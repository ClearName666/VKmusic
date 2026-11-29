use image::imageops::FilterType;

pub type RgbTriplet = [[u8; 3]; 3];

pub const DEFAULT_PALETTE: RgbTriplet = [[110, 65, 255], [0, 175, 255], [255, 50, 145]];

/// Извлекает 3 реальных доминирующих цвета обложки с учетом ПЛОЩАДИ (количества пикселей кластера)
/// и со строгим сохранением исходного оттенка (Hue), чтобы розовая обложка всегда давала розовый градиент,
/// зеленая — зеленый, синяя — синий, а черно-белая — стильное серебристо-платиновое свечение без случайных цветов!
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

    // 24 цветовых кластера по оттенку (по 15 градусов)
    let mut hue_clusters = [Cluster::default(); 24];
    let mut gray_cluster = Cluster::default();
    let mut total_visible_px = 0u32;
    let mut chromatic_px = 0u32;

    for (x, y, pixel) in small.enumerate_pixels() {
        let [r, g, b] = pixel.0;
        let (h, s, v) = rgb_to_hsv(r, g, b);

        // Игнорируем только чистый черный фон (< 9% яркости), чтобы темные обложки сохраняли свой тон
        if v < 0.09 {
            continue;
        }
        total_visible_px += 1;

        // Легкий приоритет центральной области обложки (где расположен главный объект арта)
        let cx = (x as f64 - 15.5).abs() / 16.0;
        let cy = (y as f64 - 15.5).abs() / 16.0;
        let center_bias = 1.22 - 0.32 * (cx.max(cy));

        // Пиксель считается цветным, если насыщенность >= 12% (учитывает нежно-розовые, пастельные и бежевые тона!)
        if s >= 0.12 && !(v > 0.94 && s < 0.18) {
            chromatic_px += 1;
            let bin = ((h / 15.0).floor() as usize).min(23);
            // Площадь кластера — главный фактор! Мягкий бонус за насыщенность НЕ позволяет 3 пикселям перебить 300 пикселей волос/фона
            let w = center_bias * (0.45 + 0.55 * (s as f64).sqrt()) * (0.35 + 0.65 * (v as f64));
            hue_clusters[bin].r_sum += f64::from(r) * w;
            hue_clusters[bin].g_sum += f64::from(g) * w;
            hue_clusters[bin].b_sum += f64::from(b) * w;
            hue_clusters[bin].weight += w;
            hue_clusters[bin].pixel_count += 1;
        } else {
            let w = center_bias * (0.3 + 0.7 * (v as f64));
            gray_cluster.r_sum += f64::from(r) * w;
            gray_cluster.g_sum += f64::from(g) * w;
            gray_cluster.b_sum += f64::from(b) * w;
            gray_cluster.weight += w;
            gray_cluster.pixel_count += 1;
        }
    }

    if total_visible_px == 0 {
        return Some([[95, 102, 125], [70, 78, 98], [120, 128, 152]]);
    }

    // Если обложка черно-белая / монохромная (< 6% цветных пикселей) — выдаем чистый серебристо-платиновый градиент под стать обложке!
    if (chromatic_px as f64) < (total_visible_px as f64) * 0.06 {
        let base_v = if gray_cluster.weight > 0.0 {
            ((gray_cluster.r_sum / gray_cluster.weight) / 255.0).clamp(0.45, 0.82) as f32
        } else {
            0.65
        };
        return Some([
            hsv_to_rgb(225.0, 0.08, (base_v * 1.12).clamp(0.58, 0.88)),
            hsv_to_rgb(215.0, 0.10, (base_v * 0.92).clamp(0.45, 0.76)),
            hsv_to_rgb(235.0, 0.06, (base_v * 1.22).clamp(0.64, 0.92)),
        ]);
    }

    // Объединяем соседние 15-градусные корзины (окно +-1 корзина), чтобы плавный градиент одного цвета не дробился по границе
    #[derive(Clone, Copy)]
    struct RankedColor {
        bin: usize,
        score: f64,
        rgb: [u8; 3],
    }

    let mut ranked: Vec<RankedColor> = Vec::new();
    for i in 0..24 {
        if hue_clusters[i].pixel_count < 3 {
            continue;
        }
        let prev = (i + 23) % 24;
        let next = (i + 1) % 24;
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
            rgb: lift_preserving_hue([r, g, b]),
        });
    }

    ranked.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

    if ranked.is_empty() {
        return Some(DEFAULT_PALETTE);
    }

    let primary = ranked[0];
    let c1 = primary.rgb;

    // Второй и третий цвета берем ТОЛЬКО если они реально занимают заметную площадь на обложке (>= 14% от главного цвета)!
    // Иначе создаем гармоничные оттенки ТОГО ЖЕ самого тона (без выдумывания случайных чужих цветов!).
    let secondary = ranked
        .iter()
        .skip(1)
        .find(|c| bin_distance(primary.bin, c.bin) >= 3 && c.score >= primary.score * 0.14);

    let c2 = if let Some(sec) = secondary {
        sec.rgb
    } else {
        analogous_shade(c1, -8.0, 0.92, 0.84)
    };

    let tertiary = ranked.iter().skip(1).find(|c| {
        bin_distance(primary.bin, c.bin) >= 3
            && secondary.map_or(true, |s| bin_distance(s.bin, c.bin) >= 3)
            && c.score >= primary.score * 0.12
    });

    let c3 = if let Some(ter) = tertiary {
        ter.rgb
    } else if let Some(sec) = secondary {
        analogous_shade(sec.rgb, 7.0, 1.04, 0.94)
    } else {
        analogous_shade(c1, 8.0, 1.06, 1.08)
    };

    Some([c1, c2, c3])
}

