use image::imageops::FilterType;

pub type RgbTriplet = [[u8; 3]; 3];

pub const DEFAULT_PALETTE: RgbTriplet = [[110, 65, 255], [0, 175, 255], [168, 85, 247]];

/// Извлекает 3 реальных доминирующих цвета обложки с защитой от темного JPEG-шума (`chroma >= 22`, площадь кластера `>= 3.2%`)
/// и строгим сохранением исходного оттенка (`Hue`), чтобы цвет анимации на 100% совпадал с визуальным цветом обложки.
pub fn extract_vibrant_palette_from_bytes(bytes: &[u8]) -> Option<RgbTriplet> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = img.resize_exact(32, 32, FilterType::Triangle).to_rgb8();

    #[derive(Clone, Copy, Default)]
    struct Cluster {
        r_sum: f64,
        g_sum: f64,
        b_sum: f64,
        weight: f64,
        pixel_count: u32,
    }

    let mut hue_clusters = [Cluster::default(); 24];
    let mut gray_cluster = Cluster::default();
    let mut total_visible_px = 0u32;
    let mut chromatic_px = 0u32;

    for (x, y, pixel) in small.enumerate_pixels() {
        let [r, g, b] = pixel.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let chroma = max_c - min_c;
        let (h, s, v) = rgb_to_hsv(r, g, b);

        if max_c < 22 {
            continue;
        }
        total_visible_px += 1;

        let cx = (x as f64 - 15.5).abs() / 16.0;
        let cy = (y as f64 - 15.5).abs() / 16.0;
        let center_bias = 1.20 - 0.30 * (cx.max(cy));

        // Защита от цветного JPEG-шума на темных серых обложках: требуем реальную разницу каналов chroma >= 22!
        if chroma >= 22 && s >= 0.14 && !(v > 0.95 && s < 0.20) {
            chromatic_px += 1;
            let bin = ((h / 15.0).floor() as usize).min(23);
            let w = center_bias * (0.55 + 0.45 * (s as f64).sqrt()) * (0.40 + 0.60 * (v as f64));
            hue_clusters[bin].r_sum += f64::from(r) * w;
            hue_clusters[bin].g_sum += f64::from(g) * w;
            hue_clusters[bin].b_sum += f64::from(b) * w;
            hue_clusters[bin].weight += w;
            hue_clusters[bin].pixel_count += 1;
        } else {
            let w = center_bias * (0.35 + 0.65 * (v as f64));
            gray_cluster.r_sum += f64::from(r) * w;
            gray_cluster.g_sum += f64::from(g) * w;
            gray_cluster.b_sum += f64::from(b) * w;
            gray_cluster.weight += w;
            gray_cluster.pixel_count += 1;
        }
    }

    if total_visible_px == 0 {
        return Some([[92, 98, 118], [72, 78, 96], [112, 118, 138]]);
    }

    let neutral_rgb = if gray_cluster.weight > 0.0 {
        let gr = (gray_cluster.r_sum / gray_cluster.weight).round().clamp(0.0, 255.0) as u8;
        let gg = (gray_cluster.g_sum / gray_cluster.weight).round().clamp(0.0, 255.0) as u8;
        let gb = (gray_cluster.b_sum / gray_cluster.weight).round().clamp(0.0, 255.0) as u8;
        lift_neutral_tone([gr, gg, gb])
    } else {
        [152, 158, 174]
    };

    // Монохромная / черно-белая обложка (< 7% реально цветных пикселей)
    if (chromatic_px as f64) < (total_visible_px as f64) * 0.07 {
        return Some([
            neutral_rgb,
            analogous_shade(neutral_rgb, -6.0, 0.95, 0.86),
            analogous_shade(neutral_rgb, 6.0, 0.95, 1.08),
        ]);
    }

    #[derive(Clone, Copy)]
    struct RankedColor {
        bin: usize,
        score: f64,
        px: u32,
        rgb: [u8; 3],
    }

    let min_cluster_px = ((total_visible_px as f64 * 0.032).ceil() as u32).max(12);
    let mut ranked: Vec<RankedColor> = Vec::new();

    for i in 0..24 {
        let prev = (i + 23) % 24;
        let next = (i + 1) % 24;
        let window_px = hue_clusters[i].pixel_count
            + hue_clusters[prev].pixel_count / 2
            + hue_clusters[next].pixel_count / 2;
        if hue_clusters[i].pixel_count < 4 || window_px < min_cluster_px {
            continue;
        }
        let w_self = hue_clusters[i].weight;
        let w_prev = hue_clusters[prev].weight * 0.35;
        let w_next = hue_clusters[next].weight * 0.35;
        let total_w = w_self + w_prev + w_next;
        if total_w <= 0.001 {
            continue;
        }
        let r = ((hue_clusters[i].r_sum + hue_clusters[prev].r_sum * 0.35 + hue_clusters[next].r_sum * 0.35) / total_w)
            .round()
            .clamp(0.0, 255.0) as u8;
        let g = ((hue_clusters[i].g_sum + hue_clusters[prev].g_sum * 0.35 + hue_clusters[next].g_sum * 0.35) / total_w)
            .round()
            .clamp(0.0, 255.0) as u8;
        let b = ((hue_clusters[i].b_sum + hue_clusters[prev].b_sum * 0.35 + hue_clusters[next].b_sum * 0.35) / total_w)
            .round()
            .clamp(0.0, 255.0) as u8;

        ranked.push(RankedColor {
            bin: i,
            score: total_w,
            px: window_px,
            rgb: lift_preserving_hue([r, g, b]),
        });
    }

    ranked.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

    if ranked.is_empty() {
        return Some([
            neutral_rgb,
            analogous_shade(neutral_rgb, -6.0, 0.95, 0.86),
            analogous_shade(neutral_rgb, 6.0, 0.95, 1.08),
        ]);
    }

    let primary = ranked[0];
    let c1 = primary.rgb;

    let secondary = ranked
        .iter()
        .skip(1)
        .find(|c| bin_distance(primary.bin, c.bin) >= 3 && c.score >= primary.score * 0.18 && c.px >= min_cluster_px);

    // Если > 60% обложки занимает нейтральный/дымчатый фон (как дождь на cov1.jpg), а в центре — цветовой акцент,
    // вторым цветом берем именно этот реальный дымчатый фон обложки, а НЕ случайный шум!
    let c2 = if let Some(sec) = secondary {
        sec.rgb
    } else if gray_cluster.pixel_count > (total_visible_px * 55 / 100) {
        neutral_rgb
    } else {
        analogous_shade(c1, -7.0, 0.92, 0.85)
    };

    let tertiary = ranked.iter().skip(1).find(|c| {
        bin_distance(primary.bin, c.bin) >= 3
            && secondary.map_or(true, |s| bin_distance(s.bin, c.bin) >= 3)
            && c.score >= primary.score * 0.16
            && c.px >= min_cluster_px
    });

    let c3 = if let Some(ter) = tertiary {
        ter.rgb
    } else if let Some(sec) = secondary {
        analogous_shade(sec.rgb, 6.0, 1.02, 0.94)
    } else {
        analogous_shade(c1, 7.0, 1.04, 1.06)
    };

    Some([c1, c2, c3])
}

