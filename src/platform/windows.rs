//! Win32 backend. A dedicated thread owns the low-level keyboard hook, the registered
//! hotkeys and the tray icon window, and runs their message loop.

use super::{Event, HotkeyAction, Waker};
use crate::keys;
use crate::model::{Settings, Source};
use crate::remap::{Action, Engine};
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Marks input we inject so our own hook lets it through. Remap outputs count as keys the
/// user is holding; temporary modifier adjustments (and pastes) don't.
const TAG_OUT: usize = 0x5645_4C51; // "VELQ"
const TAG_TEMP: usize = 0x5645_4C52;
const WM_APPLY_HOTKEYS: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
const MENU_PAUSE_REMAP: usize = 3;
const MENU_PAUSE_CLIP: usize = 4;

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);
static PREV_WINDOW: AtomicIsize = AtomicIsize::new(0);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static EVENTS: OnceLock<(Sender<Event>, Waker)> = OnceLock::new();
/// Hotkeys waiting to be (re)registered by the platform thread, and the resulting errors.
static PENDING_HOTKEYS: Mutex<Vec<(HotkeyAction, String)>> = Mutex::new(Vec::new());
static HOTKEY_ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Records a key combination for the remap editor. Keys are swallowed while recording.
#[derive(Default)]
struct Capture {
    keys: Vec<u16>,
    held: Vec<u16>,
    done: bool,
}

impl Capture {
    fn feed(&mut self, vk: u16, down: bool) {
        if self.done {
            return;
        }
        if down {
            if !self.held.contains(&vk) {
                self.held.push(vk);
                self.keys.retain(|&k| k != vk);
                self.keys.push(vk);
            }
        } else {
            self.held.retain(|&k| k != vk);
            // Ignore releases of keys that were already down when recording started.
            self.done = self.held.is_empty() && !self.keys.is_empty();
        }
    }
}

pub struct Platform {
    thread_id: AtomicU32,
}

fn emit(ev: Event) {
    if let Some((tx, wake)) = EVENTS.get() {
        let _ = tx.send(ev);
        wake();
    }
}

impl Platform {
    /// Must be called on the main thread after the event loop has been created.
    pub fn start(wake: Waker, tx: Sender<Event>) -> Self {
        let _ = EVENTS.set((tx, wake));
        unregister_raw_input();
        let (id_tx, id_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("velqit-platform".into())
            .spawn(move || unsafe { platform_thread(id_tx) })
            .expect("spawn platform thread");
        let thread_id = id_rx.recv().unwrap_or(0);
        Platform { thread_id: AtomicU32::new(thread_id) }
    }

    pub fn set_remap_paused(&self, paused: bool) {
        ENGINE.lock().unwrap().get_or_insert_with(Engine::new).set_paused(paused);
    }

    pub fn apply(&self, settings: &Settings) -> Vec<String> {
        let mut errors = ENGINE.lock().unwrap().get_or_insert_with(Engine::new).set_rules(&settings.remaps);

        let hk = &settings.hotkeys;
        *PENDING_HOTKEYS.lock().unwrap() = vec![
            (HotkeyAction::Clipboard, hk.clipboard.clone()),
            (HotkeyAction::Snippets, hk.snippets.clone()),
            (HotkeyAction::NewNote, hk.new_note.clone()),
        ];
        // Hotkeys belong to the thread that registers them, so let the platform thread do it
        // and wait briefly for its result.
        HOTKEY_ERRORS.lock().unwrap().clear();
        let tid = self.thread_id.load(Ordering::Relaxed);
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APPLY_HOTKEYS, WPARAM(0), LPARAM(0));
        }
        for _ in 0..50 {
            if PENDING_HOTKEYS.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        errors.extend(HOTKEY_ERRORS.lock().unwrap().drain(..));
        errors
    }

