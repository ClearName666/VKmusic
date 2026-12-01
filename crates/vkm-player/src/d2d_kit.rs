use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;

use image::imageops::FilterType;
use windows::core::HSTRING;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1PathGeometry,
    ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_WINDOW_STATE_OCCLUDED,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
};

pub const D2DERR_RECREATE_TARGET_HR: i32 = -2003238900; // 0x8899000C
const MAX_BITMAP_LRU: usize = 48;

#[inline]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (r as f32) / 255.0,
        g: (g as f32) / 255.0,
        b: (b as f32) / 255.0,
        a,
    }
}

#[inline]
pub const fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

#[inline]
pub fn pt_in_rect(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[inline]
pub const fn pt2(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

pub struct D2dSharedFactories {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub fmt_brand: IDWriteTextFormat,
    pub fmt_beta: IDWriteTextFormat,
    pub fmt_nav: IDWriteTextFormat,
    pub fmt_nav_bold: IDWriteTextFormat,
    pub fmt_sec_cap: IDWriteTextFormat,
    pub fmt_h1: IDWriteTextFormat,
    pub fmt_h2: IDWriteTextFormat,
    pub fmt_track_title: IDWriteTextFormat,
    pub fmt_track_sub: IDWriteTextFormat,
    pub fmt_small: IDWriteTextFormat,
    pub fmt_small_bold: IDWriteTextFormat,
    pub fmt_tiny_bold: IDWriteTextFormat,
    pub fmt_wrap_sub: IDWriteTextFormat,
}

impl D2dSharedFactories {
    pub fn new() -> Result<Self, String> {
        let d2d: ID2D1Factory = unsafe {
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory: {e}"))?
        };
        let dwrite: IDWriteFactory = unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?
        };

        let make_fmt = |size: f32, weight, wrap: bool| -> Result<IDWriteTextFormat, String> {
            unsafe {
                let fmt = dwrite
                    .CreateTextFormat(
                        &HSTRING::from("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        &HSTRING::from("ru-RU"),
                    )
                    .map_err(|e| format!("CreateTextFormat({size}): {e}"))?;
                let _ = fmt.SetWordWrapping(if wrap {
                    DWRITE_WORD_WRAPPING_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                });
                let _ = fmt.SetParagraphAlignment(if wrap {
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR
                } else {
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER
                });
                if !wrap {
                    if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
                        let trim = DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        };
                        let _ = fmt.SetTrimming(&trim, &ellipsis);
                    }
                }
                Ok(fmt)
            }
        };

        Ok(Self {
            fmt_brand: make_fmt(14.0, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_beta: make_fmt(9.5, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_nav: make_fmt(13.2, DWRITE_FONT_WEIGHT_MEDIUM, false)?,
            fmt_nav_bold: make_fmt(13.2, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            fmt_sec_cap: make_fmt(10.5, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_h1: make_fmt(17.0, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_h2: make_fmt(15.0, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_track_title: make_fmt(13.2, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            fmt_track_sub: make_fmt(12.0, DWRITE_FONT_WEIGHT_REGULAR, false)?,
            fmt_small: make_fmt(11.5, DWRITE_FONT_WEIGHT_REGULAR, false)?,
            fmt_small_bold: make_fmt(11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            fmt_tiny_bold: make_fmt(10.0, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_wrap_sub: make_fmt(12.0, DWRITE_FONT_WEIGHT_REGULAR, true)?,
            d2d,
            dwrite,
        })
    }

    /// Точно измеряет ширину строки в логических пикселях (в том числе для каретки поиска с кириллицей и эмодзи).
    pub fn measure_text_width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            if let Ok(layout) = self.dwrite.CreateTextLayout(&utf16, fmt, 4096.0, 64.0) {
                let mut metrics = std::mem::zeroed();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
        (text.chars().count() as f32) * 7.2
    }
}

pub enum EndDrawOutcome {
    Ok,
    RecreateTarget,
}

pub struct HwndCanvas {
    pub rt: ID2D1HwndRenderTarget,
    pub brush: ID2D1SolidColorBrush,
    pub round_stroke: windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle,
    bitmaps: VecDeque<(String, ID2D1Bitmap)>,
    pending_urls: RefCell<HashSet<String>>,
}

impl HwndCanvas {
    pub fn new(
        factories: &D2dSharedFactories,
        raw_hwnd: isize,
        phys_w: u32,
        phys_h: u32,
        scale_factor: f64,
    ) -> Result<Self, String> {
        let dpi = (96.0 * scale_factor) as f32;
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_UNKNOWN,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi,
            dpiY: dpi,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: HWND(raw_hwnd as *mut c_void),
            pixelSize: D2D_SIZE_U {
                width: phys_w.max(1),
                height: phys_h.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE, // Аппаратный VSync монитора 60-144 Гц!
        };

        let rt = unsafe {
            factories
                .d2d
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .map_err(|e| format!("CreateHwndRenderTarget: {e}"))?
        };
        unsafe {
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let brush = unsafe {
            rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))?
        };

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 2.0,
            ..Default::default()
        };
        let round_stroke = unsafe {
            factories
                .d2d
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("CreateStrokeStyle: {e}"))?
        };

        Ok(Self {
            rt,
            brush,
            round_stroke,
            bitmaps: VecDeque::with_capacity(MAX_BITMAP_LRU),
            pending_urls: RefCell::new(HashSet::new()),
        })
    }

    pub fn mark_url_pending(&self, key: String) -> bool {
        self.pending_urls.borrow_mut().insert(key)
    }

    pub fn is_occluded(&self) -> bool {
        unsafe { (self.rt.CheckWindowState().0 & D2D1_WINDOW_STATE_OCCLUDED.0) != 0 }
    }

    pub fn resize(&self, phys_w: u32, phys_h: u32, scale_factor: f64) {
        let dpi = (96.0 * scale_factor) as f32;
        unsafe {
            self.rt.SetDpi(dpi, dpi);
            let _ = self.rt.Resize(&D2D_SIZE_U {
                width: phys_w.max(1),
                height: phys_h.max(1),
            });
        }
    }

    pub fn begin_draw(&self) {
        unsafe {
            self.rt.BeginDraw();
        }
    }

    pub fn end_draw(&self) -> EndDrawOutcome {
        let res = unsafe { self.rt.EndDraw(None, None) };
        match res {
            Ok(()) => EndDrawOutcome::Ok,
            Err(e) if e.code().0 == D2DERR_RECREATE_TARGET_HR => EndDrawOutcome::RecreateTarget,
            Err(_) => EndDrawOutcome::RecreateTarget,
        }
    }

    pub fn clear(&self, c: D2D1_COLOR_F) {
        unsafe {
            self.rt.Clear(Some(&c));
        }
    }

    pub fn get_bitmap(&self, key: &str) -> Option<ID2D1Bitmap> {
        self.bitmaps
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, bmp)| bmp.clone())
    }

    pub fn upload_premultiplied_bgra_bitmap(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) {
        self.pending_urls.borrow_mut().remove(&key);
        if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
            return;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bmp_res = unsafe {
            self.rt.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(bgra.as_ptr() as *const c_void),
                width * 4,
                &props,
            )
        };
        if let Ok(bmp) = bmp_res {
            self.bitmaps.retain(|(k, _)| k != &key);
            if self.bitmaps.len() >= MAX_BITMAP_LRU {
                self.bitmaps.pop_front();
            }
            self.bitmaps.push_back((key, bmp));
        }
    }

    #[inline]
    pub fn set_color(&self, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
        }
    }

    pub fn fill_rect(&self, r: D2D_RECT_F, c: D2D1_COLOR_F) {
        self.set_color(c);
        unsafe {
            self.rt.FillRectangle(&r, &self.brush);
        }
    }

    pub fn fill_round(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        self.set_color(c);
        let rr = D2D1_ROUNDED_RECT {
            rect: r,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.rt.FillRoundedRectangle(&rr, &self.brush);
        }
    }

    pub fn stroke_round(&self, r: D2D_RECT_F, radius: f32, width: f32, c: D2D1_COLOR_F) {
        self.set_color(c);
        let rr = D2D1_ROUNDED_RECT {
            rect: r,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.rt.DrawRoundedRectangle(&rr, &self.brush, width, None);
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, radius: f32, c: D2D1_COLOR_F) {
        self.set_color(c);
        let el = D2D1_ELLIPSE {
            point: pt2(cx, cy),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.rt.FillEllipse(&el, &self.brush);
        }
    }

    pub fn draw_line(&self, p0: D2D_POINT_2F, p1: D2D_POINT_2F, width: f32, c: D2D1_COLOR_F) {
        self.set_color(c);
        unsafe {
            self.rt
                .DrawLine(p0, p1, &self.brush, width, &self.round_stroke);
        }
    }

    /// Матовая стеклянная карточка в стиле iOS Liquid Glass (градиент + верхний блик + тонкая рамка).
    pub fn draw_glass_panel(
        &self,
        r: D2D_RECT_F,
        radius: f32,
        top_col: D2D1_COLOR_F,
        bot_col: D2D1_COLOR_F,
        border_col: D2D1_COLOR_F,
    ) {
        self.fill_linear_grad_round(
            r,
            radius,
            pt2(r.left, r.top),
            pt2(r.left, r.bottom),
            &[(0.0, top_col), (1.0, bot_col)],
        );
        self.stroke_round(r, radius, 1.0, border_col);
        // Тонкий внутренний верхний блик стекла
        if r.right - r.left > radius * 2.2 {
            self.draw_line(
                pt2(r.left + radius * 0.85, r.top + 0.8),
                pt2(r.right - radius * 0.85, r.top + 0.8),
                1.0,
                rgba(255, 255, 255, border_col.a * 0.65),
            );
        }
    }

    pub fn fill_linear_grad_round(
        &self,
        r: D2D_RECT_F,
        radius: f32,
        start: D2D_POINT_2F,
        end: D2D_POINT_2F,
        stops: &[(f32, D2D1_COLOR_F)],
    ) {
        let raw_stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|&(pos, color)| D2D1_GRADIENT_STOP { position: pos, color })
            .collect();
        unsafe {
            let Ok(coll) =
                self.rt
                    .CreateGradientStopCollection(&raw_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: start,
                endPoint: end,
            };
            if let Ok(gbrush) = self.rt.CreateLinearGradientBrush(&props, None, &coll) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rr, &gbrush);
            }
        }
    }

    pub fn draw_radial_aura_blob(
        &self,
        bounds: D2D_RECT_F,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        rgb: [u8; 3],
        alpha: f32,
    ) {
        if alpha <= 0.004 {
            return;
        }
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(rgb[0], rgb[1], rgb[2], alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: rgba(rgb[0], rgb[1], rgb[2], alpha * 0.42),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(rgb[0], rgb[1], rgb[2], 0.0),
            },
        ];
        unsafe {
            let Ok(coll) =
                self.rt
                    .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: pt2(cx, cy),
                gradientOriginOffset: pt2(0.0, 0.0),
                radiusX: rx.max(1.0),
                radiusY: ry.max(1.0),
            };
            if let Ok(rbrush) = self.rt.CreateRadialGradientBrush(&props, None, &coll) {
                self.rt.FillRectangle(&bounds, &rbrush);
            }
        }
    }

    /// Рисует 3 плавных градиентных слоя аудио-волн Direct2D (`ID2D1PathGeometry`) под цвет обложки трека.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_audio_waves(
        &self,
        factories: &D2dSharedFactories,
        dock_rect: D2D_RECT_F,
        c1: [u8; 3],
        c2: [u8; 3],
        c3: [u8; 3],
        wave_phase: f32,
        smooth_amp: f32,
        vibrancy_norm: f32,
    ) {
        let w = dock_rect.right - dock_rect.left;
        let h = dock_rect.bottom - dock_rect.top;
        if w < 40.0 || h < 20.0 {
            return;
        }
        let base_opacity = (0.12 + vibrancy_norm * 0.88).clamp(0.0, 1.0);

        for layer in 0..3 {
            let lf = layer as f32;
            let layer_alpha = (0.52 - lf * 0.13) * base_opacity;
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(c1[0], c1[1], c1[2], layer_alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.5,
                    color: rgba(c2[0], c2[1], c2[2], layer_alpha * 0.94),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(c3[0], c3[1], c3[2], layer_alpha),
                },
            ];

            unsafe {
                let Ok(coll) =
                    self.rt
                        .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                else {
                    continue;
                };
                let gprops = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: pt2(dock_rect.left, dock_rect.bottom),
                    endPoint: pt2(dock_rect.right, dock_rect.bottom),
                };
                let Ok(gbrush) = self.rt.CreateLinearGradientBrush(&gprops, None, &coll) else {
                    continue;
                };
                let Ok(geom): Result<ID2D1PathGeometry, _> = factories.d2d.CreatePathGeometry() else {
                    continue;
                };
                let Ok(sink) = geom.Open() else {
                    continue;
                };

                let max_amp = 13.5 - lf * 2.8;
                let amp = 2.4 + (max_amp - 2.4) * smooth_amp;
                let freq = 0.0075 + lf * 0.0028;
                let speed = wave_phase * (1.0 + lf * 0.32) + lf * 1.7;
                let base_y = dock_rect.bottom - 22.0 - lf * 6.5;

                sink.BeginFigure(pt2(dock_rect.left, dock_rect.bottom), D2D1_FIGURE_BEGIN_FILLED);
                let steps = ((w / 10.0).ceil() as usize).clamp(16, 220);
                for s in 0..=steps {
                    let ratio = (s as f32) / (steps as f32);
                    let x = dock_rect.left + ratio * w;
                    let env = (ratio * std::f32::consts::PI).sin();
                    let y = base_y
                        + ((x - dock_rect.left) * freq + speed).sin() * amp * env
                        + ((x - dock_rect.left) * freq * 1.8 - speed * 0.7).cos() * (amp * 0.45) * env;
                    sink.AddLine(pt2(x, y));
                }
                sink.AddLine(pt2(dock_rect.right, dock_rect.bottom));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    self.rt.FillGeometry(&geom, &gbrush, None);
                }
            }
        }
    }

    pub fn draw_bitmap(&self, bmp: &ID2D1Bitmap, dst: D2D_RECT_F, alpha: f32) {
        if alpha <= 0.005 {
            return;
        }
        unsafe {
            self.rt.DrawBitmap(
                bmp,
                Some(&dst),
                alpha.clamp(0.0, 1.0),
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    pub fn draw_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        color: D2D1_COLOR_F,
        align: i32,
    ) {
        if text.is_empty() || rect.right <= rect.left {
            return;
        }
        let utf16: Vec<u16> = text.encode_utf16().collect();
        self.set_color(color);
        unsafe {
            let alignment = match align {
                0 => DWRITE_TEXT_ALIGNMENT_CENTER,
                1 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            };
            let _ = fmt.SetTextAlignment(alignment);
            self.rt.DrawText(
                &utf16,
                fmt,
                &rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                Default::default(),
            );
            if align != -1 {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            }
        }
    }

    /// Рисует вращающуюся дугу индикатора буферизации вокруг кнопки Play или обложки.
    pub fn draw_spinner_arc(
        &self,
        factories: &D2dSharedFactories,
        cx: f32,
        cy: f32,
        radius: f32,
        angle_rad: f32,
        stroke_w: f32,
        color: D2D1_COLOR_F,
    ) {
        let a0 = angle_rad;
        let a1 = angle_rad + 2.25;
        let p0 = pt2(cx + radius * a0.cos(), cy + radius * a0.sin());
        let p1 = pt2(cx + radius * a1.cos(), cy + radius * a1.sin());

        unsafe {
            let Ok(geom) = factories.d2d.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p1,
                size: D2D_SIZE_F {
                    width: radius,
                    height: radius,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if (a1 - a0) > std::f32::consts::PI {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.rt
                    .DrawGeometry(&geom, &self.brush, stroke_w, &self.round_stroke);
            }
        }
    }

    /// Рисует векторное сердечко лайка (залитое или контурное) через кривые Безье Direct2D.
    pub fn draw_heart_icon(
        &self,
        factories: &D2dSharedFactories,
        cx: f32,
        cy: f32,
        scale: f32,
        filled: bool,
        color: D2D1_COLOR_F,
    ) {
        unsafe {
            let Ok(geom) = factories.d2d.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            let s = scale;
            sink.BeginFigure(
                pt2(cx, cy + 6.5 * s),
                if filled {
                    D2D1_FIGURE_BEGIN_FILLED
                } else {
                    D2D1_FIGURE_BEGIN_HOLLOW
                },
            );
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: pt2(cx - 8.2 * s, cy + 1.2 * s),
                point2: pt2(cx - 9.0 * s, cy - 5.2 * s),
                point3: pt2(cx - 4.4 * s, cy - 6.2 * s),
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: pt2(cx - 2.0 * s, cy - 6.7 * s),
                point2: pt2(cx - 0.5 * s, cy - 4.8 * s),
                point3: pt2(cx, cy - 3.4 * s),
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: pt2(cx + 0.5 * s, cy - 4.8 * s),
                point2: pt2(cx + 2.0 * s, cy - 6.7 * s),
                point3: pt2(cx + 4.4 * s, cy - 6.2 * s),
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: pt2(cx + 9.0 * s, cy - 5.2 * s),
                point2: pt2(cx + 8.2 * s, cy + 1.2 * s),
                point3: pt2(cx, cy + 6.5 * s),
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.set_color(color);
                if filled {
                    self.rt.FillGeometry(&geom, &self.brush, None);
                } else {
                    self.rt
                        .DrawGeometry(&geom, &self.brush, 1.55, &self.round_stroke);
                }
            }
        }
    }

    pub fn draw_play_triangle(&self, factories: &D2dSharedFactories, cx: f32, cy: f32, r: f32, color: D2D1_COLOR_F) {
        unsafe {
            let Ok(geom) = factories.d2d.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            sink.BeginFigure(pt2(cx - r * 0.42 + 1.0, cy - r * 0.65), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt2(cx + r * 0.68 + 1.0, cy));
            sink.AddLine(pt2(cx - r * 0.42 + 1.0, cy + r * 0.65));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.rt.FillGeometry(&geom, &self.brush, None);
            }
        }
    }

    pub fn draw_pause_bars(&self, cx: f32, cy: f32, h: f32, color: D2D1_COLOR_F) {
        let bw = (h * 0.24).max(2.6);
        let gap = (h * 0.22).max(2.4);
        self.fill_round(rect_f(cx - gap * 0.5 - bw, cy - h * 0.5, bw, h), 1.4, color);
        self.fill_round(rect_f(cx + gap * 0.5, cy - h * 0.5, bw, h), 1.4, color);
    }

    pub fn draw_skip_icon(
        &self,
        factories: &D2dSharedFactories,
        cx: f32,
        cy: f32,
        is_next: bool,
        color: D2D1_COLOR_F,
    ) {
        let dir = if is_next { 1.0 } else { -1.0 };
        unsafe {
            if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                if let Ok(sink) = geom.Open() {
                    sink.BeginFigure(pt2(cx - 4.8 * dir, cy - 5.2), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(pt2(cx + 2.8 * dir, cy));
                    sink.AddLine(pt2(cx - 4.8 * dir, cy + 5.2));
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    if sink.Close().is_ok() {
                        self.set_color(color);
                        self.rt.FillGeometry(&geom, &self.brush, None);
                    }
                }
            }
        }
        let bar_x = if is_next { cx + 3.6 } else { cx - 5.4 };
        self.fill_round(rect_f(bar_x, cy - 5.2, 1.9, 10.4), 0.9, color);
    }

    /// Фирменный градиентный значок VK Музыки с 5 эквалайзерными полосками (статичный или анимированный).
    pub fn draw_brand_squircle(&self, r: D2D_RECT_F, radius: f32, anim_phase: Option<f32>) {
        self.fill_linear_grad_round(
            r,
            radius,
            pt2(r.left, r.top),
            pt2(r.right, r.bottom),
            &[
                (0.0, rgba(0, 119, 255, 1.0)),
                (0.52, rgba(143, 43, 255, 1.0)),
                (1.0, rgba(255, 42, 138, 1.0)),
            ],
        );
        self.stroke_round(r, radius, 1.0, rgba(255, 255, 255, 0.25));

        let w = r.right - r.left;
        let h = r.bottom - r.top;
        let cx = r.left + w * 0.5;
        let cy = r.top + h * 0.5;
        let bar_w = (w * 0.085).max(2.2);
        let step = bar_w * 1.85;
        let base_ratios = [0.24f32, 0.46, 0.62, 0.42, 0.24];

        for (idx, &br) in base_ratios.iter().enumerate() {
            let mult = if let Some(ph) = anim_phase {
                0.55 + 0.55 * ((ph * 3.8 + (idx as f32) * 0.85).sin().abs())
            } else {
                1.0
            };
            let bh = (h * br * mult).clamp(bar_w, h * 0.72);
            let bx = cx + ((idx as f32) - 2.0) * step - bar_w * 0.5;
            self.fill_round(
                rect_f(bx, cy - bh * 0.5, bar_w, bh),
                bar_w * 0.5,
                rgba(255, 255, 255, 0.96),
            );
        }
    }
}

