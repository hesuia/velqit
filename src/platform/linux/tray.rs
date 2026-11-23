//! Tray icon through StatusNotifierItem (KDE, Xfce, Cinnamon, ...; GNOME needs the AppIndicator
//! extension). `ksni` serves it over D-Bus from its own thread.

use crate::platform::Event;
use crate::platform::common::{Notifier, TrayItem, tray_menu};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct VelqitTray {
    notifier: Notifier,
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
        self.notifier.send(Event::TrayOpen);
    }

    /// Implemented (empty) so ksni rebuilds the menu each time it opens: the pause states may
    /// have been changed from the window meanwhile.
    fn menu_about_to_show(&mut self) {}

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let items = tray_menu(self.remap_paused.load(Ordering::Relaxed));
        items
            .into_iter()
            .map(|item| match item {
                TrayItem::Separator => MenuItem::Separator,
                TrayItem::Entry { label, checked, event } => {
                    let activate = Box::new(move |t: &mut Self| t.notifier.send(event));
                    match checked {
                        None => StandardItem { label: label.into(), activate, ..Default::default() }.into(),
                        Some(checked) => CheckmarkItem { label: label.into(), checked, activate, ..Default::default() }.into(),
                    }
                }
            })
            .collect()
    }
}

/// Converts raw RGBA (assets/icon-N.rgba) to the ARGB32 network byte order SNI expects.
fn icon_from_rgba(size: i32, rgba: &[u8]) -> ksni::Icon {
    let data = rgba.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [a, r, g, b]).collect();
    ksni::Icon { width: size, height: size, data }
}

pub struct Tray {
    handle: Handle<VelqitTray>,
}

impl Tray {
    /// Starts serving the icon. Registers even if no StatusNotifierWatcher is up yet (velqit
    /// may start before the panel at login); the icon appears once one is. Fails without a
    /// session bus.
    pub fn spawn(notifier: Notifier, remap_paused: Arc<AtomicBool>) -> Option<Tray> {
        let tray = VelqitTray { notifier, remap_paused };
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
