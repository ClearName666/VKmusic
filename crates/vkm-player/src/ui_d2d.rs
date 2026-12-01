use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use tao::keyboard::{Key, KeyCode, ModifiersState};
use tao::platform::windows::WindowExtWindows;
use tao::window::{ResizeDirection, Window};
use vkm_core::palette::RgbTriplet;
use vkm_core::state::{FxSettings, APP_VERSION};
use vkm_core::updater::UpdateStatePayload;
use vkm_core::vk_api::{SectionKind, VkPlaylist, VkSectionView, VkTrack};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::d2d_kit::{
    pt2, pt_in_rect, rect_f, rgba, D2dSharedFactories, EndDrawOutcome, HwndCanvas,
};

#[derive(Debug, Clone)]
pub enum UiAction {
    Navigate(SectionKind),
    NavBack,
    NavForward,
    ReloadSection,
    StartVkMix,
    PlaySectionTrack(usize),
    ToggleTrackLike(usize),
    OpenPlaylist(VkPlaylist),
    TogglePlay,
    PrevTrack,
    NextTrack,
    SeekSeconds(f64),
    SeekRelative(f64),
    ToggleCurrentLike,
    ToggleShuffle,
    ToggleRepeat,
    CycleSpeed,
    CycleSleepTimer,
    ToggleMute,
    SetVolume(f64),
    SetFx(FxSettings),
    ClearCache,
    OpenLogFile,
    CheckUpdates,
    InstallUpdate,
    CreateDesktopShortcut,
    LoginOrSwitchAccount,
    DragWindow,
    ResizeWindow(ResizeDirection),
    MinimizeWindow,
    ToggleMaximize,
    HideToTray,
    ToggleMiniMode,
}

#[derive(Clone)]
enum HitTarget {
    Action(UiAction),
    OpenSettings,
    CloseSettings,
    DismissUpdateBanner,
    FocusSearch,
    ClearSearch,
    SubmitSearch,
    SubbarChip(usize),
    SeekBar(D2D_RECT_F),
    VolumeBar(D2D_RECT_F),
    VibrancyBar(D2D_RECT_F),
    ScrollbarTrack(D2D_RECT_F),
}

#[derive(Clone, Copy, PartialEq)]
enum ActiveDrag {
    None,
    Seek(D2D_RECT_F),
    Volume(D2D_RECT_F),
    Vibrancy(D2D_RECT_F),
    Scrollbar(D2D_RECT_F),
}

pub struct PlayerViewModel<'a> {
    pub active_kind: &'a SectionKind,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub section: Option<&'a VkSectionView>,
    pub is_loading_section: bool,
    pub section_error: Option<&'a str>,
    pub has_session: bool,
    pub is_online: bool,
    pub reconnected_flash: bool,
    pub current_track: Option<&'a VkTrack>,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub pos_secs: f64,
    pub dur_secs: f64,
    pub volume: f64,
    pub muted: bool,
    pub playback_rate: f64,
    pub shuffle: bool,
    pub repeat: bool,
    pub sleep_minutes_left: Option<u32>,
    pub fx: FxSettings,
    pub cache_size_label: &'a str,
    pub update_state: Option<&'a UpdateStatePayload>,
    pub is_mini_mode: bool,
    pub is_win10: bool,
}

pub struct UiD2dState {
    canvas: Option<HwndCanvas>,
    hits: Vec<(D2D_RECT_F, HitTarget)>,
    cursor_x: f32,
    cursor_y: f32,
    modifiers: ModifiersState,
    active_drag: ActiveDrag,
    drag_seek_ratio: f32,
    seek_guard_until: Option<Instant>,
    committed_seek_secs: f64,

    // Поиск с полной поддержкой кириллицы, UTF-8 границ, выделения и буфера обмена
    pub search_query: String,
    search_cursor_byte: usize,
    pub search_focused: bool,
    last_search_base: String,
    pub subbar_chips: Vec<(String, String)>,
    pub active_chip_idx: usize,

    // Инерционный виртуализированный скролл центральной сцены
    pub scroll_y: f32,
    pub target_scroll_y: f32,
    max_scroll_y: f32,

    // Настройки, тосты и баннеры
    pub settings_open: bool,
    pub update_banner_dismissed: bool,
    toast_text: String,
    toast_until: Option<Instant>,
    last_titlebar_click: Option<Instant>,

    // Плавные анимации Direct2D (60-144 FPS, 0 зависаний после трея!)
    current_palette: [[f32; 3]; 3],
    target_palette: [[f32; 3]; 3],
    pub wave_phase: f32,
    pub aura_phase: f32,
    smooth_wave_amp: f32,
    loader_phase: f32,
    caret_phase: f32,
    last_frame_instant: Option<Instant>,

    // Двойной буфер кроссфейда обложки
    cur_cover_url: String,
    prev_cover_url: String,
    cover_fade: f32,
}

impl UiD2dState {
    pub fn new(initial_palette: RgbTriplet) -> Self {
        let pal_f = palette_to_f32(initial_palette);
        Self {
            canvas: None,
            hits: Vec::with_capacity(96),
            cursor_x: -100.0,
            cursor_y: -100.0,
            modifiers: ModifiersState::empty(),
            active_drag: ActiveDrag::None,
            drag_seek_ratio: 0.0,
            seek_guard_until: None,
            committed_seek_secs: 0.0,
            search_query: String::new(),
            search_cursor_byte: 0,
            search_focused: false,
            last_search_base: String::new(),
            subbar_chips: Vec::new(),
            active_chip_idx: 0,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll_y: 0.0,
            settings_open: false,
            update_banner_dismissed: false,
            toast_text: String::new(),
            toast_until: None,
            last_titlebar_click: None,
            current_palette: pal_f,
            target_palette: pal_f,
            wave_phase: 0.0,
            aura_phase: 0.0,
            smooth_wave_amp: 0.18,
            loader_phase: 0.0,
            caret_phase: 0.0,
            last_frame_instant: None,
            cur_cover_url: String::new(),
            prev_cover_url: String::new(),
            cover_fade: 1.0,
        }
    }

    /// Вызывается при уходе в трей: полностью освобождает GPU swapchain и текстуры обложек (`~4-8 МБ` экономии!).
    pub fn release_gpu_resources_for_tray(&mut self) {
        self.canvas = None;
        self.active_drag = ActiveDrag::None;
        self.last_frame_instant = None;
    }

    pub fn has_gpu_canvas(&self) -> bool {
        self.canvas.is_some()
    }

    /// Вызывается при выходе из трея: сбрасывает дельту времени и мгновенно будит рендер без скачков и фризов!
    pub fn on_restore_from_tray(&mut self, window: &Window) {
        self.last_frame_instant = Some(Instant::now());
        window.request_redraw();
    }

    pub fn set_target_palette(&mut self, rgb: RgbTriplet) {
        self.target_palette = palette_to_f32(rgb);
    }

    pub fn current_palette_u8(&self) -> RgbTriplet {
        [
            [
                self.current_palette[0][0].round().clamp(0.0, 255.0) as u8,
                self.current_palette[0][1].round().clamp(0.0, 255.0) as u8,
                self.current_palette[0][2].round().clamp(0.0, 255.0) as u8,
            ],
            [
                self.current_palette[1][0].round().clamp(0.0, 255.0) as u8,
                self.current_palette[1][1].round().clamp(0.0, 255.0) as u8,
                self.current_palette[1][2].round().clamp(0.0, 255.0) as u8,
            ],
            [
                self.current_palette[2][0].round().clamp(0.0, 255.0) as u8,
                self.current_palette[2][1].round().clamp(0.0, 255.0) as u8,
                self.current_palette[2][2].round().clamp(0.0, 255.0) as u8,
            ],
        ]
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_text = msg.into();
        self.toast_until = Some(Instant::now() + Duration::from_millis(2400));
    }

    pub fn reset_scroll(&mut self) {
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
    }

