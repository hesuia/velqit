//! Tray icon through StatusNotifierItem (KDE, Xfce, Cinnamon, ...; GNOME needs the AppIndicator
//! extension). `ksni` serves it over D-Bus from its own thread.

use super::Notify;
use crate::platform::Event;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct VelqitTray {
    notify: Notify,
    remap_paused: Arc<AtomicBool>,
}

impl ksni::Tray for VelqitTray {
    fn id(&self) -> String {
        "velqit".into()
    }

    fn title(&self) -> String {
        "velqit".into()
    }

    fn icon_name(&self) -> String {
        "edit-paste".into()
    }

    /// Used when the icon theme has no `edit-paste`.
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![fallback_icon(32)]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "velqit".into(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.notify)(Event::TrayOpen);
    }

    /// Implemented (empty) so ksni rebuilds the menu each time it opens: the pause states may
    /// have been changed from the window meanwhile.
    fn menu_about_to_show(&mut self) {}

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, ev: fn() -> Event| {
            StandardItem { label: label.into(), activate: Box::new(move |t: &mut Self| (t.notify)(ev())), ..Default::default() }.into()
        };
        let check = |label: &str, checked: bool, ev: fn() -> Event| {
            CheckmarkItem { label: label.into(), checked, activate: Box::new(move |t: &mut Self| (t.notify)(ev())), ..Default::default() }.into()
        };
        vec![
            item("開く", || Event::TrayOpen),
            MenuItem::Separator,
            check("キーリマップを一時停止", self.remap_paused.load(Ordering::Relaxed), || Event::TrayToggleRemap),
            check("クリップボード履歴を一時停止", crate::clipboard::is_paused(), || Event::TrayToggleClip),
            MenuItem::Separator,
            item("終了", || Event::TrayQuit),
        ]
    }
}

/// A plain rounded square in the accent color, as ARGB32 in network byte order.
fn fallback_icon(size: i32) -> ksni::Icon {
    let r = size as f32 * 0.2;
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Distance outside the inner rectangle, for the rounded corners.
            let dx = (r - x as f32 - 0.5).max(x as f32 + 0.5 - (size as f32 - r)).max(0.0);
            let dy = (r - y as f32 - 0.5).max(y as f32 + 0.5 - (size as f32 - r)).max(0.0);
            let inside = (dx * dx + dy * dy).sqrt() <= r;
            data.extend_from_slice(if inside { &[0xFF, 0x3A, 0x6E, 0xD8] } else { &[0, 0, 0, 0] });
        }
    }
    ksni::Icon { width: size, height: size, data }
}

pub struct Tray {
    handle: Handle<VelqitTray>,
}

impl Tray {
    /// Starts serving the icon. Registers even if no StatusNotifierWatcher is up yet (velqit
    /// may start before the panel at login); the icon appears once one is. Fails without a
    /// session bus.
    pub fn spawn(notify: Notify, remap_paused: Arc<AtomicBool>) -> Option<Tray> {
        let tray = VelqitTray { notify, remap_paused };
        match tray.assume_sni_available(true).spawn() {
            Ok(handle) => Some(Tray { handle }),
            Err(e) => {
                eprintln!("tray icon unavailable: {e}");
                None
            }
        }
    }

    /// Re-reads the menu state (after a pause toggle). `update` blocks on the tray thread, so
    /// it runs on its own thread to keep the UI thread free.
    pub fn refresh(&self) {
        let handle = self.handle.clone();
        let _ = std::thread::Builder::new().name("velqit-tray-refresh".into()).spawn(move || {
            handle.update(|_| {});
        });
    }

    pub fn shutdown(&self) {
        self.handle.shutdown().wait();
    }
}
