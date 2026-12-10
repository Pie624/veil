# Veil

A small, fast **VLESS + REALITY** client for Windows with a clean, macOS-style interface.
Veil runs the official [Xray-core](https://github.com/XTLS/Xray-core) and stays out of the way with
no web view, no Electron, and no CPU use at all while it sits in the tray.

<p align="center">
  <img src="docs/screenshots/hero.png" width="760" alt="Veil connected, in light and dark mode">
</p>

- **One button.** Connect and disconnect from a big power button, the tray icon, or the terminal.
- **Light on old laptops.** It draws on the CPU (no GPU driver overhead): about 25 MB of RAM
  and 0% CPU when idle. Built for machines like an i5-7200U with integrated graphics.
- **Looks like a Mac app.** Traffic-light window controls, inset grouped settings, iOS-style
  switches, and automatic light/dark mode.
- **Easy import.** Paste `vless://` links, base64 subscriptions or Clash YAML, or import
  straight from Clash Verge Rev in one click.
- **System proxy, SOCKS5 and TUN.** Browsers use it automatically; TUN mode captures every
  app (games, voice chat, programs without proxy settings).
- **Terminal commands.** `veil on`, `veil off`, `veil status` and more.
- **Your icon.** Use any image as the taskbar, tray and `Veil.exe` icon.

Supports VLESS with REALITY or TLS over TCP (incl. `xtls-rprx-vision`), XHTTP, gRPC,
WebSocket and HTTPUpgrade.

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/settings-light.png" width="360" alt="Settings"><br><sub>Settings</sub></td>
    <td align="center"><img src="docs/screenshots/add-server.png" width="360" alt="Add Server"><br><sub>Add a server or import from Clash Verge Rev</sub></td>
  </tr>
</table>

<sub>Screenshots are rendered from the real UI with demo data:
`cargo run --release --example screenshots`.</sub>

## Install

1. Download `Veil-<version>-win64.zip` from [Releases](../../releases) and unzip it somewhere
   permanent (not Downloads), e.g. `C:\Apps\Veil`.
2. If you use Clash Verge Rev, quit it first so the two don't fight over the system proxy.
3. Run `Veil.exe`, click **Add Server…**, and paste your link or use
   **Import from Clash Verge Rev**.
4. Click the power button.

Windows SmartScreen may warn about an unrecognised app because Veil isn't code-signed:
choose **More info → Run anyway**.

## Terminal

Turn on **Settings → Command Line → Use "veil" in Terminal**, then open a new terminal:

| Command | What it does |
| --- | --- |
| `veil on` / `veil off` / `veil toggle` | Connect / disconnect (starts Veil in the tray if needed) |
| `veil status` | Connection, time, traffic; exit code 0 when connected |
| `veil servers`, `veil use 2` | List servers, switch by number or name |
| `veil tun on` / `veil tun off` | TUN mode |
| `veil icon C:\pic.png`, `veil icon reset` | Custom icon |
| `veil log`, `veil open`, `veil quit`, `veil help` | Troubleshooting and window control |

Dashes are optional (`veil -on` works). `Veil.exe on` / `Veil.exe off` also work for shortcuts.

## TUN mode

**Settings → Proxy → TUN Mode** sends every app through the tunnel using Xray's built-in
TUN (Wintun). It needs administrator rights, so Veil restarts itself once through a UAC
prompt; with **Launch at Login** on, it then starts through Task Scheduler so you aren't asked
at every sign-in. While TUN is on, DNS goes through the tunnel, IPv6 is blocked rather than
leaking around it, and captive-portal (Wi-Fi sign-in) pages won't load, so sign in first.

## Build it yourself

Requires Windows, [Rust](https://rustup.rs) (MSVC toolchain) and the Visual Studio Build Tools.

```powershell
.\fetch-xray.ps1          # official Xray-core release, SHA-256 verified, into vendor\xray
cargo build --release
.\package.ps1             # -> dist\Veil-<version>-win64.zip
```

`Veil.exe` looks for Xray at `core\xray.exe` next to itself. The terminal command is built as
`veil-cli.exe` and shipped as `veil.com`: Windows runs `.com` before `.exe`, so typing `veil`
starts the console program (which can print) while double-clicking still opens the app.

| Path | What |
| --- | --- |
| `ui/app.slint` | Pages (home, settings, add server, server detail, log) and the `AppState` global |
| `ui/widgets.slint`, `ui/theme.slint` | Apple-style widgets, system colours, icons |
| `src/main.rs` | Controller: connect/disconnect, tray, timers, settings, terminal commands |
| `src/xray.rs` | Xray config generation, process, stats and latency probes |
| `src/server.rs` | `vless://` links, base64 subscriptions, Clash/mihomo YAML, Clash Verge Rev import |
| `src/sys.rs` | System proxy, job object, single instance, autostart, elevation, PATH |
| `src/icon.rs`, `src/icon_draw.rs` | Custom icons and the built-in procedural icon |
| `src/ipc.rs`, `src/cli.rs` | Named-pipe control channel and the `veil` command |

## Instructions for AI agents

Working on Veil with an AI coding agent (Claude Code, Codex, Cursor, Copilot…)? Point it at
[**AGENTS.md**](AGENTS.md); Claude Code picks it up automatically through `CLAUDE.md`. It covers:

- build, test, package and screenshot commands, and how to run from `target\release`;
- a map of the code and how connect, stop, stats, the terminal pipe and TUN elevation work;
- ground rules: keep idle CPU at 0%, never log or commit server links or keys, test headlessly
  with `veil` commands, undo proxy/TUN/PATH changes, and ask a human before anything needs UAC;
- known Slint and Windows gotchas, the release checklist, and how an agent can *operate* Veil
  (`veil status` exit codes, the local SOCKS5/HTTP ports) without touching settings.

## Licenses

- Veil's own code: [MIT](LICENSE).
- [Xray-core](https://github.com/XTLS/Xray-core) by XTLS: MPL-2.0. Releases ship the
  unmodified official binary; its license is in `core\LICENSE-Xray.txt`.
- [Wintun](https://www.wintun.net) by WireGuard LLC: shipped from the same Xray release,
  license in `core\LICENSE-Wintun.txt`.
- The interface is made with [Slint](https://slint.dev), used under its Royalty-free license.
