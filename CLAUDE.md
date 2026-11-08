# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

velqit: clipboard history, snippets, notes and key remapping in one tray app (Rust + eframe/egui). Windows is the primary target; Linux only has the GUI and data features so far.

## Commands

**Migration in progress (egui -> Slint, see docs/slint-migration/HANDOFF.md).** The old egui UI is parked in `old_egui/` (not compiled) until each tab is ported to `ui/*.slint` + `src/app.rs`. After cloning, run `scripts/apply-slint-patch.sh` once (builds `vendor/i-slint-core` with the IME patch; Cargo.toml needs it).

Development happens in WSL; the Windows build is cross-compiled and run on the Windows host.

- Check both targets (keep clippy at 0 warnings on both): `cargo clippy` and `cargo clippy --target x86_64-pc-windows-gnu`
- Unit tests (run natively): `cargo test`
- Windows exe: `cargo build --release --target x86_64-pc-windows-gnu` (~1 min; `target/x86_64-pc-windows-gnu/release/velqit.exe`)
- Run it on Windows by copying the exe under `/mnt/c/Users/Public/velqit-test/` — see `/windows-test`.

## Architecture

- `src/remap.rs` is the OS-independent remap engine (pure state machine, unit-tested). Platform code only feeds it key events and sends back the returned `Action`s. Add remap behavior and tests here, not in the backend.
- `src/platform/windows.rs` owns one thread with the low-level keyboard hook, `RegisterHotKey` and the tray window. `platform/other.rs` is the stub for non-Windows; keep both APIs identical.
- `src/keys.rs` key names use Windows virtual-key codes; other backends must translate.
- `src/app/` is the window: `mod.rs` has the shared state, tab bar and hint/status bar; one `*_tab.rs` per tab; `widgets.rs` has the shared layout pieces (`section`, `list_row`, `primary_button`, `confirm_button`, `empty_state`, `apply_bar`). Keep the layout consistent: list on the left, chosen item on the right with its main action first (filled) and delete last; settings in titled `section`s with a one-line description.
- Settings, history, snippets and notes all live in one `data.json` (`%APPDATA%\velqit\data\`), written atomically from `model.rs`.

## Gotchas

- winit registers raw keyboard input at startup, which silently stops our `WH_KEYBOARD_LL` hook from being called. `Platform::start` removes that registration (`unregister_raw_input`); it must run after the event loop exists. Do not remove it.
- Injected keys carry `dwExtraInfo` tags (`TAG_OUT` / `TAG_TEMP`) so the hook ignores them. `TAG_OUT` events are reported back to the engine as held keys; `TAG_TEMP` (modifier tweaks, paste) are not. Never hold the `ENGINE` lock while calling `SendInput`.
- egui's bundled fonts lack Japanese and emoji. Japanese comes from a system font (`install_cjk_font`); don't use emoji in the UI, they render as tofu. Use plain text or `★ ☆ ×`.
- `eframe` features are limited to `glow` + `x11` on purpose (`wgpu`/`wayland` pull in versions that don't resolve).

## Conventions

- Commit messages and code comments in English; user-facing UI strings in Japanese.
- Develop and commit on `dev`. `main` holds releases only: merge `dev` into `main` (`git merge --no-ff dev`) when a body of work is complete or the version is bumped, then switch back to `dev`. Never commit directly to `main`.
- Windows test needs only one velqit instance (single-instance mutex); the user may have their own copy running, so ask before killing it.