    /// Switches back to the window that was active before our hotkey, and sends Ctrl+V.
    pub fn paste_to_previous(&self, cursor_back: usize) {
        let prev = PREV_WINDOW.load(Ordering::Relaxed);
        std::thread::spawn(move || unsafe {
            std::thread::sleep(Duration::from_millis(120));
            if prev != 0 {
                let _ = SetForegroundWindow(HWND(prev as _));
                std::thread::sleep(Duration::from_millis(80));
            }
            let v = b'V' as u16;
            send(&[
                Action::Temp(VK_LCONTROL.0, true),
                Action::Temp(v, true),
                Action::Temp(v, false),
                Action::Temp(VK_LCONTROL.0, false),
            ]);
            if cursor_back > 0 {
                // Let the target finish pasting before the caret moves.
                std::thread::sleep(Duration::from_millis(120));
                let left: Vec<Action> = (0..cursor_back)
                    .flat_map(|_| [Action::Temp(VK_LEFT.0, true), Action::Temp(VK_LEFT.0, false)])
                    .collect();
                send(&left);
            }
        });
    }

    pub fn start_capture(&self) {
        *CAPTURE.lock().unwrap() = Some(Capture::default());
    }

    pub fn cancel_capture(&self) {
        *CAPTURE.lock().unwrap() = None;
    }

    /// Returns the recorded keys once every captured key has been released.
    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        let mut cap = CAPTURE.lock().unwrap();
        if cap.as_ref().is_some_and(|c| c.done) {
            return cap.take().map(|c| c.keys);
        }
        None
    }

    pub fn shutdown(&self) {
        unsafe {
            let hwnd = TRAY_HWND.load(Ordering::Relaxed);
            if hwnd != 0 {
                let nid = tray_data(HWND(hwnd as _));
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            let _ = PostThreadMessageW(self.thread_id.load(Ordering::Relaxed), WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// True if the current clipboard content asked to be excluded from history (e.g. passwords).
pub fn clipboard_is_sensitive() -> bool {
    unsafe {
        use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
        let fmt = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        fmt != 0 && IsClipboardFormatAvailable(fmt).is_ok()
    }
}

/// The app that put the current content on the clipboard, and its window title.
///
/// The clipboard owner is usually a hidden window, so the title comes from the foreground
/// window when it belongs to the same process. Without an owner, the foreground window is used.
pub fn clipboard_source() -> Source {
    use windows::Win32::System::DataExchange::GetClipboardOwner;
    unsafe {
        let fg = GetForegroundWindow();
        let fg_pid = window_pid(fg);
        let owner_pid = GetClipboardOwner().ok().map(window_pid).filter(|&p| p != 0);
        let Some(pid) = owner_pid.or((fg_pid != 0).then_some(fg_pid)) else {
            return Source::default();
        };
        let title = if pid == fg_pid { window_title(fg) } else { String::new() };
        Source { app: process_exe(pid).unwrap_or_default(), title }
    }
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    if !hwnd.is_invalid() {
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    }
    pid
}

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    let title = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    title.trim().chars().take(200).collect()
}

/// Executable name (lower case) of a process.
fn process_exe(pid: u32) -> Option<String> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::core::PWSTR;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(process, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        r.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_lowercase)
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("velqit");

/// True if velqit is registered to start at login.
pub fn autostart_enabled() -> bool {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_READ, &mut key).is_err() {
            return false;
        }
        let found = RegQueryValueExW(key, RUN_VALUE, None, None, None, None).is_ok();
        let _ = RegCloseKey(key);
        found
    }
}

/// Adds or removes the per-user `Run` entry that starts velqit hidden at login.
pub fn set_autostart(enable: bool) -> Result<(), String> {
    use windows::Win32::System::Registry::*;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE, &mut key)
            .ok()
            .map_err(|e| e.to_string())?;
        let result = if enable {
            let cmd = format!("\"{}\" --hidden", exe.display());
            let bytes: Vec<u8> = cmd.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(&bytes)).ok()
        } else {
            match RegDeleteValueW(key, RUN_VALUE) {
                e if e == ERROR_FILE_NOT_FOUND => Ok(()),
                e => e.ok(),
            }
        };
        let _ = RegCloseKey(key);
        result.map_err(|e| e.to_string())
    }
}