    pub fn configure_chips_for_section(&mut self, kind: &SectionKind) {
        match kind {
            SectionKind::Podcasts { .. } => {
                if self.subbar_chips.is_empty() || self.subbar_chips[0].0 != "Все подкасты" {
                    self.subbar_chips = vec![
                        ("Все подкасты".into(), "подкаст".into()),
                        ("Наука".into(), "подкаст наука".into()),
                        ("Технологии".into(), "подкаст технологии".into()),
                        ("История".into(), "подкаст история".into()),
                        ("Аудиокниги".into(), "аудиокнига".into()),
                        ("Юмор".into(), "подкаст юмор".into()),
                    ];
                    self.active_chip_idx = 0;
                }
            }
            SectionKind::Search { .. } => {
                if self.subbar_chips.is_empty() || self.subbar_chips[0].0 != "Все треки" {
                    self.subbar_chips = vec![
                        ("Все треки".into(), "".into()),
                        ("Phonk".into(), " phonk".into()),
                        ("Remix".into(), " remix".into()),
                        ("Slowed".into(), " slowed".into()),
                        ("Instrumental".into(), " instrumental".into()),
                    ];
                    self.active_chip_idx = 0;
                }
            }
            _ => {
                self.subbar_chips.clear();
                self.active_chip_idx = 0;
            }
        }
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

    pub fn on_modifiers_changed(&mut self, m: ModifiersState) {
        self.modifiers = m;
    }

    pub fn on_ime_text(&mut self, text: &str) {
        if !self.search_focused {
            return;
        }
        self.insert_search_text(text);
    }

    fn insert_search_text(&mut self, raw: &str) {
        let filtered: String = raw
            .chars()
            .map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        if filtered.is_empty() {
            return;
        }
        let cur_chars = self.search_query.chars().count();
        if cur_chars >= 200 {
            return;
        }
        let allowed: String = filtered.chars().take(200 - cur_chars).collect();
        let idx = self.search_cursor_byte.min(self.search_query.len());
        self.search_query.insert_str(idx, &allowed);
        self.search_cursor_byte = idx + allowed.len();
        self.caret_phase = 0.0;
    }

    pub fn on_key_event(
        &mut self,
        window: &Window,
        physical_key: KeyCode,
        logical_key: &Key<'_>,
        text: Option<&str>,
        pressed: bool,
    ) -> Option<UiAction> {
        if !pressed {
            return None;
        }
        let ctrl = self.modifiers.control_key() && !self.modifiers.alt_key();

        // Физические коды клавиш работают идентично на русской (ЙЦУКЕН) и английской (QWERTY) раскладках!
        if ctrl {
            match physical_key {
                KeyCode::KeyK => {
                    self.search_focused = true;
                    self.search_cursor_byte = self.search_query.len();
                    self.caret_phase = 0.0;
                    window.request_redraw();
                    return None;
                }
                KeyCode::KeyM => {
                    return Some(UiAction::ToggleMiniMode);
                }
                KeyCode::KeyV if self.search_focused => {
                    if let Some(clip) = read_win32_clipboard_unicode(window.hwnd() as isize) {
                        self.insert_search_text(&clip);
                        window.request_redraw();
                    }
                    return None;
                }
                KeyCode::KeyC if self.search_focused => {
                    write_win32_clipboard_unicode(window.hwnd() as isize, &self.search_query);
                    return None;
                }
                KeyCode::KeyX if self.search_focused => {
                    write_win32_clipboard_unicode(window.hwnd() as isize, &self.search_query);
                    self.search_query.clear();
                    self.search_cursor_byte = 0;
                    window.request_redraw();
                    return None;
                }
                KeyCode::KeyA if self.search_focused => {
                    self.search_cursor_byte = self.search_query.len();
                    window.request_redraw();
                    return None;
                }
                _ => {}
            }
        }

        if matches!(logical_key, Key::Escape) {
            if self.active_drag != ActiveDrag::None {
                self.active_drag = ActiveDrag::None;
                window.request_redraw();
                return None;
            }
            if self.settings_open {
                self.settings_open = false;
                window.request_redraw();
                return None;
            }
            if self.search_focused {
                self.search_focused = false;
                window.request_redraw();
                return None;
            }
            return None;
        }

        if self.search_focused {
            match logical_key {
                Key::Enter => {
                    let q = self.search_query.trim().to_string();
                    if !q.is_empty() {
                        self.last_search_base = q.clone();
                        self.search_focused = false;
                        window.request_redraw();
                        return Some(UiAction::Navigate(SectionKind::Search { query: q }));
                    }
                    return None;
                }
                Key::Backspace => {
                    if self.search_cursor_byte > 0 {
                        let prev = self.search_query[..self.search_cursor_byte]
                            .char_indices()
                            .next_back()
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        self.search_query.drain(prev..self.search_cursor_byte);
                        self.search_cursor_byte = prev;
                        self.caret_phase = 0.0;
                        window.request_redraw();
                    }
                    return None;
                }
                Key::Delete => {
                    if self.search_cursor_byte < self.search_query.len() {
                        let next_len = self.search_query[self.search_cursor_byte..]
                            .chars()
                            .next()
                            .map(|c| c.len_utf8())
                            .unwrap_or(0);
                        self.search_query
                            .drain(self.search_cursor_byte..self.search_cursor_byte + next_len);
                        self.caret_phase = 0.0;
                        window.request_redraw();
                    }
                    return None;
                }
                Key::ArrowLeft => {
                    if self.search_cursor_byte > 0 {
                        self.search_cursor_byte = self.search_query[..self.search_cursor_byte]
                            .char_indices()
                            .next_back()
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        self.caret_phase = 0.0;
                        window.request_redraw();
                    }
                    return None;
                }
                Key::ArrowRight => {
                    if self.search_cursor_byte < self.search_query.len() {
                        let step = self.search_query[self.search_cursor_byte..]
                            .chars()
                            .next()
                            .map(|c| c.len_utf8())
                            .unwrap_or(0);
                        self.search_cursor_byte += step;
                        self.caret_phase = 0.0;
                        window.request_redraw();
                    }
                    return None;
                }
                Key::Home => {
                    self.search_cursor_byte = 0;
                    self.caret_phase = 0.0;
                    window.request_redraw();
                    return None;
                }
                Key::End => {
                    self.search_cursor_byte = self.search_query.len();
                    self.caret_phase = 0.0;
                    window.request_redraw();
                    return None;
                }
                _ => {}
            }

            if !ctrl && !self.modifiers.super_key() {
                if let Some(txt) = text {
                    self.insert_search_text(txt);
                    window.request_redraw();
                } else if matches!(logical_key, Key::Space) {
                    self.insert_search_text(" ");
                    window.request_redraw();
                }
            }
            return None;
        }

        // Глобальные хоткеи плеера (когда фокус НЕ в строке поиска)
        if !ctrl && !self.modifiers.alt_key() && !self.modifiers.super_key() {
            match logical_key {
                Key::Space => return Some(UiAction::TogglePlay),
                Key::ArrowLeft => return Some(UiAction::SeekRelative(-5.0)),
                Key::ArrowRight => return Some(UiAction::SeekRelative(5.0)),
                _ => {}
            }
        }
        None
    }

    pub fn on_mouse_wheel(
        &mut self,
        window: &Window,
        delta_y: f32,
        is_mini: bool,
        cur_vol: f64,
    ) -> Option<UiAction> {
        let sz = window.inner_size();
        let scale = window.scale_factor() as f32;
        let win_w = (sz.width as f32) / scale;
        let win_h = (sz.height as f32) / scale;

        let over_vol = !is_mini && self.cursor_y >= win_h - 92.0 && self.cursor_x >= win_w - 220.0;
        if is_mini || over_vol {
            let step = if delta_y > 0.0 { 0.04 } else { -0.04 };
            let next_v = (cur_vol + step).clamp(0.0, 1.0);
            if is_mini {
                self.show_toast(format!("Громкость: {}%", (next_v * 100.0).round() as u32));
            }
            window.request_redraw();
            return Some(UiAction::SetVolume(next_v));
        }

        if !is_mini && self.cursor_y > 46.0 && self.cursor_y < win_h - 92.0 {
            self.target_scroll_y = (self.target_scroll_y - delta_y * 68.0).clamp(0.0, self.max_scroll_y);
            window.request_redraw();
        }
        None
    }

    pub fn on_cursor_moved(
        &mut self,
        window: &Window,
        phys_x: f64,
        phys_y: f64,
        fx: FxSettings,
    ) -> Option<UiAction> {
        let scale = window.scale_factor() as f32;
        self.cursor_x = (phys_x as f32) / scale;
        self.cursor_y = (phys_y as f32) / scale;
        window.request_redraw();

        match self.active_drag {
            ActiveDrag::None => None,
            ActiveDrag::Seek(r) => {
                self.drag_seek_ratio = ((self.cursor_x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                None
            }
            ActiveDrag::Volume(r) => {
                let ratio = ((self.cursor_x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                Some(UiAction::SetVolume(f64::from(ratio)))
            }
            ActiveDrag::Vibrancy(r) => {
                let ratio = ((self.cursor_x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                let vib = (10.0 + ratio * 90.0).round().clamp(10.0, 100.0) as u8;
                let mut next_fx = fx;
                next_fx.vibrancy = vib;
                Some(UiAction::SetFx(next_fx))
            }
            ActiveDrag::Scrollbar(r) => {
                let ratio = ((self.cursor_y - r.top) / (r.bottom - r.top).max(1.0)).clamp(0.0, 1.0);
                self.target_scroll_y = ratio * self.max_scroll_y;
                self.scroll_y = self.target_scroll_y;
                None
            }
        }
    }

    pub fn on_mouse_input(
        &mut self,
        window: &Window,
        pressed: bool,
        dur_secs: f64,
        fx: FxSettings,
        is_mini: bool,
        is_maximized: bool,
    ) -> Option<UiAction> {
        window.request_redraw();

        if !pressed {
            if let ActiveDrag::Seek(_) = self.active_drag {
                self.active_drag = ActiveDrag::None;
                if dur_secs > 0.5 {
                    let target_s = f64::from(self.drag_seek_ratio) * dur_secs;
                    self.committed_seek_secs = target_s;
                    self.seek_guard_until = Some(Instant::now() + Duration::from_millis(750));
                    return Some(UiAction::SeekSeconds(target_s));
                }
            }
            self.active_drag = ActiveDrag::None;
            return None;
        }

        let x = self.cursor_x;
        let y = self.cursor_y;
        let sz = window.inner_size();
        let scale = window.scale_factor() as f32;
        let win_w = (sz.width as f32) / scale;
        let win_h = (sz.height as f32) / scale;

        // 1. 8-сторонний ресайз безрамочного окна (в обычном не развернутом режиме)
        if !is_mini && !is_maximized {
            if let Some(dir) = hit_resize_border(x, y, win_w, win_h) {
                return Some(UiAction::ResizeWindow(dir));
            }
        }

        // 2. Проверяем интерактивные зоны сверху вниз (обратный порядок слоев Z)
        let mut clicked_target: Option<HitTarget> = None;
        for (rect, target) in self.hits.iter().rev() {
            if pt_in_rect(rect, x, y) {
                clicked_target = Some(target.clone());
                break;
            }
        }

        // Закрываем настройки при клике мимо поповера
        if self.settings_open {
            let pop_rect = rect_f(win_w - 342.0, 54.0, 328.0, 340.0);
            if !pt_in_rect(&pop_rect, x, y)
                && !matches!(clicked_target, Some(HitTarget::OpenSettings))
            {
                self.settings_open = false;
            }
        }

        if !matches!(
            clicked_target,
            Some(HitTarget::FocusSearch | HitTarget::ClearSearch | HitTarget::SubmitSearch)
        ) {
            self.search_focused = false;
        }

        if let Some(target) = clicked_target {
            match target {
                HitTarget::Action(act) => return Some(act),
                HitTarget::OpenSettings => {
                    self.settings_open = !self.settings_open;
                    return None;
                }
                HitTarget::CloseSettings => {
                    self.settings_open = false;
                    return None;
                }
                HitTarget::DismissUpdateBanner => {
                    self.update_banner_dismissed = true;
                    return None;
                }
                HitTarget::FocusSearch => {
                    self.search_focused = true;
                    self.search_cursor_byte = self.search_query.len();
                    self.caret_phase = 0.0;
                    return None;
                }
                HitTarget::ClearSearch => {
                    self.search_query.clear();
                    self.search_cursor_byte = 0;
                    self.search_focused = true;
                    return None;
                }
                HitTarget::SubmitSearch => {
                    let q = self.search_query.trim().to_string();
                    if !q.is_empty() {
                        self.last_search_base = q.clone();
                        self.search_focused = false;
                        return Some(UiAction::Navigate(SectionKind::Search { query: q }));
                    }
                    return None;
                }
                HitTarget::SubbarChip(idx) => {
                    if let Some((_, val)) = self.subbar_chips.get(idx).cloned() {
                        self.active_chip_idx = idx;
                        if self.subbar_chips[0].0 == "Все подкасты" {
                            return Some(UiAction::Navigate(SectionKind::Podcasts { topic: val }));
                        } else {
                            let base = if self.last_search_base.is_empty() {
                                self.search_query.trim().to_string()
                            } else {
                                self.last_search_base.clone()
                            };
                            return Some(UiAction::Navigate(SectionKind::Search {
                                query: format!("{base}{val}"),
                            }));
                        }
                    }
                    return None;
                }
                HitTarget::SeekBar(r) => {
                    if dur_secs > 0.5 {
                        self.drag_seek_ratio =
                            ((x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                        self.active_drag = ActiveDrag::Seek(r);
                    }
                    return None;
                }
                HitTarget::VolumeBar(r) => {
                    let ratio = ((x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                    self.active_drag = ActiveDrag::Volume(r);
                    return Some(UiAction::SetVolume(f64::from(ratio)));
                }
                HitTarget::VibrancyBar(r) => {
                    let ratio = ((x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                    let vib = (10.0 + ratio * 90.0).round().clamp(10.0, 100.0) as u8;
                    self.active_drag = ActiveDrag::Vibrancy(r);
                    let mut next_fx = fx;
                    next_fx.vibrancy = vib;
                    return Some(UiAction::SetFx(next_fx));
                }
                HitTarget::ScrollbarTrack(r) => {
                    let ratio = ((y - r.top) / (r.bottom - r.top).max(1.0)).clamp(0.0, 1.0);
                    self.target_scroll_y = ratio * self.max_scroll_y;
                    self.scroll_y = self.target_scroll_y;
                    self.active_drag = ActiveDrag::Scrollbar(r);
                    return None;
                }
            }
        }

        // Перетаскивание окна за шапку (или двойной клик для разворота)
        let tb_h = if is_mini { 32.0 } else { 46.0 };
        if y <= tb_h {
            let now = Instant::now();
            if !is_mini {
                if let Some(prev) = self.last_titlebar_click {
                    if now.duration_since(prev) < Duration::from_millis(320) {
                        self.last_titlebar_click = None;
                        return Some(UiAction::ToggleMaximize);
                    }
                }
                self.last_titlebar_click = Some(now);
            }
            return Some(UiAction::DragWindow);
        }

        None
    }

    /// Главный кадр рендера Direct2D (возвращает `true`, если нужен следующий VSync-кадр анимации).
    pub fn render(
        &mut self,
        factories: &D2dSharedFactories,
        window: &Window,
        vm: &PlayerViewModel<'_>,
        cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
    ) -> bool {
        let sz = window.inner_size();
        if sz.width == 0 || sz.height == 0 {
            return false;
        }
        let scale = window.scale_factor();
        let win_w = (sz.width as f32) / (scale as f32);
        let win_h = (sz.height as f32) / (scale as f32);

        if self.canvas.is_none() {
            if let Ok(c) = HwndCanvas::new(
                factories,
                window.hwnd() as isize,
                sz.width,
                sz.height,
                scale,
            ) {
                self.canvas = Some(c);
            }
        }
        let Some(ref mut c) = self.canvas else {
            return false;
        };

        // Если окно перекрыто / экран погашен — не крутим цикл впустую!
        if c.is_occluded() {
            self.last_frame_instant = None;
            return false;
        }

        // Честный delta-time с защитой от скачков после паузы/трея
        let now = Instant::now();
        let dt = self
            .last_frame_instant
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.05))
            .unwrap_or(1.0 / 60.0);
        self.last_frame_instant = Some(now);

        // 1. Обновление кроссфейда обложки
        let next_cov = vm
            .current_track
            .map(|t| t.cover_url.as_str())
            .unwrap_or_default();
        if next_cov != self.cur_cover_url {
            self.prev_cover_url = std::mem::replace(&mut self.cur_cover_url, next_cov.to_string());
            self.cover_fade = 0.0;
        }
        if self.cover_fade < 1.0 {
            self.cover_fade = (self.cover_fade + dt * 4.2).min(1.0);
        }

        // 2. Плавный перелив палитры обложки
        let blend = 1.0 - (-dt * 2.1).exp();
        let mut color_transitioning = false;
        for i in 0..3 {
            for ch in 0..3 {
                let diff = self.target_palette[i][ch] - self.current_palette[i][ch];
                if diff.abs() > 0.35 {
                    color_transitioning = true;
                }
                self.current_palette[i][ch] += diff * blend;
            }
        }

        // 3. Амплитуда и фаза аудио-волн (строго по модулю TAU — 0 потери точности f32 за сутки!)
        let target_amp = if vm.is_playing { 1.0 } else { 0.0 };
        let amp_diff = target_amp - self.smooth_wave_amp;
        let amp_transitioning = amp_diff.abs() > 0.01;
        self.smooth_wave_amp += amp_diff * (1.0 - (-dt * 5.2).exp());

        if vm.is_playing || amp_transitioning {
            self.wave_phase = (self.wave_phase + dt * 2.05).rem_euclid(TAU);
            self.aura_phase = (self.aura_phase + dt * 0.78).rem_euclid(TAU);
        } else if color_transitioning {
            self.aura_phase = (self.aura_phase + dt * 0.28).rem_euclid(TAU);
        }

        if vm.is_buffering || vm.is_loading_section {
            self.loader_phase = (self.loader_phase + dt * 2.4).rem_euclid(TAU);
        }
        if self.search_focused {
            self.caret_phase = (self.caret_phase + dt * 2.0).rem_euclid(TAU);
        }

        // 4. Плавная инерция скролла
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, self.max_scroll_y);
        let scroll_diff = self.target_scroll_y - self.scroll_y;
        let scrolling_active = scroll_diff.abs() > 0.35;
        if scrolling_active {
            self.scroll_y += scroll_diff * (1.0 - (-dt * 16.0).exp());
        } else {
            self.scroll_y = self.target_scroll_y;
        }

        if let Some(until) = self.toast_until {
            if now >= until {
                self.toast_until = None;
                self.toast_text.clear();
            }
        }

        let pal = [
            [
                self.current_palette[0][0].round().clamp(0.0, 255.0) as u8,
                self.current_palette[0][1].round().clamp(0.0, 255.0) as u8,
                self.current_palette[0][2].round().clamp(0.0, 255.0) as u8,
            ],
            [
                self.current_palette[1][0].round().clamp(0.0, 255.0) as u8,
                self.current_palette[1][1].round().clamp(0.0, 255.0) as u8,
                self.current_palette[1][2].round().clamp(0.0, 255.0) as u8,
            ],
            [
                self.current_palette[2][0].round().clamp(0.0, 255.0) as u8,
                self.current_palette[2][1].round().clamp(0.0, 255.0) as u8,
                self.current_palette[2][2].round().clamp(0.0, 255.0) as u8,
            ],
        ];
        let vibrancy_norm = f32::from(vm.fx.vibrancy.clamp(10, 100)) / 100.0;

        self.hits.clear();
        c.begin_draw();
        c.clear(rgba(3, 3, 6, 1.0));

        // ================= АТМОСФЕРНЫЙ ГРАДИЕНТ НИЖНЕЙ ПОЛОВИНЫ ОКНА =================
        if vm.fx.aura {
            let aura_alpha = vibrancy_norm * 0.56;
            let aura_bounds = rect_f(0.0, win_h * 0.32, win_w, win_h * 0.68);
            c.draw_radial_aura_blob(
                aura_bounds,
                win_w * (0.20 + (self.aura_phase * 0.7).sin() * 0.08),
                win_h * (0.86 + (self.aura_phase * 0.55).cos() * 0.06),
                win_w * 0.48,
                win_h * 0.44,
                pal[0],
                aura_alpha * 0.85,
            );
            c.draw_radial_aura_blob(
                aura_bounds,
                win_w * (0.54 + (self.aura_phase * 0.62).cos() * 0.10),
                win_h * (0.90 + (self.aura_phase * 0.8).sin() * 0.05),
                win_w * 0.46,
                win_h * 0.42,
                pal[1],
                aura_alpha * 0.78,
            );
            c.draw_radial_aura_blob(
                aura_bounds,
                win_w * (0.86 + (self.aura_phase * 0.5 + 1.8).sin() * 0.08),
                win_h * (0.84 + (self.aura_phase * 0.72 + 1.1).cos() * 0.06),
                win_w * 0.44,
                win_h * 0.40,
                pal[2],
                aura_alpha * 0.82,
            );
        }

        let effective_pos = if matches!(self.active_drag, ActiveDrag::Seek(_)) {
            f64::from(self.drag_seek_ratio) * vm.dur_secs
        } else if self
            .seek_guard_until
            .map_or(false, |until| now < until && (vm.pos_secs - self.committed_seek_secs).abs() > 1.5)
        {
            self.committed_seek_secs
        } else {
            vm.pos_secs
        };

        if vm.is_mini_mode {
            render_mini_player_layout(
                c,
                factories,
                &mut self.hits,
                self.cursor_x,
                self.cursor_y,
                win_w,
                win_h,
                vm,
                pal,
                vibrancy_norm,
                self.wave_phase,
                self.smooth_wave_amp,
                self.loader_phase,
                effective_pos,
                &self.cur_cover_url,
                &self.prev_cover_url,
                self.cover_fade,
                cover_req_tx,
            );
        } else {
            let side_w = if win_w < 680.0 {
                0.0
            } else if win_w < 1000.0 {
                68.0
            } else {
                220.0
            };
            let subbar_h = if self.subbar_chips.is_empty() { 0.0 } else { 42.0 };
            let stage_rect = rect_f(
                side_w,
                46.0 + subbar_h,
                (win_w - side_w).max(100.0),
                (win_h - 46.0 - subbar_h - 92.0).max(80.0),
            );

            // 1. Виртуализированная центральная сцена
            self.max_scroll_y = render_center_stage(
                c,
                factories,
                &mut self.hits,
                self.cursor_x,
                self.cursor_y,
                stage_rect,
                self.scroll_y,
                vm,
                pal,
                self.loader_phase,
                cover_req_tx,
            );

            // 2. Субпанель фильтр-чипов (Подкасты / Поиск)
            if subbar_h > 0.0 {
                let sb_rect = rect_f(side_w, 46.0, win_w - side_w, subbar_h);
                c.fill_rect(sb_rect, rgba(12, 12, 19, 0.80));
                c.draw_line(
                    pt2(sb_rect.left, sb_rect.bottom),
                    pt2(sb_rect.right, sb_rect.bottom),
                    1.0,
                    rgba(255, 255, 255, 0.09),
                );
                let mut cx_chip = side_w + 18.0;
                for (idx, (label, _)) in self.subbar_chips.iter().enumerate() {
                    let tw = factories.measure_text_width(label, &factories.fmt_small_bold);
                    let cw = tw + 24.0;
                    if cx_chip + cw > win_w - 14.0 {
                        break;
                    }
                    let cr = rect_f(cx_chip, 53.0, cw, 28.0);
                    let active = idx == self.active_chip_idx;
                    let hov = pt_in_rect(&cr, self.cursor_x, self.cursor_y);
                    if active {
                        c.fill_round(cr, 14.0, rgba(255, 255, 255, 1.0));
                        c.draw_text(label, &factories.fmt_small_bold, cr, rgba(0, 0, 0, 1.0), 0);
                    } else {
                        c.fill_round(
                            cr,
                            14.0,
                            if hov {
                                rgba(255, 255, 255, 0.14)
                            } else {
                                rgba(255, 255, 255, 0.065)
                            },
                        );
                        c.stroke_round(cr, 14.0, 1.0, rgba(255, 255, 255, 0.14));
                        c.draw_text(
                            label,
                            &factories.fmt_small_bold,
                            cr,
                            rgba(220, 220, 232, 1.0),
                            0,
                        );
                    }
                    self.hits.push((cr, HitTarget::SubbarChip(idx)));
                    cx_chip += cw + 8.0;
                }
            }

            // 3. Левая боковая панель
            if side_w > 0.0 {
                render_sidebar(
                    c,
                    factories,
                    &mut self.hits,
                    self.cursor_x,
                    self.cursor_y,
                    side_w,
                    win_h,
                    vm,
                );
            }

            // 4. Верхняя шапка 46px с интерактивным поиском
            render_titlebar(
                c,
                factories,
                &mut self.hits,
                self.cursor_x,
                self.cursor_y,
                win_w,
                vm,
                &self.search_query,
                self.search_cursor_byte,
                self.search_focused,
                self.caret_phase,
                self.settings_open,
            );

            // 5. Нижний док плеера 92px + градиентные аудио-волны
            render_bottom_dock(
                c,
                factories,
                &mut self.hits,
                self.cursor_x,
                self.cursor_y,
                win_w,
                win_h,
                vm,
                pal,
                vibrancy_norm,
                self.wave_phase,
                self.smooth_wave_amp,
                self.loader_phase,
                effective_pos,
                matches!(self.active_drag, ActiveDrag::Seek(_)),
                &self.cur_cover_url,
                &self.prev_cover_url,
                self.cover_fade,
                cover_req_tx,
            );

            // 6. Баннер офлайн / восстановления сети
            if !vm.is_online || vm.reconnected_flash {
                render_offline_banner(
                    c,
                    factories,
                    &mut self.hits,
                    self.cursor_x,
                    self.cursor_y,
                    side_w,
                    win_w,
                    vm.is_online,
                );
            }

            // 7. Плашка автообновления GitHub
            if !self.update_banner_dismissed {
                if let Some(upd) = vm.update_state {
                    if matches!(upd.status.as_str(), "available" | "downloading" | "error") {
                        render_update_banner(
                            c,
                            factories,
                            &mut self.hits,
                            self.cursor_x,
                            self.cursor_y,
                            win_w,
                            upd,
                        );
                    }
                }
            }

            // 8. Всплывающее окно настроек анимаций, кэша и логов
            if self.settings_open {
                render_settings_popover(
                    c,
                    factories,
                    &mut self.hits,
                    self.cursor_x,
                    self.cursor_y,
                    win_w,
                    vm,
                );
            }
        }

        // Тост-уведомление
        if self.toast_until.is_some() && !self.toast_text.is_empty() {
            let tw = factories
                .measure_text_width(&self.toast_text, &factories.fmt_nav)
                .clamp(120.0, win_w - 40.0)
                + 30.0;
            let ty = if vm.is_mini_mode { 38.0 } else { win_h - 140.0 };
            let tr = rect_f(win_w - tw - 18.0, ty, tw, 36.0);
            c.draw_glass_panel(
                tr,
                11.0,
                rgba(24, 24, 36, 0.94),
                rgba(14, 14, 22, 0.97),
                rgba(255, 255, 255, 0.22),
            );
            c.draw_text(
                &self.toast_text,
                &factories.fmt_nav,
                rect_f(tr.left + 14.0, tr.top, tw - 28.0, 36.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
        }

        // Тонкая четкая рамка безрамочного окна для Windows 10
        if vm.is_win10 {
            c.stroke_round(
                rect_f(0.5, 0.5, win_w - 1.0, win_h - 1.0),
                0.0,
                1.0,
                rgba(255, 255, 255, 0.14),
            );
        }

        if matches!(c.end_draw(), EndDrawOutcome::RecreateTarget) {
            self.canvas = None;
            return true;
        }

        let needs_next_frame = (vm.is_playing && (vm.fx.waves || vm.fx.aura))
            || vm.is_buffering
            || vm.is_loading_section
            || color_transitioning
            || amp_transitioning
            || scrolling_active
            || self.cover_fade < 1.0
            || self.search_focused
            || self.toast_until.is_some();

        needs_next_frame
    }
}

#[allow(clippy::too_many_arguments)]
fn render_titlebar(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    vm: &PlayerViewModel<'_>,
    query: &str,
    cursor_byte: usize,
    focused: bool,
    caret_phase: f32,
    settings_open: bool,
) {
    let tb = rect_f(0.0, 0.0, win_w, 46.0);
    c.fill_rect(tb, rgba(12, 12, 19, 0.86));
    c.draw_line(
        pt2(0.0, 46.0),
        pt2(win_w, 46.0),
        1.0,
        rgba(255, 255, 255, 0.11),
    );

    c.draw_brand_squircle(rect_f(14.0, 9.5, 27.0, 27.0), 8.0, None);
    c.draw_text(
        "VK Музыка",
        &factories.fmt_brand,
        rect_f(50.0, 0.0, 88.0, 46.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );

    let beta_r = rect_f(136.0, 14.0, 42.0, 18.0);
    c.fill_round(beta_r, 9.0, rgba(168, 85, 247, 0.24));
    c.stroke_round(beta_r, 9.0, 1.0, rgba(216, 180, 254, 0.42));
    c.draw_text(
        "BETA",
        &factories.fmt_beta,
        beta_r,
        rgba(243, 232, 255, 1.0),
        0,
    );

    // Кнопки истории < > ↻
    let nav_items: [(f32, &str, bool, UiAction); 3] = [
        (188.0, "‹", vm.can_go_back, UiAction::NavBack),
        (220.0, "›", vm.can_go_forward, UiAction::NavForward),
        (252.0, "↻", true, UiAction::ReloadSection),
    ];
    for (bx, sym, enabled, act) in nav_items {
        let br = rect_f(bx, 8.0, 28.0, 30.0);
        let hov = enabled && pt_in_rect(&br, mx, my);
        if hov {
            c.fill_round(br, 8.0, rgba(255, 255, 255, 0.09));
        }
        c.draw_text(
            sym,
            &factories.fmt_h2,
            br,
            if !enabled {
                rgba(90, 90, 102, 0.55)
            } else if hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(156, 156, 170, 1.0)
            },
            0,
        );
        if enabled {
            hits.push((br, HitTarget::Action(act)));
        }
    }

    // Поле поиска по центру
    let right_controls_w = 216.0;
    let search_left = 292.0f32.max((win_w - 480.0) * 0.5).min(win_w - right_controls_w - 150.0);
    let search_w = (win_w - right_controls_w - search_left - 12.0).clamp(130.0, 480.0);
    let sr = rect_f(search_left, 7.0, search_w, 32.0);
    c.fill_round(
        sr,
        10.5,
        if focused {
            rgba(255, 255, 255, 0.105)
        } else {
            rgba(255, 255, 255, 0.065)
        },
    );
    c.stroke_round(
        sr,
        10.5,
        1.0,
        if focused {
            rgba(192, 132, 252, 0.62)
        } else {
            rgba(255, 255, 255, 0.13)
        },
    );

    c.draw_text(
        "🔍",
        &factories.fmt_small,
        rect_f(sr.left + 8.0, sr.top, 22.0, 32.0),
        rgba(130, 130, 144, 1.0),
        0,
    );

    let go_btn = rect_f(sr.right - 60.0, sr.top + 4.0, 55.0, 24.0);
    let clear_w = if query.is_empty() { 0.0 } else { 24.0 };
    let text_box = rect_f(
        sr.left + 31.0,
        sr.top,
        (sr.right - sr.left - 96.0 - clear_w).max(30.0),
        32.0,
    );
    hits.push((
        rect_f(sr.left, sr.top, sr.right - sr.left - 62.0 - clear_w, 32.0),
        HitTarget::FocusSearch,
    ));

    if query.is_empty() {
        c.draw_text(
            "Поиск музыки, артистов, подкастов... (Ctrl+K)",
            &factories.fmt_nav,
            text_box,
            rgba(108, 108, 122, 1.0),
            -1,
        );
    } else {
        c.draw_text(
            query,
            &factories.fmt_nav,
            text_box,
            rgba(255, 255, 255, 1.0),
            -1,
        );
        let clr_r = rect_f(go_btn.left - 26.0, sr.top + 4.0, 22.0, 24.0);
        let clr_hov = pt_in_rect(&clr_r, mx, my);
        c.draw_text(
            "✕",
            &factories.fmt_small,
            clr_r,
            if clr_hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(150, 150, 165, 1.0)
            },
            0,
        );
        hits.push((clr_r, HitTarget::ClearSearch));
    }

    if focused && caret_phase.sin() >= -0.15 {
        let prefix = &query[..cursor_byte.min(query.len())];
        let cx_off = factories.measure_text_width(prefix, &factories.fmt_nav);
        let caret_x = (text_box.left + cx_off).min(text_box.right - 2.0);
        c.draw_line(
            pt2(caret_x, sr.top + 7.0),
            pt2(caret_x, sr.bottom - 7.0),
            1.4,
            rgba(216, 180, 254, 0.95),
        );
    }

    let go_hov = pt_in_rect(&go_btn, mx, my);
    c.fill_round(
        go_btn,
        7.5,
        if go_hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(255, 255, 255, 0.11)
        },
    );
    c.draw_text(
        "Найти",
        &factories.fmt_small_bold,
        go_btn,
        if go_hov {
            rgba(0, 0, 0, 1.0)
        } else {
            rgba(244, 244, 248, 1.0)
        },
        0,
    );
    hits.push((go_btn, HitTarget::SubmitSearch));

    // Кнопки окна справа: Настройки, Мини, Трей, Свернуть, Развернуть, Закрыть
    let mut wx = win_w - 212.0;
    let win_items: [(&str, HitTarget, bool, bool); 6] = [
        ("⚙", HitTarget::OpenSettings, settings_open, false),
        ("⧉", HitTarget::Action(UiAction::ToggleMiniMode), false, false),
        ("↓", HitTarget::Action(UiAction::HideToTray), false, false),
        ("—", HitTarget::Action(UiAction::MinimizeWindow), false, false),
        ("▢", HitTarget::Action(UiAction::ToggleMaximize), false, false),
        ("✕", HitTarget::Action(UiAction::HideToTray), false, true),
    ];
    for (sym, tgt, active, is_close) in win_items {
        let wr = rect_f(wx, 8.0, 33.0, 30.0);
        let hov = pt_in_rect(&wr, mx, my);
        if hov || active {
            c.fill_round(
                wr,
                7.0,
                if is_close && hov {
                    rgba(225, 29, 72, 1.0)
                } else {
                    rgba(255, 255, 255, 0.10)
                },
            );
        }
        c.draw_text(
            sym,
            &factories.fmt_nav,
            wr,
            if hov || active {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(150, 150, 164, 1.0)
            },
            0,
        );
        hits.push((wr, tgt));
        wx += 34.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn render_sidebar(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    side_w: f32,
    win_h: f32,
    vm: &PlayerViewModel<'_>,
) {
    let sb = rect_f(0.0, 46.0, side_w, win_h - 46.0 - 92.0);
    c.fill_linear_grad_round(
        sb,
        0.0,
        pt2(0.0, sb.top),
        pt2(0.0, sb.bottom),
        &[
            (0.0, rgba(14, 14, 22, 0.72)),
            (1.0, rgba(8, 8, 14, 0.56)),
        ],
    );
    c.draw_line(
        pt2(side_w, sb.top),
        pt2(side_w, sb.bottom),
        1.0,
        rgba(255, 255, 255, 0.095),
    );

    let compact = side_w < 120.0;

    // Кнопка «VK Микс»
    let mix_r = rect_f(10.0, 60.0, side_w - 20.0, 52.0);
    let mix_hov = pt_in_rect(&mix_r, mx, my);
    c.draw_glass_panel(
        mix_r,
        14.0,
        rgba(255, 255, 255, if mix_hov { 0.16 } else { 0.115 }),
        rgba(255, 255, 255, if mix_hov { 0.07 } else { 0.04 }),
        rgba(255, 255, 255, if mix_hov { 0.30 } else { 0.18 }),
    );
    let play_cx = if compact { side_w * 0.5 } else { 33.0 };
    c.fill_circle(play_cx, 86.0, 15.0, rgba(255, 255, 255, 1.0));
    c.draw_play_triangle(factories, play_cx, 86.0, 6.8, rgba(0, 0, 0, 1.0));
    if !compact {
        c.draw_text(
            "VK Микс",
            &factories.fmt_nav_bold,
            rect_f(56.0, 67.0, side_w - 68.0, 19.0),
            rgba(255, 255, 255, 1.0),
            -1,
        );
        c.draw_text(
            "Моя умная волна",
            &factories.fmt_small,
            rect_f(56.0, 85.0, side_w - 68.0, 18.0),
            rgba(148, 148, 164, 1.0),
            -1,
        );
    }
    hits.push((mix_r, HitTarget::Action(UiAction::StartVkMix)));

    let mut ny = 126.0;
    if !compact {
        c.draw_text(
            "МУЗЫКА",
            &factories.fmt_sec_cap,
            rect_f(20.0, ny, side_w - 30.0, 18.0),
            rgba(98, 98, 114, 1.0),
            -1,
        );
        ny += 22.0;
    }

    let active_id = vm.active_kind.sidebar_id();
    let nav_defs: [(&str, &str, &str, SectionKind); 6] = [
        ("⌂", "Главная", "general", SectionKind::General),
        ("♪", "Моя музыка", "all", SectionKind::MyMusic),
        ("◎", "Обзор и Чарты", "explore", SectionKind::Explore),
        ("✦", "Новинки", "updates", SectionKind::Updates),
        (
            "🎙",
            "Подкасты и Книги",
            "podcasts",
            SectionKind::Podcasts {
                topic: "подкаст".into(),
            },
        ),
        ("📻", "Радиостанции", "radio", SectionKind::Radio),
    ];

    for (idx, (ico, title, sid, kind)) in nav_defs.into_iter().enumerate() {
        if idx == 4 && !compact {
            ny += 8.0;
            c.draw_text(
                "ШОУ И ЭФИР",
                &factories.fmt_sec_cap,
                rect_f(20.0, ny, side_w - 30.0, 18.0),
                rgba(98, 98, 114, 1.0),
                -1,
            );
            ny += 22.0;
        }
        let nr = rect_f(10.0, ny, side_w - 20.0, 38.0);
        let is_act = active_id == sid;
        let hov = pt_in_rect(&nr, mx, my);
        if is_act {
            c.draw_glass_panel(
                nr,
                11.0,
                rgba(255, 255, 255, 0.145),
                rgba(255, 255, 255, 0.065),
                rgba(255, 255, 255, 0.16),
            );
        } else if hov {
            c.fill_round(nr, 11.0, rgba(255, 255, 255, 0.065));
        }

        let col = if is_act || hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(162, 162, 178, 1.0)
        };
        if compact {
            c.draw_text(ico, &factories.fmt_nav_bold, nr, col, 0);
        } else {
            c.draw_text(
                ico,
                &factories.fmt_nav,
                rect_f(18.0, ny, 24.0, 38.0),
                col,
                0,
            );
            c.draw_text(
                title,
                if is_act {
                    &factories.fmt_nav_bold
                } else {
                    &factories.fmt_nav
                },
                rect_f(46.0, ny, side_w - 60.0, 38.0),
                col,
                -1,
            );
        }
        hits.push((nr, HitTarget::Action(UiAction::Navigate(kind))));
        ny += 41.0;
    }

    // Нижний блок боковой панели
    let foot_top = (sb.bottom - 116.0).max(ny + 10.0);
    if foot_top + 104.0 <= sb.bottom {
        c.draw_line(
            pt2(12.0, foot_top),
            pt2(side_w - 12.0, foot_top),
            1.0,
            rgba(255, 255, 255, 0.08),
        );
        let foot_items: [(&str, &str, HitTarget, bool); 3] = [
            ("☾", "Анимации", HitTarget::OpenSettings, false),
            (
                "⬇",
                "Ярлык на стол",
                HitTarget::Action(UiAction::CreateDesktopShortcut),
                false,
            ),
            (
                "↪",
                if vm.has_session {
                    "Сменить аккаунт"
                } else {
                    "Войти в ВК"
                },
                HitTarget::Action(UiAction::LoginOrSwitchAccount),
                true,
            ),
        ];
        let mut fy = foot_top + 8.0;
        for (ico, label, tgt, is_acc) in foot_items {
            let fr = rect_f(10.0, fy, side_w - 20.0, 32.0);
            let hov = pt_in_rect(&fr, mx, my);
            if hov {
                c.fill_round(
                    fr,
                    9.0,
                    if is_acc && vm.has_session {
                        rgba(225, 29, 72, 0.15)
                    } else {
                        rgba(255, 255, 255, 0.065)
                    },
                );
            }
            let col = if is_acc && hov && vm.has_session {
                rgba(253, 164, 175, 1.0)
            } else if hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(148, 148, 162, 1.0)
            };
            if compact {
                c.draw_text(ico, &factories.fmt_small_bold, fr, col, 0);
            } else {
                c.draw_text(
                    ico,
                    &factories.fmt_small,
                    rect_f(18.0, fy, 22.0, 32.0),
                    col,
                    0,
                );
                c.draw_text(
                    label,
                    &factories.fmt_small_bold,
                    rect_f(44.0, fy, side_w - 56.0, 32.0),
                    col,
                    -1,
                );
            }
            hits.push((fr, tgt));
            fy += 34.0;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_center_stage(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    stage: D2D_RECT_F,
    scroll_y: f32,
    vm: &PlayerViewModel<'_>,
    pal: RgbTriplet,
    loader_phase: f32,
    cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
) -> f32 {
    unsafe {
        c.rt.PushAxisAlignedClip(&stage, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
    }

    let stage_w = stage.right - stage.left;
    let stage_h = stage.bottom - stage.top;
    let content_pad = (stage_w * 0.025).clamp(16.0, 28.0);
    let inner_w = (stage_w - content_pad * 2.0 - 10.0).min(1460.0);
    let base_x = stage.left + (stage_w - inner_w) * 0.5;

    let has_tracks = vm.section.map_or(false, |s| !s.tracks.is_empty());
    let has_playlists = vm.section.map_or(false, |s| !s.playlists.is_empty());

    // 1. Если пользователь еще не вошел в аккаунт и нет кэша — экран приветствия
    if !vm.has_session && !has_tracks && !has_playlists {
        let cx = stage.left + stage_w * 0.5;
        let cy = stage.top + stage_h * 0.48;
        c.draw_brand_squircle(rect_f(cx - 41.0, cy - 110.0, 82.0, 82.0), 24.0, Some(loader_phase));
        c.draw_text(
            "Добро пожаловать в VK Музыку",
            &factories.fmt_h1,
            rect_f(cx - 220.0, cy - 14.0, 440.0, 26.0),
            rgba(255, 255, 255, 1.0),
            0,
        );
        c.draw_text(
            "Нативный клиент на чистом Rust • Ультра-низкое потребление ОЗУ",
            &factories.fmt_track_sub,
            rect_f(cx - 240.0, cy + 14.0, 480.0, 22.0),
            rgba(154, 154, 172, 1.0),
            0,
        );
        let btn = rect_f(cx - 115.0, cy + 50.0, 230.0, 38.0);
        let hov = pt_in_rect(&btn, mx, my);
        c.fill_round(
            btn,
            11.0,
            if hov {
                rgba(235, 235, 245, 1.0)
            } else {
                rgba(255, 255, 255, 1.0)
            },
        );
        c.draw_text(
            "Войти в аккаунт ВКонтакте",
            &factories.fmt_nav_bold,
            btn,
            rgba(0, 0, 0, 1.0),
            0,
        );
        hits.push((btn, HitTarget::Action(UiAction::LoginOrSwitchAccount)));
        unsafe {
            c.rt.PopAxisAlignedClip();
        }
        return 0.0;
    }

    // 2. Экран загрузки или диагностики ошибки (когда кэш раздела еще пуст)
    if !has_tracks && !has_playlists {
        let cx = stage.left + stage_w * 0.5;
        let cy = stage.top + stage_h * 0.46;
        c.draw_brand_squircle(
            rect_f(cx - 41.0, cy - 96.0, 82.0, 82.0),
            24.0,
            if vm.section_error.is_some() {
                None
            } else {
                Some(loader_phase)
            },
        );

        if let Some(err) = vm.section_error {
            c.draw_text(
                "Не удалось загрузить раздел",
                &factories.fmt_h1,
                rect_f(cx - 220.0, cy - 2.0, 440.0, 24.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
            let box_r = rect_f(cx - 240.0, cy + 30.0, 480.0, 102.0);
            c.draw_glass_panel(
                box_r,
                15.0,
                rgba(32, 16, 26, 0.85),
                rgba(16, 14, 22, 0.90),
                rgba(251, 113, 133, 0.40),
            );
            c.draw_text(
                err,
                &factories.fmt_wrap_sub,
                rect_f(box_r.left + 16.0, box_r.top + 12.0, 448.0, 42.0),
                rgba(254, 205, 211, 1.0),
                0,
            );
            let b_retry = rect_f(cx - 146.0, box_r.bottom - 42.0, 136.0, 32.0);
            let b_log = rect_f(cx + 10.0, box_r.bottom - 42.0, 136.0, 32.0);
            c.fill_round(b_retry, 9.0, rgba(255, 255, 255, 1.0));
            c.draw_text("Повторить", &factories.fmt_small_bold, b_retry, rgba(0, 0, 0, 1.0), 0);
            c.fill_round(b_log, 9.0, rgba(255, 255, 255, 0.10));
            c.stroke_round(b_log, 9.0, 1.0, rgba(255, 255, 255, 0.18));
            c.draw_text(
                "Открыть лог",
                &factories.fmt_small_bold,
                b_log,
                rgba(255, 255, 255, 1.0),
                0,
            );
            hits.push((b_retry, HitTarget::Action(UiAction::ReloadSection)));
            hits.push((b_log, HitTarget::Action(UiAction::OpenLogFile)));
        } else {
            c.draw_text(
                "Загружаем медиатеку ВК...",
                &factories.fmt_h1,
                rect_f(cx - 210.0, cy + 2.0, 420.0, 26.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
            c.draw_text(
                "Прямое защищённое соединение без браузерных процессов",
                &factories.fmt_track_sub,
                rect_f(cx - 230.0, cy + 30.0, 460.0, 22.0),
                rgba(150, 150, 168, 1.0),
                0,
            );
        }

        unsafe {
            c.rt.PopAxisAlignedClip();
        }
        return 0.0;
    }

    let Some(sec) = vm.section else {
        unsafe {
            c.rt.PopAxisAlignedClip();
        }
        return 0.0;
    };

    let mut cur_y = stage.top + 16.0 - scroll_y;

    // Заголовок активного раздела + индикатор фонового обновления кэша
    let head_r = rect_f(base_x, cur_y, inner_w, 30.0);
    if head_r.bottom >= stage.top && head_r.top <= stage.bottom {
        c.draw_text(
            &sec.title,
            &factories.fmt_h1,
            rect_f(base_x, cur_y, inner_w - 180.0, 30.0),
            rgba(255, 255, 255, 1.0),
            -1,
        );
        if vm.is_loading_section {
            let sync_r = rect_f(base_x + inner_w - 156.0, cur_y + 3.0, 156.0, 24.0);
            c.fill_round(sync_r, 12.0, rgba(168, 85, 247, 0.16));
            c.stroke_round(sync_r, 12.0, 1.0, rgba(192, 132, 252, 0.32));
            c.draw_text(
                "• Обновление...",
                &factories.fmt_small_bold,
                sync_r,
                rgba(233, 213, 255, 1.0),
                0,
            );
        }
    }
    cur_y += 40.0;

    // 3. Интерактивный баннер «Слушать VK Микс» на Главной
    if sec.has_vk_mix_hero {
        let hero_h = 164.0;
        let hero_r = rect_f(base_x, cur_y, inner_w, hero_h);
        if hero_r.bottom >= stage.top && hero_r.top <= stage.bottom {
            let hov = pt_in_rect(&hero_r, mx, my);
            c.draw_glass_panel(
                hero_r,
                16.0,
                rgba(18, 18, 26, 0.88),
                rgba(10, 10, 16, 0.92),
                rgba(255, 255, 255, if hov { 0.22 } else { 0.09 }),
            );
            c.draw_radial_aura_blob(
                hero_r,
                hero_r.left + inner_w * 0.28,
                hero_r.top + hero_h * 0.5,
                inner_w * 0.36,
                hero_h * 0.95,
                pal[0],
                0.28,
            );
            c.draw_radial_aura_blob(
                hero_r,
                hero_r.left + inner_w * 0.74,
                hero_r.top + hero_h * 0.55,
                inner_w * 0.34,
                hero_h * 0.90,
                pal[1],
                0.24,
            );
            let hcx = hero_r.left + inner_w * 0.5;
            let hcy = hero_r.top + 56.0;
            c.fill_circle(hcx, hcy, 24.0, rgba(255, 255, 255, 1.0));
            c.draw_play_triangle(factories, hcx, hcy, 10.5, rgba(0, 0, 0, 1.0));
            c.draw_text(
                "Слушать VK Микс",
                &factories.fmt_h1,
                rect_f(hcx - 160.0, hero_r.top + 92.0, 320.0, 24.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
            c.draw_text(
                "Музыкальные рекомендации для вас",
                &factories.fmt_track_sub,
                rect_f(hcx - 180.0, hero_r.top + 118.0, 360.0, 20.0),
                rgba(164, 164, 180, 1.0),
                0,
            );
            if my >= stage.top && my <= stage.bottom {
                hits.push((hero_r, HitTarget::Action(UiAction::StartVkMix)));
            }
        }
        cur_y += hero_h + 20.0;
    }

    // 4. Горизонтальная сетка плейлистов / альбомов
    if !sec.playlists.is_empty() {
        let cap_r = rect_f(base_x, cur_y, inner_w, 24.0);
        if cap_r.bottom >= stage.top && cap_r.top <= stage.bottom {
            c.draw_text(
                "Плейлисты и подборки",
                &factories.fmt_h2,
                cap_r,
                rgba(244, 244, 248, 1.0),
                -1,
            );
        }
        cur_y += 30.0;

        let cols = ((inner_w / 154.0).floor() as usize).clamp(2, 8);
        let gap = 14.0;
        let card_w = (inner_w - gap * ((cols - 1) as f32)) / (cols as f32);
        let card_h = card_w + 44.0;
        let shown = sec.playlists.len().min(cols * 2);
        let rows_count = (shown + cols - 1) / cols;

        for row in 0..rows_count {
            let ry = cur_y + (row as f32) * (card_h + 14.0);
            if ry + card_h >= stage.top && ry <= stage.bottom {
                for col in 0..cols {
                    let pidx = row * cols + col;
                    if pidx >= shown {
                        break;
                    }
                    let pl = &sec.playlists[pidx];
                    let rx = base_x + (col as f32) * (card_w + gap);
                    let item_r = rect_f(rx, ry, card_w, card_h);
                    let hov = pt_in_rect(&item_r, mx, my);
                    if hov {
                        c.fill_round(
                            rect_f(rx - 5.0, ry - 5.0, card_w + 10.0, card_h + 8.0),
                            14.0,
                            rgba(255, 255, 255, 0.06),
                        );
                    }
                    let cov_r = rect_f(rx, ry, card_w, card_w);
                    c.fill_round(cov_r, 12.0, rgba(22, 22, 32, 1.0));
                    if !pl.cover_url.is_empty() {
                        let bkey = format!("144:{}", pl.cover_url);
                        if let Some(bmp) = c.get_bitmap(&bkey) {
                            c.draw_bitmap(&bmp, cov_r, 1.0);
                        } else {
                            if c.mark_url_pending(bkey) {
                                let _ = cover_req_tx.send((pl.cover_url.clone(), 144));
                            }
                            c.draw_brand_squircle(cov_r, 12.0, None);
                        }
                    } else {
                        c.draw_brand_squircle(cov_r, 12.0, None);
                    }
                    c.stroke_round(cov_r, 12.0, 1.0, rgba(255, 255, 255, 0.09));
                    c.draw_text(
                        &pl.title,
                        &factories.fmt_small_bold,
                        rect_f(rx, ry + card_w + 5.0, card_w, 18.0),
                        rgba(244, 244, 248, 1.0),
                        -1,
                    );
                    c.draw_text(
                        &pl.subtitle,
                        &factories.fmt_small,
                        rect_f(rx, ry + card_w + 22.0, card_w, 17.0),
                        rgba(138, 138, 154, 1.0),
                        -1,
                    );
                    if my >= stage.top && my <= stage.bottom {
                        hits.push((item_r, HitTarget::Action(UiAction::OpenPlaylist(pl.clone()))));
                    }
                }
            }
        }
        cur_y += (rows_count as f32) * (card_h + 14.0) + 10.0;
    }

    // 5. Виртуализированный список треков (O(видимых_строк) — 0 лагов даже на 3000 треков!)
    if !sec.tracks.is_empty() {
        let cap_title = if matches!(vm.active_kind, SectionKind::Radio) {
            format!("Эфирные станции ({})", sec.tracks.len())
        } else {
            format!("Треки ({})", sec.tracks.len())
        };
        let cap_r = rect_f(base_x, cur_y, inner_w, 26.0);
        if cap_r.bottom >= stage.top && cap_r.top <= stage.bottom {
            c.draw_text(
                &cap_title,
                &factories.fmt_h2,
                cap_r,
                rgba(244, 244, 248, 1.0),
                -1,
            );
        }
        cur_y += 32.0;

        let two_cols = matches!(vm.active_kind, SectionKind::General) && inner_w >= 760.0;
        let cols = if two_cols { 2usize } else { 1usize };
        let row_h = 54.0f32;
        let col_gap = 16.0f32;
        let col_w = if two_cols {
            (inner_w - col_gap) * 0.5
        } else {
            inner_w
        };
        let total_rows = (sec.tracks.len() + cols - 1) / cols;

        let first_vis_row = if cur_y < stage.top {
            (((stage.top - cur_y) / row_h).floor() as usize).saturating_sub(1)
        } else {
            0
        };
        let max_vis_rows = ((stage_h / row_h).ceil() as usize) + 3;
        let end_row = (first_vis_row + max_vis_rows).min(total_rows);

        let cur_playing_key = vm.current_track.map(|t| t.audio_key());

        for r_idx in first_vis_row..end_row {
            let ry = cur_y + (r_idx as f32) * row_h;
            for c_idx in 0..cols {
                let tidx = r_idx * cols + c_idx;
                if tidx >= sec.tracks.len() {
                    break;
                }
                let tr = &sec.tracks[tidx];
                let rx = base_x + (c_idx as f32) * (col_w + col_gap);
                let row_rect = rect_f(rx, ry, col_w, row_h - 4.0);
                let is_cur = cur_playing_key.as_deref() == Some(tr.audio_key().as_str());
                let hov = pt_in_rect(&row_rect, mx, my);

                if is_cur {
                    c.fill_round(row_rect, 11.0, rgba(168, 85, 247, 0.15));
                    c.stroke_round(row_rect, 11.0, 1.0, rgba(192, 132, 252, 0.30));
                } else if hov {
                    c.fill_round(row_rect, 11.0, rgba(255, 255, 255, 0.068));
                }

                let cov_r = rect_f(rx + 7.0, ry + 5.0, 40.0, 40.0);
                c.fill_round(cov_r, 8.0, rgba(22, 22, 32, 1.0));
                if !tr.cover_url.is_empty() {
                    let bkey = format!("64:{}", tr.cover_url);
                    if let Some(bmp) = c.get_bitmap(&bkey) {
                        c.draw_bitmap(&bmp, cov_r, 1.0);
                    } else {
                        if c.mark_url_pending(bkey) {
                            let _ = cover_req_tx.send((tr.cover_url.clone(), 64));
                        }
                        c.draw_brand_squircle(cov_r, 8.0, None);
                    }
                } else {
                    c.draw_brand_squircle(cov_r, 8.0, None);
                }

                if is_cur {
                    c.fill_round(cov_r, 8.0, rgba(0, 0, 0, 0.45));
                    if vm.is_playing {
                        c.draw_pause_bars(rx + 27.0, ry + 25.0, 12.0, rgba(255, 255, 255, 1.0));
                    } else {
                        c.draw_play_triangle(factories, rx + 27.0, ry + 25.0, 7.5, rgba(255, 255, 255, 1.0));
                    }
                }

                let heart_r = rect_f(row_rect.right - 78.0, ry + 11.0, 28.0, 28.0);
                let heart_hov = pt_in_rect(&heart_r, mx, my);
                let meta_w = (col_w - 140.0).max(40.0);

                c.draw_text(
                    &tr.title,
                    &factories.fmt_track_title,
                    rect_f(rx + 58.0, ry + 6.0, meta_w, 20.0),
                    if is_cur {
                        rgba(233, 213, 255, 1.0)
                    } else {
                        rgba(244, 244, 248, 1.0)
                    },
                    -1,
                );
                c.draw_text(
                    &tr.artist,
                    &factories.fmt_track_sub,
                    rect_f(rx + 58.0, ry + 25.0, meta_w, 18.0),
                    rgba(142, 142, 158, 1.0),
                    -1,
                );

                if !tr.is_live_radio && (hov || tr.is_liked) {
                    c.draw_heart_icon(
                        factories,
                        heart_r.left + 14.0,
                        heart_r.top + 14.0,
                        0.76,
                        tr.is_liked,
                        if tr.is_liked {
                            rgba(244, 63, 94, 1.0)
                        } else if heart_hov {
                            rgba(255, 255, 255, 1.0)
                        } else {
                            rgba(140, 140, 156, 1.0)
                        },
                    );
                }

                let dur_label = if tr.is_live_radio {
                    "LIVE".to_string()
                } else {
                    format_time(f64::from(tr.duration))
                };
                c.draw_text(
                    &dur_label,
                    &factories.fmt_small,
                    rect_f(row_rect.right - 48.0, ry, 40.0, row_h - 4.0),
                    if tr.is_live_radio {
                        rgba(52, 211, 153, 1.0)
                    } else {
                        rgba(130, 130, 146, 1.0)
                    },
                    1,
                );

                if my >= stage.top && my <= stage.bottom {
                    if !tr.is_live_radio && heart_hov {
                        hits.push((heart_r, HitTarget::Action(UiAction::ToggleTrackLike(tidx))));
                    } else {
                        hits.push((row_rect, HitTarget::Action(UiAction::PlaySectionTrack(tidx))));
                    }
                }
            }
        }

        cur_y += (total_rows as f32) * row_h + 24.0;
    }

    let total_content_h = (cur_y + scroll_y) - stage.top;
    let max_scroll = (total_content_h - stage_h).max(0.0);

    // Аккуратная полоса прокрутки справа
    if max_scroll > 8.0 {
        let sb_track = rect_f(stage.right - 8.0, stage.top + 6.0, 5.0, stage_h - 12.0);
        let track_h = sb_track.bottom - sb_track.top;
        let thumb_h = ((stage_h / total_content_h) * track_h).clamp(28.0, track_h);
        let thumb_y = sb_track.top + (scroll_y / max_scroll).clamp(0.0, 1.0) * (track_h - thumb_h);
        c.fill_round(
            rect_f(sb_track.left, thumb_y, 5.0, thumb_h),
            2.5,
            rgba(255, 255, 255, 0.22),
        );
        hits.push((
            rect_f(stage.right - 14.0, sb_track.top, 14.0, track_h),
            HitTarget::ScrollbarTrack(sb_track),
        ));
    }

    unsafe {
        c.rt.PopAxisAlignedClip();
    }
    max_scroll
}

#[allow(clippy::too_many_arguments)]
fn render_bottom_dock(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    win_h: f32,
    vm: &PlayerViewModel<'_>,
    pal: RgbTriplet,
    vibrancy_norm: f32,
    wave_phase: f32,
    smooth_wave_amp: f32,
    loader_phase: f32,
    pos_secs: f64,
    dragging_seek: bool,
    cur_cover: &str,
    prev_cover: &str,
    cover_fade: f32,
    cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
) {
    let dock = rect_f(0.0, win_h - 92.0, win_w, 92.0);
    c.fill_linear_grad_round(
        dock,
        0.0,
        pt2(0.0, dock.top),
        pt2(0.0, dock.bottom),
        &[
            (0.0, rgba(20, 20, 30, 0.78)),
            (1.0, rgba(8, 8, 14, 0.90)),
        ],
    );

    if vm.fx.waves {
        c.draw_audio_waves(
            factories,
            dock,
            pal[0],
            pal[1],
            pal[2],
            wave_phase,
            smooth_wave_amp,
            vibrancy_norm,
        );
    }

    c.draw_line(
        pt2(0.0, dock.top),
        pt2(win_w, dock.top),
        1.0,
        rgba(255, 255, 255, 0.15),
    );

    // 1. Левый блок: обложка с двухслойным кроссфейдом + название + исполнитель + лайк
    let cov_r = rect_f(18.0, dock.top + 19.0, 54.0, 54.0);
    c.fill_round(cov_r, 11.0, rgba(16, 16, 22, 1.0));
    draw_crossfaded_cover(c, cov_r, 11.0, cur_cover, prev_cover, cover_fade, cover_req_tx);
    c.stroke_round(cov_r, 11.0, 1.0, rgba(255, 255, 255, 0.12));
    if vm.is_buffering {
        c.draw_spinner_arc(
            factories,
            cov_r.left + 27.0,
            cov_r.top + 27.0,
            13.0,
            loader_phase * 2.5,
            2.2,
            rgba(0, 185, 255, 0.95),
        );
    }

    let left_max_w = (win_w * 0.28 - 96.0).clamp(90.0, 280.0);
    let title_str = vm
        .current_track
        .map(|t| t.title.as_str())
        .unwrap_or("VK Музыка готова");
    let artist_str = if let Some(t) = vm.current_track {
        t.artist.as_str()
    } else {
        "Выберите трек или включите VK Микс"
    };
    let liked = vm.current_track.map_or(false, |t| t.is_liked);

    let title_w = factories
        .measure_text_width(title_str, &factories.fmt_track_title)
        .min(left_max_w);
    c.draw_text(
        title_str,
        &factories.fmt_track_title,
        rect_f(84.0, dock.top + 24.0, left_max_w, 20.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    c.draw_text(
        artist_str,
        &factories.fmt_track_sub,
        rect_f(84.0, dock.top + 45.0, left_max_w, 19.0),
        rgba(150, 150, 165, 1.0),
        -1,
    );

    if vm.current_track.map_or(false, |t| !t.is_live_radio) {
        let heart_x = 84.0 + title_w.max(factories.measure_text_width(artist_str, &factories.fmt_track_sub).min(left_max_w)) + 8.0;
        let hr = rect_f(heart_x.min(84.0 + left_max_w + 6.0), dock.top + 31.0, 28.0, 28.0);
        let h_hov = pt_in_rect(&hr, mx, my);
        if h_hov {
            c.fill_round(hr, 8.0, rgba(255, 255, 255, 0.08));
        }
        c.draw_heart_icon(
            factories,
            hr.left + 14.0,
            hr.top + 14.0,
            0.80,
            liked,
            if liked {
                rgba(244, 63, 94, 1.0)
            } else if h_hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(136, 136, 152, 1.0)
            },
        );
        hits.push((hr, HitTarget::Action(UiAction::ToggleCurrentLike)));
    }

    // 2. Центральный блок: управление + ползунок таймлайна с предпросмотром времени
    let cx = win_w * 0.5;
    let cy_btn = dock.top + 31.0;

    let ctrl_defs: [(f32, &str, bool, UiAction); 6] = [
        (cx - 126.0, "🔀", vm.shuffle, UiAction::ToggleShuffle),
        (cx - 88.0, "-15с", false, UiAction::SeekRelative(-15.0)),
        (cx - 48.0, "⏮", false, UiAction::PrevTrack),
        (cx + 20.0, "⏭", false, UiAction::NextTrack),
        (cx + 56.0, "+30с", false, UiAction::SeekRelative(30.0)),
        (cx + 98.0, "🔁", vm.repeat, UiAction::ToggleRepeat),
    ];
    for (bx, lbl, act_flag, action) in ctrl_defs {
        let bw = if lbl.len() > 3 { 34.0 } else { 28.0 };
        let br = rect_f(bx, cy_btn - 14.0, bw, 28.0);
        let hov = pt_in_rect(&br, mx, my);
        if act_flag {
            c.fill_round(br, 8.0, rgba(255, 255, 255, 0.16));
        } else if hov {
            c.fill_round(br, 8.0, rgba(255, 255, 255, 0.085));
        }
        let col = if act_flag || hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(160, 160, 175, 1.0)
        };
        if lbl == "⏮" {
            c.draw_skip_icon(factories, br.left + bw * 0.5, cy_btn, false, col);
        } else if lbl == "⏭" {
            c.draw_skip_icon(factories, br.left + bw * 0.5, cy_btn, true, col);
        } else {
            c.draw_text(lbl, &factories.fmt_tiny_bold, br, col, 0);
        }
        hits.push((br, HitTarget::Action(action)));
    }

    // Главная круглая кнопка Play/Pause
    let play_r = rect_f(cx - 20.0, cy_btn - 20.0, 40.0, 40.0);
    c.fill_circle(cx, cy_btn, 20.0, rgba(255, 255, 255, 1.0));
    if vm.is_playing {
        c.draw_pause_bars(cx, cy_btn, 13.0, rgba(0, 0, 0, 1.0));
    } else {
        c.draw_play_triangle(factories, cx, cy_btn, 9.2, rgba(0, 0, 0, 1.0));
    }
    if vm.is_buffering {
        c.draw_spinner_arc(
            factories,
            cx,
            cy_btn,
            23.5,
            loader_phase * 2.5,
            2.3,
            rgba(168, 85, 247, 1.0),
        );
    }
    hits.push((play_r, HitTarget::Action(UiAction::TogglePlay)));

    // Таймлайн перемотки
    let seek_w = (win_w * 0.36).clamp(180.0, 460.0);
    let seek_rail = rect_f(cx - seek_w * 0.5, dock.top + 68.0, seek_w, 4.5);
    let seek_hit = rect_f(seek_rail.left, dock.top + 58.0, seek_w, 22.0);
    let seek_hov = pt_in_rect(&seek_hit, mx, my) || dragging_seek;

    c.draw_text(
        &format_time(pos_secs),
        &factories.fmt_small,
        rect_f(seek_rail.left - 46.0, dock.top + 60.0, 40.0, 20.0),
        rgba(140, 140, 155, 1.0),
        1,
    );
    let dur_str = if vm.current_track.map_or(false, |t| t.is_live_radio) {
        "LIVE".to_string()
    } else {
        format_time(vm.dur_secs)
    };
    c.draw_text(
        &dur_str,
        &factories.fmt_small,
        rect_f(seek_rail.right + 7.0, dock.top + 60.0, 44.0, 20.0),
        rgba(140, 140, 155, 1.0),
        -1,
    );

    let rail_h = if seek_hov { 6.0 } else { 4.2 };
    let rail_y = dock.top + 70.0 - rail_h * 0.5;
    c.fill_round(
        rect_f(seek_rail.left, rail_y, seek_w, rail_h),
        rail_h * 0.5,
        rgba(255, 255, 255, 0.16),
    );
    let ratio = if vm.dur_secs > 0.5 {
        ((pos_secs / vm.dur_secs) as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fill_w = seek_w * ratio;
    if fill_w > 1.0 {
        c.fill_round(
            rect_f(seek_rail.left, rail_y, fill_w, rail_h),
            rail_h * 0.5,
            rgba(255, 255, 255, 1.0),
        );
    }
    if seek_hov && vm.dur_secs > 0.5 {
        c.fill_circle(seek_rail.left + fill_w, dock.top + 70.0, 6.2, rgba(255, 255, 255, 1.0));
        let hover_ratio = ((mx - seek_rail.left) / seek_w).clamp(0.0, 1.0);
        let tip_secs = if dragging_seek {
            pos_secs
        } else {
            f64::from(hover_ratio) * vm.dur_secs
        };
        let tip_x = (seek_rail.left + (if dragging_seek { ratio } else { hover_ratio }) * seek_w - 24.0)
            .clamp(seek_rail.left, seek_rail.right - 48.0);
        let tip_r = rect_f(tip_x, dock.top + 38.0, 48.0, 20.0);
        c.draw_glass_panel(
            tip_r,
            6.0,
            rgba(22, 22, 34, 0.92),
            rgba(12, 12, 20, 0.96),
            rgba(255, 255, 255, 0.22),
        );
        c.draw_text(&format_time(tip_secs), &factories.fmt_tiny_bold, tip_r, rgba(255, 255, 255, 1.0), 0);
    }
    hits.push((seek_hit, HitTarget::SeekBar(seek_rail)));

    // 3. Правый блок: Скорость, Таймер сна, Мини-плеер, Громкость
    let mut rx = win_w - 18.0;
    let eff_vol = if vm.muted { 0.0 } else { vm.volume.clamp(0.0, 1.0) };

    let pct_r = rect_f(rx - 32.0, dock.top + 34.0, 32.0, 24.0);
    c.draw_text(
        &format!("{}%", (eff_vol * 100.0).round() as u32),
        &factories.fmt_small,
        pct_r,
        rgba(148, 148, 162, 1.0),
        1,
    );
    rx -= 36.0;

    let vol_w = if win_w < 960.0 { 58.0 } else { 78.0 };
    let vol_rail = rect_f(rx - vol_w, dock.top + 44.0, vol_w, 4.0);
    let vol_hit = rect_f(vol_rail.left, dock.top + 32.0, vol_w, 28.0);
    c.fill_round(vol_rail, 2.0, rgba(255, 255, 255, 0.18));
    let vfill = vol_w * (eff_vol as f32);
    if vfill > 1.0 {
        c.fill_round(
            rect_f(vol_rail.left, vol_rail.top, vfill, 4.0),
            2.0,
            rgba(255, 255, 255, 0.96),
        );
    }
    c.fill_circle(vol_rail.left + vfill, dock.top + 46.0, 5.5, rgba(255, 255, 255, 1.0));
    hits.push((vol_hit, HitTarget::VolumeBar(vol_rail)));
    rx -= vol_w + 6.0;

    let mute_r = rect_f(rx - 28.0, dock.top + 32.0, 28.0, 28.0);
    c.draw_text(
        if eff_vol < 0.01 { "🔇" } else { "🔊" },
        &factories.fmt_small,
        mute_r,
        rgba(165, 165, 180, 1.0),
        0,
    );
    hits.push((mute_r, HitTarget::Action(UiAction::ToggleMute)));
    rx -= 32.0;

    if win_w >= 860.0 {
        let sleep_r = rect_f(rx - 30.0, dock.top + 33.0, 28.0, 26.0);
        let sleep_act = vm.sleep_minutes_left.is_some();
        if sleep_act {
            c.fill_round(sleep_r, 7.0, rgba(168, 85, 247, 0.25));
        }
        let sleep_lbl = if let Some(m) = vm.sleep_minutes_left {
            format!("{m}м")
        } else {
            "🕒".to_string()
        };
        c.draw_text(
            &sleep_lbl,
            &factories.fmt_tiny_bold,
            sleep_r,
            if sleep_act {
                rgba(233, 213, 255, 1.0)
            } else {
                rgba(160, 160, 175, 1.0)
            },
            0,
        );
        hits.push((sleep_r, HitTarget::Action(UiAction::CycleSleepTimer)));
        rx -= 33.0;

        let sp_r = rect_f(rx - 36.0, dock.top + 33.0, 34.0, 26.0);
        let sp_act = (vm.playback_rate - 1.0).abs() > 0.01;
        c.fill_round(
            sp_r,
            7.5,
            if sp_act {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(255, 255, 255, 0.08)
            },
        );
        c.stroke_round(sp_r, 7.5, 1.0, rgba(255, 255, 255, 0.15));
        c.draw_text(
            &format!("{}x", vm.playback_rate),
            &factories.fmt_tiny_bold,
            sp_r,
            if sp_act {
                rgba(0, 0, 0, 1.0)
            } else {
                rgba(230, 230, 240, 1.0)
            },
            0,
        );
        hits.push((sp_r, HitTarget::Action(UiAction::CycleSpeed)));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_mini_player_layout(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    win_h: f32,
    vm: &PlayerViewModel<'_>,
    pal: RgbTriplet,
    vibrancy_norm: f32,
    wave_phase: f32,
    smooth_wave_amp: f32,
    loader_phase: f32,
    pos_secs: f64,
    cur_cover: &str,
    prev_cover: &str,
    cover_fade: f32,
    cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
) {
    if vm.fx.waves {
        c.draw_audio_waves(
            factories,
            rect_f(0.0, win_h - 86.0, win_w, 86.0),
            pal[0],
            pal[1],
            pal[2],
            wave_phase,
            smooth_wave_amp,
            vibrancy_norm,
        );
    }

    // Компактная шапка 32px
    c.fill_rect(rect_f(0.0, 0.0, win_w, 32.0), rgba(6, 6, 10, 0.72));
    c.draw_line(
        pt2(0.0, 32.0),
        pt2(win_w, 32.0),
        1.0,
        rgba(255, 255, 255, 0.08),
    );
    c.draw_brand_squircle(rect_f(10.0, 6.0, 20.0, 20.0), 6.0, None);
    c.draw_text(
        "VK Музыка",
        &factories.fmt_small_bold,
        rect_f(36.0, 0.0, 90.0, 32.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );

    let b_expand = rect_f(win_w - 64.0, 3.0, 28.0, 26.0);
    let b_close = rect_f(win_w - 33.0, 3.0, 28.0, 26.0);
    if pt_in_rect(&b_expand, mx, my) {
        c.fill_round(b_expand, 6.0, rgba(255, 255, 255, 0.12));
    }
    if pt_in_rect(&b_close, mx, my) {
        c.fill_round(b_close, 6.0, rgba(225, 29, 72, 0.90));
    }
    c.draw_text("⧉", &factories.fmt_small_bold, b_expand, rgba(230, 230, 240, 1.0), 0);
    c.draw_text("✕", &factories.fmt_small_bold, b_close, rgba(230, 230, 240, 1.0), 0);
    hits.push((b_expand, HitTarget::Action(UiAction::ToggleMiniMode)));
    hits.push((b_close, HitTarget::Action(UiAction::HideToTray)));

    // Обложка + метаданные + лайк
    let cov_r = rect_f(14.0, 42.0, 46.0, 46.0);
    c.fill_round(cov_r, 10.0, rgba(18, 18, 26, 1.0));
    draw_crossfaded_cover(c, cov_r, 10.0, cur_cover, prev_cover, cover_fade, cover_req_tx);

    let title_str = vm
        .current_track
        .map(|t| t.title.as_str())
        .unwrap_or("VK Музыка");
    let artist_str = vm
        .current_track
        .map(|t| t.artist.as_str())
        .unwrap_or("Готов к воспроизведению");
    c.draw_text(
        title_str,
        &factories.fmt_track_title,
        rect_f(70.0, 45.0, win_w - 116.0, 20.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    c.draw_text(
        artist_str,
        &factories.fmt_small,
        rect_f(70.0, 65.0, win_w - 116.0, 18.0),
        rgba(155, 155, 170, 1.0),
        -1,
    );

    let liked = vm.current_track.map_or(false, |t| t.is_liked);
    let hr = rect_f(win_w - 40.0, 51.0, 28.0, 28.0);
    c.draw_heart_icon(
        factories,
        hr.left + 14.0,
        hr.top + 14.0,
        0.78,
        liked,
        if liked {
            rgba(244, 63, 94, 1.0)
        } else {
            rgba(180, 180, 195, 1.0)
        },
    );
    hits.push((hr, HitTarget::Action(UiAction::ToggleCurrentLike)));

    // Нижняя строка мини-плеера: Prev / Play / Next + Seek
    let prev_r = rect_f(12.0, 106.0, 28.0, 28.0);
    let play_r = rect_f(44.0, 103.0, 34.0, 34.0);
    let next_r = rect_f(82.0, 106.0, 28.0, 28.0);
    c.draw_skip_icon(factories, 26.0, 120.0, false, rgba(235, 235, 245, 1.0));
    c.fill_circle(61.0, 120.0, 17.0, rgba(255, 255, 255, 1.0));
    if vm.is_playing {
        c.draw_pause_bars(61.0, 120.0, 11.0, rgba(0, 0, 0, 1.0));
    } else {
        c.draw_play_triangle(factories, 61.0, 120.0, 7.8, rgba(0, 0, 0, 1.0));
    }
    if vm.is_buffering {
        c.draw_spinner_arc(
            factories,
            61.0,
            120.0,
            20.0,
            loader_phase * 2.5,
            2.0,
            rgba(168, 85, 247, 1.0),
        );
    }
    c.draw_skip_icon(factories, 96.0, 120.0, true, rgba(235, 235, 245, 1.0));
    hits.push((prev_r, HitTarget::Action(UiAction::PrevTrack)));
    hits.push((play_r, HitTarget::Action(UiAction::TogglePlay)));
    hits.push((next_r, HitTarget::Action(UiAction::NextTrack)));

    let seek_rail = rect_f(120.0, 118.0, (win_w - 168.0).max(60.0), 4.2);
    c.fill_round(seek_rail, 2.1, rgba(255, 255, 255, 0.18));
    let ratio = if vm.dur_secs > 0.5 {
        ((pos_secs / vm.dur_secs) as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fw = (seek_rail.right - seek_rail.left) * ratio;
    if fw > 1.0 {
        c.fill_round(
            rect_f(seek_rail.left, seek_rail.top, fw, 4.2),
            2.1,
            rgba(255, 255, 255, 1.0),
        );
    }
    c.draw_text(
        &format_time(pos_secs),
        &factories.fmt_tiny_bold,
        rect_f(seek_rail.right + 6.0, 110.0, 38.0, 20.0),
        rgba(175, 175, 190, 1.0),
        1,
    );
    hits.push((
        rect_f(seek_rail.left, 106.0, seek_rail.right - seek_rail.left, 28.0),
        HitTarget::SeekBar(seek_rail),
    ));
}

fn render_settings_popover(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    vm: &PlayerViewModel<'_>,
) {
    let pop = rect_f(win_w - 342.0, 54.0, 328.0, 336.0);
    c.draw_glass_panel(
        pop,
        18.0,
        rgba(18, 18, 28, 0.95),
        rgba(11, 11, 18, 0.98),
        rgba(255, 255, 255, 0.20),
    );

    c.draw_text(
        "Настройки и диагностика",
        &factories.fmt_nav_bold,
        rect_f(pop.left + 16.0, pop.top + 12.0, 240.0, 24.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    let cls = rect_f(pop.right - 36.0, pop.top + 11.0, 24.0, 24.0);
    c.draw_text("✕", &factories.fmt_small, cls, rgba(160, 160, 175, 1.0), 0);
    hits.push((cls, HitTarget::CloseSettings));
    c.draw_line(
        pt2(pop.left + 16.0, pop.top + 42.0),
        pt2(pop.right - 16.0, pop.top + 42.0),
        1.0,
        rgba(255, 255, 255, 0.08),
    );

    // 1. Переключатель Аудио-волны
    let r_waves = rect_f(pop.left + 16.0, pop.top + 50.0, 296.0, 38.0);
    c.draw_text(
        "Аудио-волны в плеере",
        &factories.fmt_small_bold,
        rect_f(r_waves.left, r_waves.top, 230.0, 20.0),
        rgba(240, 240, 246, 1.0),
        -1,
    );
    c.draw_text(
        "Плавные волны под цвет обложки",
        &factories.fmt_small,
        rect_f(r_waves.left, r_waves.top + 18.0, 230.0, 17.0),
        rgba(130, 130, 146, 1.0),
        -1,
    );
    draw_toggle_switch(c, r_waves.right - 36.0, r_waves.top + 9.0, vm.fx.waves);
    let mut fx_w = vm.fx.clone();
    fx_w.waves = !fx_w.waves;
    hits.push((r_waves, HitTarget::Action(UiAction::SetFx(fx_w))));

    // 2. Переключатель Атмосферное свечение
    let r_aura = rect_f(pop.left + 16.0, pop.top + 96.0, 296.0, 38.0);
    c.draw_text(
        "Атмосферное свечение",
        &factories.fmt_small_bold,
        rect_f(r_aura.left, r_aura.top, 230.0, 20.0),
        rgba(240, 240, 246, 1.0),
        -1,
    );
    c.draw_text(
        "Мягкий градиент от обложки снизу",
        &factories.fmt_small,
        rect_f(r_aura.left, r_aura.top + 18.0, 230.0, 17.0),
        rgba(130, 130, 146, 1.0),
        -1,
    );
    draw_toggle_switch(c, r_aura.right - 36.0, r_aura.top + 9.0, vm.fx.aura);
    let mut fx_a = vm.fx.clone();
    fx_a.aura = !fx_a.aura;
    hits.push((r_aura, HitTarget::Action(UiAction::SetFx(fx_a))));

    // 3. Ползунок Сочность градиента (10..100%)
    c.draw_text(
        "Сочность градиента и волн",
        &factories.fmt_small,
        rect_f(pop.left + 16.0, pop.top + 144.0, 210.0, 18.0),
        rgba(165, 165, 180, 1.0),
        -1,
    );
    c.draw_text(
        &format!("{}%", vm.fx.vibrancy),
        &factories.fmt_small_bold,
        rect_f(pop.right - 64.0, pop.top + 144.0, 48.0, 18.0),
        rgba(255, 255, 255, 1.0),
        1,
    );
    let vib_rail = rect_f(pop.left + 16.0, pop.top + 169.0, 296.0, 4.5);
    c.fill_round(vib_rail, 2.2, rgba(255, 255, 255, 0.16));
    let vib_ratio = (f32::from(vm.fx.vibrancy.clamp(10, 100)) - 10.0) / 90.0;
    let vib_fw = 296.0 * vib_ratio;
    c.fill_round(
        rect_f(vib_rail.left, vib_rail.top, vib_fw, 4.5),
        2.2,
        rgba(192, 132, 252, 1.0),
    );
    c.fill_circle(vib_rail.left + vib_fw, vib_rail.top + 2.2, 6.0, rgba(255, 255, 255, 1.0));
    hits.push((
        rect_f(vib_rail.left, vib_rail.top - 10.0, 296.0, 24.0),
        HitTarget::VibrancyBar(vib_rail),
    ));

    // 4. Блок TurboCache + Очистить
    let cache_box = rect_f(pop.left + 16.0, pop.top + 190.0, 296.0, 48.0);
    c.fill_round(cache_box, 12.0, rgba(255, 255, 255, 0.055));
    c.stroke_round(cache_box, 12.0, 1.0, rgba(255, 255, 255, 0.11));
    c.draw_text(
        &format!("Турбо-кэш: {}", vm.cache_size_label),
        &factories.fmt_small_bold,
        rect_f(cache_box.left + 12.0, cache_box.top + 6.0, 190.0, 19.0),
        rgba(244, 244, 248, 1.0),
        -1,
    );
    c.draw_text(
        "Сессия ВК сохраняется",
        &factories.fmt_small,
        rect_f(cache_box.left + 12.0, cache_box.top + 24.0, 190.0, 17.0),
        rgba(142, 142, 158, 1.0),
        -1,
    );
    let clr_btn = rect_f(cache_box.right - 88.0, cache_box.top + 10.0, 78.0, 28.0);
    let clr_hov = pt_in_rect(&clr_btn, mx, my);
    c.fill_round(
        clr_btn,
        8.0,
        if clr_hov {
            rgba(225, 29, 72, 1.0)
        } else {
            rgba(244, 63, 94, 0.16)
        },
    );
    c.stroke_round(clr_btn, 8.0, 1.0, rgba(244, 63, 94, 0.42));
    c.draw_text(
        "Очистить",
        &factories.fmt_small_bold,
        clr_btn,
        if clr_hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(253, 164, 175, 1.0)
        },
        0,
    );
    hits.push((clr_btn, HitTarget::Action(UiAction::ClearCache)));

    // 5. Лог диагностики
    let log_btn = rect_f(pop.left + 16.0, pop.top + 248.0, 296.0, 30.0);
    let log_hov = pt_in_rect(&log_btn, mx, my);
    c.fill_round(
        log_btn,
        8.5,
        if log_hov {
            rgba(255, 255, 255, 0.14)
        } else {
            rgba(255, 255, 255, 0.065)
        },
    );
    c.stroke_round(log_btn, 8.5, 1.0, rgba(255, 255, 255, 0.13));
    c.draw_text(
        "Открыть файл лога (vkm-player.log)",
        &factories.fmt_small_bold,
        log_btn,
        rgba(235, 235, 245, 1.0),
        0,
    );
    hits.push((log_btn, HitTarget::Action(UiAction::OpenLogFile)));

    // 6. Версия и проверка обновлений
    c.draw_text(
        &format!("Версия v{APP_VERSION}"),
        &factories.fmt_small,
        rect_f(pop.left + 16.0, pop.top + 292.0, 145.0, 28.0),
        rgba(148, 148, 164, 1.0),
        -1,
    );
    let upd_btn = rect_f(pop.right - 156.0, pop.top + 292.0, 140.0, 28.0);
    let upd_hov = pt_in_rect(&upd_btn, mx, my);
    c.fill_round(
        upd_btn,
        8.0,
        if upd_hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(255, 255, 255, 0.08)
        },
    );
    c.draw_text(
        "Проверить обновления",
        &factories.fmt_tiny_bold,
        upd_btn,
        if upd_hov {
            rgba(0, 0, 0, 1.0)
        } else {
            rgba(244, 244, 248, 1.0)
        },
        0,
    );
    hits.push((upd_btn, HitTarget::Action(UiAction::CheckUpdates)));
}

#[allow(clippy::too_many_arguments)]
fn render_offline_banner(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    side_w: f32,
    win_w: f32,
    reconnected: bool,
) {
    let bw = (win_w - side_w - 40.0).clamp(280.0, 540.0);
    let bx = side_w + ((win_w - side_w) - bw) * 0.5;
    let br = rect_f(bx, 56.0, bw, 52.0);
    c.draw_glass_panel(
        br,
        14.0,
        rgba(24, 16, 26, 0.92),
        rgba(14, 14, 22, 0.96),
        if reconnected {
            rgba(52, 211, 153, 0.55)
        } else {
            rgba(251, 113, 133, 0.50)
        },
    );
    c.draw_text(
        if reconnected {
            "Соединение восстановлено"
        } else {
            "Нет подключения к интернету"
        },
        &factories.fmt_small_bold,
        rect_f(br.left + 16.0, br.top + 7.0, bw - 120.0, 19.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    c.draw_text(
        if reconnected {
            "Медиатека синхронизируется..."
        } else {
            "Доступны сохранённые треки и разделы из Турбо-кэша"
        },
        &factories.fmt_small,
        rect_f(br.left + 16.0, br.top + 26.0, bw - 120.0, 18.0),
        rgba(170, 170, 186, 1.0),
        -1,
    );
    if !reconnected {
        let rb = rect_f(br.right - 98.0, br.top + 12.0, 84.0, 28.0);
        if pt_in_rect(&rb, mx, my) {
            c.fill_round(rb, 8.0, rgba(255, 255, 255, 1.0));
            c.draw_text("Повторить", &factories.fmt_tiny_bold, rb, rgba(0, 0, 0, 1.0), 0);
        } else {
            c.fill_round(rb, 8.0, rgba(255, 255, 255, 0.10));
            c.draw_text("Повторить", &factories.fmt_tiny_bold, rb, rgba(255, 255, 255, 1.0), 0);
        }
        hits.push((rb, HitTarget::Action(UiAction::ReloadSection)));
    }
}

fn render_update_banner(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    upd: &UpdateStatePayload,
) {
    let ub = rect_f(win_w - 372.0, 56.0, 354.0, 146.0);
    c.draw_glass_panel(
        ub,
        17.0,
        rgba(20, 18, 32, 0.94),
        rgba(12, 12, 20, 0.98),
        rgba(168, 115, 255, 0.50),
    );
    let ver = upd.latest_version.as_deref().unwrap_or("2.1.0");
    c.draw_text(
        &format!("Доступно обновление v{ver}"),
        &factories.fmt_nav_bold,
        rect_f(ub.left + 15.0, ub.top + 12.0, 295.0, 22.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    let cls = rect_f(ub.right - 34.0, ub.top + 10.0, 24.0, 24.0);
    c.draw_text("✕", &factories.fmt_small, cls, rgba(160, 160, 175, 1.0), 0);
    hits.push((cls, HitTarget::DismissUpdateBanner));

    let sub = upd
        .notes
        .as_deref()
        .or(upd.message.as_deref())
        .unwrap_or("Готова свежая сборка VK Музыки.");
    c.draw_text(
        sub,
        &factories.fmt_small,
        rect_f(ub.left + 15.0, ub.top + 38.0, 324.0, 20.0),
        rgba(175, 175, 192, 1.0),
        -1,
    );

    if upd.status == "downloading" {
        let pct = f32::from(upd.percent.unwrap_or(1).clamp(1, 100));
        let rail = rect_f(ub.left + 15.0, ub.top + 72.0, 324.0, 6.0);
        c.fill_round(rail, 3.0, rgba(255, 255, 255, 0.14));
        c.fill_round(
            rect_f(rail.left, rail.top, 324.0 * (pct / 100.0), 6.0),
            3.0,
            rgba(168, 85, 247, 1.0),
        );
        c.draw_text(
            &format!("Загрузка установщика... {}%", pct as u32),
            &factories.fmt_small_bold,
            rect_f(ub.left + 15.0, ub.top + 88.0, 324.0, 22.0),
            rgba(230, 230, 244, 1.0),
            -1,
        );
    } else {
        let b_inst = rect_f(ub.left + 15.0, ub.bottom - 44.0, 234.0, 32.0);
        let b_lat = rect_f(ub.right - 96.0, ub.bottom - 44.0, 81.0, 32.0);
        let hov = pt_in_rect(&b_inst, mx, my);
        c.fill_linear_grad_round(
            b_inst,
            9.0,
            pt2(b_inst.left, b_inst.top),
            pt2(b_inst.right, b_inst.bottom),
            &[
                (0.0, rgba(0, 119, 255, if hov { 1.0 } else { 0.92 })),
                (0.55, rgba(143, 43, 255, if hov { 1.0 } else { 0.92 })),
                (1.0, rgba(255, 42, 138, if hov { 1.0 } else { 0.92 })),
            ],
        );
        c.draw_text(
            "Установить и перезапустить",
            &factories.fmt_small_bold,
            b_inst,
            rgba(255, 255, 255, 1.0),
            0,
        );
        c.fill_round(b_lat, 9.0, rgba(255, 255, 255, 0.08));
        c.draw_text("Позже", &factories.fmt_small_bold, b_lat, rgba(200, 200, 214, 1.0), 0);
        hits.push((b_inst, HitTarget::Action(UiAction::InstallUpdate)));
        hits.push((b_lat, HitTarget::DismissUpdateBanner));
    }
}

fn draw_toggle_switch(c: &HwndCanvas, x: f32, y: f32, on: bool) {
    let r = rect_f(x, y, 36.0, 20.0);
    c.fill_round(
        r,
        10.0,
        if on {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(38, 38, 48, 1.0)
        },
    );
    let knob_x = if on { x + 26.0 } else { x + 10.0 };
    c.fill_circle(
        knob_x,
        y + 10.0,
        7.5,
        if on {
            rgba(0, 0, 0, 1.0)
        } else {
            rgba(154, 154, 170, 1.0)
        },
    );
}

fn draw_crossfaded_cover(
    c: &HwndCanvas,
    dst: D2D_RECT_F,
    radius: f32,
    cur_url: &str,
    prev_url: &str,
    fade: f32,
    cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
) {
    if fade < 1.0 && !prev_url.is_empty() {
        let pkey = format!("144:{prev_url}");
        if let Some(pbmp) = c.get_bitmap(&pkey) {
            c.draw_bitmap(&pbmp, dst, 1.0);
        }
    }
    if !cur_url.is_empty() {
        let ckey = format!("144:{cur_url}");
        if let Some(cbmp) = c.get_bitmap(&ckey) {
            c.draw_bitmap(&cbmp, dst, fade);
            return;
        }
        if c.mark_url_pending(ckey) {
            let _ = cover_req_tx.send((cur_url.to_string(), 144));
        }
    }
    c.draw_brand_squircle(dst, radius, None);
}

fn hit_resize_border(x: f32, y: f32, w: f32, h: f32) -> Option<ResizeDirection> {
    let corner = 8.0;
    let edge = 4.5;
    let left = x < corner;
    let right = x > w - corner;
    let top = y < corner;
    let bottom = y > h - corner;

    if top && left {
        Some(ResizeDirection::NorthWest)
    } else if top && right {
        Some(ResizeDirection::NorthEast)
    } else if bottom && left {
        Some(ResizeDirection::SouthWest)
    } else if bottom && right {
        Some(ResizeDirection::SouthEast)
    } else if y < edge {
        Some(ResizeDirection::North)
    } else if y > h - edge {
        Some(ResizeDirection::South)
    } else if x < edge {
        Some(ResizeDirection::West)
    } else if x > w - edge {
        Some(ResizeDirection::East)
    } else {
        None
    }
}

fn palette_to_f32(p: RgbTriplet) -> [[f32; 3]; 3] {
    [
        [f32::from(p[0][0]), f32::from(p[0][1]), f32::from(p[0][2])],
        [f32::from(p[1][0]), f32::from(p[1][1]), f32::from(p[1][2])],
        [f32::from(p[2][0]), f32::from(p[2][1]), f32::from(p[2][2])],
    ]
}

pub fn format_time(secs: f64) -> String {
    let s = secs.max(0.0).floor() as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let r = s % 60;
    if h > 0 {
        format!("{h}:{m:02}:{r:02}")
    } else {
        format!("{m}:{r:02}")
    }
}

fn read_win32_clipboard_unicode(raw_hwnd: isize) -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        let mut opened = false;
        for _ in 0..3 {
            if OpenClipboard(raw_hwnd as _) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if !opened {
            return None;
        }
        let hmem = GetClipboardData(CF_UNICODETEXT);
        if hmem.is_null() {
            let _ = CloseClipboard();
            return None;
        }
        let max_u16 = GlobalSize(hmem) / 2;
        let ptr = GlobalLock(hmem) as *const u16;
        let out = if !ptr.is_null() && max_u16 > 0 {
            let slice = std::slice::from_raw_parts(ptr, max_u16.min(4096));
            let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            Some(String::from_utf16_lossy(&slice[..len]))
        } else {
            None
        };
        if !ptr.is_null() {
            let _ = GlobalUnlock(hmem);
        }
        let _ = CloseClipboard();
        out
    }
}

fn write_win32_clipboard_unicode(raw_hwnd: isize, text: &str) {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };
    const CF_UNICODETEXT: u32 = 13;

    if text.is_empty() {
        return;
    }
    let wide_units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide_units.len() * 2;

    unsafe {
        if OpenClipboard(raw_hwnd as _) == 0 {
            return;
        }
        let _ = EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if !hmem.is_null() {
            let dst = GlobalLock(hmem) as *mut u16;
            if !dst.is_null() {
                std::ptr::copy_nonoverlapping(wide_units.as_ptr(), dst, wide_units.len());
                let _ = GlobalUnlock(hmem);
                if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                    let _ = GlobalFree(hmem);
                }
            } else {
                let _ = GlobalFree(hmem);
            }
        }
        let _ = CloseClipboard();
    }
}
