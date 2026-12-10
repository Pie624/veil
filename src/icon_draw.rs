// Procedural app icon: an Apple-style "squircle" with a soft vertical gradient and a
// white "V" monogram. Shared by build.rs (the .exe icon) and the app (tray + window icon),
// so there are no image files to ship. Output is straight (non-premultiplied) RGBA8.

#[allow(dead_code)]
pub fn draw_icon(size: u32, active: bool) -> Vec<u8> {
    let s = size as f32;
    // Small icons fill the canvas; large ones get a little breathing room like macOS icons.
    let inset = if size >= 48 { 0.055 } else { 0.0 };
    let half = 0.5 - inset;
    let ss: u32 = if size <= 64 { 6 } else { 3 }; // supersamples per axis
    let (top, bottom): ([f32; 3], [f32; 3]) = if active {
        ([0x5a as f32, 0xc8 as f32, 0xfa as f32], [0x00 as f32, 0x62 as f32, 0xe8 as f32])
    } else {
        ([0xb8 as f32, 0xb8 as f32, 0xbe as f32], [0x78 as f32, 0x78 as f32, 0x80 as f32])
    };
    let mut out = vec![0u8; (size * size * 4) as usize];
    let n = (ss * ss) as f32;
    for py in 0..size {
        for px in 0..size {
            let mut shape = 0.0f32;
            let mut glyph = 0.0f32;
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (px as f32 + (sx as f32 + 0.5) / ss as f32) / s;
                    let y = (py as f32 + (sy as f32 + 0.5) / ss as f32) / s;
                    let cx = (x - 0.5) / half;
                    let cy = (y - 0.5) / half;
                    if cx.abs().powi(5) + cy.abs().powi(5) <= 1.0 {
                        shape += 1.0;
                        let u = (cx + 1.0) * 0.5;
                        let v = (cy + 1.0) * 0.5;
                        let d = seg_dist(u, v, 0.285, 0.30, 0.5, 0.715)
                            .min(seg_dist(u, v, 0.5, 0.715, 0.715, 0.30));
                        if d <= 0.074 {
                            glyph += 1.0;
                        }
                    }
                }
            }
            let a = shape / n;
            if a <= 0.0 {
                continue;
            }
            let gf = (glyph / shape).clamp(0.0, 1.0);
            let t = ((py as f32 + 0.5) / s - inset) / (1.0 - 2.0 * inset);
            let t = t.clamp(0.0, 1.0);
            let i = ((py * size + px) * 4) as usize;
            for c in 0..3 {
                let bg = top[c] + (bottom[c] - top[c]) * t;
                out[i + c] = (bg * (1.0 - gf) + 255.0 * gf).round() as u8;
            }
            out[i + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (qx, qy) = (ax + t * dx - px, ay + t * dy - py);
    (qx * qx + qy * qy).sqrt()
}

/// One icon image as Windows stores it inside .ico files and RT_ICON resources:
/// a 32-bit DIB with doubled height (colour + AND mask).
#[allow(dead_code)]
pub fn dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut bmp = Vec::new();
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(size as i32).to_le_bytes());
    bmp.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&32u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    let mask_stride = ((size + 31) / 32) * 4;
    let img_bytes = size * size * 4 + mask_stride * size;
    bmp.extend_from_slice(&img_bytes.to_le_bytes());
    bmp.extend_from_slice(&[0u8; 16]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            bmp.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    bmp.extend(std::iter::repeat(0u8).take((mask_stride * size) as usize));
    bmp
}

/// Encodes several sizes into a Windows .ico file (32-bit BMP entries).
#[allow(dead_code)]
pub fn encode_ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut entries = Vec::new();
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    for (size, rgba) in images {
        entries.push(*size);
        blobs.push(dib(*size, rgba));
    }
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, blob) in entries.iter().zip(&blobs) {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        ico.extend_from_slice(&[dim, dim, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += blob.len() as u32;
    }
    for blob in blobs {
        ico.extend_from_slice(&blob);
    }
    ico
}
