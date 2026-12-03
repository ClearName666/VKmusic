use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use vkm_core::palette::RgbTriplet;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetForegroundWindow};

use crate::d2d_kit::{
    pt2, pt_in_rect, rect_f, rgba, D2dSharedFactories, EndDrawOutcome, HwndCanvas, VectorIcon,
};
use crate::get_primary_work_area;

pub const TRAY_LOGICAL_W: f32 = 284.0;
pub const TRAY_LOGICAL_H: f32 = 338.0;

#[derive(Debug, Clone)]
pub enum TrayAction {
    Prev,
    TogglePlay,
    Next,
    ToggleLike,
    SetVolume(f64),
    ToggleWindow,
    ToggleMini,
    ToggleFx,
    Quit,
}

pub struct TraySnapshot<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub cover_key: &'a str,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub is_liked: bool,
    pub volume: f64,
    pub muted: bool,
    pub window_visible: bool,
    pub is_mini_mode: bool,
    pub fx_enabled: bool,
    pub vibrancy: u8,
    pub palette: RgbTriplet,
}

pub struct TrayMenuD2d {
    pub open_flag: Arc<AtomicBool>,
    canvas: Option<HwndCanvas>,
    cursor_x: f32,
    cursor_y: f32,
    dragging_vol: bool,
    spinner_angle: f32,
    open_fade: f32,
}