/// Декодирует JPEG/PNG/WebP в premultiplied `BGRA8` заданного размера с антиалиасингом скруглённых углов!
pub fn decode_rounded_cover_bgra(bytes: &[u8], target_px: u32, corner_radius_px: f32) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let resized = img
        .resize_to_fill(target_px, target_px, FilterType::Triangle)
        .into_rgba8();
    let w = target_px;
    let h = target_px;
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    let rad = corner_radius_px.clamp(0.0, (target_px as f32) * 0.5);
    let wf = w as f32;
    let hf = h as f32;

    for (x, y, px) in resized.enumerate_pixels() {
        let xf = (x as f32) + 0.5;
        let yf = (y as f32) + 0.5;

        // Антиалиасинг скруглённого прямоугольника через SDF (идеально гладкие углы на любом фоне!)
        let qx = (xf - wf * 0.5).abs() - (wf * 0.5 - rad);
        let qy = (yf - hf * 0.5).abs() - (hf * 0.5 - rad);
        let dist = (qx.max(0.0).hypot(qy.max(0.0))) + qx.min(0.0).max(qy.min(0.0)) - rad;
        let edge_alpha = (0.5 - dist).clamp(0.0, 1.0);

        let a_f = (f32::from(px[3]) / 255.0) * edge_alpha;
        let a_u8 = (a_f * 255.0).round() as u8;
        let b_u8 = (f32::from(px[2]) * a_f).round() as u8;
        let g_u8 = (f32::from(px[1]) * a_f).round() as u8;
        let r_u8 = (f32::from(px[0]) * a_f).round() as u8;

        let idx = ((y * w + x) * 4) as usize;
        bgra[idx] = b_u8;
        bgra[idx + 1] = g_u8;
        bgra[idx + 2] = r_u8;
        bgra[idx + 3] = a_u8;
    }

    let _ = BOOL(1);
    Some((w, h, bgra))
}
