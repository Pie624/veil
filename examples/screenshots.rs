//! Renders the README screenshots from Veil's real UI, off-screen and with demo data
//! (no real servers, no desktop in the background).
//!
//!     cargo run --release --example screenshots
//!
//! Writes docs/screenshots/*.png: the window at 2x, with macOS-style rounded corners and a
//! soft shadow on a transparent background, so it looks right on light and dark pages.

#[path = "../src/icon_draw.rs"]
mod icon_draw;

use image::{imageops, Rgba, RgbaImage};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

const SCALE: f32 = 2.0;
const WIDTH: u32 = 360;
const HEIGHT: u32 = 560;

struct ShotPlatform {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
}

impl Platform for ShotPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
    // A clock we control, so page transitions can be fast-forwarded to their end.
    fn duration_since_start(&self) -> Duration {
        self.now.get()
    }
}

fn rgba_image(rgba: &[u8], size: u32) -> slint::Image {
    slint::Image::from_rgba8(SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba, size, size))
}

fn fill_demo(ui: &AppWindow) {
    let icon = rgba_image(&icon_draw::draw_icon(64, true), 64);
    ui.set_app_icon(icon.clone());
    let s = ui.global::<AppState>();
    s.set_status(2);
    s.set_status_title("Connected".into());
    s.set_status_detail("Tokyo · 12:41".into());
    s.set_latency("48 ms".into());
    s.set_latency_level(1);
    s.set_up_speed("212.4 KB/s".into());
    s.set_down_speed("6.8 MB/s".into());
    s.set_up_total("21.4 MB".into());
    s.set_down_total("1.27 GB".into());
    let servers = vec![
        ServerItem {
            name: "Tokyo".into(),
            detail: "tokyo.example.net:443 · REALITY".into(),
            latency: "48 ms".into(),
            level: 1,
            selected: true,
        },
        ServerItem {
            name: "Frankfurt".into(),
            detail: "fra.example.net:443 · REALITY".into(),
            latency: "163 ms".into(),
            level: 2,
            selected: false,
        },
    ];
    s.set_servers(ModelRc::new(VecModel::from(servers)));
    s.set_launch_at_login(true);
    s.set_auto_connect(true);
    s.set_system_proxy(true);
    s.set_tun(false);
    s.set_allow_lan(false);
    s.set_socks_port("10808".into());
    s.set_http_port("10809".into());
    s.set_icon_preview(icon);
    s.set_cli_on_path(true);
    s.set_about("Veil 1.0.0 · Xray-core 26.11.9 · Built with Slint".into());
}

fn render(ui: &AppWindow, window: &MinimalSoftwareWindow, now: &Cell<Duration>, appearance: i32, page: i32) -> RgbaImage {
    ui.global::<Theme>().set_appearance(appearance);
    ui.global::<AppState>().set_page(page);
    now.set(now.get() + Duration::from_secs(2));
    slint::platform::update_timers_and_animations();
    window.request_redraw();
    let (w, h) = ((WIDTH as f32 * SCALE) as u32, (HEIGHT as f32 * SCALE) as u32);
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
    window.draw_if_needed(|renderer| {
        renderer.render(buf.make_mut_slice(), w as usize);
    });
    let mut img = RgbaImage::new(w, h);
    for (i, px) in buf.as_slice().iter().enumerate() {
        img.put_pixel(i as u32 % w, i as u32 / w, Rgba([px.r, px.g, px.b, 255]));
    }
    img
}