impl TrayMenuD2d {
    pub fn new(open_flag: Arc<AtomicBool>) -> Self {
        Self {
            open_flag,
            canvas: None,
            cursor_x: -100.0,
            cursor_y: -100.0,
            dragging_vol: false,
            spinner_angle: 0.0,
            open_fade: 1.0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open_flag.load(Ordering::SeqCst)
    }

    pub fn open_near_cursor(&mut self, window: &Window) {
        let scale = window.scale_factor();
        let pop_w = (f64::from(TRAY_LOGICAL_W) * scale).round() as i32;
        let pop_h = (f64::from(TRAY_LOGICAL_H) * scale).round() as i32;
        let mut pt = POINT { x: 1200, y: 900 };
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let wa = get_primary_work_area();
        let x = (pt.x - pop_w / 2).clamp(wa.left + 8, (wa.right - pop_w - 8).max(wa.left + 8));
        let y = (pt.y - pop_h - 10).clamp(wa.top + 8, (wa.bottom - pop_h - 8).max(wa.top + 8));

        window.set_inner_size(LogicalSize::new(
            f64::from(TRAY_LOGICAL_W),
            f64::from(TRAY_LOGICAL_H),
        ));
        window.set_outer_position(PhysicalPosition::new(x, y));
        self.open_fade = 0.0;
        window.set_visible(true);
        unsafe {
            let _ = SetForegroundWindow(window.hwnd() as _);
        }
        self.open_flag.store(true, Ordering::SeqCst);
        window.request_redraw();
    }

    pub fn close(&mut self, window: &Window) {
        self.dragging_vol = false;
        self.open_flag.store(false, Ordering::SeqCst);
        window.set_visible(false);
        self.canvas = None;
    }

    pub fn upload_cover(&mut self, key: String, w: u32, h: u32, bgra: &[u8]) {
        if let Some(ref mut c) = self.canvas {
            c.upload_premultiplied_bgra_bitmap(key, w, h, bgra);
        }
    }

    pub fn on_resize(&mut self, window: &Window) {
        if let Some(ref c) = self.canvas {
            let sz = window.inner_size();
            c.resize(sz.width, sz.height, window.scale_factor());
        }
    }

    pub fn on_cursor_moved(&mut self, window: &Window, phys_x: f64, phys_y: f64) -> Option<TrayAction> {
        let scale = window.scale_factor() as f32;
        self.cursor_x = (phys_x as f32) / scale;
        self.cursor_y = (phys_y as f32) / scale;
        window.request_redraw();

        if self.dragging_vol {
            let vol = Self::vol_from_x(self.cursor_x);
            return Some(TrayAction::SetVolume(vol));
        }
        None
    }

    pub fn on_mouse_input(&mut self, window: &Window, pressed: bool) -> Option<TrayAction> {
        window.request_redraw();
        if !pressed {
            self.dragging_vol = false;
            return None;
        }

        let x = self.cursor_x;
        let y = self.cursor_y;

        let vol_hit = rect_f(38.0, 134.0, 186.0, 26.0);
        if pt_in_rect(&vol_hit, x, y) {
            self.dragging_vol = true;
            return Some(TrayAction::SetVolume(Self::vol_from_x(x)));
        }

        let cx = TRAY_LOGICAL_W * 0.5;
        if pt_in_rect(&rect_f(cx - 86.0, 82.0, 34.0, 34.0), x, y) {
            return Some(TrayAction::Prev);
        }
        if pt_in_rect(&rect_f(cx - 42.0, 79.0, 40.0, 40.0), x, y) {
            return Some(TrayAction::TogglePlay);
        }
        if pt_in_rect(&rect_f(cx + 8.0, 82.0, 34.0, 34.0), x, y) {
            return Some(TrayAction::Next);
        }
        if pt_in_rect(&rect_f(cx + 52.0, 82.0, 34.0, 34.0), x, y) {
            return Some(TrayAction::ToggleLike);
        }

        if pt_in_rect(&rect_f(13.0, 174.0, TRAY_LOGICAL_W - 26.0, 34.0), x, y) {
            return Some(TrayAction::ToggleWindow);
        }
        if pt_in_rect(&rect_f(13.0, 210.0, TRAY_LOGICAL_W - 26.0, 34.0), x, y) {
            return Some(TrayAction::ToggleMini);
        }
        if pt_in_rect(&rect_f(13.0, 246.0, TRAY_LOGICAL_W - 26.0, 34.0), x, y) {
            return Some(TrayAction::ToggleFx);
        }
        if pt_in_rect(&rect_f(13.0, 290.0, TRAY_LOGICAL_W - 26.0, 34.0), x, y) {
            return Some(TrayAction::Quit);
        }
        None
    }

    fn vol_from_x(x: f32) -> f64 {
        let ratio = ((x - 42.0) / 176.0).clamp(0.0, 1.0);
        f64::from(ratio)
    }

    pub fn attach_custom_canvas(&mut self, canvas: HwndCanvas) {
        self.canvas = Some(canvas);
        self.open_fade = 1.0;
    }

    pub fn upload_cover_ready(&mut self, key: String, w: u32, h: u32, bgra: &[u8]) {
        if let Some(ref mut c) = self.canvas {
            c.upload_premultiplied_bgra_bitmap_ready(key, w, h, bgra);
        }
    }

    pub fn render(
        &mut self,
        factories: &D2dSharedFactories,
        window: &Window,
        snap: &TraySnapshot<'_>,
        cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
    ) -> bool {
        if !self.is_open() {
            return false;
        }
        if self.canvas.is_none() {
            let sz = window.inner_size();
            if let Ok(c) = HwndCanvas::new(
                factories,
                window.hwnd() as isize,
                sz.width,
                sz.height,
                window.scale_factor(),
            ) {
                self.canvas = Some(c);
            }
        }
        self.render_offscreen(factories, snap, cover_req_tx)
    }

    pub fn render_offscreen(
        &mut self,
        factories: &D2dSharedFactories,
        snap: &TraySnapshot<'_>,
        cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
    ) -> bool {
        let Some(ref mut c) = self.canvas else {
            return false;
        };

        self.spinner_angle = (self.spinner_angle + 0.14).rem_euclid(std::f32::consts::TAU);
        if self.open_fade < 1.0 {
            self.open_fade = (self.open_fade + 0.12).min(1.0);
        }

        c.begin_draw();
        c.clear(rgba(8, 8, 13, 1.0));

        let full = rect_f(0.5, 0.5, TRAY_LOGICAL_W - 1.0, TRAY_LOGICAL_H - 1.0);
        c.draw_glass_panel(
            full,
            12.0,
            rgba(16, 16, 25, 0.96),
            0.055,
            rgba(255, 255, 255, 0.18),
        );

        if self.open_fade < 0.999 {
            c.push_opacity_layer(0, full, self.open_fade);
        }

        if snap.fx_enabled {
            let vib = (f32::from(snap.vibrancy.clamp(10, 100)) / 100.0) * 0.34;
            c.draw_cached_aura_blob(
                snap.palette,
                0,
                full,
                TRAY_LOGICAL_W * 0.22,
                TRAY_LOGICAL_H * 0.16,
                165.0,
                130.0,
                vib,
            );
            c.draw_cached_aura_blob(
                snap.palette,
                1,
                full,
                TRAY_LOGICAL_W * 0.82,
                TRAY_LOGICAL_H * 0.28,
                150.0,
                120.0,
                vib * 0.9,
            );
        }

        // Стеклянная карточка текущего трека
        let tr_card = rect_f(13.0, 13.0, TRAY_LOGICAL_W - 26.0, 58.0);
        c.draw_glass_panel(
            tr_card,
            12.0,
            rgba(255, 255, 255, 0.065),
            0.045,
            rgba(255, 255, 255, 0.15),
        );

        let cov_rect = rect_f(23.0, 21.0, 42.0, 42.0);
        c.fill_round(cov_rect, 8.0, rgba(22, 22, 31, 1.0));
        if !snap.cover_key.is_empty() {
            let bmp_key = format!("64:{}", snap.cover_key);
            if let Some((bmp, fade)) = c.get_bitmap_with_fade(&bmp_key) {
                if fade < 0.99 {
                    c.draw_brand_squircle(cov_rect, 8.0, None);
                }
                c.draw_bitmap(&bmp, cov_rect, fade);
            } else {
                if c.mark_url_pending(bmp_key) {
                    let _ = cover_req_tx.send((snap.cover_key.to_string(), 64));
                }
                c.draw_brand_squircle(cov_rect, 8.0, None);
            }
        } else {
            c.draw_brand_squircle(cov_rect, 8.0, None);
        }

        let title_txt = if snap.title.is_empty() {
            "VK Музыка"
        } else {
            snap.title
        };
        let sub_txt = if snap.is_buffering && snap.artist.is_empty() {
            "Загрузка аудиопотока..."
        } else if snap.artist.is_empty() {
            "Готов к воспроизведению"
        } else {
            snap.artist
        };
        c.draw_text(
            title_txt,
            &factories.fmt_track_title,
            rect_f(75.0, 23.0, TRAY_LOGICAL_W - 94.0, 20.0),
            rgba(255, 255, 255, 1.0),
            -1,
        );
        c.draw_text(
            sub_txt,
            &factories.fmt_small,
            rect_f(75.0, 42.0, TRAY_LOGICAL_W - 94.0, 18.0),
            rgba(154, 154, 170, 1.0),
            -1,
        );

        let cx = TRAY_LOGICAL_W * 0.5;
        let prev_r = rect_f(cx - 86.0, 82.0, 34.0, 34.0);
        let next_r = rect_f(cx + 8.0, 82.0, 34.0, 34.0);
        let like_r = rect_f(cx + 52.0, 82.0, 34.0, 34.0);

        for r in [prev_r, next_r, like_r] {
            let hov = pt_in_rect(&r, self.cursor_x, self.cursor_y);
            c.draw_glass_panel(
                r,
                10.0,
                rgba(255, 255, 255, if hov { 0.16 } else { 0.075 }),
                if hov { 0.05 } else { 0.02 },
                rgba(255, 255, 255, 0.13),
            );
        }

        c.draw_skip_icon(factories, cx - 69.0, 99.0, false, rgba(235, 235, 244, 1.0));
        c.draw_skip_icon(factories, cx + 25.0, 99.0, true, rgba(235, 235, 244, 1.0));
        c.draw_heart_icon(
            factories,
            cx + 69.0,
            99.0,
            0.85,
            snap.is_liked,
            if snap.is_liked {
                rgba(244, 63, 94, 1.0)
            } else {
                rgba(212, 212, 224, 1.0)
            },
        );

        c.fill_circle(cx - 22.0, 99.0, 20.0, rgba(255, 255, 255, 1.0));
        if snap.is_playing {
            c.draw_pause_bars(cx - 22.0, 99.0, 12.0, rgba(0, 0, 0, 1.0));
        } else {
            c.draw_play_triangle(factories, cx - 22.0, 99.0, 9.0, rgba(0, 0, 0, 1.0));
        }
        if snap.is_buffering {
            c.draw_spinner_arc(
                factories,
                cx - 22.0,
                99.0,
                23.5,
                self.spinner_angle,
                2.2,
                rgba(168, 85, 247, 1.0),
            );
        }

        let vol_box = rect_f(13.0, 132.0, TRAY_LOGICAL_W - 26.0, 28.0);
        c.fill_round(vol_box, 8.0, rgba(255, 255, 255, 0.04));
        let eff_vol = if snap.muted { 0.0 } else { snap.volume.clamp(0.0, 1.0) };
        let vol_ico = if eff_vol < 0.01 {
            VectorIcon::VolumeMute
        } else if eff_vol < 0.50 {
            VectorIcon::VolumeLow
        } else {
            VectorIcon::VolumeHigh
        };
        c.draw_vector_icon(
            factories,
            vol_ico,
            28.0,
            146.0,
            0.90,
            rgba(176, 176, 192, 1.0),
        );
        let rail = rect_f(42.0, 144.0, 176.0, 4.0);
        c.fill_round(rail, 2.0, rgba(255, 255, 255, 0.18));
        let fill_w = (eff_vol as f32) * 176.0;
        if fill_w > 1.0 {
            c.fill_round(rect_f(42.0, 144.0, fill_w, 4.0), 2.0, rgba(255, 255, 255, 0.95));
        }
        c.fill_circle(42.0 + fill_w, 146.0, 5.8, rgba(255, 255, 255, 1.0));
        let pct_str = format!("{}%", (eff_vol * 100.0).round() as u32);
        c.draw_text(
            &pct_str,
            &factories.fmt_small,
            rect_f(222.0, 132.0, 42.0, 28.0),
            rgba(156, 156, 172, 1.0),
            1,
        );

        c.draw_line(
            pt2(15.0, 167.0),
            pt2(TRAY_LOGICAL_W - 15.0, 167.0),
            1.0,
            rgba(255, 255, 255, 0.08),
        );

        let rows: [(VectorIcon, &str, Option<&str>, f32, bool); 4] = [
            (
                VectorIcon::WinMaximize,
                if snap.window_visible {
                    "Свернуть окно в трей"
                } else {
                    "Открыть окно плеера"
                },
                None,
                174.0,
                false,
            ),
            (
                VectorIcon::MiniPip,
                "Мини-плеер поверх окон",
                Some(if snap.is_mini_mode { "Вкл" } else { "Выкл" }),
                210.0,
                false,
            ),
            (
                VectorIcon::NavSparkle,
                "Анимации и градиенты",
                Some(if snap.fx_enabled { "Вкл" } else { "Выкл" }),
                246.0,
                false,
            ),
            (VectorIcon::WinClose, "Выйти из VK Музыки", None, 290.0, true),
        ];

        c.draw_line(
            pt2(15.0, 284.0),
            pt2(TRAY_LOGICAL_W - 15.0, 284.0),
            1.0,
            rgba(255, 255, 255, 0.08),
        );

        for (ico, label, pill, ry, is_quit) in rows {
            let rr = rect_f(13.0, ry, TRAY_LOGICAL_W - 26.0, 32.0);
            let hov = pt_in_rect(&rr, self.cursor_x, self.cursor_y);
            if hov {
                c.fill_round(
                    rr,
                    8.0,
                    if is_quit {
                        rgba(225, 29, 72, 0.22)
                    } else {
                        rgba(255, 255, 255, 0.09)
                    },
                );
            }
            let text_col = if is_quit {
                if hov {
                    rgba(255, 255, 255, 1.0)
                } else {
                    rgba(253, 164, 175, 1.0)
                }
            } else if hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(214, 214, 226, 1.0)
            };
            c.draw_vector_icon(factories, ico, 29.0, ry + 16.0, 0.88, text_col);
            c.draw_text(
                label,
                &factories.fmt_nav,
                rect_f(44.0, ry, TRAY_LOGICAL_W - 112.0, 32.0),
                text_col,
                -1,
            );
            if let Some(p_txt) = pill {
                let pr = rect_f(TRAY_LOGICAL_W - 62.0, ry + 7.0, 42.0, 18.0);
                c.fill_round(pr, 9.0, rgba(255, 255, 255, 0.13));
                c.draw_text(p_txt, &factories.fmt_tiny_bold, pr, rgba(230, 230, 240, 1.0), 0);
            }
        }

        if self.open_fade < 0.999 {
            c.pop_layer();
        }

        let fading_bmp = c.has_fading_bitmaps();
        if matches!(c.end_draw(), EndDrawOutcome::RecreateTarget) {
            self.canvas = None;
            return true;
        }
        snap.is_buffering || self.open_fade < 0.999 || fading_bmp
    }
}