fn bin_distance(a: usize, b: usize) -> usize {
    let diff = a.abs_diff(b);
    diff.min(24 - diff)
}

/// Мягко подсвечивает цвет для черного фона СТРОГО без изменения его оттенка (Hue остается 100% прежним!).
fn lift_preserving_hue(rgb: [u8; 3]) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    // Пастельные цвета (например нежно-розовые волосы s=0.33) остаются нежно-розовыми, а насыщенные — сочными!
    let s_out = if s < 0.25 {
        (s * 1.28).clamp(0.15, 0.45)
    } else {
        (s * 1.20).clamp(0.38, 0.95)
    };
    let v_out = (v * 1.32).clamp(0.76, 0.96);
    hsv_to_rgb(h, s_out, v_out)
}

fn analogous_shade(rgb: [u8; 3], hue_delta: f32, sat_mul: f32, val_mul: f32) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let h_new = (h + hue_delta).rem_euclid(360.0);
    let s_new = (s * sat_mul).clamp(0.12, 0.95);
    let v_new = (v * val_mul).clamp(0.50, 0.96);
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
        // 1. Розовые пастельные волосы + 2 пикселя красного зрачка -> доминантный цвет СТРОГО нежно-розовый (G > 110, B > 125), а НЕ кроваво-красный [192,24,24]!
        let mut pink_img: image::RgbImage = ImageBuffer::new(32, 32);
        for (x, y, px) in pink_img.enumerate_pixels_mut() {
            *px = if x == 24 && y == 16 {
                Rgb([170u8, 15, 15]) // Маленький красный глаз
            } else if y < 22 {
                Rgb([214u8, 142, 158]) // Розовые волосы
            } else {
                Rgb([15u8, 15, 18]) // Темная одежда
            };
        }
        let mut pink_png = Vec::new();
        pink_img
            .write_to(&mut std::io::Cursor::new(&mut pink_png), image::ImageFormat::Png)
            .unwrap();
        let pink_pal = extract_vibrant_palette_from_bytes(&pink_png).expect("pink palette");
        assert!(
            pink_pal[0][0] > 200 && pink_pal[0][1] > 115 && pink_pal[0][2] > 130,
            "Expected rose-pink palette, got: {:?}",
            pink_pal
        );

        // 2. Однотонная изумрудно-зеленая обложка -> ВСЕ 3 цвета строго зеленые (без случайного фиолетового/красного!)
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
            assert!(col[1] > col[0] + 40, "All 3 colors must stay green, got: {:?}", green_pal);
        }

        // 3. Черно-белая обложка -> чистое серебристое свечение
        let mut bw_img: image::RgbImage = ImageBuffer::new(32, 32);
        for (x, _, px) in bw_img.enumerate_pixels_mut() {
            let v = if x < 16 { 180u8 } else { 40u8 };
            *px = Rgb([v, v, v]);
        }
        let mut bw_png = Vec::new();
        bw_img
            .write_to(&mut std::io::Cursor::new(&mut bw_png), image::ImageFormat::Png)
            .unwrap();
        let bw_pal = extract_vibrant_palette_from_bytes(&bw_png).expect("bw palette");
        let spread = bw_pal[0][0].abs_diff(bw_pal[0][2]);
        assert!(spread < 25, "Monochrome cover should stay neutral silver, got: {:?}", bw_pal);

        // 4. Если на ПК лежат реальные скачанные обложки пользователя cov1.jpg / cov2.jpg — проверяем и выводим их палитру
        for p in [
            std::env::temp_dir().join("cov1.jpg"),
            std::env::temp_dir().join("cov2.jpg"),
        ] {
            if let Ok(bytes) = std::fs::read(&p) {
                let real_pal = extract_vibrant_palette_from_bytes(&bytes).unwrap();
                println!("Real cover {:?} -> {:?}", p.file_name().unwrap(), real_pal);
            }
        }

        assert!(crate::https_agent().is_ok());
    }
}
