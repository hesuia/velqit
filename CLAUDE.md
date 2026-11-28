# CLAUDE.md

velqit: clipboard history, snippets, notes and key remapping in one tray app (Rust + Slint, software renderer). Windows is the primary target; Linux has the GUI, data features, key remapping and hotkeys (`platform/linux/remap.rs` / `hotkey.rs`: evdev grab + uinput, needs `input` group access; hotkeys are matched on the remapped output stream, so any configured hotkey keeps the keyboards grabbed), a StatusNotifierItem tray (`tray.rs`, `ksni`), single instance (`instance.rs`: running `velqit` again opens the window, `velqit --action clipboard|snippets|new-note` can be bound to a desktop shortcut), XDG autostart and window drag, and in X11 sessions (`x11.rs`, `x11rb`; chosen at run time like winit does) paste via XTest, foreground tracking, raise/center and the clipboard source app. Under Wayland those X11 parts are stubs (no paste, no foreground tracking).

## Commands

**After cloning, run `scripts/apply-slint-patch.sh` once.** It downloads `i-slint-core` into `vendor/` (untracked) and applies `patches/i-slint-core-1.19.0.patch` (IME composition drawn as underlines instead of the selection colour; TAB drawn as ~4 spaces instead of the missing-glyph box; named fallback fonts such as Cambria Math / Segoe UI Symbol for symbols parley's per-script fallback misses, e.g. 𝐸); `Cargo.toml` points `[patch.crates-io]` at it. To bump slint: change the `~x.y` pins in `Cargo.toml` and `VER` in the script, port the patch (regenerate it with `diff -ruN` against the pristine crate) and re-run the script.

Development happens in WSL; the Windows build is cross-compiled and run on the Windows host.

- Format: `cargo fmt` (style: `rustfmt.toml`). Run it after editing Rust and before `audit`.
- Check both targets (keep clippy at 0 warnings on both): `cargo clippy` and `cargo clippy --target x86_64-pc-windows-gnu`
- Unit tests (run natively): `cargo test`
- Windows exe: `cargo build --release --target x86_64-pc-windows-gnu` (~2 min with LTO; `target/x86_64-pc-windows-gnu/release/velqit.exe`). Use `--profile fast` (no LTO, ~5 s incremental; `target/x86_64-pc-windows-gnu/fast/velqit.exe`) for exes the user only tests, and `--release` for real use / handover and for measuring memory or speed.
- Run it on Windows by copying the exe under `/mnt/c/Users/Public/velqit-test/`; see `/windows-test`.

## Architecture

**Platform layer** (`src/platform/`)
- `mod.rs` defines `Event`, `HotkeyAction` and `Waker`, and re-exports an explicit list of items from the active backend (`windows/`, `linux/` or `other.rs`). Both backends must provide exactly those items, including the `AUTOSTART_SUPPORTED` constant and `clipboard_idle_poll()`; app code never uses `cfg!(windows)`.
- `common.rs` holds what both native backends share, so they behave the same: `Notifier` (queue an event + wake the UI), `lock`, hotkey parsing (`parse_hotkeys`), the tray menu (`tray_menu`), `take_finished` for the key capture, `Rect` and the main window title. Put new cross-backend logic there instead of writing it twice.
- `windows/` owns one thread (`mod.rs`) with the low-level keyboard hook (`hook.rs`), `RegisterHotKey` (`hotkey.rs`) and the tray window (`tray.rs`). `window.rs` (drag, raise, foreground tracking, raw-input fix), `clipboard_owner.rs` and `autostart.rs` hold the rest.
- `linux/` is the Linux backend (remap + hotkeys via evdev/uinput, keyboard detection / safe grab / virtual keyboard / hotplug in `device.rs`, VK <-> evdev table in `keymap.rs`, tray, single instance, autostart, and X11-only paste / window tracking in `x11.rs`; keep all Linux-specific code here). `other.rs` is the all-stub fallback for any other OS.
- `src/remap.rs` is the OS-independent remap engine (pure state machine, unit-tested). Platform code only feeds it key events and sends back the returned `Action`s. Add remap behavior and tests here, not in the backend.
- `src/keys.rs` key names use Windows virtual-key codes; other backends must translate.

**Rust app** (`src/app/`)
- `mod.rs` has `State` (all UI state, in a thread-local reached via `with_state`), the event pump and window lifecycle.
- One `*_tab.rs` per tab with `setup` (registers callbacks once), `*_refresh` (pushes data into the globals) and the tab's own state struct (`ClipView`, `SnipView`, `NoteView`, `RemapView`, held in `State` as `clip` / `snip` / `note` / `remap`). App-wide state stays directly in `State`.
- `markdown.rs` turns note text into preview blocks; `text.rs` has formatting and list helpers (`step`, `header`, ...).
- Outside `app/`: `model.rs` (data types, JSON files, backups; note/snippet edits go through its helpers such as `Note::set_text`), `search.rs` (search tokens and `ClipFilter`), `time.rs` (timestamps and their display), `history.rs` (SQLite history).
- Background threads (platform, clipboard watcher) never touch the UI; they queue work and call a `Waker`, which does `invoke_from_event_loop(pump)`.
- No window exists until the first hotkey / tray action (keeps a hidden tray app small). Startup never opens a window. Debug aids (these do open one at startup): `--tab N`, `--open-note`.

**UI** (`ui/*.slint`)
- `main.slint` (window, tab bar, hint/status bar), `common.slint` (shared pieces: `Section`, `ItemList`, `ConfirmButton`, `ApplyBar`, `Chip`, ...), one `*_tab.slint` per tab, `note_window.slint`.
- Each tab keeps its state and callbacks in a `global` (`Clip`, `Snip`, `Notes`, `Remap`, `DataTab`, `SettingsTab`, `Shell`).
- Keep the layout consistent: list on the left, chosen item on the right with its main action first (filled) and delete last; settings in titled `Section`s with a one-line description.

**Data**
- Everything lives in `%APPDATA%\velqit\data\`: `settings.json`, `snippets.json` and `notes.json` (meant to be shareable via git / chezmoi), `local.json` (machine-specific settings: `LocalSettings`), and `history.db` (SQLite, `history.rs`). `model.rs` writes each JSON file atomically and only when its content changed. Machine-specific settings go in `LocalSettings`, not `Settings`.

## Gotchas

- winit registers raw keyboard input at startup, which silently stops our `WH_KEYBOARD_LL` hook from being called. `Platform::start` removes that registration (`unregister_raw_input` in `windows/window.rs`) and `platform::window_created()` repeats it after a window is created or shown. It must run after the event loop exists. Do not remove it.
- Injected keys carry `dwExtraInfo` tags (`TAG_OUT` / `TAG_TEMP`, in `windows/hook.rs`) so the hook ignores them. `TAG_OUT` events are reported back to the engine as held keys; `TAG_TEMP` (modifier tweaks, paste) are not. Never hold the `ENGINE` lock while calling `SendInput`.
- The renderer is chosen at startup, not later: `select_renderer` in `main.rs` calls `BackendSelector` from `Settings.renderer` (`software` default, `femtovg`; `--renderer NAME` overrides for one run). Slint cannot switch after the first window, so the Settings combo only takes effect on restart. Always select explicitly: with several renderers compiled in, the default would no longer be software, and OpenGL costs ~90 MB resident vs ~10 MB.
- Slint struct/global fields are kebab-case in `.slint` and snake_case in Rust. Never call into `with_state` while already inside it (a Slint setter that fires a callback synchronously would re-enter); `with_state` returns `None` instead of panicking in that case.
- Text fields that the user types in are bound two-way to a global (`text <=> Snip.body`) and only (re)loaded from Rust when the selection changes, otherwise the cursor jumps.
- Don't use emoji in the UI; use plain text or `★ ☆ ×`. The font is `Yu Gothic UI` (Windows).

## Delegation (keep the main context small)

- Codebase searches go to subagents, not the main session: `search` for "where / how does X work" exploration, `grep` for every definition and call site of a symbol. Only Read a file directly when you are about to edit it and already know where.
- Tests and checks go to `audit`: after editing Rust code (or anything that can affect tests/clippy), run `cargo fmt` yourself, then `audit` (`cargo test`, `cargo clippy` on both targets, diff review) before committing. Skip `audit` when the change cannot affect them, e.g. only `.slint` / docs / scripts changed and the Windows build already compiled. It runs in the working tree (no worktree) and only reports, so don't edit files while it runs. Don't run `cargo test` / `cargo clippy` in the main session.
- Exceptions: `cargo fmt`, `cargo build` for `/windows-test`, and quick one-off commands whose output you need in full.

## Conventions

- Commit messages and code comments in English; user-facing UI strings in Japanese.
- `unsafe`: keep each block to the FFI call itself with a `// SAFETY:` comment (clippy `undocumented_unsafe_blocks` warns), keep functions safe unless callers must uphold something, and free Win32 handles through `windows::core::Owned` instead of manual close calls.
- Develop and commit on `dev`. `main` holds releases only: merge `dev` into `main` (`git merge --no-ff dev`) when a body of work is complete or the version is bumped, then switch back to `dev`. Never commit directly to `main`.
- Windows test needs only one velqit instance (single-instance mutex); the user may have their own copy running, so ask before killing it.
