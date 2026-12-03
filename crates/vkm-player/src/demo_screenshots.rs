use std::fs;
use std::path::Path;
use std::sync::{mpsc, atomic::AtomicBool, Arc};

use image::{ImageBuffer, Rgba, RgbaImage};
use vkm_core::palette::RgbTriplet;
use vkm_core::state::FxSettings;
use vkm_core::vk_api::{SectionKind, SectionPageCursor, VkPlaylist, VkSectionView, VkTrack};

use crate::d2d_kit::{decode_rounded_cover_bgra, wic_bitmap_to_rgba_image, D2dSharedFactories, HwndCanvas};
use crate::tray_menu::{TrayMenuD2d, TraySnapshot, TRAY_LOGICAL_H, TRAY_LOGICAL_W};
use crate::ui_d2d::{PlayerViewModel, UiD2dState};

const DEMO_PALETTES: [RgbTriplet; 6] = [
    [[148, 56, 255], [0, 178, 255], [255, 52, 146]],
    [[255, 62, 130], [124, 58, 237], [56, 189, 248]],
    [[16, 185, 129], [6, 182, 212], [99, 102, 241]],
    [[245, 158, 11], [239, 68, 68], [168, 85, 247]],
    [[59, 130, 246], [147, 51, 234], [236, 72, 153]],
    [[236, 72, 153], [139, 92, 246], [20, 184, 166]],
];

