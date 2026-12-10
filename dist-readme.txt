Veil 1.0 - a small VLESS + REALITY client for Windows
======================================================

Setup
-----
1. Unzip this folder somewhere permanent, for example C:\Apps\Veil
   (not Downloads: "Launch at Login" remembers where Veil.exe lives).
2. Quit Clash Verge Rev first (right-click its tray icon > Quit) so the two
   apps don't fight over the Windows proxy setting.
3. Open Veil.exe and click "Add Server...", then either
     - click "Import from Clash Verge Rev" (copies the servers you already use), or
     - paste your vless:// link and click "Add Server".
4. Click the big power button. Green means connected.

Everyday use
------------
- Closing the window keeps Veil running in the system tray (the "V" icon,
  blue when connected, grey when not). Left-click it to open Veil,
  right-click for Connect / Disconnect / Quit.
- Settings (sliders icon, top right): Launch at Login, Connect When Veil
  Starts, system proxy on/off, ports, and a list of sites that should skip
  the proxy. Your local network always skips the proxy.
- Apps that ignore the Windows proxy can be pointed at SOCKS5 127.0.0.1:10808
  (or HTTP 127.0.0.1:10809).
- Press Esc to go back, or to hide the window on the main page.

TUN mode (every app)
--------------------
Settings > Proxy > TUN Mode sends ALL apps through the tunnel, including games,
Discord voice and apps without proxy settings. It needs administrator rights,
so turning it on restarts Veil once with a Windows (UAC) prompt; choose Yes.
While it's on:
- Veil runs as administrator. With Launch at Login on, it starts through Task
  Scheduler so there's no prompt every time you sign in.
- IPv6 is paused (it isn't tunnelled, so it's blocked rather than leaking).
- DNS goes through the tunnel; the school's DNS isn't used.
- Sign in to the school Wi-Fi first: TUN blocks captive-portal login pages.
- Other VPNs' DNS (Tailscale, some others) won't resolve while TUN is on.
- The tunnel shows up as a "Veil" network adapter while connected.
Turn it off the same way. "veil tun on" / "veil tun off" work too.

Terminal commands
-----------------
Settings > Command Line > Use "veil" in Terminal adds this folder to your PATH.
Then, in a NEW terminal window (PowerShell, cmd or Windows Terminal):

  veil on                 connect (starts Veil in the tray if needed)
  veil off                disconnect
  veil toggle             flip between the two
  veil status             what's going on (exit code 0 = connected)
  veil servers            list servers;  veil use 2  /  veil use vivo  to switch
  veil icon C:\pic.png    change the icon;  veil icon reset  to undo
  veil tun on | off       TUN mode (asks for administrator rights once)
  veil log                recent log lines, for troubleshooting
  veil open | quit | help

Dashes are optional (veil -on, veil --on). Without the PATH setting you can still
run them from this folder as .\veil on. Shortcuts can use "Veil.exe on" too.

Custom icon
-----------
Settings > App Icon > Choose... (or "veil icon <file>") uses any PNG, JPG, BMP,
GIF, ICO or WebP for the taskbar, tray and Veil.exe itself. The tray version
turns grey while disconnected. If Veil is pinned to the taskbar, unpin and
re-pin it once so Windows picks up the new picture.

Good to know
------------
- If Windows SmartScreen says "Windows protected your PC", click
  More info > Run anyway. Veil isn't code-signed.
- If Veil is ever killed while connected, the next launch repairs the
  Windows proxy setting automatically.
- "Veil.exe --quit" closes a running Veil cleanly (disconnects first).
- Your servers and settings live in %APPDATA%\Veil.

Credits
-------
- Xray-core 26.11.9 by XTLS, unmodified official release in core\
  (Mozilla Public License 2.0, source: https://github.com/XTLS/Xray-core).
- Wintun by WireGuard LLC (core\wintun.dll, from the same Xray release).
- User interface built with Slint (https://slint.dev).
