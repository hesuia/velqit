---
name: windows-test
description: Cross-build velqit and run it on the Windows host (from WSL) to verify a change in the real app, including simulated key input.
disable-model-invocation: true
---

Verify the current change on Windows.

1. Tests and clippy (both targets) must be clean: run the `audit` subagent unless it already passed on the current changes. Don't run `cargo test` / `cargo clippy` in the main session.
2. Check for a running instance: `powershell.exe -NoProfile -Command "Get-Process velqit* | Select Id,StartTime,Path"`. The user may be using it. If one is running, ask before stopping it (the single-instance mutex otherwise makes the new launch exit silently, and the exe can't be overwritten while running).
3. Back up the real data before any test that writes settings: copy the `*.json` files and `history.db*` in `/mnt/c/Users/*/AppData/Roaming/velqit/data/` to the scratchpad, and restore it (verify with `cmp`) when done. Never overwrite it without a backup.
4. `cargo build --profile fast --target x86_64-pc-windows-gnu` (no LTO, quicker; use `--release` when handing over a release build), then copy `target/x86_64-pc-windows-gnu/fast/velqit.exe` (or `release/`) to `/mnt/c/Users/Public/velqit-test/`.
5. Drive it from a PowerShell script (`powershell.exe -NoProfile -STA -ExecutionPolicy Bypass -File ...` with a `C:\...` path; write the script under `/mnt/c/Users/Public/velqit-test/`):
   - Key input: `keybd_event` via `Add-Type` P/Invoke.
   - UI: `SetForegroundWindow` + `GetWindowRect` + `CopyFromScreen` to save a PNG, then Read it. `SetProcessDPIAware` first so coordinates are real pixels.
   - Key-behavior tests: a WinForms form with a TextBox in the foreground, send keys, compare `.Text`.
6. Clean up: stop test instances, delete the scripts/PNGs, restore those data files, and relaunch the user's instance if you stopped it.
