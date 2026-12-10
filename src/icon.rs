//! Custom app icon: decode a user image, size it for the taskbar/tray, and write it
//! into Veil.exe's icon resource so Explorer shows it too.

use crate::{icon_draw, store, sys::wide};
use image::{imageops::FilterType, RgbaImage};
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::Mutex;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{RT_GROUP_ICON, RT_ICON};

/// Sizes written into Veil.exe (Explorer, Start menu, Alt+Tab at any DPI).
pub const EXE_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
/// Matches `LANGUAGE 0x09, 0x01` in build.rs.
const LANG_EN_US: u16 = 0x0409;
const MASTER: u32 = 256;

pub fn custom_path() -> PathBuf {
    store::data_dir().join("icon.png")
}

/// Decodes PNG/JPEG/BMP/GIF/ICO/WebP and fits it, uncropped, into a 256×256 square.
pub fn load_user_image(path: &Path) -> Result<RgbaImage, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("Couldn't open that file ({e})."))?
        .with_guessed_format()
        .map_err(|e| format!("Couldn't read that file ({e})."))?
        .decode()
        .map_err(|_| "That file isn't an image Veil can read. Try PNG or JPG.".to_string())?
        .to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err("That image is empty.".into());
    }
    let scale = MASTER as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).clamp(1, MASTER);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, MASTER);
    let fitted = resize(&img, nw, nh);
    let mut canvas = RgbaImage::new(MASTER, MASTER);
    image::imageops::replace(
        &mut canvas,
        &fitted,
        ((MASTER - nw) / 2) as i64,
        ((MASTER - nh) / 2) as i64,
    );
    Ok(canvas)
}

pub fn save_custom(img: &RgbaImage) -> Result<(), String> {
    let _ = std::fs::create_dir_all(store::data_dir());
    img.save_with_format(custom_path(), image::ImageFormat::Png)
        .map_err(|e| format!("Couldn't save the icon ({e})."))
}

pub fn load_custom() -> Option<RgbaImage> {
    image::open(custom_path()).ok().map(|i| i.to_rgba8())
}