/// Coverage (0..1) of a rounded rectangle at pixel (x, y), anti-aliased.
fn rounded(x: u32, y: u32, w: u32, h: u32, r: f32) -> f32 {
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let cx = px.clamp(r, w as f32 - r);
    let cy = py.clamp(r, h as f32 - r);
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

fn over(dst: &mut Rgba<u8>, src: [f32; 3], sa: f32) {
    let da = dst[3] as f32 / 255.0;
    let oa = sa + da * (1.0 - sa);
    if oa <= 0.0 {
        return;
    }
    for c in 0..3 {
        let v = (src[c] * sa + dst[c] as f32 * da * (1.0 - sa)) / oa;
        dst[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (oa * 255.0).round() as u8;
}

/// The window with rounded corners, a hairline edge and a soft drop shadow.
fn framed(img: &RgbaImage, dark: bool) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (m, radius) = (72u32, 10.0 * SCALE);
    let mut shadow = RgbaImage::new(w + 2 * m, h + 2 * m);
    for y in 0..h {
        for x in 0..w {
            let a = rounded(x, y, w, h, radius);
            if a > 0.0 {
                shadow.put_pixel(x + m, y + m + 16, Rgba([0, 0, 0, (a * if dark { 120.0 } else { 80.0 }) as u8]));
            }
        }
    }
    let mut out = imageops::blur(&shadow, 24.0);
    let edge = if dark { [255.0, 255.0, 255.0] } else { [0.0, 0.0, 0.0] };
    for y in 0..h {
        for x in 0..w {
            let a = rounded(x, y, w, h, radius);
            if a <= 0.0 {
                continue;
            }
            let p = img.get_pixel(x, y);
            let dst = out.get_pixel_mut(x + m, y + m);
            over(dst, [p[0] as f32, p[1] as f32, p[2] as f32], a);
            // 1 px edge, like a macOS window outline.
            let inner = rounded(x, y, w, h, radius) - rounded_inset(x, y, w, h, radius, SCALE);
            if inner > 0.0 {
                over(dst, edge, inner * 0.14);
            }
        }
    }
    out
}

fn rounded_inset(x: u32, y: u32, w: u32, h: u32, r: f32, inset: f32) -> f32 {
    let (px, py) = (x as f32 + 0.5 - inset, y as f32 + 0.5 - inset);
    let (iw, ih, ir) = (w as f32 - 2.0 * inset, h as f32 - 2.0 * inset, (r - inset).max(0.0));
    if px < 0.0 || py < 0.0 || px > iw || py > ih {
        return 0.0;
    }
    let cx = px.clamp(ir, iw - ir);
    let cy = py.clamp(ir, ih - ir);
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    (ir - d + 0.5).clamp(0.0, 1.0)
}

/// Two framed windows side by side, the second slightly overlapping the first's shadow.
fn side_by_side(a: &RgbaImage, b: &RgbaImage) -> RgbaImage {
    let overlap = 70;
    let mut out = RgbaImage::new(a.width() + b.width() - overlap, a.height().max(b.height()));
    imageops::overlay(&mut out, a, 0, 0);
    imageops::overlay(&mut out, b, (a.width() - overlap) as i64, 0);
    out
}

fn main() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let now = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(ShotPlatform { window: window.clone(), now: now.clone() }))
        .expect("platform");
    let ui = AppWindow::new().expect("ui");
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE });
    window.set_size(slint::PhysicalSize::new((WIDTH as f32 * SCALE) as u32, (HEIGHT as f32 * SCALE) as u32));
    ui.show().expect("show");
    fill_demo(&ui);

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs").join("screenshots");
    std::fs::create_dir_all(&dir).unwrap();
    let save = |name: &str, img: &RgbaImage| {
        let path = dir.join(name);
        img.save(&path).unwrap();
        println!("wrote {}", path.display());
    };

    // Render everything first (theme changes re-render the whole UI).
    let home_light = framed(&render(&ui, &window, &now, 1, 0), false);
    let home_dark = framed(&render(&ui, &window, &now, 2, 0), true);
    let settings_light = framed(&render(&ui, &window, &now, 1, 1), false);
    let add_light = framed(&render(&ui, &window, &now, 1, 2), false);
    let settings_dark = framed(&render(&ui, &window, &now, 2, 1), true);

    save("home-light.png", &home_light);
    save("home-dark.png", &home_dark);
    save("settings-light.png", &settings_light);
    save("settings-dark.png", &settings_dark);
    save("add-server.png", &add_light);
    save("hero.png", &side_by_side(&home_light, &home_dark));
}