/// Returns false if another instance is already running.
pub fn ensure_single_instance() -> bool {
    unsafe {
        // Intentionally leaked: the mutex must live as long as the process.
        let _ = CreateMutexW(None, true, w!("Local\\velqit-single-instance"));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Starts a native move/resize drag of the foreground window (ours, since the user just clicked it).
/// `hit` is a Win32 hit-test code: 2 = caption (move), 10..=17 = the resize edges and corners.
pub fn begin_window_drag(hit: i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, WM_NCLBUTTONDOWN};
    unsafe {
        let hwnd = GetForegroundWindow();
        // Focus may have moved since the click; never start a drag on another application's window.
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if hwnd.is_invalid() || pid != std::process::id() {
            return;
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // The move/size loop needs the screen position of the click in lParam (as winit's drag_window does).
        let pos = ((pt.y as u16 as u32) << 16) | (pt.x as u16 as u32);
        let _ = ReleaseCapture();
        let _ = PostMessageW(Some(hwnd), WM_NCLBUTTONDOWN, WPARAM(hit as usize), LPARAM(pos as isize));
    }
}

/// Whether the foreground window belongs to this process (`None` while there is none).
pub fn foreground_is_own() -> Option<bool> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        Some(pid == std::process::id())
    }
}

/// Raises the main window (found by its title among this thread's windows) above the others and
/// asks for the focus. `show()` alone does nothing when Slint already considers the window visible,
/// e.g. when it was only covered by another application's window.
pub fn raise_main_window() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        unsafe {
            if window_title(hwnd) == "velqit" {
                *(lparam.0 as *mut HWND) = hwnd;
                return windows::core::BOOL(0);
            }
        }
        windows::core::BOOL(1)
    }
    unsafe {
        let mut main = HWND::default();
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find), LPARAM(&mut main as *mut HWND as isize));
        if main.is_invalid() {
            return;
        }
        if IsIconic(main).as_bool() {
            let _ = ShowWindow(main, SW_RESTORE);
        }
        let _ = SetWindowPos(main, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetWindowPos(main, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetForegroundWindow(main);
    }
}

/// Call again after creating a window: winit may register raw input once more.
pub fn reapply_raw_input_fix() {
    unregister_raw_input();
}

/// winit registers the process for raw keyboard/mouse input, which stops our low-level
/// keyboard hook from being called. winit only uses window messages, so drop the registration.
pub fn unregister_raw_input() {
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
    let devices = [2u16, 6].map(|usage| RAWINPUTDEVICE {
        usUsagePage: 1, // generic desktop: 2 = mouse, 6 = keyboard
        usUsage: usage,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND::default(),
    });
    if let Err(e) = unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) } {
        eprintln!("failed to unregister raw input: {e}");
    }
}

fn send(actions: &[Action]) {
    if actions.is_empty() {
        return;
    }
    let inputs: Vec<INPUT> = actions
        .iter()
        .map(|&a| match a {
            Action::Out(vk, down) => key_input(vk, down, TAG_OUT),
            Action::Temp(vk, down) => key_input(vk, down, TAG_TEMP),
        })
        .collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

fn key_input(vk: u16, down: bool, tag: usize) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if keys::is_extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: tag,
            },
        },
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = (info.vkCode & 0xFF) as u16;
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // The lock is released before injecting: SendInput may re-enter this hook.
            let actions = match info.dwExtraInfo {
                TAG_TEMP => None,
                TAG_OUT => {
                    if let Some(e) = ENGINE.lock().unwrap().as_mut() {
                        e.observe(vk, down);
                    }
                    None
                }
                _ => {
                    if let Some(cap) = CAPTURE.lock().unwrap().as_mut() {
                        cap.feed(vk, down);
                        if let Some((_, wake)) = EVENTS.get() {
                            wake();
                        }
                        return LRESULT(1);
                    }
                    ENGINE.lock().unwrap().as_mut().and_then(|e| e.handle(vk, down))
                }
            };
            if let Some(actions) = actions {
                send(&actions);
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() },
        ..Default::default()
    };
    for (dst, src) in nid.szTip.iter_mut().zip("velqit".encode_utf16()) {
        *dst = src;
    }
    nid
}