/// Resizes with premultiplied alpha so transparent edges don't get dark fringes.
fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let mut p = img.clone();
    for px in p.pixels_mut() {
        let a = px[3] as u32;
        for c in 0..3 {
            px[c] = ((px[c] as u32 * a + 127) / 255) as u8;
        }
    }
    let mut r = image::imageops::resize(&p, w, h, FilterType::Lanczos3);
    for px in r.pixels_mut() {
        let a = px[3] as u32;
        if a > 0 {
            for c in 0..3 {
                px[c] = ((px[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    r
}

/// RGBA pixels of the app icon at `size`: the custom image if there is one, else the
/// built-in "V". `active == false` gives the greyed-out tray variant.
pub fn pixels(custom: Option<&RgbaImage>, size: u32, active: bool) -> Vec<u8> {
    match custom {
        None => icon_draw::draw_icon(size, active),
        Some(master) => {
            let mut v = resize(master, size, size).into_raw();
            if !active {
                for px in v.chunks_exact_mut(4) {
                    let l = 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
                    let l = (l * 0.85 + 30.0).min(255.0) as u8;
                    px[0] = l;
                    px[1] = l;
                    px[2] = l;
                    px[3] = (px[3] as f32 * 0.8) as u8;
                }
            }
            v
        }
    }
}

// ---------------------------------------------------------------------------
// Veil.exe icon resource
// ---------------------------------------------------------------------------

static EXE_LOCK: Mutex<()> = Mutex::new(());

fn res_id(id: u16) -> *const u16 {
    id as usize as *const u16
}

/// RT_ICON ids referenced by the running exe's icon group (so stale ones can be removed).
fn current_icon_ids() -> Vec<u16> {
    unsafe {
        let m = GetModuleHandleW(null());
        let r = FindResourceExW(m, RT_GROUP_ICON, res_id(1), LANG_EN_US);
        if r.is_null() {
            return Vec::new();
        }
        let p = LockResource(LoadResource(m, r)) as *const u8;
        let n = SizeofResource(m, r) as usize;
        if p.is_null() || n < 6 {
            return Vec::new();
        }
        let d = std::slice::from_raw_parts(p, n);
        let count = u16::from_le_bytes([d[4], d[5]]) as usize;
        (0..count)
            .filter_map(|i| {
                let o = 6 + i * 14 + 12;
                d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
            })
            .collect()
    }
}

/// Leftovers from earlier icon changes (a running exe can be renamed but not deleted).
pub fn cleanup_old_exes() {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) else {
        return;
    };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("veil.") && (name.ends_with(".old") || name.ends_with(".new")) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Rewrites the icon inside Veil.exe. Windows won't let a running exe be modified, so a
/// copy is patched and then swapped in (the running file is renamed out of the way and
/// deleted on the next launch).
pub fn set_exe_icon(custom: Option<&RgbaImage>) -> Result<(), String> {
    let _guard = EXE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no folder")?.to_path_buf();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = dir.join(format!("Veil.{stamp}.new"));
    let old = dir.join(format!("Veil.{stamp}.old"));
    std::fs::copy(&exe, &tmp).map_err(|e| format!("Veil's folder isn't writable ({e})."))?;

    let images: Vec<(u32, Vec<u8>)> =
        EXE_SIZES.iter().map(|&s| (s, pixels(custom, s, true))).collect();
    let old_ids = current_icon_ids();
    let patched = unsafe {
        let tmp_w = wide(&tmp.to_string_lossy());
        let h = BeginUpdateResourceW(tmp_w.as_ptr(), 0);
        if h.is_null() {
            false
        } else {
            let mut ok = true;
            for id in old_ids.iter().filter(|id| **id as usize > images.len()) {
                UpdateResourceW(h, RT_ICON, res_id(*id), LANG_EN_US, null(), 0);
            }
            let mut group: Vec<u8> = Vec::new();
            group.extend_from_slice(&0u16.to_le_bytes());
            group.extend_from_slice(&1u16.to_le_bytes());
            group.extend_from_slice(&(images.len() as u16).to_le_bytes());
            for (i, (size, rgba)) in images.iter().enumerate() {
                let data = icon_draw::dib(*size, rgba);
                let id = (i + 1) as u16;
                ok &= UpdateResourceW(
                    h,
                    RT_ICON,
                    res_id(id),
                    LANG_EN_US,
                    data.as_ptr() as *const _,
                    data.len() as u32,
                ) != 0;
                let dim = if *size >= 256 { 0 } else { *size as u8 };
                group.extend_from_slice(&[dim, dim, 0, 0]);
                group.extend_from_slice(&1u16.to_le_bytes());
                group.extend_from_slice(&32u16.to_le_bytes());
                group.extend_from_slice(&(data.len() as u32).to_le_bytes());
                group.extend_from_slice(&id.to_le_bytes());
            }
            ok &= UpdateResourceW(
                h,
                RT_GROUP_ICON,
                res_id(1),
                LANG_EN_US,
                group.as_ptr() as *const _,
                group.len() as u32,
            ) != 0;
            EndUpdateResourceW(h, if ok { 0 } else { 1 }) != 0 && ok
        }
    };
    if !patched {
        let _ = std::fs::remove_file(&tmp);
        return Err("Windows wouldn't update the icon inside Veil.exe.".into());
    }

    std::fs::rename(&exe, &old).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Couldn't replace Veil.exe ({e}).")
    })?;
    if let Err(e) = std::fs::rename(&tmp, &exe) {
        let _ = std::fs::rename(&old, &exe);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Couldn't replace Veil.exe ({e})."));
    }
    // The old file is still mapped by this process; try now, else the next launch cleans it.
    let _ = std::fs::remove_file(&old);
    unsafe {
        let p = wide(&exe.to_string_lossy());
        SHChangeNotify(SHCNE_UPDATEITEM as i32, SHCNF_PATHW, p.as_ptr() as *const _, null());
        SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null());
    }
    Ok(())
}

/// Shows the Windows "Open" dialog for images. Blocks the calling thread.
pub fn pick_image(owner: isize) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let filter: Vec<u16> = "Images\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.ico;*.webp\0All files\0*.*\0\0"
            .encode_utf16()
            .collect();
        let title = wide("Choose an icon image");
        let mut buf = vec![0u16; 1024];
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner as _;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
        let ok = GetOpenFileNameW(&mut ofn) != 0;
        CoUninitialize();
        if !ok {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }
}
