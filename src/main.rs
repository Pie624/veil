#![windows_subsystem = "windows"]

mod icon;
mod icon_draw;
mod ipc;
mod server;
mod store;
mod sys;
mod xray;

use image::RgbaImage;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

slint::include_modules!();

const WINDOW_W: f64 = 360.0;
const WINDOW_H: f64 = 560.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Off,
    Connecting,
    On,
}

/// None = not tested, Some(None) = timed out, Some(Some(ms)).
type Latency = Option<Option<u32>>;

struct App {
    ui: AppWindow,
    store: RefCell<store::Store>,
    phase: Cell<Phase>,
    error: RefCell<Option<String>>,
    generation: Cell<u64>,
    running: RefCell<Option<xray::Running>>,
    connected_at: Cell<Option<Instant>>,
    last_sample: Cell<Option<(Instant, u64, u64)>>,
    latencies: RefCell<Vec<Latency>>,
    hero_latency: Cell<Latency>,
    pending_tests: Cell<usize>,
    servers_model: Rc<VecModel<ServerItem>>,
    tick: slint::Timer,
    log_timer: slint::Timer,
    log: xray::LogBuffer,
    job: Option<sys::Job>,
    visible: Cell<bool>,
    tray: RefCell<Option<TrayIcon>>,
    tray_toggle: RefCell<Option<MenuItem>>,
    tray_state: Cell<Option<(Phase, usize)>>,
    xray_path: Option<PathBuf>,
    detail_index: Cell<usize>,
    custom_icon: RefCell<Option<RgbaImage>>,
    /// Terminal commands waiting for a connection attempt to finish.
    waiters: RefCell<Vec<mpsc::Sender<String>>>,
    /// Running with administrator rights (needed for TUN mode).
    elevated: bool,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app {
        f(&app);
    }
}

/// Runs `f` on the UI thread (from any thread).
fn post(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

fn latency_text(l: Latency) -> (String, i32) {
    match l {
        None => (String::new(), 0),
        Some(None) => ("Timeout".into(), 3),
        Some(Some(ms)) => (
            format!("{ms} ms"),
            if ms < 150 {
                1
            } else if ms < 400 {
                2
            } else {
                3
            },
        ),
    }
}

fn rgba_image(rgba: &[u8], size: u32) -> slint::Image {
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba, size, size);
    slint::Image::from_rgba8(buf)
}

impl App {
    // -----------------------------------------------------------------------
    // Icons (window/taskbar, tray, settings preview, Veil.exe)
    // -----------------------------------------------------------------------

    fn tray_icon(&self, active: bool) -> Option<Icon> {
        let size = sys::small_icon_size();
        let px = icon::pixels(self.custom_icon.borrow().as_ref(), size, active);
        Icon::from_rgba(px, size, size).ok()
    }

    fn apply_icons(&self) {
        let custom = self.custom_icon.borrow();
        let px = icon::pixels(custom.as_ref(), 64, true);
        let img = rgba_image(&px, 64);
        // Slint hands this to both the title-bar and taskbar icon.
        self.ui.set_app_icon(img.clone());
        let s = self.state();
        s.set_icon_preview(img);
        s.set_icon_custom(custom.is_some());
        drop(custom);
        self.tray_state.set(None);
        self.update_tray();
    }

