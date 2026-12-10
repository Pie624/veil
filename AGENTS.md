# Instructions for AI agents

This file is for AI coding agents (Claude Code, Codex, Cursor, Copilot and similar) working on
Veil, and for agents that *use* Veil from scripts. Humans may find it useful too.

## What Veil is

A Windows-only VLESS (+ REALITY / TLS) client. It is a thin, native front end for the official
[Xray-core](https://github.com/XTLS/Xray-core) binary: Veil writes an Xray config, runs
`xray.exe`, switches the Windows proxy, and shows status. Rust 2021 + [Slint](https://slint.dev)
1.19 (Cupertino style, **software renderer**, winit backend).

Two binaries from one crate:

| Target | Output | Notes |
| --- | --- | --- |
| `Veil` (`src/main.rs`) | `Veil.exe` | GUI, `windows_subsystem = "windows"` |
| `veil-cli` (`src/cli.rs`) | shipped as `veil.com` | Console program; Windows runs `.com` before `.exe`, so typing `veil` gets the one that can print |

## Commands

```powershell
.\fetch-xray.ps1                          # once: official Xray + Wintun into vendor\xray (SHA-256 + signature checked)
cargo build --release
cargo test --release                      # includes a test that runs `xray run -test` on generated configs
.\package.ps1                             # -> dist\Veil-<version>-win64.zip
cargo run --release --example screenshots # -> docs\screenshots\*.png (off-screen, demo data)
```

To run from `target\release`, copy `vendor\xray\xray.exe` and `wintun.dll` into
`target\release\core\` (Veil looks for `core\xray.exe` next to itself), and
`target\release\veil-cli.exe` to `target\release\veil.com` for the terminal command.

Re-run the screenshot example after any visible UI change and commit the new PNGs.

## Map

| Path | What |
| --- | --- |
| `ui/app.slint` | `AppState` global (all UI state and callbacks), pages, the window |
| `ui/widgets.slint`, `ui/theme.slint` | Apple-style widgets (Card, Row, Toggle, Segmented, TrafficLights...), system colours, icons |
| `src/main.rs` | `App` controller: connect lifecycle, tray, timers, settings, terminal-command handler, startup |
| `src/xray.rs` | Config generation (incl. TUN inbound), process spawn/stop, stats, latency probes |
| `src/server.rs` | `Server` model; `vless://`, base64 and Clash/mihomo YAML import; Clash Verge Rev import |
| `src/store.rs` | `%APPDATA%\Veil\veil.json` (settings + servers) |
| `src/sys.rs` | WinINet system proxy, job object, single instance, autostart (Run key / Task Scheduler), elevation, PATH, named-object security |
| `src/ipc.rs` | Named-pipe protocol shared by both binaries |
| `src/icon.rs`, `src/icon_draw.rs` | Custom icons (incl. rewriting Veil.exe's icon resource) and the procedural built-in icon |
| `examples/screenshots.rs` | Renders README screenshots with a custom Slint platform |

### How the pieces fit

- **Connect:** `build_config` -> `%APPDATA%\Veil\xray-config.json` -> spawn Xray with
  `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`, assigned to a kill-on-close job object -> a thread
  waits for the SOCKS port -> `on_core_ready` sets the system proxy. A generation counter makes
  stale events from older Xray processes harmless.
- **Stop:** Ctrl+Break through `AttachConsole` so Xray exits cleanly (TUN removes its routes,
  WFP filters and adapter), then a kill fallback.
- **Stats:** Xray's `metrics` listener, `GET /debug/vars`, counters of the `proxy` outbound.
  Polled once a second **only while the window is visible and connected**.
- **UI:** Rust sets `AppState` properties and implements its callbacks. `App` lives in a
  `thread_local`; background threads hand results back with `post(|app| ...)`.
- **Terminal commands:** pipe `\\.\pipe\Veil.<USERNAME>.control`. Request: one line. Reply:
  `<exit code>\n<text>`. Commands: `on`, `off`, `toggle`, `status`, `servers`, `use <n|name>`,
  `tun [on|off|status]`, `icon <path|reset>`, `log [n]`, `show`, `quit`.
- **TUN / admin:** TUN needs administrator rights. Veil relaunches itself with `runas` and
  `--after <pid>` (the new copy waits for the old one to exit). The mutex, events and pipe get the
  SDDL `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;<user SID>)S:(ML;;NW;;;ME)` so a non-admin `veil`
  can still talk to an admin Veil. With TUN on, Launch at Login uses a Task Scheduler task.
- **Command-line flags of Veil.exe:** `--tray` (start hidden), `--show`, `--quit`, `on`, `off`,
  `toggle`, `--after <pid>`. Dashes and slashes are optional.

## Ground rules

1. **Stay light.** The target is an i5-7200U with integrated graphics. A hidden, connected Veil
   must use 0% CPU: no timers or polling unless the window is visible or work is in progress.
   Keep the software renderer (OpenGL measured ~150 MB RAM vs ~28 MB). Measure before and after
   touching anything that runs repeatedly.
2. **Few dependencies.** Prefer `windows-sys` (pinned to 0.61 to match `tray-icon` and `winreg`)
   and crates already in `Cargo.lock`. No web views.
3. **Look like a Mac app.** Use the colours in `ui/theme.slint` and the existing widgets; keep
   copy short and in sentence case. The window is a fixed 360x560 logical pixels so it fits a
   1366x768 screen at 125% scaling; longer pages scroll.
4. **Secrets.** Server entries (`vless://` links, UUIDs, REALITY keys) are credentials. Never
   print, log or commit them, or anything from `%APPDATA%\Veil`. Use `example.com`,
   `203.0.113.0/24` and dummy UUIDs in tests, docs and screenshots. `vendor/`, `target/` and
   `dist/` are not committed.
5. **Leave the machine as you found it.** If you connect, enable TUN, Launch at Login or the PATH
   entry while testing, undo it. `veil quit` (or `Veil.exe --quit`) disconnects and restores the
   proxy; afterwards `ProxyEnable` under
   `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` should be `0`.
6. **Test headlessly.** Prefer `Veil.exe --tray` plus `veil` commands to clicking the GUI; the
   person may be using the desktop. If you must send input, first confirm the Veil window is
   the foreground window.
7. **Admin needs a human.** TUN and anything elevated shows a UAC prompt. Ask before triggering
   it and never try to bypass UAC.
8. **Validate Xray configs** with `xray run -test -c <file>` (the unit tests do this for the
   generated configs). Check option names against the Xray docs for the pinned version.
9. **Updating Xray:** bump the version and SHA-256 (from the release's `.dgst`) in
   `fetch-xray.ps1`, run `cargo test --release`, and update the version in `README.md` and
   `dist-readme.txt`.

## Known gotchas

- Slint `ScrollView`: use `content-width` / `content-height` / `content-y`; the `viewport-*`
  names are deprecated.
- Slint rejects `width` together with `min-width` on one element; `PushButton` has `base-width`.
- Window attributes (DWM shadow, rounded corners, position) are set in
  `BackendSelector::with_winit_window_attributes_hook` (Slint feature `unstable-winit-030`).
- Windows PowerShell 5.1 `Set-Content -Encoding utf8` adds a BOM. `Store::load` tolerates it,
  but write JSON with `[IO.File]::WriteAllText(path, text, (New-Object Text.UTF8Encoding($false)))`.
- Named-pipe server: close the handle after `FlushFileBuffers`; `DisconnectNamedPipe` makes the
  client's last read fail with error 233 instead of a clean end of file.
- Synthetic clicks: Slint uses the last pointer position it saw, so move the mouse onto the
  target (real move events) before pressing.
- A running exe can't be modified: the icon feature patches a copy and swaps it in.
- Routing order matters: private ranges go `direct` first; in TUN mode, multicast and broadcast
  (LLMNR, mDNS, NetBIOS, which Windows sends into every adapter) are `block`ed before that.
  Xray reuses an existing Wintun adapter named `Veil`.

## Releasing

1. Bump `version` in `Cargo.toml`.
2. `cargo test --release`, `cargo build --release`, `.\package.ps1`.
3. Smoke test from `dist\Veil`: `.\veil on`, `.\veil status`, `.\veil off`, `.\veil quit`.
4. `gh release create vX.Y.Z dist\Veil-X.Y.Z-win64.zip` with notes and the zip's SHA-256.

## Using Veil from an agent

If you only need to *operate* Veil (for example to route your own requests through the user's
tunnel), use the terminal command and don't touch the GUI:

- `veil status`: exit code `0` when connected, `1` when not; the text lists ports and traffic.
- `veil on`: blocks until connected; exit `1` with the reason if it can't connect.
- `veil off`, `veil servers`, `veil use <n|name>`, `veil log 100`.
- Route your own traffic through SOCKS5 `127.0.0.1:10808` or HTTP `127.0.0.1:10809`
  (the user can change these; `veil status` shows the current ones).
- Don't add, remove or export servers, change settings, or turn on TUN unless the person asked.
