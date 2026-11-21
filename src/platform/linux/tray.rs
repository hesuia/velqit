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

    /// Left empty so the panel uses the pixmaps below instead of a theme icon.
    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![icon_from_rgba(32, include_bytes!("../../../assets/icon-32.rgba")), icon_from_rgba(64, include_bytes!("../../../assets/icon-64.rgba"))]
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

/// Converts raw RGBA (assets/icon-N.rgba) to the ARGB32 network byte order SNI expects.
fn icon_from_rgba(size: i32, rgba: &[u8]) -> ksni::Icon {
    let data = rgba.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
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
