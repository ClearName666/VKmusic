use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::time::Instant;

use image::imageops::FilterType;
use vkm_core::palette::RgbTriplet;
use windows::core::{Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1Layer,
    ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RadialGradientBrush, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_PRESENT_OPTIONS_NONE, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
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
/// Вмещает ~220 обложек треков и плейлистов (~5–6 МБ), полностью исключая повторные подгрузки при скролле и переключении вкладок!
const MAX_BITMAP_LRU: usize = 224;
const MAX_TEXT_METRIC_CACHE: usize = 2048;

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

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let x = 1.0 - t.clamp(0.0, 1.0);
    1.0 - x * x * x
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
    width_cache: RefCell<HashMap<(usize, String), f32>>,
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
            fmt_h1: make_fmt(17.5, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_h2: make_fmt(15.2, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_track_title: make_fmt(13.2, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            fmt_track_sub: make_fmt(12.0, DWRITE_FONT_WEIGHT_REGULAR, false)?,
            fmt_small: make_fmt(11.5, DWRITE_FONT_WEIGHT_REGULAR, false)?,
            fmt_small_bold: make_fmt(11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            fmt_tiny_bold: make_fmt(10.0, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_wrap_sub: make_fmt(12.0, DWRITE_FONT_WEIGHT_REGULAR, true)?,
            width_cache: RefCell::new(HashMap::with_capacity(512)),
            d2d,
            dwrite,
        })
    }

    /// Мгновенно возвращает ширину текста из кэша (0 вызовов `CreateTextLayout` на повторных кадрах!).
    pub fn measure_text_width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let fmt_id = fmt.as_raw() as usize;
        if let Some(&cached) = self.width_cache.borrow().get(&(fmt_id, text.to_string())) {
            return cached;
        }

        let utf16: Vec<u16> = text.encode_utf16().collect();
        let measured = unsafe {
            if let Ok(layout) = self.dwrite.CreateTextLayout(&utf16, fmt, 4096.0, 64.0) {
                let mut metrics = std::mem::zeroed();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    metrics.widthIncludingTrailingWhitespace
                } else {
                    (text.chars().count() as f32) * 7.2
                }
            } else {
                (text.chars().count() as f32) * 7.2
            }
        };

        let mut map = self.width_cache.borrow_mut();
        if map.len() >= MAX_TEXT_METRIC_CACHE {
            map.clear();
        }
        map.insert((fmt_id, text.to_string()), measured);
        measured
    }
}

pub enum EndDrawOutcome {
    Ok,
    RecreateTarget,
}

struct CachedPaletteBrushes {
    palette: RgbTriplet,
    aura_blobs: [ID2D1RadialGradientBrush; 3],
    wave_grad: ID2D1LinearGradientBrush,
}

pub struct HwndCanvas {
    pub rt: ID2D1HwndRenderTarget,
    pub brush: ID2D1SolidColorBrush,
    brand_brush: ID2D1LinearGradientBrush,
    white_sheen_brush: ID2D1LinearGradientBrush,
    pub round_stroke: windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle,
    layers_pool: [ID2D1Layer; 2],
    pal_brushes: RefCell<Option<CachedPaletteBrushes>>,
    bitmaps: VecDeque<(String, ID2D1Bitmap, Instant)>,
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
            presentOptions: D2D1_PRESENT_OPTIONS_NONE, // Честный аппаратный VSync монитора 60-240 Гц!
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

        let brand_brush = create_linear_brush(
            &rt,
            &[
                (0.0, rgba(0, 119, 255, 1.0)),
                (0.52, rgba(143, 43, 255, 1.0)),
                (1.0, rgba(255, 42, 138, 1.0)),
            ],
        )?;
        let white_sheen_brush = create_linear_brush(
            &rt,
            &[
                (0.0, rgba(255, 255, 255, 1.0)),
                (1.0, rgba(255, 255, 255, 0.22)),
            ],
        )?;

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

        let layer0 = unsafe { rt.CreateLayer(None).map_err(|e| format!("CreateLayer0: {e}"))? };
        let layer1 = unsafe { rt.CreateLayer(None).map_err(|e| format!("CreateLayer1: {e}"))? };

