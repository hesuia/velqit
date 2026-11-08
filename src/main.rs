#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// TODO(slint-migration): remove once the tabs are ported and use the model/clipboard APIs again.
#![allow(dead_code)]

mod app;
mod clipboard;
mod keys;
mod model;
mod platform;
mod remap;

slint::include_modules!();

fn main() {
    if !platform::ensure_single_instance() {
        return;
    }
    let start_hidden = std::env::args().any(|a| a == "--hidden");
    app::run(model::Data::load(), start_hidden);
}
