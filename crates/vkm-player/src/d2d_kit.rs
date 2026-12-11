use std::cell::{Cell, RefCell};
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
    D2D1CreateFactory, ID2D1Bitmap, ID2D1BitmapRenderTarget, ID2D1Factory, ID2D1HwndRenderTarget,
    ID2D1Layer, ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RadialGradientBrush,
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_ALIASED,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND,
    D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_PRESENT_OPTIONS_NONE, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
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
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub const D2DERR_RECREATE_TARGET_HR: i32 = -2003238900; // 0x8899000C
pub const DOCK_BLUR_STRIP_H: f32 = 124.0;
/// Расширенный LRU-кэш обложек в ОЗУ/VRAM (до 512 текстур ~15–22 МБ) — исключает повторное декодирование при скролле!
const MAX_BITMAP_LRU: usize = 512;
const MAX_TEXT_METRIC_CACHE: usize = 3072;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorIcon {
    Shuffle,
    Repeat,
    RewindArc,
    ForwardArc,
    SleepMoon,
    VolumeMute,
    VolumeLow,
    VolumeHigh,
    Search,
    ChevronLeft,
    ChevronRight,
    Refresh,
    SettingsSliders,
    MiniPip,
    TrayDown,
    WinMinimize,
    WinMaximize,
    WinRestore,
    WinClose,
    NavHome,
    NavMusic,
    NavCompass,
    NavSparkle,
    NavPodcast,
    NavRadio,
    NavShortcut,
    NavAccount,
}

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
    pub fmt_micro_bold: IDWriteTextFormat,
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
            fmt_tiny_bold: make_fmt(10.2, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_micro_bold: make_fmt(8.6, DWRITE_FONT_WEIGHT_BOLD, false)?,
            fmt_wrap_sub: make_fmt(12.0, DWRITE_FONT_WEIGHT_REGULAR, true)?,
            width_cache: RefCell::new(HashMap::with_capacity(768)),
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

/// Низкоразмерный (`256x160`) offscreen-кэш атмосферного свечения: снижает нагрузку на пиксельные шейдеры видеокарты в ~250 раз!
struct AuraBackdropCache {
    rt: ID2D1BitmapRenderTarget,
    bmp: ID2D1Bitmap,
    last_pal: RgbTriplet,
    last_phase: f32,
    last_vib_q: u8,
    seq: u64,
}

/// Полноразмерный offscreen-кэш верхней сцены (`Шапка + Боковая панель + Список треков`) для Eco-режима и живого размытия дока!
struct StaticSceneCache {
    rt: ID2D1BitmapRenderTarget,
    bmp: ID2D1Bitmap,
    cap_w: u32,
    cap_h: u32,
    dip_w_bits: u32,
    dip_h_bits: u32,
    state_hash: u64,
    valid: bool,
}

/// Пирамида двукратного размытия (Dual-Kawase `640x62 -> 320x31 -> 160x16 -> 320x31 -> 640x62`) для матового стекла нижнего плеера без мерцания текста.
struct DockBlurCache {
    rt0: ID2D1BitmapRenderTarget,
    bmp0: ID2D1Bitmap,
    rt1: ID2D1BitmapRenderTarget,
    bmp1: ID2D1Bitmap,
    rt2: ID2D1BitmapRenderTarget,
    bmp2: ID2D1Bitmap,
    last_scene_hash: u64,
    last_aura_seq: u64,
    valid: bool,
}

pub struct HwndCanvas {
    pub root_rt: ID2D1RenderTarget,
    pub hwnd_rt: Option<ID2D1HwndRenderTarget>,
    active_rt: RefCell<ID2D1RenderTarget>,
    pub brush: ID2D1SolidColorBrush,
    brand_brush: ID2D1LinearGradientBrush,
    white_sheen_brush: ID2D1LinearGradientBrush,
    dock_mask_brush: ID2D1LinearGradientBrush,
    dock_tint_brush: ID2D1LinearGradientBrush,
    pub round_stroke: windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle,
    layers_pool: [ID2D1Layer; 2],
    pal_brushes: RefCell<Option<CachedPaletteBrushes>>,
    aura_cache: RefCell<Option<AuraBackdropCache>>,
    scene_cache: RefCell<Option<StaticSceneCache>>,
    dock_blur_cache: RefCell<Option<DockBlurCache>>,
    bitmaps_map: HashMap<String, (ID2D1Bitmap, Instant)>,
    bitmaps_order: VecDeque<String>,
    pending_urls: RefCell<HashSet<String>>,
    last_dpi: Cell<f32>,
    last_phys_size: Cell<(u32, u32)>,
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
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };

        let hwnd_rt = unsafe {
            factories
                .d2d
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .map_err(|e| format!("CreateHwndRenderTarget: {e}"))?
        };
        let root_rt: ID2D1RenderTarget = hwnd_rt
            .cast()
            .map_err(|e| format!("Cast ID2D1RenderTarget: {e}"))?;
        let canvas = Self::from_root_rt(factories, root_rt, Some(hwnd_rt))?;
        canvas.last_dpi.set(dpi);
        canvas
            .last_phys_size
            .set((phys_w.max(1), phys_h.max(1)));
        Ok(canvas)
    }

    /// Создаёт изолированный программный WIC-холст точного разрешения (`96 DPI`) для генерации эталонных скриншотов без утечек личной сессии.
    pub fn new_wic_offscreen(
        factories: &D2dSharedFactories,
        width: u32,
        height: u32,
    ) -> Result<(Self, IWICBitmap), String> {
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("WIC factory: {e}"))?;
            let wic_bmp = wic
                .CreateBitmap(
                    width.max(1),
                    height.max(1),
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )
                .map_err(|e| format!("WIC CreateBitmap: {e}"))?;
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let root_rt = factories
                .d2d
                .CreateWicBitmapRenderTarget(&wic_bmp, &rt_props)
                .map_err(|e| format!("CreateWicBitmapRenderTarget: {e}"))?;
            let canvas = Self::from_root_rt(factories, root_rt, None)?;
            Ok((canvas, wic_bmp))
        }
    }

    fn from_root_rt(
        factories: &D2dSharedFactories,
        root_rt: ID2D1RenderTarget,
        hwnd_rt: Option<ID2D1HwndRenderTarget>,
    ) -> Result<Self, String> {
        unsafe {
            root_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let brush = unsafe {
            root_rt
                .CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))?
        };

        let brand_brush = create_linear_brush(
            &root_rt,
            &[
                (0.0, rgba(0, 119, 255, 1.0)),
                (0.52, rgba(143, 43, 255, 1.0)),
                (1.0, rgba(255, 42, 138, 1.0)),
            ],
        )?;
        let white_sheen_brush = create_linear_brush(
            &root_rt,
            &[
                (0.0, rgba(255, 255, 255, 1.0)),
                (1.0, rgba(255, 255, 255, 0.22)),
            ],
        )?;
        let dock_mask_brush = create_linear_brush(
            &root_rt,
            &[
                (0.00, rgba(255, 255, 255, 0.00)),
                (0.18, rgba(255, 255, 255, 0.24)),
                (0.38, rgba(255, 255, 255, 0.72)),
                (0.64, rgba(255, 255, 255, 0.94)),
                (1.00, rgba(255, 255, 255, 1.00)),
            ],
        )?;
        let dock_tint_brush = create_linear_brush(
            &root_rt,
            &[
                (0.00, rgba(7, 7, 13, 0.00)),
                (0.20, rgba(8, 8, 15, 0.22)),
                (0.40, rgba(8, 8, 15, 0.68)),
                (0.72, rgba(6, 6, 12, 0.86)),
                (1.00, rgba(5, 5, 10, 0.94)),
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

        let layer0 = unsafe {
            root_rt
                .CreateLayer(None)
                .map_err(|e| format!("CreateLayer0: {e}"))?
        };
        let layer1 = unsafe {
            root_rt
                .CreateLayer(None)
                .map_err(|e| format!("CreateLayer1: {e}"))?
        };

        let active_rt = RefCell::new(root_rt.clone());
        Ok(Self {
            root_rt,
            hwnd_rt,
            active_rt,
            brush,
            brand_brush,
            white_sheen_brush,
            dock_mask_brush,
            dock_tint_brush,
            round_stroke,
            layers_pool: [layer0, layer1],
            pal_brushes: RefCell::new(None),
            aura_cache: RefCell::new(None),
            scene_cache: RefCell::new(None),
            dock_blur_cache: RefCell::new(None),
            bitmaps_map: HashMap::with_capacity(MAX_BITMAP_LRU),
            bitmaps_order: VecDeque::with_capacity(MAX_BITMAP_LRU),
            pending_urls: RefCell::new(HashSet::new()),
            last_dpi: Cell::new(96.0),
            last_phys_size: Cell::new((0, 0)),
        })
    }

    #[inline]
    fn rt(&self) -> std::cell::Ref<'_, ID2D1RenderTarget> {
        self.active_rt.borrow()
    }

    pub fn resize(&self, phys_w: u32, phys_h: u32, scale_factor: f64) {
        let pw = phys_w.max(1);
        let ph = phys_h.max(1);
        let dpi = (96.0 * scale_factor) as f32;
        let dpi_changed = (dpi - self.last_dpi.get()).abs() > 0.05;
        if !dpi_changed && self.last_phys_size.get() == (pw, ph) {
            return;
        }
        self.last_dpi.set(dpi);
        self.last_phys_size.set((pw, ph));

        if dpi_changed {
            *self.scene_cache.borrow_mut() = None;
        } else if let Some(ref mut sc) = *self.scene_cache.borrow_mut() {
            sc.valid = false;
        }
        if let Some(ref mut bc) = *self.dock_blur_cache.borrow_mut() {
            bc.valid = false;
        }
        unsafe {
            self.root_rt.SetDpi(dpi, dpi);
            if let Some(ref hrt) = self.hwnd_rt {
                let _ = hrt.Resize(&D2D_SIZE_U {
                    width: pw,
                    height: ph,
                });
            }
        }
    }

    /// Предварительно резервирует `ID2D1BitmapRenderTarget` максимального размера перед стартом плавного раскрытия окна (0 перевыделений текстур во время анимации!).
    pub fn ensure_scene_cache_capacity(&self, min_dip_w: f32, min_dip_h: f32) {
        let req_w = min_dip_w.ceil().max(1.0) as u32;
        let req_h = min_dip_h.ceil().max(1.0) as u32;
        let mut guard = self.scene_cache.borrow_mut();
        let (need_alloc, target_w, target_h) = match guard.as_ref() {
            Some(sc) if sc.cap_w >= req_w && sc.cap_h >= req_h => (false, sc.cap_w, sc.cap_h),
            Some(sc) => (true, req_w.max(sc.cap_w), req_h.max(sc.cap_h)),
            None => (true, req_w, req_h),
        };
        if !need_alloc {
            return;
        }
        let sz_f = D2D_SIZE_F {
            width: target_w as f32,
            height: target_h as f32,
        };
        let fmt = D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        };
        *guard = unsafe {
            self.root_rt
                .CreateCompatibleRenderTarget(
                    Some(&sz_f),
                    None,
                    Some(&fmt),
                    D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                )
                .ok()
                .and_then(|ort| {
                    ort.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    let bmp = ort.GetBitmap().ok()?;
                    Some(StaticSceneCache {
                        rt: ort,
                        bmp,
                        cap_w: target_w,
                        cap_h: target_h,
                        dip_w_bits: 0,
                        dip_h_bits: 0,
                        state_hash: 0,
                        valid: false,
                    })
                })
        };
    }

    pub fn invalidate_scene_cache(&self) {
        if let Some(ref mut sc) = *self.scene_cache.borrow_mut() {
            sc.valid = false;
        }
        if let Some(ref mut bc) = *self.dock_blur_cache.borrow_mut() {
            bc.valid = false;
        }
    }

    pub fn mark_url_pending(&self, key: String) -> bool {
        self.pending_urls.borrow_mut().insert(key)
    }

    pub fn begin_draw(&self) {
        *self.active_rt.borrow_mut() = self.root_rt.clone();
        unsafe {
            self.root_rt.BeginDraw();
        }
    }

    pub fn end_draw(&self) -> EndDrawOutcome {
        let res = unsafe { self.root_rt.EndDraw(None, None) };
        match res {
            Ok(()) => EndDrawOutcome::Ok,
            Err(e) if e.code().0 == D2DERR_RECREATE_TARGET_HR => EndDrawOutcome::RecreateTarget,
            Err(_) => EndDrawOutcome::RecreateTarget,
        }
    }

    pub fn clear(&self, c: D2D1_COLOR_F) {
        unsafe {
            self.rt().Clear(Some(&c));
        }
    }

    /// Рендерит атмосферный фон обложки через лёгкую `256x160` offscreen-текстуру (строго целые гармоники фазы — бесшовный цикл!).
    pub fn draw_cached_aura_backdrop(
        &self,
        pal: RgbTriplet,
        aura_phase: f32,
        vibrancy_norm: f32,
        win_w: f32,
        win_h: f32,
    ) {
        const AURA_W: f32 = 256.0;
        const AURA_H: f32 = 160.0;
        let vib_q = (vibrancy_norm.clamp(0.0, 1.0) * 100.0).round() as u8;

        self.ensure_palette_brushes(pal);

        let mut cache_guard = self.aura_cache.borrow_mut();
        if cache_guard.is_none() {
            let sz_f = D2D_SIZE_F {
                width: AURA_W,
                height: AURA_H,
            };
            let px_u = D2D_SIZE_U {
                width: 256,
                height: 160,
            };
            let fmt = D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            };
            unsafe {
                if let Ok(ort) = self.root_rt.CreateCompatibleRenderTarget(
                    Some(&sz_f),
                    Some(&px_u),
                    Some(&fmt),
                    D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                ) {
                    if let Ok(bmp) = ort.GetBitmap() {
                        *cache_guard = Some(AuraBackdropCache {
                            rt: ort,
                            bmp,
                            last_pal: [[0; 3]; 3],
                            last_phase: -10.0,
                            last_vib_q: 255,
                            seq: 0,
                        });
                    }
                }
            }
        }

        if let Some(ref mut ac) = *cache_guard {
            let d_ang = if ac.last_phase < 0.0 {
                10.0
            } else {
                let da = aura_phase - ac.last_phase;
                da.sin().hypot(da.cos() - 1.0)
            };
            let need_redraw = ac.last_pal != pal || ac.last_vib_q != vib_q || d_ang >= 0.042;

            if need_redraw {
                if let Some(ref brushes) = *self.pal_brushes.borrow() {
                    let aura_alpha = vibrancy_norm * 0.58;
                    let bounds = rect_f(0.0, 0.0, AURA_W, AURA_H);
                    unsafe {
                        ac.rt.BeginDraw();
                        ac.rt.Clear(Some(&rgba(4, 4, 8, 1.0)));

                        // Целочисленные множители фазы (1x и 2x) гарантируют полное совпадение начала и конца цикла TAU!
                        let blobs: [(usize, f32, f32, f32, f32, f32); 4] = [
                            (
                                0,
                                AURA_W * (0.22 + aura_phase.sin() * 0.08),
                                AURA_H * (0.86 + aura_phase.cos() * 0.06),
                                AURA_W * 0.50,
                                AURA_H * 0.46,
                                aura_alpha * 0.86,
                            ),
                            (
                                1,
                                AURA_W * (0.55 + aura_phase.cos() * 0.10),
                                AURA_H * (0.90 + (aura_phase * 2.0).sin() * 0.05),
                                AURA_W * 0.48,
                                AURA_H * 0.44,
                                aura_alpha * 0.78,
                            ),
                            (
                                2,
                                AURA_W * (0.86 + (aura_phase * 2.0 + 1.8).sin() * 0.08),
                                AURA_H * (0.84 + (aura_phase + 1.1).cos() * 0.06),
                                AURA_W * 0.46,
                                AURA_H * 0.42,
                                aura_alpha * 0.82,
                            ),
                            (
                                0,
                                AURA_W * 0.36,
                                AURA_H * 0.12,
                                AURA_W * 0.45,
                                AURA_H * 0.28,
                                aura_alpha * 0.16,
                            ),
                        ];

                        for (slot, cx, cy, rx, ry, alpha) in blobs {
                            if alpha > 0.004 {
                                let b = &brushes.aura_blobs[slot];
                                b.SetCenter(pt2(cx, cy));
                                b.SetRadiusX(rx);
                                b.SetRadiusY(ry);
                                b.SetOpacity(alpha.clamp(0.0, 1.0));
                                ac.rt.FillRectangle(&bounds, b);
                            }
                        }

                        if ac.rt.EndDraw(None, None).is_ok() {
                            ac.last_pal = pal;
                            ac.last_phase = aura_phase;
                            ac.last_vib_q = vib_q;
                            ac.seq = ac.seq.wrapping_add(1);
                        }
                    }
                }
            }

            let dst = rect_f(0.0, 0.0, win_w, win_h);
            unsafe {
                self.rt().DrawBitmap(
                    &ac.bmp,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }

    /// Проверяет, готов ли актуальный кэш статичной верхней сцены (`Sidebar + Stage + Titlebar`), и если да — рисует его за 1 вызов GPU!
    pub fn try_blit_cached_scene(&self, dip_w: f32, dip_h: f32, state_hash: u64) -> bool {
        let guard = self.scene_cache.borrow();
        if let Some(ref sc) = *guard {
            if sc.valid
                && sc.dip_w_bits == dip_w.to_bits()
                && sc.dip_h_bits == dip_h.to_bits()
                && sc.state_hash == state_hash
            {
                let sub = rect_f(0.0, 0.0, dip_w, dip_h);
                unsafe {
                    self.rt().DrawBitmap(
                        &sc.bmp,
                        Some(&sub),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&sub),
                    );
                }
                return true;
            }
        }
        false
    }

    /// Записывает верхнюю сцену в полупрозрачный `ID2D1BitmapRenderTarget` и выводит её на экран.
    /// При `mark_valid = true` сохраняет кэш для Eco-режима; `can_shrink = false` удерживает предрезервированную ёмкость во время плавного раскрытия окна.
    pub fn record_and_blit_scene<F>(
        &self,
        dip_w: f32,
        dip_h: f32,
        state_hash: u64,
        mark_valid: bool,
        can_shrink: bool,
        mut draw_fn: F,
    ) where
        F: FnMut(&Self),
    {
        let req_w = dip_w.ceil().max(1.0) as u32;
        let req_h = dip_h.ceil().max(1.0) as u32;

        {
            let mut guard = self.scene_cache.borrow_mut();
            let alloc_target = match guard.as_ref() {
                None => Some((req_w, req_h)),
                Some(sc) if sc.cap_w < req_w || sc.cap_h < req_h => {
                    Some((req_w.max(sc.cap_w), req_h.max(sc.cap_h)))
                }
                Some(sc) if can_shrink && (sc.cap_w > req_w + 256 || sc.cap_h > req_h + 256) => {
                    Some((req_w, req_h))
                }
                Some(_) => None,
            };
            if let Some((tw, th)) = alloc_target {
                let sz_f = D2D_SIZE_F {
                    width: tw as f32,
                    height: th as f32,
                };
                let fmt = D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                };
                *guard = unsafe {
                    self.root_rt
                        .CreateCompatibleRenderTarget(
                            Some(&sz_f),
                            None,
                            Some(&fmt),
                            D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                        )
                        .ok()
                        .and_then(|ort| {
                            ort.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                            let bmp = ort.GetBitmap().ok()?;
                            Some(StaticSceneCache {
                                rt: ort,
                                bmp,
                                cap_w: tw,
                                cap_h: th,
                                dip_w_bits: 0,
                                dip_h_bits: 0,
                                state_hash: 0,
                                valid: false,
                            })
                        })
                };
            }
        }

        let off_rt_opt = self
            .scene_cache
            .borrow()
            .as_ref()
            .and_then(|sc| sc.rt.cast::<ID2D1RenderTarget>().ok());

        if let Some(off_rt) = off_rt_opt {
            let prev_rt = self.active_rt.replace(off_rt.clone());
            let sub = rect_f(0.0, 0.0, dip_w, dip_h);
            unsafe {
                off_rt.BeginDraw();
                off_rt.PushAxisAlignedClip(&sub, D2D1_ANTIALIAS_MODE_ALIASED);
                off_rt.Clear(Some(&rgba(0, 0, 0, 0.0)));
            }
            draw_fn(self);
            let ok = unsafe {
                off_rt.PopAxisAlignedClip();
                off_rt.EndDraw(None, None).is_ok()
            };
            *self.active_rt.borrow_mut() = prev_rt;

            if ok {
                let mut guard = self.scene_cache.borrow_mut();
                if let Some(ref mut sc) = *guard {
                    sc.dip_w_bits = dip_w.to_bits();
                    sc.dip_h_bits = dip_h.to_bits();
                    sc.state_hash = if mark_valid { state_hash } else { 0 };
                    sc.valid = mark_valid;
                    unsafe {
                        self.rt().DrawBitmap(
                            &sc.bmp,
                            Some(&sub),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&sub),
                        );
                    }
                    return;
                }
            }
        }

        draw_fn(self);
    }

    /// Рисует прогрессивно размытую стеклянную подложку нижнего плеера: плотное матовое стекло снизу плавно растворяется к верху без резкой границы!
    #[allow(clippy::too_many_arguments)]
    pub fn draw_progressive_frosted_dock_backdrop(
        &self,
        factories: &D2dSharedFactories,
        win_w: f32,
        win_h: f32,
        aura_enabled: bool,
        can_reuse_eco_blur: bool,
        scene_hash: u64,
        pal: RgbTriplet,
        wave_phase: f32,
        smooth_amp: f32,
        vibrancy_norm: f32,
        waves_enabled: bool,
    ) {
        let strip_h = DOCK_BLUR_STRIP_H.min(win_h);
        if win_w < 32.0 || strip_h < 24.0 {
            return;
        }
        let y0 = (win_h - strip_h).max(0.0);

        {
            let mut guard = self.dock_blur_cache.borrow_mut();
            if guard.is_none() {
                let make_lvl = |w: u32, h: u32| -> Option<(ID2D1BitmapRenderTarget, ID2D1Bitmap)> {
                    let sz_f = D2D_SIZE_F {
                        width: w as f32,
                        height: h as f32,
                    };
                    let px_u = D2D_SIZE_U {
                        width: w,
                        height: h,
                    };
                    let fmt = D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    };
                    unsafe {
                        let ort = self
                            .root_rt
                            .CreateCompatibleRenderTarget(
                                Some(&sz_f),
                                Some(&px_u),
                                Some(&fmt),
                                D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                            )
                            .ok()?;
                        let bmp = ort.GetBitmap().ok()?;
                        Some((ort, bmp))
                    }
                };
                if let (Some((rt0, bmp0)), Some((rt1, bmp1)), Some((rt2, bmp2))) =
                    (make_lvl(640, 62), make_lvl(320, 31), make_lvl(160, 16))
                {
                    *guard = Some(DockBlurCache {
                        rt0,
                        bmp0,
                        rt1,
                        bmp1,
                        rt2,
                        bmp2,
                        last_scene_hash: 0,
                        last_aura_seq: u64::MAX,
                        valid: false,
                    });
                }
            }
        }

        let aura_seq = if aura_enabled {
            self.aura_cache.borrow().as_ref().map_or(0, |ac| ac.seq)
        } else {
            0
        };
        let aura_bmp_opt = if aura_enabled {
            self.aura_cache
                .borrow()
                .as_ref()
                .map(|ac| ac.bmp.clone())
        } else {
            None
        };
        let scene_bmp_opt = self
            .scene_cache
            .borrow()
            .as_ref()
            .map(|sc| sc.bmp.clone());

        let blurred_bmp_opt = {
            let mut guard = self.dock_blur_cache.borrow_mut();
            if let Some(ref mut bc) = *guard {
                let need_blur = !can_reuse_eco_blur
                    || !bc.valid
                    || bc.last_scene_hash != scene_hash
                    || bc.last_aura_seq != aura_seq;
                if need_blur {
                    let dst0 = rect_f(0.0, 0.0, 640.0, 62.0);
                    let dst1 = rect_f(0.0, 0.0, 320.0, 31.0);
                    let dst2 = rect_f(0.0, 0.0, 160.0, 16.0);
                    unsafe {
                        // Шаг 1: Сбор нижнего среза ауры + прокручиваемого списка в 640x62 (~2x)
                        bc.rt0.BeginDraw();
                        bc.rt0.Clear(Some(&rgba(4, 4, 8, 1.0)));
                        if let Some(ref aura_bmp) = aura_bmp_opt {
                            let aura_y0 = 160.0 * (y0 / win_h.max(1.0)).clamp(0.0, 0.98);
                            let aura_src = rect_f(0.0, aura_y0, 256.0, (160.0 - aura_y0).max(1.0));
                            bc.rt0.DrawBitmap(
                                aura_bmp,
                                Some(&dst0),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                Some(&aura_src),
                            );
                        }
                        if let Some(ref scene_bmp) = scene_bmp_opt {
                            let safe_w = (win_w - 0.5).max(1.0);
                            let safe_h = (strip_h.min(win_h - y0) - 0.5).max(1.0);
                            let src_scene = rect_f(0.0, y0, safe_w, safe_h);
                            bc.rt0.DrawBitmap(
                                scene_bmp,
                                Some(&dst0),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                Some(&src_scene),
                            );
                        }
                        let _ = bc.rt0.EndDraw(None, None);

                        // Шаг 2: 640x62 -> 320x31
                        bc.rt1.BeginDraw();
                        let src0 = rect_f(0.5, 0.5, 639.0, 61.0);
                        bc.rt1.DrawBitmap(
                            &bc.bmp0,
                            Some(&dst1),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&src0),
                        );
                        let _ = bc.rt1.EndDraw(None, None);

                        // Шаг 3: 320x31 -> 160x16
                        bc.rt2.BeginDraw();
                        let src1 = rect_f(0.5, 0.5, 319.0, 30.0);
                        bc.rt2.DrawBitmap(
                            &bc.bmp1,
                            Some(&dst2),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&src1),
                        );
                        let _ = bc.rt2.EndDraw(None, None);

                        // Шаг 4: Dual-Kawase апсемпл 160x16 -> 320x31
                        bc.rt1.BeginDraw();
                        let up2 = rect_f(0.35, 0.35, 159.3, 15.3);
                        bc.rt1.DrawBitmap(
                            &bc.bmp2,
                            Some(&dst1),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&up2),
                        );
                        let _ = bc.rt1.EndDraw(None, None);

                        // Шаг 5: Dual-Kawase апсемпл 320x31 -> 640x62
                        bc.rt0.BeginDraw();
                        let up1 = rect_f(0.35, 0.35, 319.3, 30.3);
                        bc.rt0.DrawBitmap(
                            &bc.bmp1,
                            Some(&dst0),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&up1),
                        );
                        if bc.rt0.EndDraw(None, None).is_ok() {
                            bc.last_scene_hash = scene_hash;
                            bc.last_aura_seq = aura_seq;
                            bc.valid = true;
                        }
                    }
                }
                Some(bc.bmp0.clone())
            } else {
                None
            }
        };

        let strip_rect = rect_f(0.0, y0, win_w, strip_h);
        unsafe {
            self.dock_mask_brush.SetStartPoint(pt2(0.0, y0));
            self.dock_mask_brush.SetEndPoint(pt2(0.0, win_h));
            self.dock_tint_brush.SetStartPoint(pt2(0.0, y0));
            self.dock_tint_brush.SetEndPoint(pt2(0.0, win_h));

            let Ok(mask_brush) = self
                .dock_mask_brush
                .cast::<windows::Win32::Graphics::Direct2D::ID2D1Brush>()
            else {
                return;
            };
            let mut params = D2D1_LAYER_PARAMETERS {
                contentBounds: strip_rect,
                geometricMask: std::mem::ManuallyDrop::new(None),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(Some(mask_brush)),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.rt().PushLayer(&params, &self.layers_pool[0]);
            // Освобождаем временную COM-ссылку кисти маски сразу после PushLayer!
            std::mem::ManuallyDrop::drop(&mut params.opacityBrush);

            if let Some(ref blur_bmp) = blurred_bmp_opt {
                self.rt().DrawBitmap(
                    blur_bmp,
                    Some(&strip_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            self.rt().FillRectangle(&strip_rect, &self.dock_tint_brush);
        }

        if waves_enabled {
            let wave_rect = rect_f(0.0, (win_h - 94.0).max(y0), win_w, 94.0_f32.min(strip_h));
            self.draw_audio_waves(
                factories,
                wave_rect,
                pal,
                wave_phase,
                smooth_amp,
                vibrancy_norm,
            );
        }

        self.pop_layer();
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
            self.rt().PushLayer(&params, layer);
        }
    }

    pub fn pop_layer(&self) {
        unsafe {
            self.rt().PopLayer();
        }
    }

    pub fn push_clip(&self, bounds: D2D_RECT_F) {
        unsafe {
            self.rt()
                .PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    pub fn pop_clip(&self) {
        unsafe {
            self.rt().PopAxisAlignedClip();
        }
    }

    /// Возвращает текстуру обложки за `O(1)` из HashMap и прогресс её мягкого появления (`0.0..=1.0` за `210 мс`).
    pub fn get_bitmap_with_fade(&self, key: &str) -> Option<(ID2D1Bitmap, f32)> {
        self.bitmaps_map.get(key).map(|(bmp, t0)| {
            let fade = (t0.elapsed().as_secs_f32() / 0.21).clamp(0.08, 1.0);
            (bmp.clone(), ease_out_cubic(fade))
        })
    }

    pub fn has_fading_bitmaps(&self) -> bool {
        self.bitmaps_map
            .values()
            .any(|(_, t0)| t0.elapsed().as_secs_f32() < 0.22)
    }

    pub fn upload_premultiplied_bgra_bitmap(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) {
        self.upload_premultiplied_bgra_bitmap_inner(key, width, height, bgra, false);
    }

    pub fn upload_premultiplied_bgra_bitmap_ready(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) {
        self.upload_premultiplied_bgra_bitmap_inner(key, width, height, bgra, true);
    }

    fn upload_premultiplied_bgra_bitmap_inner(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        bgra: &[u8],
        ready_immediately: bool,
    ) {
        self.pending_urls.borrow_mut().remove(&key);
        self.invalidate_scene_cache();
        if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
            return;
        }
        if self.bitmaps_map.contains_key(&key) {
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
            self.root_rt.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(bgra.as_ptr() as *const c_void),
                width * 4,
                &props,
            )
        };
        if let Ok(bmp) = bmp_res {
            while self.bitmaps_order.len() >= MAX_BITMAP_LRU {
                if let Some(evicted) = self.bitmaps_order.pop_front() {
                    self.bitmaps_map.remove(&evicted);
                }
            }
            let stamp = if ready_immediately {
                Instant::now()
                    .checked_sub(std::time::Duration::from_secs(2))
                    .unwrap_or_else(Instant::now)
            } else {
                Instant::now()
            };
            self.bitmaps_order.push_back(key.clone());
            self.bitmaps_map.insert(key, (bmp, stamp));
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
            self.rt().FillRoundedRectangle(&rr, &self.brush);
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
            self.rt()
                .DrawRoundedRectangle(&rr, &self.brush, width, &self.round_stroke);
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
            self.rt().FillEllipse(&el, &self.brush);
        }
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, radius: f32, width: f32, c: D2D1_COLOR_F) {
        self.set_color(c);
        let el = D2D1_ELLIPSE {
            point: pt2(cx, cy),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.rt()
                .DrawEllipse(&el, &self.brush, width, &self.round_stroke);
        }
    }

    pub fn draw_line(&self, p0: D2D_POINT_2F, p1: D2D_POINT_2F, width: f32, c: D2D1_COLOR_F) {
        self.set_color(c);
        unsafe {
            self.rt()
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
            self.rt().FillRoundedRectangle(&rr, &self.brand_brush);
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
                self.rt().FillRoundedRectangle(&rr, &self.white_sheen_brush);
            }
        }
        self.stroke_round(r, radius, 1.0, border_col);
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
        let Ok(b0) = create_radial_brush(&self.root_rt, pal[0]) else {
            return;
        };
        let Ok(b1) = create_radial_brush(&self.root_rt, pal[1]) else {
            return;
        };
        let Ok(b2) = create_radial_brush(&self.root_rt, pal[2]) else {
            return;
        };
        let Ok(wg) = create_linear_brush(
            &self.root_rt,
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

    /// Рисует локальное радиальное свечение (для карточек и ореола обложки) с переиспользованием GPU-кисти!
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
                self.rt().FillRectangle(&bounds, b);
            }
        }
    }

    /// Рисует 3 плавных градиентных слоя аудио-волн с точными целочисленными гармониками фазы (абсолютно бесшовный цикл!).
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

        let steps = ((w / 16.0).ceil() as usize).clamp(18, 96);
        for layer in 0..3 {
            let lf = layer as f32;
            let layer_alpha = ((0.54 - lf * 0.13) * base_opacity).clamp(0.0, 1.0);
            unsafe {
                cached.wave_grad.SetOpacity(layer_alpha);
                let Ok(geom): Result<ID2D1PathGeometry, _> = factories.d2d.CreatePathGeometry()
                else {
                    continue;
                };
                let Ok(sink) = geom.Open() else {
                    continue;
                };

                let base_y = dock_rect.bottom - 23.0 - lf * 6.5;

                sink.BeginFigure(pt2(dock_rect.left, dock_rect.bottom), D2D1_FIGURE_BEGIN_FILLED);
                for s in 0..=steps {
                    let ratio = (s as f32) / (steps as f32);
                    let x = dock_rect.left + ratio * w;
                    let y = base_y + eval_wave_offset_y(layer, ratio, w, wave_phase, smooth_amp);
                    sink.AddLine(pt2(x, y));
                }
                sink.AddLine(pt2(dock_rect.right, dock_rect.bottom));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    self.rt().FillGeometry(&geom, &cached.wave_grad, None);
                }
            }
        }
    }

    pub fn draw_bitmap(&self, bmp: &ID2D1Bitmap, dst: D2D_RECT_F, alpha: f32) {
        if alpha <= 0.005 {
            return;
        }
        unsafe {
            self.rt().DrawBitmap(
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
        // Включаем цветные шрифты ТОЛЬКО если в строке реально есть эмодзи (например, в названии трека),
        // чтобы обычные ASCII/кириллические подписи рендерились в разы быстрее на ГП и без квадратных плашек!
        let has_emoji = text.chars().any(|ch| (ch as u32) >= 0x2600);
        let opts = if has_emoji {
            D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT
        } else {
            D2D1_DRAW_TEXT_OPTIONS_CLIP
        };
        unsafe {
            let alignment = match align {
                0 => DWRITE_TEXT_ALIGNMENT_CENTER,
                1 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            };
            let _ = fmt.SetTextAlignment(alignment);
            self.rt()
                .DrawText(&utf16, fmt, &rect, &self.brush, opts, Default::default());
            if align != -1 {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            }
        }
    }

    /// Отрисовка современных векторных иконок плеера и навигации на чистом Direct2D (чёткие при любом масштабе DPI, 0 эмодзи-заглушек!).
    pub fn draw_vector_icon(
        &self,
        factories: &D2dSharedFactories,
        icon: VectorIcon,
        cx: f32,
        cy: f32,
        scale: f32,
        color: D2D1_COLOR_F,
    ) {
        let s = scale;
        let sw = (1.65 * s).max(1.2);
        match icon {
            VectorIcon::Shuffle => {
                // Переплетённые S-ленты Безье с острыми наконечниками (стиль iOS Apple Music / VK Music)
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            // Нижняя-левая -> верхняя-правая лента
                            sink.BeginFigure(pt2(cx - 6.8 * s, cy + 3.8 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx - 1.8 * s, cy + 3.8 * s),
                                point2: pt2(cx + 0.6 * s, cy - 3.8 * s),
                                point3: pt2(cx + 6.2 * s, cy - 3.8 * s),
                            });
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            // Верхняя-левая -> нижняя-правая лента
                            sink.BeginFigure(pt2(cx - 6.8 * s, cy - 3.8 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx - 1.8 * s, cy - 3.8 * s),
                                point2: pt2(cx + 0.6 * s, cy + 3.8 * s),
                                point3: pt2(cx + 6.2 * s, cy + 3.8 * s),
                            });
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            // Верхний наконечник
                            sink.BeginFigure(pt2(cx + 3.8 * s, cy - 6.1 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddLine(pt2(cx + 6.6 * s, cy - 3.8 * s));
                            sink.AddLine(pt2(cx + 3.8 * s, cy - 1.5 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            // Нижний наконечник
                            sink.BeginFigure(pt2(cx + 3.8 * s, cy + 1.5 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddLine(pt2(cx + 6.6 * s, cy + 3.8 * s));
                            sink.AddLine(pt2(cx + 3.8 * s, cy + 6.1 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt()
                                    .DrawGeometry(&geom, &self.brush, sw, &self.round_stroke);
                            }
                        }
                    }
                }
            }

            VectorIcon::Repeat => {
                // Замкнутый капсульный контур повтора с двумя встречными стрелками
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            // Верхняя дуга вправо
                            sink.BeginFigure(pt2(cx - 6.4 * s, cy - 0.8 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx - 6.4 * s, cy - 3.8 * s),
                                point2: pt2(cx - 4.8 * s, cy - 4.4 * s),
                                point3: pt2(cx - 2.2 * s, cy - 4.4 * s),
                            });
                            sink.AddLine(pt2(cx + 5.8 * s, cy - 4.4 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            // Верхний наконечник
                            sink.BeginFigure(pt2(cx + 3.4 * s, cy - 6.7 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddLine(pt2(cx + 6.2 * s, cy - 4.4 * s));
                            sink.AddLine(pt2(cx + 3.4 * s, cy - 2.1 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            // Нижняя дуга влево
                            sink.BeginFigure(pt2(cx + 6.4 * s, cy + 0.8 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx + 6.4 * s, cy + 3.8 * s),
                                point2: pt2(cx + 4.8 * s, cy + 4.4 * s),
                                point3: pt2(cx + 2.2 * s, cy + 4.4 * s),
                            });
                            sink.AddLine(pt2(cx - 5.8 * s, cy + 4.4 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            // Нижний наконечник
                            sink.BeginFigure(pt2(cx - 3.4 * s, cy + 2.1 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddLine(pt2(cx - 6.2 * s, cy + 4.4 * s));
                            sink.AddLine(pt2(cx - 3.4 * s, cy + 6.7 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt()
                                    .DrawGeometry(&geom, &self.brush, sw, &self.round_stroke);
                            }
                        }
                    }
                }
            }

            VectorIcon::RewindArc | VectorIcon::ForwardArc => {
                // Круговая стрелка перемотки (-15 / +30) в стиле iOS Музыки / Подкастов
                let is_fwd = matches!(icon, VectorIcon::ForwardArc);
                let r = 8.4 * s;
                let a_start: f32 = -std::f32::consts::FRAC_PI_2;
                let a_end: f32 = if is_fwd {
                    a_start + 5.05
                } else {
                    a_start - 5.05
                };
                let p0 = pt2(cx + r * a_start.cos(), cy + r * a_start.sin());
                let p1 = pt2(cx + r * a_end.cos(), cy + r * a_end.sin());
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: p1,
                                size: D2D_SIZE_F {
                                    width: r,
                                    height: r,
                                },
                                rotationAngle: 0.0,
                                sweepDirection: if is_fwd {
                                    D2D1_SWEEP_DIRECTION_CLOCKWISE
                                } else {
                                    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                                },
                                arcSize: D2D1_ARC_SIZE_LARGE,
                            });
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            let dir = if is_fwd { 1.0 } else { -1.0 };
                            sink.BeginFigure(
                                pt2(cx - 2.2 * dir * s, cy - r - 2.3 * s),
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddLine(pt2(cx + 1.2 * dir * s, cy - r));
                            sink.AddLine(pt2(cx - 2.2 * dir * s, cy - r + 2.3 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt().DrawGeometry(
                                    &geom,
                                    &self.brush,
                                    (1.45 * s).max(1.15),
                                    &self.round_stroke,
                                );
                            }
                        }
                    }
                }
            }

            VectorIcon::SleepMoon => {
                // Изящный полумесяц таймера сна + мерцающая искра
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            let r_out = 6.2 * s;
                            let r_in = 5.2 * s;
                            let top_pt = pt2(cx + 0.8 * s, cy - 5.8 * s);
                            let bot_pt = pt2(cx + 4.8 * s, cy + 3.8 * s);
                            sink.BeginFigure(top_pt, D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: bot_pt,
                                size: D2D_SIZE_F {
                                    width: r_out,
                                    height: r_out,
                                },
                                rotationAngle: 0.0,
                                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                                arcSize: D2D1_ARC_SIZE_LARGE,
                            });
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: top_pt,
                                size: D2D_SIZE_F {
                                    width: r_in,
                                    height: r_in,
                                },
                                rotationAngle: 0.0,
                                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                                arcSize: D2D1_ARC_SIZE_SMALL,
                            });
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt().FillGeometry(&geom, &self.brush, None);
                            }
                        }
                    }
                }
                // Маленькая 4-лучевая звезда рядом с полумесяцем
                let sx = cx + 4.2 * s;
                let sy = cy - 3.6 * s;
                self.draw_line(pt2(sx - 1.9 * s, sy), pt2(sx + 1.9 * s, sy), 1.2 * s, color);
                self.draw_line(pt2(sx, sy - 1.9 * s), pt2(sx, sy + 1.9 * s), 1.2 * s, color);
            }

            VectorIcon::VolumeMute | VectorIcon::VolumeLow | VectorIcon::VolumeHigh => {
                // Конус динамика + звуковые дуги (или крестик при Mute)
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(pt2(cx - 6.2 * s, cy - 2.3 * s), D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddLine(pt2(cx - 3.3 * s, cy - 2.3 * s));
                            sink.AddLine(pt2(cx + 0.4 * s, cy - 5.6 * s));
                            sink.AddLine(pt2(cx + 0.4 * s, cy + 5.6 * s));
                            sink.AddLine(pt2(cx - 3.3 * s, cy + 2.3 * s));
                            sink.AddLine(pt2(cx - 6.2 * s, cy + 2.3 * s));
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt().FillGeometry(&geom, &self.brush, None);
                            }
                        }
                    }
                }
                if matches!(icon, VectorIcon::VolumeMute) {
                    self.draw_line(
                        pt2(cx + 2.6 * s, cy - 2.6 * s),
                        pt2(cx + 6.6 * s, cy + 2.6 * s),
                        1.55 * s,
                        rgba(251, 113, 133, color.a),
                    );
                    self.draw_line(
                        pt2(cx + 6.6 * s, cy - 2.6 * s),
                        pt2(cx + 2.6 * s, cy + 2.6 * s),
                        1.55 * s,
                        rgba(251, 113, 133, color.a),
                    );
                } else {
                    self.draw_arc_stroke(
                        factories,
                        cx + 0.5 * s,
                        cy,
                        3.5 * s,
                        -0.85,
                        0.85,
                        1.5 * s,
                        color,
                    );
                    if matches!(icon, VectorIcon::VolumeHigh) {
                        self.draw_arc_stroke(
                            factories,
                            cx + 0.5 * s,
                            cy,
                            6.2 * s,
                            -0.92,
                            0.92,
                            1.5 * s,
                            color,
                        );
                    }
                }
            }

            VectorIcon::Search => {
                self.stroke_circle(cx - 1.3 * s, cy - 1.3 * s, 4.6 * s, sw, color);
                self.draw_line(
                    pt2(cx + 2.1 * s, cy + 2.1 * s),
                    pt2(cx + 5.8 * s, cy + 5.8 * s),
                    sw,
                    color,
                );
            }

            VectorIcon::ChevronLeft | VectorIcon::ChevronRight => {
                let dir = if matches!(icon, VectorIcon::ChevronRight) {
                    1.0
                } else {
                    -1.0
                };
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(
                                pt2(cx - 2.2 * dir * s, cy - 4.8 * s),
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddLine(pt2(cx + 2.6 * dir * s, cy));
                            sink.AddLine(pt2(cx - 2.2 * dir * s, cy + 4.8 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt()
                                    .DrawGeometry(&geom, &self.brush, sw, &self.round_stroke);
                            }
                        }
                    }
                }
            }

            VectorIcon::Refresh => {
                self.draw_arc_stroke(factories, cx, cy, 5.2 * s, -1.1, 4.1, sw, color);
                self.draw_line(
                    pt2(cx + 2.4 * s, cy - 4.6 * s),
                    pt2(cx + 5.5 * s, cy - 4.2 * s),
                    sw,
                    color,
                );
                self.draw_line(
                    pt2(cx + 5.5 * s, cy - 4.2 * s),
                    pt2(cx + 4.6 * s, cy - 1.2 * s),
                    sw,
                    color,
                );
            }

            VectorIcon::SettingsSliders => {
                // Современные 2-полосные эквалайзер-слайдеры настроек (вместо шестерёнки)
                self.draw_line(
                    pt2(cx - 6.2 * s, cy - 3.2 * s),
                    pt2(cx + 6.2 * s, cy - 3.2 * s),
                    1.55 * s,
                    color,
                );
                self.fill_circle(cx + 2.2 * s, cy - 3.2 * s, 2.3 * s, color);

                self.draw_line(
                    pt2(cx - 6.2 * s, cy + 3.2 * s),
                    pt2(cx + 6.2 * s, cy + 3.2 * s),
                    1.55 * s,
                    color,
                );
                self.fill_circle(cx - 2.2 * s, cy + 3.2 * s, 2.3 * s, color);
            }

            VectorIcon::MiniPip => {
                self.stroke_round(
                    rect_f(cx - 6.5 * s, cy - 5.0 * s, 13.0 * s, 10.0 * s),
                    2.4 * s,
                    1.45 * s,
                    color,
                );
                self.fill_round(
                    rect_f(cx - 0.2 * s, cy - 0.3 * s, 5.4 * s, 4.1 * s),
                    1.3 * s,
                    color,
                );
            }

            VectorIcon::TrayDown => {
                self.draw_line(pt2(cx, cy - 5.2 * s), pt2(cx, cy + 2.6 * s), sw, color);
                self.draw_line(
                    pt2(cx - 3.4 * s, cy - 0.6 * s),
                    pt2(cx, cy + 2.9 * s),
                    sw,
                    color,
                );
                self.draw_line(
                    pt2(cx + 3.4 * s, cy - 0.6 * s),
                    pt2(cx, cy + 2.9 * s),
                    sw,
                    color,
                );
                self.draw_line(
                    pt2(cx - 5.0 * s, cy + 5.2 * s),
                    pt2(cx + 5.0 * s, cy + 5.2 * s),
                    sw,
                    color,
                );
            }

            VectorIcon::WinMinimize => {
                self.draw_line(pt2(cx - 5.2 * s, cy), pt2(cx + 5.2 * s, cy), 1.5 * s, color);
            }

            VectorIcon::WinMaximize => {
                self.stroke_round(
                    rect_f(cx - 4.8 * s, cy - 4.8 * s, 9.6 * s, 9.6 * s),
                    1.8 * s,
                    1.45 * s,
                    color,
                );
            }

            VectorIcon::WinRestore => {
                self.stroke_round(
                    rect_f(cx - 5.2 * s, cy - 2.4 * s, 7.8 * s, 7.8 * s),
                    1.5 * s,
                    1.4 * s,
                    color,
                );
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(
                                pt2(cx - 2.2 * s, cy - 2.6 * s),
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddLine(pt2(cx - 2.2 * s, cy - 5.0 * s));
                            sink.AddLine(pt2(cx + 5.0 * s, cy - 5.0 * s));
                            sink.AddLine(pt2(cx + 5.0 * s, cy + 2.2 * s));
                            sink.AddLine(pt2(cx + 2.8 * s, cy + 2.2 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt()
                                    .DrawGeometry(&geom, &self.brush, 1.35 * s, &self.round_stroke);
                            }
                        }
                    }
                }
            }

            VectorIcon::WinClose => {
                self.draw_line(
                    pt2(cx - 4.6 * s, cy - 4.6 * s),
                    pt2(cx + 4.6 * s, cy + 4.6 * s),
                    1.55 * s,
                    color,
                );
                self.draw_line(
                    pt2(cx + 4.6 * s, cy - 4.6 * s),
                    pt2(cx - 4.6 * s, cy + 4.6 * s),
                    1.55 * s,
                    color,
                );
            }

            VectorIcon::NavHome => {
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(pt2(cx - 6.0 * s, cy - 0.4 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddLine(pt2(cx, cy - 5.8 * s));
                            sink.AddLine(pt2(cx + 6.0 * s, cy - 0.4 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);

                            sink.BeginFigure(pt2(cx - 4.2 * s, cy - 1.2 * s), D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddLine(pt2(cx - 4.2 * s, cy + 5.4 * s));
                            sink.AddLine(pt2(cx + 4.2 * s, cy + 5.4 * s));
                            sink.AddLine(pt2(cx + 4.2 * s, cy - 1.2 * s));
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt()
                                    .DrawGeometry(&geom, &self.brush, sw, &self.round_stroke);
                            }
                        }
                    }
                }
            }

            VectorIcon::NavMusic => {
                self.draw_line(
                    pt2(cx - 2.2 * s, cy + 3.8 * s),
                    pt2(cx - 2.2 * s, cy - 4.8 * s),
                    sw,
                    color,
                );
                self.draw_line(
                    pt2(cx + 4.6 * s, cy + 2.4 * s),
                    pt2(cx + 4.6 * s, cy - 6.0 * s),
                    sw,
                    color,
                );
                self.draw_line(
                    pt2(cx - 2.2 * s, cy - 4.8 * s),
                    pt2(cx + 4.6 * s, cy - 6.0 * s),
                    sw * 1.15,
                    color,
                );
                self.fill_circle(cx - 3.9 * s, cy + 4.1 * s, 2.3 * s, color);
                self.fill_circle(cx + 2.9 * s, cy + 2.8 * s, 2.3 * s, color);
            }

            VectorIcon::NavCompass => {
                self.stroke_circle(cx, cy, 5.8 * s, sw, color);
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(pt2(cx + 2.6 * s, cy - 2.6 * s), D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddLine(pt2(cx + 0.9 * s, cy + 0.9 * s));
                            sink.AddLine(pt2(cx - 2.6 * s, cy + 2.6 * s));
                            sink.AddLine(pt2(cx - 0.9 * s, cy - 0.9 * s));
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt().FillGeometry(&geom, &self.brush, None);
                            }
                        }
                    }
                }
            }

            VectorIcon::NavSparkle => {
                unsafe {
                    if let Ok(geom) = factories.d2d.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(pt2(cx, cy - 6.2 * s), D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx + 0.6 * s, cy - 1.6 * s),
                                point2: pt2(cx + 1.6 * s, cy - 0.6 * s),
                                point3: pt2(cx + 6.2 * s, cy),
                            });
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx + 1.6 * s, cy + 0.6 * s),
                                point2: pt2(cx + 0.6 * s, cy + 1.6 * s),
                                point3: pt2(cx, cy + 6.2 * s),
                            });
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx - 0.6 * s, cy + 1.6 * s),
                                point2: pt2(cx - 1.6 * s, cy + 0.6 * s),
                                point3: pt2(cx - 6.2 * s, cy),
                            });
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(cx - 1.6 * s, cy - 0.6 * s),
                                point2: pt2(cx - 0.6 * s, cy - 1.6 * s),
                                point3: pt2(cx, cy - 6.2 * s),
                            });
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            if sink.Close().is_ok() {
                                self.set_color(color);
                                self.rt().FillGeometry(&geom, &self.brush, None);
                            }
                        }
                    }
                }
            }

            VectorIcon::NavPodcast => {
                self.stroke_round(
                    rect_f(cx - 2.3 * s, cy - 6.0 * s, 4.6 * s, 7.6 * s),
                    2.3 * s,
                    sw,
                    color,
                );
                self.draw_arc_stroke(
                    factories,
                    cx,
                    cy - 1.4 * s,
                    4.8 * s,
                    0.15,
                    std::f32::consts::PI - 0.15,
                    sw,
                    color,
                );
                self.draw_line(pt2(cx, cy + 3.4 * s), pt2(cx, cy + 6.0 * s), sw, color);
                self.draw_line(
                    pt2(cx - 2.6 * s, cy + 6.0 * s),
                    pt2(cx + 2.6 * s, cy + 6.0 * s),
                    sw,
                    color,
                );
            }

            VectorIcon::NavRadio => {
                self.fill_circle(cx, cy, 1.9 * s, color);
                self.draw_arc_stroke(factories, cx, cy, 4.0 * s, -0.85, 0.85, sw, color);
                self.draw_arc_stroke(
                    factories,
                    cx,
                    cy,
                    4.0 * s,
                    std::f32::consts::PI - 0.85,
                    std::f32::consts::PI + 0.85,
                    sw,
                    color,
                );
                self.draw_arc_stroke(factories, cx, cy, 6.4 * s, -0.92, 0.92, sw * 0.9, color);
                self.draw_arc_stroke(
                    factories,
                    cx,
                    cy,
                    6.4 * s,
                    std::f32::consts::PI - 0.92,
                    std::f32::consts::PI + 0.92,
                    sw * 0.9,
                    color,
                );
            }

            VectorIcon::NavShortcut => {
                self.draw_line(pt2(cx, cy - 5.2 * s), pt2(cx, cy + 2.4 * s), sw, color);
                self.draw_line(
                    pt2(cx - 3.2 * s, cy - 0.6 * s),
                    pt2(cx, cy + 2.7 * s),
                    sw,
                    color,
                );
                self.draw_line(
                    pt2(cx + 3.2 * s, cy - 0.6 * s),
                    pt2(cx, cy + 2.7 * s),
                    sw,
                    color,
                );
                self.stroke_round(
                    rect_f(cx - 5.4 * s, cy + 3.8 * s, 10.8 * s, 2.0 * s),
                    1.0 * s,
                    1.2 * s,
                    color,
                );
            }

            VectorIcon::NavAccount => {
                self.stroke_circle(cx, cy - 2.6 * s, 2.6 * s, sw, color);
                self.draw_arc_stroke(
                    factories,
                    cx,
                    cy + 6.4 * s,
                    5.2 * s,
                    std::f32::consts::PI + 0.42,
                    std::f32::consts::TAU - 0.42,
                    sw,
                    color,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_arc_stroke(
        &self,
        factories: &D2dSharedFactories,
        cx: f32,
        cy: f32,
        radius: f32,
        a0: f32,
        a1: f32,
        stroke_w: f32,
        color: D2D1_COLOR_F,
    ) {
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
                arcSize: if (a1 - a0).abs() > std::f32::consts::PI {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.rt()
                    .DrawGeometry(&geom, &self.brush, stroke_w, &self.round_stroke);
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
        self.draw_arc_stroke(
            factories,
            cx,
            cy,
            radius,
            angle_rad,
            angle_rad + 2.25,
            stroke_w,
            color,
        );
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
                    self.rt().FillGeometry(&geom, &self.brush, None);
                } else {
                    self.rt()
                        .DrawGeometry(&geom, &self.brush, 1.55, &self.round_stroke);
                }
            }
        }
    }

    pub fn draw_play_triangle(
        &self,
        factories: &D2dSharedFactories,
        cx: f32,
        cy: f32,
        r: f32,
        color: D2D1_COLOR_F,
    ) {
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
                self.rt().FillGeometry(&geom, &self.brush, None);
            }
        }
    }

    pub fn draw_pause_bars(&self, cx: f32, cy: f32, h: f32, color: D2D1_COLOR_F) {
        let bw = (h * 0.24).max(2.6);
        let gap = (h * 0.22).max(2.4);
        self.fill_round(rect_f(cx - gap * 0.5 - bw, cy - h * 0.5, bw, h), 1.4, color);
        self.fill_round(rect_f(cx + gap * 0.5, cy - h * 0.5, bw, h), 1.4, color);
    }

    /// Анимированный мини-эквалайзер поверх играющего трека или карточки VK Микс (строго целочисленная гармоника `3x`).
    pub fn draw_live_eq_bars(&self, cx: f32, cy: f32, phase: f32, color: D2D1_COLOR_F) {
        let bar_w = 2.6;
        let step = 4.6;
        for i in 0..4 {
            let fi = i as f32;
            let wave = (phase * 3.0 + fi * 1.15).sin().abs();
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
                        self.rt().FillGeometry(&geom, &self.brush, None);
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
                0.52 + 0.58 * ((ph * 2.0 + (idx as f32) * 0.85).sin().abs())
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

/// Чистая периодическая формула вертикального смещения аудио-волны: `eval_wave_offset_y(..., 0.0) == eval_wave_offset_y(..., TAU)`.
#[inline]
pub fn eval_wave_offset_y(
    layer: usize,
    ratio: f32,
    width: f32,
    wave_phase: f32,
    smooth_amp: f32,
) -> f32 {
    let lf = layer as f32;
    let max_amp = 14.5 - lf * 3.0;
    let amp = 2.6 + (max_amp - 2.6) * smooth_amp;
    let freq = 0.0072 + lf * 0.0027;
    let k1 = (layer + 1) as f32; // 1.0, 2.0, 3.0 — точные целые гармоники
    let k2 = (layer + 2) as f32; // 2.0, 3.0, 4.0 — точные целые гармоники
    let dx = ratio * width;
    let env = (ratio * std::f32::consts::PI).sin();
    ((dx * freq + wave_phase * k1 + lf * 1.75).sin() * amp
        + (dx * freq * 1.85 - wave_phase * k2 + lf * 0.9).cos() * (amp * 0.46))
        * env
}

pub fn wic_bitmap_to_rgba_image(
    wic_bmp: &IWICBitmap,
    width: u32,
    height: u32,
) -> Result<image::RgbaImage, String> {
    let mut bgra = vec![0u8; (width * height * 4) as usize];
    unsafe {
        wic_bmp
            .CopyPixels(std::ptr::null(), width * 4, &mut bgra)
            .map_err(|e| format!("WIC CopyPixels: {e}"))?;
    }
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    image::RgbaImage::from_raw(width, height, bgra)
        .ok_or_else(|| "Invalid RGBA buffer dimensions".to_string())
}

fn create_linear_brush(
    rt: &ID2D1RenderTarget,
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
    rt: &ID2D1RenderTarget,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wave_periodic_continuity_at_tau() {
        let tau = std::f32::consts::TAU;
        for layer in 0..3 {
            for step in 0..=32 {
                let ratio = (step as f32) / 32.0;
                let y0 = eval_wave_offset_y(layer, ratio, 1280.0, 0.0, 0.85);
                let y_tau = eval_wave_offset_y(layer, ratio, 1280.0, tau, 0.85);
                assert!(
                    (y0 - y_tau).abs() < 1e-4,
                    "wave discontinuity at TAU on layer={layer}, ratio={ratio}: y0={y0}, y_tau={y_tau}"
                );
            }
        }
    }
}