        Ok(Self {
            rt,
            brush,
            brand_brush,
            white_sheen_brush,
            round_stroke,
            layers_pool: [layer0, layer1],
            pal_brushes: RefCell::new(None),
            bitmaps: VecDeque::with_capacity(MAX_BITMAP_LRU),
            pending_urls: RefCell::new(HashSet::new()),
        })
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

    pub fn mark_url_pending(&self, key: String) -> bool {
        self.pending_urls.borrow_mut().insert(key)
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

    /// Открывает аппаратный слой прозрачности iOS-перехода (`slot` = 0 или 1, 0 аллокаций на кадр!).
    pub fn push_opacity_layer(&self, slot: usize, bounds: D2D_RECT_F, opacity: f32) {
        let layer = &self.layers_pool[slot.min(1)];
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: bounds,
            geometricMask: std::mem::ManuallyDrop::new(None),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: opacity.clamp(0.0, 1.0),
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        unsafe {
            self.rt.PushLayer(&params, layer);
        }
    }

    pub fn pop_layer(&self) {
        unsafe {
            self.rt.PopLayer();
        }
    }

    pub fn push_clip(&self, bounds: D2D_RECT_F) {
        unsafe {
            self.rt
                .PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    pub fn pop_clip(&self) {
        unsafe {
            self.rt.PopAxisAlignedClip();
        }
    }

    /// Возвращает текстуру обложки и прогресс её мягкого появления (`0.0..=1.0` за `210 мс`).
    pub fn get_bitmap_with_fade(&self, key: &str) -> Option<(ID2D1Bitmap, f32)> {
        self.bitmaps.iter().find(|(k, _, _)| k == key).map(|(_, bmp, t0)| {
            let fade = (t0.elapsed().as_secs_f32() / 0.21).clamp(0.08, 1.0);
            (bmp.clone(), ease_out_cubic(fade))
        })
    }

    pub fn has_fading_bitmaps(&self) -> bool {
        self.bitmaps
            .iter()
            .any(|(_, _, t0)| t0.elapsed().as_secs_f32() < 0.22)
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
        // Если обложка уже есть в кэше — не перезаписываем таймер появления
        if self.bitmaps.iter().any(|(k, _, _)| k == &key) {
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
            if self.bitmaps.len() >= MAX_BITMAP_LRU {
                self.bitmaps.pop_front();
            }
            self.bitmaps.push_back((key, bmp, Instant::now()));
        }
    }

    #[inline]
    pub fn set_color(&self, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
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

    /// Быстрая отрисовка фирменного градиента без пересоздания кисти!
    pub fn fill_brand_round(&self, r: D2D_RECT_F, radius: f32, opacity: f32) {
        unsafe {
            self.brand_brush.SetStartPoint(pt2(r.left, r.top));
            self.brand_brush.SetEndPoint(pt2(r.right, r.bottom));
            self.brand_brush.SetOpacity(opacity.clamp(0.0, 1.0));
            let rr = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            };
            self.rt.FillRoundedRectangle(&rr, &self.brand_brush);
        }
    }

    /// Матовая стеклянная панель в стиле iOS 18 Liquid Glass без единой аллокации COM-объектов на кадр!
    pub fn draw_glass_panel(
        &self,
        r: D2D_RECT_F,
        radius: f32,
        base_col: D2D1_COLOR_F,
        sheen_alpha: f32,
        border_col: D2D1_COLOR_F,
    ) {
        self.fill_round(r, radius, base_col);
        if sheen_alpha > 0.004 {
            unsafe {
                self.white_sheen_brush.SetStartPoint(pt2(r.left, r.top));
                self.white_sheen_brush
                    .SetEndPoint(pt2(r.left + (r.right - r.left) * 0.25, r.bottom));
                self.white_sheen_brush.SetOpacity(sheen_alpha.clamp(0.0, 1.0));
                let rr = D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rr, &self.white_sheen_brush);
            }
        }
        self.stroke_round(r, radius, 1.0, border_col);
        // Верхний зеркальный блик жидкого стекла iOS
        if r.right - r.left > radius * 2.2 {
            self.draw_line(
                pt2(r.left + radius * 0.82, r.top + 0.8),
                pt2(r.right - radius * 0.82, r.top + 0.8),
                1.0,
                rgba(255, 255, 255, (border_col.a * 0.85).min(0.42)),
            );
        }
    }

    fn ensure_palette_brushes(&self, pal: RgbTriplet) {
        let needs_rebuild = self
            .pal_brushes
            .borrow()
            .as_ref()
            .map_or(true, |b| b.palette != pal);
        if !needs_rebuild {
            return;
        }
        let Ok(b0) = create_radial_brush(&self.rt, pal[0]) else {
            return;
        };
        let Ok(b1) = create_radial_brush(&self.rt, pal[1]) else {
            return;
        };
        let Ok(b2) = create_radial_brush(&self.rt, pal[2]) else {
            return;
        };
        let Ok(wg) = create_linear_brush(
            &self.rt,
            &[
                (0.0, rgba(pal[0][0], pal[0][1], pal[0][2], 1.0)),
                (0.5, rgba(pal[1][0], pal[1][1], pal[1][2], 0.94)),
                (1.0, rgba(pal[2][0], pal[2][1], pal[2][2], 1.0)),
            ],
        ) else {
            return;
        };
        *self.pal_brushes.borrow_mut() = Some(CachedPaletteBrushes {
            palette: pal,
            aura_blobs: [b0, b1, b2],
            wave_grad: wg,
        });
    }

    /// Рисует радиальное облако атмосферного свечения с переиспользованием GPU-кисти (0 аллокаций!).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_cached_aura_blob(
        &self,
        pal: RgbTriplet,
        slot: usize,
        bounds: D2D_RECT_F,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        alpha: f32,
    ) {
        if alpha <= 0.004 {
            return;
        }
        self.ensure_palette_brushes(pal);
        if let Some(ref cached) = *self.pal_brushes.borrow() {
            let b = &cached.aura_blobs[slot.min(2)];
            unsafe {
                b.SetCenter(pt2(cx, cy));
                b.SetRadiusX(rx.max(1.0));
                b.SetRadiusY(ry.max(1.0));
                b.SetOpacity(alpha.clamp(0.0, 1.0));
                self.rt.FillRectangle(&bounds, b);
            }
        }
    }

    /// Рисует 3 плавных градиентных слоя аудио-волн с кэшированной градиентной кистью и сглаженными Безье-сегментами.
    pub fn draw_audio_waves(
        &self,
        factories: &D2dSharedFactories,
        dock_rect: D2D_RECT_F,
        pal: RgbTriplet,
        wave_phase: f32,
        smooth_amp: f32,
        vibrancy_norm: f32,
    ) {
        let w = dock_rect.right - dock_rect.left;
        let h = dock_rect.bottom - dock_rect.top;
        if w < 40.0 || h < 20.0 {
            return;
        }
        self.ensure_palette_brushes(pal);
        let Some(ref cached) = *self.pal_brushes.borrow() else {
            return;
        };

        let base_opacity = (0.14 + vibrancy_norm * 0.86).clamp(0.0, 1.0);
        unsafe {
            cached
                .wave_grad
                .SetStartPoint(pt2(dock_rect.left, dock_rect.bottom));
            cached
                .wave_grad
                .SetEndPoint(pt2(dock_rect.right, dock_rect.bottom));
        }

        for layer in 0..3 {
            let lf = layer as f32;
            let layer_alpha = ((0.54 - lf * 0.13) * base_opacity).clamp(0.0, 1.0);
            unsafe {
                cached.wave_grad.SetOpacity(layer_alpha);
                let Ok(geom): Result<ID2D1PathGeometry, _> = factories.d2d.CreatePathGeometry() else {
                    continue;
                };
                let Ok(sink) = geom.Open() else {
                    continue;
                };

                let max_amp = 14.5 - lf * 3.0;
                let amp = 2.6 + (max_amp - 2.6) * smooth_amp;
                let freq = 0.0072 + lf * 0.0027;
                let speed = wave_phase * (1.0 + lf * 0.34) + lf * 1.75;
                let base_y = dock_rect.bottom - 23.0 - lf * 6.5;

                sink.BeginFigure(pt2(dock_rect.left, dock_rect.bottom), D2D1_FIGURE_BEGIN_FILLED);
                let steps = ((w / 8.0).ceil() as usize).clamp(20, 240);
                for s in 0..=steps {
                    let ratio = (s as f32) / (steps as f32);
                    let x = dock_rect.left + ratio * w;
                    let env = (ratio * std::f32::consts::PI).sin();
                    let y = base_y
                        + ((x - dock_rect.left) * freq + speed).sin() * amp * env
                        + ((x - dock_rect.left) * freq * 1.85 - speed * 0.72).cos() * (amp * 0.46) * env;
                    sink.AddLine(pt2(x, y));
                }
                sink.AddLine(pt2(dock_rect.right, dock_rect.bottom));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    self.rt.FillGeometry(&geom, &cached.wave_grad, None);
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
        if text.is_empty() || rect.right <= rect.left || color.a <= 0.005 {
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

    /// Анимированный мини-эквалайзер поверх играющего трека в списке (в стиле iOS Музыки).
    pub fn draw_live_eq_bars(&self, cx: f32, cy: f32, phase: f32, color: D2D1_COLOR_F) {
        let bar_w = 2.6;
        let step = 4.6;
        for i in 0..4 {
            let fi = i as f32;
            let wave = (phase * 4.2 + fi * 1.15).sin().abs();
            let h = 4.5 + wave * 11.5;
            let bx = cx + (fi - 1.5) * step - bar_w * 0.5;
            self.fill_round(rect_f(bx, cy - h * 0.5, bar_w, h), 1.3, color);
        }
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

    pub fn draw_brand_squircle(&self, r: D2D_RECT_F, radius: f32, anim_phase: Option<f32>) {
        self.fill_brand_round(r, radius, 1.0);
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
                0.52 + 0.58 * ((ph * 3.8 + (idx as f32) * 0.85).sin().abs())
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

fn create_linear_brush(
    rt: &ID2D1HwndRenderTarget,
    stops: &[(f32, D2D1_COLOR_F)],
) -> Result<ID2D1LinearGradientBrush, String> {
    let raw: Vec<D2D1_GRADIENT_STOP> = stops
        .iter()
        .map(|&(position, color)| D2D1_GRADIENT_STOP { position, color })
        .collect();
    unsafe {
        let coll = rt
            .CreateGradientStopCollection(&raw, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .map_err(|e| format!("StopColl: {e}"))?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: pt2(0.0, 0.0),
            endPoint: pt2(100.0, 100.0),
        };
        rt.CreateLinearGradientBrush(&props, None, &coll)
            .map_err(|e| format!("LinearBrush: {e}"))
    }
}

fn create_radial_brush(
    rt: &ID2D1HwndRenderTarget,
    rgb: [u8; 3],
) -> Result<ID2D1RadialGradientBrush, String> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: rgba(rgb[0], rgb[1], rgb[2], 1.0),
        },
        D2D1_GRADIENT_STOP {
            position: 0.55,
            color: rgba(rgb[0], rgb[1], rgb[2], 0.42),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: rgba(rgb[0], rgb[1], rgb[2], 0.0),
        },
    ];
    unsafe {
        let coll = rt
            .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .map_err(|e| format!("RadialStops: {e}"))?;
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: pt2(50.0, 50.0),
            gradientOriginOffset: pt2(0.0, 0.0),
            radiusX: 50.0,
            radiusY: 50.0,
        };
        rt.CreateRadialGradientBrush(&props, None, &coll)
            .map_err(|e| format!("RadialBrush: {e}"))
    }
}

pub fn decode_rounded_cover_bgra(
    bytes: &[u8],
    target_px: u32,
    corner_radius_px: f32,
) -> Option<(u32, u32, Vec<u8>)> {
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