fn bin_distance(a: usize, b: usize) -> usize {
    let diff = a.abs_diff(b);
    diff.min(24 - diff)
}

fn lift_neutral_tone(rgb: [u8; 3]) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    hsv_to_rgb(h, s.clamp(0.0, 0.18), (v * 1.25).clamp(0.52, 0.82))
}

fn lift_preserving_hue(rgb: [u8; 3]) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let s_out = (s * 1.16).clamp(s.min(0.18), 0.92);
    let v_out = (v * 1.26).clamp(0.68, 0.95);
    hsv_to_rgb(h, s_out, v_out)
}

fn analogous_shade(rgb: [u8; 3], hue_delta: f32, sat_mul: f32, val_mul: f32) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let h_new = (h + hue_delta).rem_euclid(360.0);
    let s_new = (s * sat_mul).clamp(0.04, 0.94);
    let v_new = (v * val_mul).clamp(0.48, 0.95);
    hsv_to_rgb(h_new, s_new, v_new)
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
    let (r1, g1, b1) = match (h.floor() as i32).rem_euclid(360) {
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
        // 1. Пастельно-розовые волосы + мелкая красная деталь -> строго нежно-розовый тон
        let mut pink_img: image::RgbImage = ImageBuffer::new(32, 32);
        for (x, y, px) in pink_img.enumerate_pixels_mut() {
            *px = if x == 24 && y == 16 {
                Rgb([170u8, 15, 15])
            } else if y < 22 {
                Rgb([214u8, 142, 158])
            } else {
                Rgb([15u8, 15, 18])
            };
        }
        let mut pink_png = Vec::new();
        pink_img
            .write_to(&mut std::io::Cursor::new(&mut pink_png), image::ImageFormat::Png)
            .unwrap();
        let pink_pal = extract_vibrant_palette_from_bytes(&pink_png).expect("pink palette");
        assert!(pink_pal[0][0] > 190 && pink_pal[0][1] > 115 && pink_pal[0][2] > 130);

        // 2. Темная серо-бирюзовая обложка с легким зеленым JPEG-шумом (5 пикселей [22, 34, 22]) + бордовый квадрат -> 0% кислотно-зеленого!
        let mut dark_img: image::RgbImage = ImageBuffer::new(32, 32);
        for (x, y, px) in dark_img.enumerate_pixels_mut() {
            *px = if (11..20).contains(&x) && (8..17).contains(&y) {
                Rgb([115u8, 22, 24]) // Бордовый квадрат
            } else if x < 5 && y == 0 {
                Rgb([22u8, 36, 22]) // Мелкий JPEG-шум
            } else {
                Rgb([52u8, 62, 60]) // Дымчатый фон
            };
        }
        let mut dark_png = Vec::new();
        dark_img
            .write_to(&mut std::io::Cursor::new(&mut dark_png), image::ImageFormat::Png)
            .unwrap();
        let dark_pal = extract_vibrant_palette_from_bytes(&dark_png).expect("dark palette");
        for col in &dark_pal {
            assert!(
                !(col[1] > col[0] + 35 && col[1] > col[2] + 35),
                "JPEG noise must NEVER produce neon green! Got: {:?}",
                dark_pal
            );
        }

        // 3. Однотонная изумрудно-зеленая обложка -> все 3 цвета строго зеленые
        let mut green_img: image::RgbImage = ImageBuffer::new(32, 32);
        for (_, _, px) in green_img.enumerate_pixels_mut() {
            *px = Rgb([22u8, 168, 76]);
        }
        let mut green_png = Vec::new();
        green_img
            .write_to(&mut std::io::Cursor::new(&mut green_png), image::ImageFormat::Png)
            .unwrap();
        let green_pal = extract_vibrant_palette_from_bytes(&green_png).expect("green palette");
        for col in &green_pal {
            assert!(col[1] > col[0] + 40);
        }

        assert!(crate::https_agent().is_ok());
    }
}
