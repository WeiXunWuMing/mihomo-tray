# tray-icon 0.28.0 local patch

- Upstream: <https://github.com/tauri-apps/tray-icon>
- Version: `0.28.0` (crates.io package)
- Local change: `src/platform_impl/windows/mod.rs`, `TrayIcon::set_tooltip`.

`register_tray_icon` sets `NIF_GUID` when a stable GUID is configured.
`set_tooltip` omitted that flag from its `NIM_MODIFY` request, so Windows
looked up a different `(hWnd, uID)` identity and `Shell_NotifyIconW` failed.
The patch applies the same GUID to tooltip updates as to registration,
icon changes, visibility changes, and deletion. This keeps the tooltip in
sync after Explorer restarts as well.

The source is vendored so builds do not depend on a patched global Cargo
registry. Remove the `[patch.crates-io]` entry in the workspace `Cargo.toml`
and this directory once an upstream release contains the fix and the live
tray tooltip update has been verified against it.