    fn hwnd(&self) -> isize {
        use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        self.ui
            .window()
            .with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
                _ => 0,
            })
            .unwrap_or(0)
    }

    fn choose_icon(&self) {
        let owner = self.hwnd();
        std::thread::spawn(move || {
            let Some(path) = icon::pick_image(owner) else { return };
            match icon::load_user_image(&path) {
                Ok(img) => post(move |a| a.set_custom_icon(Some(img))),
                Err(e) => post(move |a| a.state().set_icon_message(e.into())),
            }
        });
    }

    fn set_custom_icon(&self, img: Option<RgbaImage>) {
        self.set_custom_icon_then(img, None);
    }

    /// Changes the icon everywhere; `reply` (from `veil icon`) hears how it went.
    fn set_custom_icon_then(&self, img: Option<RgbaImage>, reply: Option<mpsc::Sender<String>>) {
        let s = self.state();
        match &img {
            Some(i) => {
                if let Err(e) = icon::save_custom(i) {
                    if let Some(r) = &reply {
                        let _ = r.send(ipc::reply(1, &e));
                    }
                    s.set_icon_message(e.into());
                    return;
                }
            }
            None => {
                let _ = std::fs::remove_file(icon::custom_path());
            }
        }
        *self.custom_icon.borrow_mut() = img.clone();
        self.apply_icons();
        s.set_icon_message("Updating Veil.exe…".into());
        let custom = img.is_some();
        std::thread::spawn(move || {
            let result = icon::set_exe_icon(img.as_ref());
            post(move |a| {
                let (code, msg) = match result {
                    Ok(()) if custom => (0, "Icon changed. If Veil is pinned to the taskbar, unpin and re-pin it to refresh the pin.".to_string()),
                    Ok(()) => (0, "Back to the default icon.".to_string()),
                    Err(e) => (1, format!("The taskbar and tray icons changed, but Veil.exe didn't: {e}")),
                };
                a.note(&msg);
                if let Some(r) = reply {
                    let _ = r.send(ipc::reply(code, &msg));
                }
                a.state().set_icon_message(msg.into());
            });
        });
    }

    // -----------------------------------------------------------------------
    // Terminal commands (veil on / off / status ...)
    // -----------------------------------------------------------------------

    fn settle_waiters(&self, reply: String) {
        for w in self.waiters.borrow_mut().drain(..) {
            let _ = w.send(reply.clone());
        }
    }

    fn selected_name(&self) -> String {
        self.store.borrow().selected_server().map(|s| s.name.clone()).unwrap_or_default()
    }

    fn status_text(&self) -> (i32, String) {
        let name = self.selected_name();
        match self.phase.get() {
            Phase::On => {
                let mut text = format!("Connected to {name} for {}.", self.elapsed_text());
                let port = self.running.borrow().as_ref().map(|r| r.metrics_port);
                if let Some((up, down)) = port.and_then(xray::traffic) {
                    text += &format!(
                        "\nSent {}, received {}.",
                        xray::format_bytes(up as f64),
                        xray::format_bytes(down as f64)
                    );
                }
                if let Some(Some(ms)) = self.hero_latency.get() {
                    text += &format!("\nLatency {ms} ms.");
                }
                if self.running.borrow().as_ref().is_some_and(|r| r.tun) {
                    text += "\nTUN mode: every app goes through Veil.";
                }
                let st = self.store.borrow();
                if st.settings.set_system_proxy {
                    text += &format!("\nSystem proxy: 127.0.0.1:{}.", st.settings.http_port);
                } else {
                    text += &format!(
                        "\nSystem proxy off. SOCKS5 127.0.0.1:{}, HTTP 127.0.0.1:{}.",
                        st.settings.socks_port, st.settings.http_port
                    );
                }
                (0, text)
            }
            Phase::Connecting => (1, format!("Connecting to {name}…")),
            Phase::Off => match self.error.borrow().as_ref() {
                Some(e) => (1, format!("Not connected. Last error: {e}")),
                None if name.is_empty() => (1, "Not connected, and there are no servers yet.".into()),
                None => (1, format!("Not connected. Selected server: {name}.")),
            },
        }
    }

    fn handle_cli(self: &Rc<Self>, line: &str, reply: mpsc::Sender<String>) {
        let (cmd, arg) = match line.split_once(' ') {
            Some((c, a)) => (c.to_ascii_lowercase(), a.trim().to_string()),
            None => (line.to_ascii_lowercase(), String::new()),
        };
        let send = |code: i32, text: String| {
            let _ = reply.send(ipc::reply(code, text));
        };
        let cmd = match (cmd.as_str(), self.phase.get()) {
            ("toggle", Phase::Off) => "on".to_string(),
            ("toggle", _) => "off".to_string(),
            _ => cmd,
        };
        match cmd.as_str() {
            "on" => match self.phase.get() {
                Phase::On => send(0, format!("Already connected to {}.", self.selected_name())),
                Phase::Connecting => self.waiters.borrow_mut().push(reply),
                Phase::Off => {
                    if self.store.borrow().servers.is_empty() {
                        send(1, "There are no servers yet. Add one in the Veil window first.".into());
                        return;
                    }
                    self.waiters.borrow_mut().push(reply);
                    self.connect();
                }
            },
            "off" => {
                if self.phase.get() == Phase::Off {
                    send(0, "Already disconnected.".into());
                } else {
                    self.disconnect();
                    send(0, "Disconnected.".into());
                }
            }
            "status" => {
                let (code, text) = self.status_text();
                send(code, text);
            }
            "servers" => {
                let st = self.store.borrow();
                if st.servers.is_empty() {
                    send(0, "No servers yet. Add one in the Veil window.".into());
                } else {
                    let lines: Vec<String> = st
                        .servers
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            let mark = if i == st.selected { "*" } else { " " };
                            format!("{mark} {}  {}  ({})", i + 1, s.name, s.subtitle())
                        })
                        .collect();
                    send(0, lines.join("\n"));
                }
            }
            "use" => {
                let found = {
                    let st = self.store.borrow();
                    let a = arg.to_lowercase();
                    match arg.parse::<usize>() {
                        Ok(n) if n >= 1 && n <= st.servers.len() => Some(n - 1),
                        _ => st
                            .servers
                            .iter()
                            .position(|s| s.name.to_lowercase() == a)
                            .or_else(|| st.servers.iter().position(|s| s.name.to_lowercase().starts_with(&a))),
                    }
                };
                match found {
                    None => send(1, format!("No server matches '{arg}'. Run 'veil servers' to see the list.")),
                    Some(i) if i == self.store.borrow().selected => {
                        send(0, format!("{} is already selected.", self.selected_name()))
                    }
                    Some(i) => {
                        if self.phase.get() == Phase::Off {
                            self.select_server(i);
                            send(0, format!("Selected {}.", self.selected_name()));
                        } else {
                            self.waiters.borrow_mut().push(reply);
                            self.select_server(i);
                        }
                    }
                }
            }
            "show" => {
                self.show_window();
                send(0, String::new());
            }
            "log" => {
                let n = arg.parse::<usize>().unwrap_or(40).clamp(1, 400);
                let q = self.log.lock().unwrap();
                let lines: Vec<&str> = q.iter().skip(q.len().saturating_sub(n)).map(String::as_str).collect();
                send(0, if lines.is_empty() { "The log is empty.".into() } else { lines.join("\n") });
            }
            "tun" => match arg.to_ascii_lowercase().as_str() {
                "" | "status" => {
                    let on = self.store.borrow().settings.tun;
                    let active = self.running.borrow().as_ref().is_some_and(|r| r.tun);
                    let text = match (on, active, self.elevated) {
                        (true, true, _) => "TUN mode is on and active.",
                        (true, false, true) => "TUN mode is on (it starts with the next connection).",
                        (true, false, false) => "TUN mode is on, but Veil isn't running as administrator.",
                        (false, _, _) => "TUN mode is off.",
                    };
                    send(0, text.into());
                }
                "on" | "off" => match self.set_tun(arg.eq_ignore_ascii_case("on")) {
                    Ok(msg) => send(0, msg),
                    Err(msg) => send(1, msg),
                },
                _ => send(2, "Usage: veil tun on | off | status".into()),
            },
            "icon" => {
                let a = arg.trim().trim_matches('"').to_string();
                if a.is_empty() {
                    send(2, "Usage: veil icon <image file>   or   veil icon reset".into());
                } else if a.eq_ignore_ascii_case("reset") || a.eq_ignore_ascii_case("default") {
                    self.set_custom_icon_then(None, Some(reply));
                } else {
                    std::thread::spawn(move || match icon::load_user_image(std::path::Path::new(&a)) {
                        Ok(img) => post(move |app| app.set_custom_icon_then(Some(img), Some(reply))),
                        Err(e) => {
                            let _ = reply.send(ipc::reply(1, e));
                        }
                    });
                }
            }
            "quit" => {
                send(0, "Veil has quit.".into());
                slint::Timer::single_shot(Duration::from_millis(150), || with_app(|a| a.quit()));
            }
            _ => send(2, format!("Unknown command '{cmd}'.")),
        }
    }
    fn state(&self) -> AppState<'_> {
        self.ui.global::<AppState>()
    }

    fn note(&self, msg: &str) {
        let mut q = self.log.lock().unwrap();
        if q.len() >= 400 {
            q.pop_front();
        }
        q.push_back(format!("[Veil] {msg}"));
    }

    // -----------------------------------------------------------------------
    // Rendering state into the UI
    // -----------------------------------------------------------------------

    fn refresh_servers(&self) {
        let st = self.store.borrow();
        let mut lat = self.latencies.borrow_mut();
        lat.resize(st.servers.len(), None);
        let items: Vec<ServerItem> = st
            .servers
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (text, level) = latency_text(lat[i]);
                ServerItem {
                    name: s.name.clone().into(),
                    detail: s.subtitle().into(),
                    latency: text.into(),
                    level,
                    selected: i == st.selected,
                }
            })
            .collect();
        self.servers_model.set_vec(items);
    }

    fn elapsed_text(&self) -> String {
        let secs = self.connected_at.get().map(|t| t.elapsed().as_secs()).unwrap_or(0);
        let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
        if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m:02}:{s:02}")
        }
    }

    fn refresh_status(&self) {
        let s = self.state();
        let phase = self.phase.get();
        let name = self.store.borrow().selected_server().map(|x| x.name.clone());
        let err = self.error.borrow().clone();
        s.set_status(match phase {
            Phase::Off => 0,
            Phase::Connecting => 1,
            Phase::On => 2,
        });
        s.set_has_error(err.is_some() && phase == Phase::Off);
        let (title, detail) = match phase {
            Phase::Off => match (&err, &name) {
                (Some(e), _) => ("Couldn't Connect".to_string(), e.clone()),
                (None, Some(n)) => ("Not Connected".to_string(), n.clone()),
                (None, None) => ("No Server Yet".to_string(), "Add one below to get started".to_string()),
            },
            Phase::Connecting => ("Connecting…".to_string(), name.unwrap_or_default()),
            Phase::On => {
                let tun = self.running.borrow().as_ref().is_some_and(|r| r.tun);
                (
                    "Connected".to_string(),
                    format!(
                        "{} · {}{}",
                        name.unwrap_or_default(),
                        self.elapsed_text(),
                        if tun { " · TUN" } else { "" }
                    ),
                )
            }
        };
        s.set_status_title(title.into());
        s.set_status_detail(detail.into());
        let (lt, ll) = if phase == Phase::On {
            latency_text(self.hero_latency.get())
        } else {
            (String::new(), 0)
        };
        s.set_latency(lt.into());
        s.set_latency_level(ll);
        self.update_tray();
    }

    fn reset_traffic(&self) {
        let s = self.state();
        s.set_up_speed("0 B/s".into());
        s.set_down_speed("0 B/s".into());
        s.set_up_total("0 B".into());
        s.set_down_total("0 B".into());
        self.last_sample.set(None);
    }

    fn update_tray(&self) {
        let phase = self.phase.get();
        let selected = self.store.borrow().selected;
        if self.tray_state.get() == Some((phase, selected)) {
            return;
        }
        self.tray_state.set(Some((phase, selected)));
        if let Some(item) = self.tray_toggle.borrow().as_ref() {
            item.set_text(if phase == Phase::Off { "Connect" } else { "Disconnect" });
        }
        if let Some(tray) = self.tray.borrow().as_ref() {
            let name = self.store.borrow().selected_server().map(|s| s.name.clone()).unwrap_or_default();
            let tip = match phase {
                Phase::Off => "Veil: Not connected".to_string(),
                Phase::Connecting => format!("Veil: Connecting to {name}"),
                Phase::On => format!("Veil: Connected to {name}"),
            };
            let _ = tray.set_tooltip(Some(tip));
            let _ = tray.set_icon(self.tray_icon(phase == Phase::On));
        }
    }

    /// The 1-second ticker only runs while the window is on screen and we're connected,
    /// so a hidden Veil costs no CPU at all.
    fn update_timer(&self) {
        let want = self.visible.get() && self.phase.get() == Phase::On;
        if want && !self.tick.running() {
            self.last_sample.set(None);
            self.tick.start(TimerMode::Repeated, Duration::from_secs(1), || {
                with_app(|a| a.on_tick())
            });
            self.on_tick();
        } else if !want {
            self.tick.stop();
        }
    }

    fn on_tick(&self) {
        if self.phase.get() != Phase::On {
            return;
        }
        if self.ui.window().is_minimized() {
            self.last_sample.set(None);
            return;
        }
        let port = self.running.borrow().as_ref().map(|r| r.metrics_port);
        if let Some((up, down)) = port.and_then(xray::traffic) {
            let s = self.state();
            let now = Instant::now();
            if let Some((t0, u0, d0)) = self.last_sample.get() {
                let dt = now.duration_since(t0).as_secs_f64().max(0.05);
                s.set_up_speed(xray::format_speed(up.saturating_sub(u0) as f64 / dt).into());
                s.set_down_speed(xray::format_speed(down.saturating_sub(d0) as f64 / dt).into());
            }
            self.last_sample.set(Some((now, up, down)));
            s.set_up_total(xray::format_bytes(up as f64).into());
            s.set_down_total(xray::format_bytes(down as f64).into());
        }
        self.refresh_status();
    }

    // -----------------------------------------------------------------------
    // Connection lifecycle
    // -----------------------------------------------------------------------

    fn toggle_connection(self: &Rc<Self>) {
        match self.phase.get() {
            Phase::Off => self.connect(),
            Phase::Connecting | Phase::On => self.disconnect(),
        }
    }

    fn fail(&self, msg: String) {
        self.note(&msg);
        self.settle_waiters(ipc::reply(1, format!("Couldn't connect: {msg}")));
        *self.error.borrow_mut() = Some(msg);
        self.phase.set(Phase::Off);
        self.refresh_status();
        self.update_timer();
    }

    fn connect(self: &Rc<Self>) {
        if self.phase.get() != Phase::Off {
            return;
        }
        *self.error.borrow_mut() = None;
        let (server, settings, index) = {
            let st = self.store.borrow();
            match st.selected_server() {
                Some(s) => (s.clone(), st.settings.clone(), st.selected),
                None => {
                    drop(st);
                    self.show_window();
                    self.state().invoke_navigate(2);
                    return;
                }
            }
        };
        let Some(xray_path) = self.xray_path.clone() else {
            self.fail("xray.exe is missing. It belongs in the 'core' folder next to Veil.exe.".into());
            return;
        };
        let tun = settings.tun;
        if tun && !self.elevated {
            self.fail("TUN mode needs administrator rights. Turn TUN off in Settings, or reopen Veil and allow the Windows prompt.".into());
            return;
        }
        if tun && !xray::wintun_present(&xray_path) {
            self.fail("TUN mode needs wintun.dll in the 'core' folder next to xray.exe.".into());
            return;
        }
        let metrics_port = xray::free_port();
        let cfg = xray::build_config(&server, &settings, metrics_port, tun);
        let dir = store::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("xray-config.json");
        if let Err(e) = std::fs::write(&cfg_path, serde_json::to_vec_pretty(&cfg).unwrap_or_default()) {
            self.fail(format!("Couldn't write the Xray config: {e}"));
            return;
        }
        self.note(&format!("Connecting to {}", server.name));
        let child = match xray::spawn(&xray_path, &cfg_path, &self.log) {
            Ok(c) => c,
            Err(e) => {
                self.fail(format!("Couldn't start Xray: {e}"));
                return;
            }
        };
        let gen = self.generation.get() + 1;
        self.generation.set(gen);
        let running = xray::Running {
            child,
            metrics_port,
            http_port: settings.http_port,
            server_index: index,
            tun,
        };
        if let Some(job) = &self.job {
            job.assign(running.raw_handle());
        }
        let handle = sys::dup_handle(running.raw_handle());
        *self.running.borrow_mut() = Some(running);
        self.phase.set(Phase::Connecting);
        self.hero_latency.set(None);
        self.reset_traffic();
        self.refresh_status();

        let socks = settings.socks_port;
        std::thread::spawn(move || {
            let start = Instant::now();
            let ready = loop {
                if handle.is_some_and(|h| sys::wait_process(h, 0)) {
                    break false;
                }
                let addr = SocketAddr::from(([127, 0, 0, 1], socks));
                if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
                    break true;
                }
                if start.elapsed() > Duration::from_secs(8) {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(30));
            };
            if !ready {
                if let Some(h) = handle {
                    sys::close_handle(h);
                }
                post(move |a| a.on_core_failed(gen));
                return;
            }
            post(move |a| a.on_core_ready(gen));
            if let Some(h) = handle {
                sys::wait_process(h, u32::MAX);
                sys::close_handle(h);
                post(move |a| a.on_core_exited(gen));
            }
        });
    }

    fn on_core_ready(self: &Rc<Self>, gen: u64) {
        if gen != self.generation.get() || self.phase.get() != Phase::Connecting {
            return;
        }
        let settings = self.store.borrow().settings.clone();
        if settings.set_system_proxy {
            self.enable_system_proxy(&settings);
        } else {
            self.clear_system_proxy();
        }
        self.phase.set(Phase::On);
        self.connected_at.set(Some(Instant::now()));
        self.note("Connected");
        let proxy_note = if settings.set_system_proxy {
            String::new()
        } else {
            format!(" (system proxy off; SOCKS5 127.0.0.1:{})", settings.socks_port)
        };
        self.settle_waiters(ipc::reply(0, format!("Connected to {}.{proxy_note}", self.selected_name())));
        self.refresh_status();
        self.update_timer();
        self.measure_active_delay();
    }

    fn on_core_failed(&self, gen: u64) {
        if gen != self.generation.get() {
            return;
        }
        self.stop_core();
        self.clear_system_proxy();
        // Give the log pumps a moment to catch Xray's last words.
        std::thread::sleep(Duration::from_millis(60));
        let why = xray::last_error(&self.log).unwrap_or_else(|| "Xray didn't start in time.".into());
        self.fail(why);
    }

    fn on_core_exited(&self, gen: u64) {
        if gen != self.generation.get() {
            return;
        }
        self.stop_core();
        self.clear_system_proxy();
        std::thread::sleep(Duration::from_millis(60));
        let why = xray::last_error(&self.log).unwrap_or_else(|| "unknown reason".into());
        self.connected_at.set(None);
        self.fail(format!("Xray stopped: {why}"));
    }

    fn enable_system_proxy(&self, settings: &store::Settings) {
        let bypass = sys::proxy::bypass_list(&settings.bypass_entries());
        let flags = sys::proxy::enable(settings.http_port, &bypass);
        let mut st = self.store.borrow_mut();
        if st.saved_proxy_flags != Some(flags) {
            st.saved_proxy_flags = Some(flags);
            st.save();
        }
    }

    fn clear_system_proxy(&self) {
        if sys::proxy::is_active() {
            sys::proxy::disable();
            let mut st = self.store.borrow_mut();
            st.saved_proxy_flags = None;
            st.save();
        }
    }

    fn stop_core(&self) {
        self.generation.set(self.generation.get() + 1);
        let running = self.running.borrow_mut().take();
        if let Some(r) = running {
            let started = Instant::now();
            let clean = r.stop();
            self.note(&format!(
                "Xray {} in {} ms",
                if clean { "stopped cleanly" } else { "had to be force-stopped" },
                started.elapsed().as_millis()
            ));
        }
    }

    fn disconnect(&self) {
        let was = self.phase.get();
        self.stop_core();
        self.clear_system_proxy();
        self.phase.set(Phase::Off);
        self.connected_at.set(None);
        self.hero_latency.set(None);
        if was != Phase::Off {
            self.note("Disconnected");
        }
        self.settle_waiters(ipc::reply(1, "Cancelled: Veil was disconnected."));
        self.refresh_status();
        self.update_timer();
    }

    /// Restart Xray (new server or settings) without flapping the system proxy.
    fn reconnect(self: &Rc<Self>) {
        self.stop_core();
        self.phase.set(Phase::Off);
        self.connect();
    }

    // -----------------------------------------------------------------------
    // Latency
    // -----------------------------------------------------------------------

    fn measure_active_delay(&self) {
        let gen = self.generation.get();
        let Some((port, index)) = self.running.borrow().as_ref().map(|r| (r.http_port, r.server_index)) else {
            return;
        };
        std::thread::spawn(move || {
            let r = xray::real_delay(port).or_else(|| xray::real_delay(port));
            post(move |a| a.on_latency(index, r, Some(gen), false));
        });
    }

    fn test_latency(&self) {
        if self.pending_tests.get() > 0 {
            return;
        }
        let servers = self.store.borrow().servers.clone();
        if servers.is_empty() {
            return;
        }
        let active = if self.phase.get() == Phase::On {
            self.running.borrow().as_ref().map(|r| (r.server_index, r.http_port))
        } else {
            None
        };
        let gen = self.generation.get();
        self.pending_tests.set(servers.len());
        self.state().set_testing(true);
        for (i, s) in servers.into_iter().enumerate() {
            match active {
                Some((ai, port)) if ai == i => {
                    std::thread::spawn(move || {
                        let r = xray::real_delay(port);
                        post(move |a| a.on_latency(i, r, Some(gen), true));
                    });
                }
                _ => {
                    std::thread::spawn(move || {
                        let r = xray::tcp_ping(&s.address, s.port);
                        post(move |a| a.on_latency(i, r, None, true));
                    });
                }
            }
        }
    }

    fn on_latency(&self, index: usize, r: Option<u32>, gen: Option<u64>, from_test: bool) {
        if let Some(slot) = self.latencies.borrow_mut().get_mut(index) {
            *slot = Some(r);
        }
        if gen.is_some() && gen == Some(self.generation.get()) {
            self.hero_latency.set(Some(r));
            self.refresh_status();
        }
        if from_test {
            let left = self.pending_tests.get().saturating_sub(1);
            self.pending_tests.set(left);
            if left == 0 {
                self.state().set_testing(false);
            }
        }
        self.refresh_servers();
    }

    // -----------------------------------------------------------------------
    // Servers
    // -----------------------------------------------------------------------

    fn select_server(self: &Rc<Self>, i: usize) {
        {
            let mut st = self.store.borrow_mut();
            if i >= st.servers.len() || i == st.selected {
                return;
            }
            st.selected = i;
            st.save();
        }
        *self.error.borrow_mut() = None;
        self.refresh_servers();
        self.refresh_status();
        if self.phase.get() != Phase::Off {
            self.reconnect();
        }
    }

    fn add_servers(self: &Rc<Self>, list: Vec<server::Server>) -> String {
        let (mut added, mut updated, mut touched_selected) = (0, 0, false);
        {
            let mut st = self.store.borrow_mut();
            let selected = st.selected;
            let was_empty = st.servers.is_empty();
            for s in list {
                if let Some(pos) = st.servers.iter().position(|x| x.same_endpoint(&s)) {
                    if st.servers[pos] != s {
                        st.servers[pos] = s;
                        updated += 1;
                        touched_selected |= pos == selected;
                    }
                } else {
                    st.servers.push(s);
                    added += 1;
                }
            }
            if was_empty {
                st.selected = 0;
            }
            st.save();
        }
        self.refresh_servers();
        self.refresh_status();
        if touched_selected && self.phase.get() != Phase::Off {
            self.reconnect();
        }
        if added + updated > 0 {
            self.test_latency();
        }
        match (added, updated) {
            (0, 0) => "Those servers are already in your list.".into(),
            (a, 0) => format!("Added {a} server{}.", if a == 1 { "" } else { "s" }),
            (0, u) => format!("Updated {u} server{}.", if u == 1 { "" } else { "s" }),
            (a, u) => format!("Added {a}, updated {u}."),
        }
    }

    fn import_result(self: &Rc<Self>, result: Result<Vec<server::Server>, String>) {
        let s = self.state();
        match result {
            Ok(list) => {
                let msg = self.add_servers(list);
                self.note(&msg);
                s.set_import_text(SharedString::new());
                s.set_import_ok(true);
                s.set_import_message(msg.into());
                s.invoke_navigate(0);
            }
            Err(e) => {
                s.set_import_ok(false);
                s.set_import_message(e.into());
            }
        }
    }

    fn open_add(&self) {
        let s = self.state();
        s.set_import_message(SharedString::new());
        if s.get_import_text().is_empty() {
            if let Some(clip) = sys::clipboard_get() {
                let t = clip.trim();
                if t.contains("vless://") || t.contains("proxies:") {
                    s.set_import_text(t.into());
                }
            }
        }
    }

    fn open_detail(&self, i: usize) {
        let st = self.store.borrow();
        let Some(sv) = st.servers.get(i) else { return };
        self.detail_index.set(i);
        let s = self.state();
        s.set_detail_name(sv.name.clone().into());
        let or = |v: &str, d: &str| if v.is_empty() { d.to_string() } else { v.to_string() };
        let mut rows: Vec<(&str, String)> = vec![
            ("Address", sv.address.clone()),
            ("Port", sv.port.to_string()),
            ("Protocol", "VLESS".into()),
            ("Security", sv.security_label().into()),
            ("Transport", sv.network_label().into()),
        ];
        if !sv.sni.is_empty() {
            rows.push(("Server Name (SNI)", sv.sni.clone()));
        }
        rows.push(("Flow", or(&sv.flow, "None")));
        if sv.security != "none" && !sv.security.is_empty() {
            rows.push(("Fingerprint", or(&sv.fingerprint, "chrome")));
        }
        if !sv.public_key.is_empty() {
            rows.push(("Public Key", sv.public_key.clone()));
        }
        if !sv.short_id.is_empty() {
            rows.push(("Short ID", sv.short_id.clone()));
        }
        if !sv.path.is_empty() {
            rows.push(("Path", sv.path.clone()));
        }
        if !sv.host.is_empty() {
            rows.push(("Host", sv.host.clone()));
        }
        if !sv.service_name.is_empty() {
            rows.push(("Service Name", sv.service_name.clone()));
        }
        let model: Vec<KeyValue> = rows
            .into_iter()
            .map(|(k, v)| KeyValue { key: k.into(), value: v.into() })
            .collect();
        s.set_detail_rows(ModelRc::new(VecModel::from(model)));
        s.set_detail_message(SharedString::new());
        s.set_confirm_delete(false);
        drop(st);
        s.invoke_navigate(3);
    }

    fn commit_rename(&self) {
        let i = self.detail_index.get();
        let name = self.state().get_detail_name().trim().to_string();
        let changed = {
            let mut st = self.store.borrow_mut();
            match st.servers.get_mut(i) {
                Some(sv) if !name.is_empty() && sv.name != name => {
                    sv.name = name;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.store.borrow().save();
            self.refresh_servers();
            self.tray_state.set(None);
            self.refresh_status();
        }
    }

    fn copy_link(&self) {
        let i = self.detail_index.get();
        let link = self.store.borrow().servers.get(i).map(|s| s.to_link());
        let msg = match link {
            Some(l) if sys::clipboard_set(&l) => "Share link copied. Keep it private: it works like a password.",
            _ => "Couldn't copy to the clipboard.",
        };
        self.state().set_detail_message(msg.into());
    }

    fn delete_server(self: &Rc<Self>) {
        let i = self.detail_index.get();
        let deleting_active = {
            let st = self.store.borrow();
            if i >= st.servers.len() {
                return;
            }
            i == st.selected
        };
        if deleting_active && self.phase.get() != Phase::Off {
            self.disconnect();
        }
        {
            let mut st = self.store.borrow_mut();
            st.servers.remove(i);
            if st.selected > i || st.selected >= st.servers.len() {
                st.selected = st.selected.saturating_sub(1);
            }
            st.save();
            let mut lat = self.latencies.borrow_mut();
            if i < lat.len() {
                lat.remove(i);
            }
        }
        // Make sure leaving the detail page doesn't rename whatever is at index i now.
        self.detail_index.set(usize::MAX);
        *self.error.borrow_mut() = None;
        self.refresh_servers();
        self.tray_state.set(None);
        self.refresh_status();
        self.state().invoke_navigate(0);
    }

    // -----------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------

    fn load_settings_into_ui(&self) {
        let st = self.store.borrow();
        let s = self.state();
        s.set_launch_at_login(sys::autostart::is_enabled(st.settings.tun || self.elevated));
        s.set_tun(st.settings.tun);
        s.set_tun_message(if st.settings.tun && !self.elevated {
            "TUN mode is on, but Veil isn't running as administrator, so it can't connect. Turn TUN off, or quit and reopen Veil and allow the prompt.".into()
        } else {
            SharedString::new()
        });
        s.set_auto_connect(st.settings.auto_connect);
        s.set_system_proxy(st.settings.set_system_proxy);
        s.set_allow_lan(st.settings.allow_lan);
        s.set_socks_port(st.settings.socks_port.to_string().into());
        s.set_http_port(st.settings.http_port.to_string().into());
        s.set_bypass(st.settings.bypass.clone().into());
        s.set_appearance(st.settings.appearance);
        self.ui.global::<Theme>().set_appearance(st.settings.appearance);
        s.set_cli_on_path(sys::path_env::contains_exe_dir());
        s.set_icon_message(SharedString::new());
        s.set_cli_message(SharedString::new());
    }

    /// Turns TUN mode on or off. Turning it on from a non-admin Veil restarts Veil as
    /// administrator (one UAC prompt); this copy then hands over and exits.
    fn set_tun(self: &Rc<Self>, on: bool) -> Result<String, String> {
        let current = self.store.borrow().settings.tun;
        if on == current && (!on || self.elevated) {
            return Ok(if on { "TUN mode is already on." } else { "TUN mode is already off." }.into());
        }
        if on {
            if let Some(x) = &self.xray_path {
                if !xray::wintun_present(x) {
                    self.state().set_tun(false);
                    return Err("TUN mode needs wintun.dll in the 'core' folder next to xray.exe.".into());
                }
            }
        }
        let was_active = self.phase.get() != Phase::Off;
        if on && !self.elevated {
            self.set_tun_setting(true);
            let mut args = format!("--after {}", std::process::id());
            if was_active {
                args += " --on";
            }
            args += if self.visible.get() { " --show" } else { " --tray" };
            return match sys::relaunch_elevated(&args, self.hwnd()) {
                sys::Elevate::Started => {
                    self.note("Restarting as administrator for TUN mode");
                    // Hand over: disconnect (puts the proxy back) and exit; the new copy
                    // waits for this one to be gone before it starts.
                    slint::Timer::single_shot(Duration::from_millis(250), || with_app(|a| a.quit()));
                    Ok("Restarting Veil as administrator with TUN mode on…".into())
                }
                sys::Elevate::Cancelled => {
                    self.set_tun_setting(false);
                    Err("TUN mode needs administrator rights, and the Windows prompt was declined.".into())
                }
                sys::Elevate::Failed(e) => {
                    self.set_tun_setting(false);
                    Err(format!("Couldn't restart Veil as administrator: {e}"))
                }
            };
        }
        self.set_tun_setting(on);
        if was_active {
            self.reconnect();
        }
        Ok(if on {
            "TUN mode is on: every app now goes through Veil.".into()
        } else {
            "TUN mode is off.".into()
        })
    }

    fn set_tun_setting(&self, on: bool) {
        {
            let mut st = self.store.borrow_mut();
            st.settings.tun = on;
            st.save();
        }
        self.state().set_tun(on);
        self.sync_autostart();
    }

    /// Launch at Login uses a Task Scheduler task (admin, no prompt) in TUN mode and the
    /// normal Run key otherwise. Only an admin Veil can create or remove the task.
    fn sync_autostart(&self) {
        if !self.elevated || !sys::autostart::is_enabled(true) {
            return;
        }
        let use_task = self.store.borrow().settings.tun;
        if let Err(e) = sys::autostart::set(true, use_task) {
            self.note(&format!("Couldn't update Launch at Login: {e}"));
        }
    }

    fn set_cli_on_path(&self, on: bool) {
        let s = self.state();
        match sys::path_env::set(on) {
            Ok(()) if on && !sys::cli_installed() => s.set_cli_message(
                "Added, but veil.com is missing next to Veil.exe, so commands won't print anything.".into(),
            ),
            Ok(()) if on => s.set_cli_message(
                "Done. Open a new terminal window and try: veil status".into(),
            ),
            Ok(()) => s.set_cli_message("Removed. New terminals won't know the veil command.".into()),
            Err(e) => {
                s.set_cli_on_path(!on);
                s.set_cli_message(format!("Couldn't change PATH: {e}").into());
            }
        }
    }

    fn set_appearance(&self, mode: i32) {
        self.ui.global::<Theme>().set_appearance(mode);
        let mut st = self.store.borrow_mut();
        st.settings.appearance = mode;
        st.save();
    }

    fn apply_settings(self: &Rc<Self>) {
        let s = self.state();
        let old = self.store.borrow().settings.clone();
        let mut new = old.clone();
        new.auto_connect = s.get_auto_connect();
        new.set_system_proxy = s.get_system_proxy();
        new.allow_lan = s.get_allow_lan();
        new.bypass = s.get_bypass().to_string();
        let port = |t: SharedString| t.trim().parse::<u16>().ok().filter(|p| *p >= 1024);
        match port(s.get_socks_port()) {
            Some(p) => new.socks_port = p,
            None => s.set_socks_port(old.socks_port.to_string().into()),
        }
        match port(s.get_http_port()) {
            Some(p) if p != new.socks_port => new.http_port = p,
            _ => s.set_http_port(old.http_port.to_string().into()),
        }
        if new.socks_port == new.http_port {
            new.socks_port = old.socks_port;
            s.set_socks_port(old.socks_port.to_string().into());
        }
        if new == old {
            return;
        }
        let needs_restart = new.socks_port != old.socks_port
            || new.http_port != old.http_port
            || new.allow_lan != old.allow_lan
            || new.bypass_entries() != old.bypass_entries();
        let proxy_changed = new.set_system_proxy != old.set_system_proxy
            || new.bypass_entries() != old.bypass_entries();
        {
            let mut st = self.store.borrow_mut();
            st.settings = new.clone();
            st.save();
        }
        if self.phase.get() != Phase::Off && needs_restart {
            self.reconnect();
        } else if self.phase.get() == Phase::On && proxy_changed {
            if new.set_system_proxy {
                self.enable_system_proxy(&new);
            } else {
                self.clear_system_proxy();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Log page
    // -----------------------------------------------------------------------

    fn refresh_log(&self) {
        let text = {
            let q = self.log.lock().unwrap();
            q.iter().map(String::as_str).collect::<Vec<_>>().join("\n")
        };
        self.state().set_log_text(text.into());
    }

    fn on_navigated(self: &Rc<Self>, from: i32, to: i32) {
        match from {
            1 => self.apply_settings(),
            3 => self.commit_rename(),
            4 => self.log_timer.stop(),
            _ => {}
        }
        match to {
            1 => self.load_settings_into_ui(),
            2 => self.open_add(),
            4 => {
                self.refresh_log();
                self.log_timer.start(TimerMode::Repeated, Duration::from_secs(1), || {
                    with_app(|a| a.refresh_log())
                });
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // Window & tray
    // -----------------------------------------------------------------------

    fn show_window(&self) {
        let _ = self.ui.show();
        if self.ui.window().is_minimized() {
            self.ui.window().set_minimized(false);
        }
        self.ui.window().with_winit_window(|w| w.focus_window());
        self.visible.set(true);
        self.refresh_status();
        self.update_timer();
    }

    fn on_hidden(&self) {
        self.visible.set(false);
        self.update_timer();
        self.log_timer.stop();
    }

    fn hide_window(&self) {
        let _ = self.ui.hide();
        self.on_hidden();
    }

    fn toggle_window(&self) {
        if self.visible.get() && !self.ui.window().is_minimized() {
            self.hide_window();
        } else {
            self.show_window();
        }
    }

    fn create_tray(&self) {
        let toggle = MenuItem::with_id("toggle", "Connect", true, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &MenuItem::with_id("show", "Open Veil", true, None),
            &toggle,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "Quit Veil", true, None),
        ]);
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Veil")
            .with_icon(self.tray_icon(false).expect("tray icon"))
            .build();
        match tray {
            Ok(t) => {
                *self.tray.borrow_mut() = Some(t);
                *self.tray_toggle.borrow_mut() = Some(toggle);
            }
            Err(e) => self.note(&format!("Couldn't create the tray icon: {e}")),
        }
        TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                post(|a| a.toggle_window());
            }
        }));
        MenuEvent::set_event_handler(Some(Arc::new(|e: MenuEvent| {
            let id = e.id.0.clone();
            post(move |a| match id.as_str() {
                "show" => a.show_window(),
                "toggle" => a.toggle_connection(),
                "quit" => a.quit(),
                _ => {}
            });
        })));
        self.tray_state.set(None);
        self.update_tray();
    }

    fn quit(&self) {
        self.disconnect();
        self.tray.borrow_mut().take();
        let _ = slint::quit_event_loop();
    }
}

fn on_session_end() {
    sys::proxy::disable();
}

fn wire_callbacks(ui: &AppWindow) {
    let s = ui.global::<AppState>();
    s.on_navigated(|from, to| with_app(|a| a.on_navigated(from, to)));
    s.on_toggle_connection(|| with_app(|a| a.toggle_connection()));
    s.on_select_server(|i| with_app(|a| a.select_server(i as usize)));
    s.on_open_detail(|i| with_app(|a| a.open_detail(i as usize)));
    s.on_test_latency(|| with_app(|a| a.test_latency()));
    s.on_import_paste(|| {
        with_app(|a| {
            let s = a.state();
            match sys::clipboard_get() {
                Some(t) if !t.trim().is_empty() => {
                    s.set_import_text(t.trim().into());
                    s.set_import_message(SharedString::new());
                }
                _ => {
                    s.set_import_ok(false);
                    s.set_import_message("The clipboard is empty.".into());
                }
            }
        })
    });
    s.on_import_submit(|| {
        with_app(|a| {
            let text = a.state().get_import_text().to_string();
            a.import_result(server::parse_import(&text));
        })
    });
    s.on_import_clash(|| with_app(|a| a.import_result(server::import_from_clash_verge())));
    s.on_copy_link(|| with_app(|a| a.copy_link()));
    s.on_delete_server(|| with_app(|a| a.delete_server()));
    s.on_tun_toggled(|on| {
        with_app(|a| {
            let msg = match a.set_tun(on) {
                Ok(m) | Err(m) => m,
            };
            a.state().set_tun_message(msg.into());
        })
    });
    s.on_launch_at_login_toggled(|on| {
        with_app(|a| {
            let use_task = a.store.borrow().settings.tun && a.elevated;
            if let Err(e) = sys::autostart::set(on, use_task) {
                a.note(&format!("Couldn't change launch at login: {e}"));
                a.state().set_launch_at_login(!on);
            }
        })
    });
    s.on_settings_edited(|| with_app(|a| a.apply_settings()));
    s.on_appearance_changed(|m| with_app(|a| a.set_appearance(m)));
    s.on_choose_icon(|| with_app(|a| a.choose_icon()));
    s.on_reset_icon(|| with_app(|a| a.set_custom_icon(None)));
    s.on_cli_path_toggled(|on| with_app(|a| a.set_cli_on_path(on)));
    s.on_open_data_folder(|| sys::open_folder(&store::data_dir()));
    s.on_copy_log(|| {
        with_app(|a| {
            a.refresh_log();
            sys::clipboard_set(&a.state().get_log_text());
        })
    });
    s.on_close_window(|| with_app(|a| a.hide_window()));
    s.on_minimize_window(|| with_app(|a| a.ui.window().set_minimized(true)));
}

fn main() {
    // Accepts "--tray", "-tray", "/tray" or "tray" alike, and the same for every word.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .map(|a| a.trim_start_matches(['-', '/']).to_ascii_lowercase())
        .collect();
    let has = |w: &[&str]| args.iter().any(|a| w.contains(&a.as_str()));
    // Hand-over from a copy that is restarting us as administrator: let it finish first.
    if let Some(pid) = args
        .iter()
        .position(|a| a == "after")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse::<u32>().ok())
    {
        sys::wait_for_pid(pid, 20_000);
    }
    let quit = has(&["quit", "exit"]);
    let command = if has(&["on", "connect"]) {
        Some("on")
    } else if has(&["off", "disconnect"]) {
        Some("off")
    } else if has(&["toggle"]) {
        Some("toggle")
    } else {
        None
    };
    // `Veil.exe on` etc. (e.g. from a shortcut): hand it to a running Veil if there is one.
    if let Some(cmd) = command {
        if !matches!(ipc::request(cmd), Err(ipc::Error::NotRunning)) {
            return;
        }
        if cmd == "off" {
            return;
        }
    }
    let start_hidden = has(&["tray"]) || (command.is_some() && !has(&["show"]));
    let signal = if quit { sys::QUIT_EVENT } else { sys::SHOW_EVENT };
    if !sys::claim_single_instance(signal) || quit {
        return;
    }
    icon::cleanup_old_exes();

    let mut store = store::Store::load();
    let elevated = sys::is_elevated();

    // TUN mode needs administrator rights: restart elevated (one UAC prompt) and hand over.
    // If the prompt is declined, carry on without admin; connecting then explains why.
    if store.settings.tun && !elevated {
        let mut a = vec![format!("--after {}", std::process::id())];
        a.push(if start_hidden { "--tray".into() } else { "--show".into() });
        if let Some(c) = command {
            a.push(format!("--{c}"));
        }
        if matches!(sys::relaunch_elevated(&a.join(" "), 0), sys::Elevate::Started) {
            return;
        }
    }

    // If a previous session died with the system proxy switched on, put it back.
    if sys::proxy::points_at(store.settings.http_port) {
        sys::proxy::restore(store.saved_proxy_flags.unwrap_or(sys::proxy::DEFAULT_FLAGS));
    }
    if store.saved_proxy_flags.take().is_some() {
        store.save();
    }

    std::panic::set_hook(Box::new(|info| {
        sys::proxy::disable();
        let _ = std::fs::create_dir_all(store::data_dir());
        let _ = std::fs::write(store::data_dir().join("crash.log"), format!("{info}"));
    }));

    // CPU rendering: measured at ~28 MB RAM vs ~150 MB for OpenGL, and the UI only
    // repaints when something changes, so it is the lighter choice on old laptops.
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(|attrs| {
            use slint::winit_030::winit;
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            let mut a = attrs
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round);
            if let Some((x, y)) = sys::centered_position(WINDOW_W, WINDOW_H) {
                a = a.with_position(winit::dpi::PhysicalPosition::new(x, y));
            }
            a
        })
        .select()
        .expect("Couldn't start the UI");

    let ui = AppWindow::new().expect("Couldn't create the window");

    let servers_model = Rc::new(VecModel::<ServerItem>::default());
    ui.global::<AppState>().set_servers(ModelRc::from(servers_model.clone()));

    let xray_path = xray::find_xray();
    let app = Rc::new(App {
        ui: ui.clone_strong(),
        store: RefCell::new(store),
        phase: Cell::new(Phase::Off),
        error: RefCell::new(None),
        generation: Cell::new(0),
        running: RefCell::new(None),
        connected_at: Cell::new(None),
        last_sample: Cell::new(None),
        latencies: RefCell::new(Vec::new()),
        hero_latency: Cell::new(None),
        pending_tests: Cell::new(0),
        servers_model,
        tick: slint::Timer::default(),
        log_timer: slint::Timer::default(),
        log: Arc::new(Mutex::new(VecDeque::new())),
        job: sys::Job::new(),
        visible: Cell::new(false),
        tray: RefCell::new(None),
        tray_toggle: RefCell::new(None),
        tray_state: Cell::new(None),
        xray_path: xray_path.clone(),
        detail_index: Cell::new(usize::MAX),
        custom_icon: RefCell::new(icon::load_custom()),
        waiters: RefCell::new(Vec::new()),
        elevated,
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    wire_callbacks(&ui);
    app.apply_icons();
    app.load_settings_into_ui();
    app.refresh_servers();
    app.refresh_status();
    app.state().set_about(format!("Veil {} · Built with Slint", env!("CARGO_PKG_VERSION")).into());
    if let Some(path) = xray_path {
        std::thread::spawn(move || {
            if let Some(v) = xray::xray_version(&path) {
                post(move |a| {
                    a.state().set_about(
                        format!("Veil {} · Xray-core {v} · Built with Slint", env!("CARGO_PKG_VERSION"))
                            .into(),
                    )
                });
            }
        });
    }

    ui.window().on_close_requested(|| {
        with_app(|a| a.on_hidden());
        slint::CloseRequestResponse::HideWindow
    });

    if !start_hidden {
        app.show_window();
    }
    drop(app);

    sys::install_session_end_hook(on_session_end);
    sys::on_signal(sys::SHOW_EVENT, || post(|a| a.show_window()));
    sys::on_signal(sys::QUIT_EVENT, || post(|a| a.quit()));
    ipc::serve(sys::object_security(), |line| {
        let (tx, rx) = mpsc::channel();
        post(move |a| a.handle_cli(&line, tx));
        rx.recv_timeout(Duration::from_secs(25))
            .unwrap_or_else(|_| ipc::reply(1, "Veil didn't answer in time."))
    });

    let connect_now = matches!(command, Some("on") | Some("toggle"));
    slint::Timer::single_shot(Duration::from_millis(0), move || {
        with_app(|a| {
            a.create_tray();
            if a.elevated {
                a.sync_autostart();
            }
            let has_servers = !a.store.borrow().servers.is_empty();
            if has_servers && (connect_now || a.store.borrow().settings.auto_connect) {
                a.connect();
            }
            a.test_latency();
        })
    });

    let _ = slint::run_event_loop_until_quit();

    with_app(|a| a.disconnect());
    APP.with(|a| a.borrow_mut().take());
}