/// Генерирует насыщенную процедурную обложку в памяти (PNG-байты) без обращения к сети и без пользовательских данных.
fn generate_demo_cover_png(seed: usize) -> Vec<u8> {
    let pal = DEMO_PALETTES[seed % DEMO_PALETTES.len()];
    let sz = 160u32;
    let mut img: RgbaImage = ImageBuffer::new(sz, sz);
    let phase = (seed as f32) * 1.17;

    for y in 0..sz {
        let ny = (y as f32) / (sz as f32);
        for x in 0..sz {
            let nx = (x as f32) / (sz as f32);
            let diag = (nx * 0.65 + ny * 0.55).clamp(0.0, 1.0);

            let dx = nx - (0.52 + 0.14 * phase.cos());
            let dy = ny - (0.46 + 0.14 * phase.sin());
            let radial = (1.0 - (dx.hypot(dy) * 1.85)).clamp(0.0, 1.0);
            let ring = ((dx.hypot(dy) * 26.0 - phase).sin() * 0.5 + 0.5).powi(3) * 0.28;

            let c0 = (1.0 - diag) * 0.85;
            let c1 = diag * 0.90;
            let c2 = radial * 0.85;

            let r = (f32::from(pal[0][0]) * c0
                + f32::from(pal[1][0]) * c1
                + f32::from(pal[2][0]) * c2
                + 255.0 * ring)
                .clamp(12.0, 255.0) as u8;
            let g = (f32::from(pal[0][1]) * c0
                + f32::from(pal[1][1]) * c1
                + f32::from(pal[2][1]) * c2
                + 240.0 * ring)
                .clamp(10.0, 255.0) as u8;
            let b = (f32::from(pal[0][2]) * c0
                + f32::from(pal[1][2]) * c1
                + f32::from(pal[2][2]) * c2
                + 255.0 * ring)
                .clamp(18.0, 255.0) as u8;

            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    let mut png_bytes = Vec::with_capacity(24 * 1024);
    let _ = image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png);
    png_bytes
}

fn upload_demo_covers_to_ui(ui: &mut UiD2dState, count: usize) {
    for idx in 0..count {
        let url = format!("demo://cover/{idx}");
        let png = generate_demo_cover_png(idx);
        if let Some((w, h, bgra)) = decode_rounded_cover_bgra(&png, 64, 12.0) {
            ui.upload_cover_ready(format!("64:{url}"), w, h, &bgra);
        }
        if let Some((w, h, bgra)) = decode_rounded_cover_bgra(&png, 144, 18.0) {
            ui.upload_cover_ready(format!("144:{url}"), w, h, &bgra);
        }
    }
}

fn build_clean_demo_section() -> Arc<VkSectionView> {
    let playlist_defs = [
        ("Ночной Неон", "2026 • 42 трека"),
        ("Liquid Glass Mix", "Подборка • 36 треков"),
        ("Cyberpunk Synth", "2026 • 58 треков"),
        ("Атмосфера Фокуса", "Инструментал • 30 треков"),
        ("Русская Волна", "Новинки • 45 треков"),
        ("Deep Phonk Drive", "2026 • 64 трека"),
    ];
    let playlists: Vec<VkPlaylist> = playlist_defs
        .iter()
        .enumerate()
        .map(|(i, (title, sub))| VkPlaylist {
            id: (i + 1) as i64,
            owner_id: -1000,
            access_key: String::new(),
            title: (*title).to_string(),
            subtitle: (*sub).to_string(),
            cover_url: format!("demo://cover/{}", i + 1),
            count: 42,
        })
        .collect();

    let track_defs = [
        ("Сияние Ориона (Night Mix)", "Aurora Synth & K.L.V", 214, true),
        ("Crystal Horizon", "Neon Pulse", 189, true),
        ("Невесомость в стекле", "Эхо Мегаполиса", 203, false),
        ("Midnight Overdrive", "Vortex 84", 167, true),
        ("Тёплый дождь на Тверской", "Северный Ветер", 228, false),
        ("Starlight Drift (Slowed)", "Lumina & Riser", 195, true),
        ("Глубина океана", "Полярная Звезда", 241, false),
        ("Velvet Reflections", "Subzero Ensemble", 178, true),
        ("Импульс света", "Кварц", 192, false),
        ("Hyperion Echoes", "Astral Projection", 216, true),
        ("Город засыпает", "Ночной Экспресс", 205, false),
        ("Solaris Wave", "Chroma Key", 184, true),
        ("Стеклянный Рассвет", "Вектор Света", 198, false),
        ("Neon Mirage", "Kaito & Pulse", 174, true),
    ];

    let tracks: Vec<VkTrack> = track_defs
        .iter()
        .enumerate()
        .map(|(i, (title, artist, dur, liked))| VkTrack {
            id: (100 + i) as i64,
            owner_id: 2000,
            access_key: String::new(),
            title: (*title).to_string(),
            artist: (*artist).to_string(),
            duration: *dur,
            cover_url: format!("demo://cover/{}", (i % 8) + 1),
            stream_url: "demo://audio".to_string(),
            is_hls: false,
            is_liked: *liked,
            is_explicit: false,
            is_live_radio: false,
        })
        .collect();

    Arc::new(VkSectionView {
        section_key: "v4:general".to_string(),
        title: "Главная".to_string(),
        has_vk_mix_hero: true,
        playlists,
        tracks,
        cursor: SectionPageCursor {
            section_id: "demo".to_string(),
            next_from: Some("demo_next".to_string()),
            next_offset: 12,
            total_count: Some(120),
            can_load_more: true,
            mix_fallback_pages: 0,
        },
    })
}

fn composite_card_with_shadow(dst: &mut RgbaImage, card: &RgbaImage, ox: i32, oy: i32, radius: f32) {
    let cw = card.width() as i32;
    let ch = card.height() as i32;
    let dw = dst.width() as i32;
    let dh = dst.height() as i32;

    // Мягкая тень под карточкой
    let pad = 26i32;
    for sy in (oy - pad)..(oy + ch + pad + 10) {
        if sy < 0 || sy >= dh {
            continue;
        }
        for sx in (ox - pad)..(ox + cw + pad) {
            if sx < 0 || sx >= dw {
                continue;
            }
            let lx = (sx - ox) as f32;
            let ly = (sy - (oy + 8)) as f32;
            let qx = (lx - (cw as f32) * 0.5).abs() - ((cw as f32) * 0.5 - radius);
            let qy = (ly - (ch as f32) * 0.5).abs() - ((ch as f32) * 0.5 - radius);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - radius;
            if dist > 0.0 && dist < 24.0 {
                let sh_a = ((1.0 - dist / 24.0).powi(2)) * 0.56;
                let bg = dst.get_pixel_mut(sx as u32, sy as u32);
                bg[0] = ((f32::from(bg[0]) * (1.0 - sh_a)).round()) as u8;
                bg[1] = ((f32::from(bg[1]) * (1.0 - sh_a)).round()) as u8;
                bg[2] = ((f32::from(bg[2]) * (1.0 - sh_a)).round()) as u8;
            }
        }
    }

    // Скруглённое наложение самой карточки
    for cy in 0..ch {
        let dy = oy + cy;
        if dy < 0 || dy >= dh {
            continue;
        }
        for cx in 0..cw {
            let dx = ox + cx;
            if dx < 0 || dx >= dw {
                continue;
            }
            let xf = (cx as f32) + 0.5;
            let yf = (cy as f32) + 0.5;
            let qx = (xf - (cw as f32) * 0.5).abs() - ((cw as f32) * 0.5 - radius);
            let qy = (yf - (ch as f32) * 0.5).abs() - ((ch as f32) * 0.5 - radius);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - radius;
            let edge_a = (0.5 - dist).clamp(0.0, 1.0);
            if edge_a <= 0.001 {
                continue;
            }
            let src = card.get_pixel(cx as u32, cy as u32);
            let dst_px = dst.get_pixel_mut(dx as u32, dy as u32);
            dst_px[0] = (f32::from(src[0]) * edge_a + f32::from(dst_px[0]) * (1.0 - edge_a)).round() as u8;
            dst_px[1] = (f32::from(src[1]) * edge_a + f32::from(dst_px[1]) * (1.0 - edge_a)).round() as u8;
            dst_px[2] = (f32::from(src[2]) * edge_a + f32::from(dst_px[2]) * (1.0 - edge_a)).round() as u8;
            dst_px[3] = 255;
        }
    }
}

pub fn export_clean_demo_screenshots(
    factories: &D2dSharedFactories,
    out_dir: &Path,
) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("create_dir_all {}: {e}", out_dir.display()))?;
    let (dummy_tx, _dummy_rx) = mpsc::channel::<(String, u32)>();

    let pal = DEMO_PALETTES[0];
    let sec = build_clean_demo_section();
    let cur_track = sec.tracks[0].clone();
    let fx = FxSettings {
        waves: true,
        aura: true,
        vibrancy: 82,
    };

    // ================= 1. HERO PLAYER (`1280 x 820`) =================
    {
        let w = 1280u32;
        let h = 820u32;
        let (canvas, wic_bmp) = HwndCanvas::new_wic_offscreen(factories, w, h)?;
        let mut ui = UiD2dState::new(pal);
        ui.attach_custom_canvas(canvas);
        upload_demo_covers_to_ui(&mut ui, 10);

        // На высоте 820px при scroll_y = 0 видны и полный живой баннер «VK Микс в эфире», и плейлисты, и треки, плавно уходящие под матовое размытие нижнего дока!
        ui.scroll_y = 0.0;
        ui.target_scroll_y = 0.0;
        ui.max_scroll_y = 520.0;
        ui.wave_phase = 1.18;
        ui.aura_phase = 0.85;

        let kind = SectionKind::General;
        let vm = PlayerViewModel {
            active_kind: &kind,
            can_go_back: true,
            can_go_forward: true,
            section: Some(&sec),
            is_loading_section: false,
            is_loading_more: false,
            can_load_more: true,
            section_error: None,
            has_session: true,
            is_online: true,
            reconnected_flash: false,
            current_track: Some(&cur_track),
            is_vk_mix_active: true,
            is_playing: true,
            is_buffering: false,
            pos_secs: 76.0,
            dur_secs: 214.0,
            volume: 0.82,
            muted: false,
            playback_rate: 1.0,
            shuffle: true,
            repeat: false,
            sleep_minutes_left: Some(30),
            fx: fx.clone(),
            cache_size_label: "42.8 МБ",
            update_state: None,
            is_mini_mode: false,
            is_maximized: false,
            is_fullscreen: false,
            is_win10: false,
        };

        // Несколько прогревочных кадров (с полным dt=16.6мс) для проявления карточек и обложек
        for _ in 0..24 {
            ui.settle_demo_animations(&cur_track.cover_url);
            let _ = ui.render_for_size(factories, w as f32, h as f32, &vm, &dummy_tx);
        }

        let hero_img = wic_bitmap_to_rgba_image(&wic_bmp, w, h)?;
        let hero_path = out_dir.join("hero-player.png");
        hero_img
            .save(&hero_path)
            .map_err(|e| format!("save {}: {e}", hero_path.display()))?;
    }

    // ================= 2. MINI-PLAYER + TRAY + SETTINGS COMPOSITE (`1280 x 720`) =================
    {
        let comp_w = 1280u32;
        let comp_h = 720u32;

        // 2a. Фон студийного градиента
        let mut comp: RgbaImage = ImageBuffer::new(comp_w, comp_h);
        for y in 0..comp_h {
            let ny = (y as f32) / (comp_h as f32);
            for x in 0..comp_w {
                let nx = (x as f32) / (comp_w as f32);
                let g1 = (1.0 - (nx - 0.24).hypot(ny - 0.30) * 1.55).clamp(0.0, 1.0);
                let g2 = (1.0 - (nx - 0.78).hypot(ny - 0.66) * 1.45).clamp(0.0, 1.0);
                let r = (7.0 + g1 * 48.0 + g2 * 36.0).clamp(0.0, 255.0) as u8;
                let g = (8.0 + g1 * 20.0 + g2 * 44.0).clamp(0.0, 255.0) as u8;
                let b = (15.0 + g1 * 88.0 + g2 * 76.0).clamp(0.0, 255.0) as u8;
                comp.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }

        // 2b. Рендер Мини-плеера (`404 x 156`)
        let mini_w = 404u32;
        let mini_h = 156u32;
        let (mini_canvas, mini_wic) = HwndCanvas::new_wic_offscreen(factories, mini_w, mini_h)?;
        let mut mini_ui = UiD2dState::new(pal);
        mini_ui.attach_custom_canvas(mini_canvas);
        upload_demo_covers_to_ui(&mut mini_ui, 4);
        mini_ui.wave_phase = 1.45;
        let kind = SectionKind::General;
        let mini_vm = PlayerViewModel {
            active_kind: &kind,
            can_go_back: false,
            can_go_forward: false,
            section: Some(&sec),
            is_loading_section: false,
            is_loading_more: false,
            can_load_more: false,
            section_error: None,
            has_session: true,
            is_online: true,
            reconnected_flash: false,
            current_track: Some(&cur_track),
            is_vk_mix_active: true,
            is_playing: true,
            is_buffering: false,
            pos_secs: 76.0,
            dur_secs: 214.0,
            volume: 0.82,
            muted: false,
            playback_rate: 1.0,
            shuffle: true,
            repeat: false,
            sleep_minutes_left: None,
            fx: fx.clone(),
            cache_size_label: "42.8 МБ",
            update_state: None,
            is_mini_mode: true,
            is_maximized: false,
            is_fullscreen: false,
            is_win10: false,
        };
        for _ in 0..8 {
            mini_ui.settle_demo_animations(&cur_track.cover_url);
            let _ = mini_ui.render_for_size(factories, mini_w as f32, mini_h as f32, &mini_vm, &dummy_tx);
        }
        let mini_img = wic_bitmap_to_rgba_image(&mini_wic, mini_w, mini_h)?;

        // 2c. Рендер стеклянного листа настроек (`960 x 520` на чистой ауре без фонового текста)
        let set_w = 960u32;
        let set_h = 520u32;
        let (set_canvas, set_wic) = HwndCanvas::new_wic_offscreen(factories, set_w, set_h)?;
        let mut set_ui = UiD2dState::new(pal);
        set_ui.attach_custom_canvas(set_canvas);
        set_ui.settings_open = true;
        let set_vm = PlayerViewModel {
            section: None,
            is_mini_mode: false,
            ..mini_vm
        };
        for _ in 0..6 {
            set_ui.settle_demo_animations(&cur_track.cover_url);
            let _ = set_ui.render_for_size(factories, set_w as f32, set_h as f32, &set_vm, &dummy_tx);
        }
        let set_full_img = wic_bitmap_to_rgba_image(&set_wic, set_w, set_h)?;
        let set_crop = image::imageops::crop_imm(&set_full_img, set_w - 342, 54, 328, 336).to_image();

        // 2d. Рендер нативного меню в трее (`284 x 338`)
        let tw = TRAY_LOGICAL_W as u32;
        let th = TRAY_LOGICAL_H as u32;
        let (tray_canvas, tray_wic) = HwndCanvas::new_wic_offscreen(factories, tw, th)?;
        let open_flag = Arc::new(AtomicBool::new(true));
        let mut tray = TrayMenuD2d::new(open_flag);
        tray.attach_custom_canvas(tray_canvas);
        let cov1 = generate_demo_cover_png(1);
        if let Some((w64, h64, bgra64)) = decode_rounded_cover_bgra(&cov1, 64, 12.0) {
            tray.upload_cover_ready("64:demo://cover/1".to_string(), w64, h64, &bgra64);
        }
        let snap = TraySnapshot {
            title: &cur_track.title,
            artist: &cur_track.artist,
            cover_key: &cur_track.cover_url,
            is_playing: true,
            is_buffering: false,
            is_liked: true,
            volume: 0.82,
            muted: false,
            window_visible: true,
            is_mini_mode: false,
            fx_enabled: true,
            vibrancy: 82,
            palette: pal,
        };
        let _ = tray.render_offscreen(factories, &snap, &dummy_tx);
        let tray_img = wic_bitmap_to_rgba_image(&tray_wic, tw, th)?;

        composite_card_with_shadow(&mut comp, &mini_img, 86, 78, 14.0);
        composite_card_with_shadow(&mut comp, &set_crop, 124, 292, 18.0);
        composite_card_with_shadow(&mut comp, &tray_img, 856, 191, 14.0);

        let mini_path = out_dir.join("mini-and-tray.png");
        comp.save(&mini_path)
            .map_err(|e| format!("save {}: {e}", mini_path.display()))?;
    }

    Ok(())
}
