use image::imageops::FilterType;

pub type RgbTriplet = [[u8; 3]; 3];

pub const DEFAULT_PALETTE: RgbTriplet = [[110, 65, 255], [0, 175, 255], [255, 50, 145]];

/// Сверхбыстрое нативное Rust-извлечение 3 сочных контрастных цветов из обложки трека (PNG/JPEG/WebP -> 24x24).
pub fn extract_vibrant_palette_from_bytes(bytes: &[u8]) -> Option<RgbTriplet> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = img.resize_exact(24, 24, FilterType::Triangle).to_rgb8();

    #[derive(Clone, Copy)]
    struct Cand {
        r: u8,
        g: u8,
        b: u8,
        score: f32,
    }

    let mut candidates = Vec::with_capacity(576);
    for pixel in small.pixels() {
        let [r, g, b] = pixel.0;
        let max = r.max(g).max(b) as f32;
        let min = r.min(g).min(b) as f32;
        let sat = if max < 1.0 { 0.0 } else { (max - min) / max };
        let lum = (f32::from(r) + f32::from(g) + f32::from(b)) / 3.0;
        if lum > 20.0 && lum < 242.0 {
            candidates.push(Cand {
                r,
                g,
                b,
                score: sat * 1.75 + (lum / 255.0) * 0.38,
            });
        }
    }

    if candidates.len() < 3 {
        return Some(DEFAULT_PALETTE);
    }

    candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

    let mut picked: Vec<[u8; 3]> = vec![[candidates[0].r, candidates[0].g, candidates[0].b]];
    for c in &candidates {
        if picked.len() >= 3 {
            break;
        }
        let distinct = picked.iter().all(|p| {
            let dr = f32::from(p[0]) - f32::from(c.r);
            let dg = f32::from(p[1]) - f32::from(c.g);
            let db = f32::from(p[2]) - f32::from(c.b);
            (dr * dr + dg * dg + db * db).sqrt() > 54.0
        });
        if distinct {
            picked.push([c.r, c.g, c.b]);
        }
    }

    while picked.len() < 3 {
        let base = picked[0];
        let step = picked.len() as i16;
        picked.push(shift_rgb(base, 42 * step, -28 * step, 52));
    }

    Some([
        boost_vibrancy(picked[0]),
        boost_vibrancy(picked[1]),
        boost_vibrancy(picked[2]),
    ])
}

#[allow(dead_code)]
fn hue_bucket_distance(a: usize, b: usize) -> usize {
    let diff = a.abs_diff(b);
    diff.min(12 - diff)
}

fn shift_rgb(c: [u8; 3], dr: i16, dg: i16, db: i16) -> [u8; 3] {
    [
        (i16::from(c[0]) + dr).clamp(24, 255) as u8,
        (i16::from(c[1]) + dg).clamp(24, 255) as u8,
        (i16::from(c[2]) + db).clamp(24, 255) as u8,
    ]
}

fn boost_vibrancy(rgb: [u8; 3]) -> [u8; 3] {
    let rf = f32::from(rgb[0]);
    let gf = f32::from(rgb[1]);
    let bf = f32::from(rgb[2]);
    let avg = (rf + gf + bf) / 3.0;
    let mut nr = (avg + (rf - avg) * 1.72).max(0.0);
    let mut ng = (avg + (gf - avg) * 1.72).max(0.0);
    let mut nb = (avg + (bf - avg) * 1.72).max(0.0);
    let peak = nr.max(ng).max(nb).max(1.0);
    if peak < 192.0 {
        let lift = 192.0 / peak;
        nr *= lift;
        ng *= lift;
        nb *= lift;
    }
    let (h, s, v) = rgb_to_hsv(
        nr.round().clamp(0.0, 255.0) as u8,
        ng.round().clamp(0.0, 255.0) as u8,
        nb.round().clamp(0.0, 255.0) as u8,
    );
    if s > 0.08 {
        hsv_to_rgb(h, s.clamp(0.55, 1.0), v.clamp(0.72, 1.0))
    } else {
        [
            nr.round().clamp(30.0, 235.0) as u8,
            ng.round().clamp(30.0, 235.0) as u8,
            nb.round().clamp(30.0, 235.0) as u8,
        ]
    }
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;

    let h = if delta < 1e-5 {
        0.0
    } else if (max - rf).abs() < 1e-5 {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() < 1e-5 {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let s = if max < 1e-5 { 0.0 } else { delta / max };
    (h, s, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h as u32) % 360 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    #[test]
    fn test_extract_vibrant_palette_png() {
        let mut img: image::RgbImage = ImageBuffer::new(32, 32);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = if x < 16 {
                Rgb([235u8, 45, 135])
            } else if y < 16 {
                Rgb([20u8, 140, 255])
            } else {
                Rgb([125u8, 50, 250])
            };
        }
        let mut png_bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let pal = extract_vibrant_palette_from_bytes(&png_bytes).expect("palette extracted");
        assert_ne!(pal[0], [0, 0, 0]);
        assert_ne!(pal[0], pal[1]);

        // Проверяем, что изумрудно-зеленая обложка дает яркий зеленый доминантный цвет, отличный от дефолтного фиолетового
        let mut green_img: image::RgbImage = ImageBuffer::new(24, 24);
        for (_, _, px) in green_img.enumerate_pixels_mut() {
            *px = Rgb([22u8, 168, 76]);
        }
        let mut green_png = Vec::new();
        green_img
            .write_to(&mut std::io::Cursor::new(&mut green_png), image::ImageFormat::Png)
            .unwrap();
        let green_pal = extract_vibrant_palette_from_bytes(&green_png).expect("green palette");
        assert!(green_pal[0][1] > 190 && green_pal[0][1] > green_pal[0][0]);

        // Проверяем инициализацию системного HTTPS TLS-клиента
        assert!(crate::https_agent().is_ok());
    }
}