unsafe extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_CLIPBOARDUPDATE {
            crate::clipboard::notify();
            return LRESULT(0);
        }
        if msg == WM_TRAY {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => emit(Event::TrayOpen),
                WM_RBUTTONUP => {
                    let menu = CreatePopupMenu().unwrap();
                    let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("開く"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let remap_paused = ENGINE.lock().unwrap().as_ref().is_some_and(Engine::paused);
                    let checked = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(menu, MF_STRING | checked(remap_paused), MENU_PAUSE_REMAP, w!("キーリマップを一時停止"));
                    let _ = AppendMenuW(menu, MF_STRING | checked(crate::clipboard::is_paused()), MENU_PAUSE_CLIP, w!("クリップボード履歴を一時停止"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("終了"));
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    // Required so the menu closes when clicking elsewhere.
                    let _ = SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
                    let _ = DestroyMenu(menu);
                    match cmd.0 as usize {
                        MENU_OPEN => emit(Event::TrayOpen),
                        MENU_PAUSE_REMAP => emit(Event::TrayToggleRemap),
                        MENU_PAUSE_CLIP => emit(Event::TrayToggleClip),
                        MENU_QUIT => emit(Event::TrayQuit),
                        _ => {}
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe fn create_tray() -> Option<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(tray_wndproc),
            hInstance: instance,
            lpszClassName: w!("VelqitTray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("VelqitTray"),
            w!("velqit"),
            WINDOW_STYLE(0),
            0, 0, 0, 0,
            None, None, Some(instance), None,
        )
        .ok()?;
        let nid = tray_data(hwnd);
        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            return None;
        }
        TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        if let Err(e) = windows::Win32::System::DataExchange::AddClipboardFormatListener(hwnd) {
            eprintln!("failed to listen for clipboard updates: {e}");
        }
        Some(hwnd)
    }
}

unsafe fn register_hotkeys(registered: &mut Vec<i32>) {
    unsafe {
        for id in registered.drain(..) {
            let _ = UnregisterHotKey(None, id);
        }
        // Lock errors before draining `pending`: `apply` waits for `pending` to be empty and then
        // reads errors, which must block until we're done.
        let mut errors = HOTKEY_ERRORS.lock().unwrap();
        let pending = std::mem::take(&mut *PENDING_HOTKEYS.lock().unwrap());
        for (action, text) in pending {
            if text.trim().is_empty() {
                continue;
            }
            let (m, vk) = match keys::parse_hotkey(&text) {
                Ok(v) => v,
                Err(e) => {
                    errors.push(e);
                    continue;
                }
            };
            let mut mods = MOD_NOREPEAT;
            if m.ctrl { mods |= MOD_CONTROL; }
            if m.alt { mods |= MOD_ALT; }
            if m.shift { mods |= MOD_SHIFT; }
            if m.win { mods |= MOD_WIN; }
            let id = action as i32 + 1;
            if RegisterHotKey(None, id, mods, vk as u32).is_ok() {
                registered.push(id);
            } else {
                errors.push(format!("ホットキー '{text}' を登録できません (他のアプリが使用中の可能性)"));
            }
        }
    }
}

/// WinEvent callback: reports foreground window changes (no polling needed). Runs on the platform
/// thread through its message loop.
unsafe extern "system" fn foreground_changed(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if hwnd.is_invalid() {
        return;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    emit(Event::ForegroundChanged { own: pid == std::process::id() });
}

unsafe fn platform_thread(id_tx: std::sync::mpsc::Sender<u32>) {
    unsafe {
        // Make sure the thread has a message queue before anyone posts to it.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
        let _ = id_tx.send(GetCurrentThreadId());

        let module = GetModuleHandleW(None).ok().map(HINSTANCE::from);
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0);
        if hook.is_err() {
            eprintln!("keyboard hook failed: {hook:?}");
        }
        let fg_hook = windows::Win32::UI::Accessibility::SetWinEventHook(
            windows::Win32::UI::WindowsAndMessaging::EVENT_SYSTEM_FOREGROUND,
            windows::Win32::UI::WindowsAndMessaging::EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::WINEVENT_OUTOFCONTEXT,
        );
        let _tray = create_tray();
        let mut registered = Vec::new();

        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_HOTKEY => {
                    PREV_WINDOW.store(GetForegroundWindow().0 as isize, Ordering::Relaxed);
                    let action = match msg.wParam.0 {
                        1 => HotkeyAction::Clipboard,
                        2 => HotkeyAction::Snippets,
                        _ => HotkeyAction::NewNote,
                    };
                    emit(Event::Hotkey(action));
                }
                WM_APPLY_HOTKEYS => register_hotkeys(&mut registered),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if let Ok(h) = hook {
            let _ = UnhookWindowsHookEx(h);
        }
        let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(fg_hook);
    }
}

