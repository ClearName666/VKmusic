use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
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
    ease_out_cubic, pt2, pt_in_rect, rect_f, rgba, D2dSharedFactories, EndDrawOutcome, HwndCanvas,
    VectorIcon,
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
    ToggleFullscreen,
    HideToTray,
    ToggleMiniMode,
}

#[derive(Clone)]
enum HitTarget {
    NoOp,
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

struct OutgoingSectionState {
    kind: SectionKind,
    view: Arc<VkSectionView>,
    scroll_y: f32,
    dir_sign: f32,
}

pub struct PlayerViewModel<'a> {
    pub active_kind: &'a SectionKind,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub section: Option<&'a Arc<VkSectionView>>,
    pub is_loading_section: bool,
    pub is_loading_more: bool,
    pub can_load_more: bool,
    pub section_error: Option<&'a str>,
    pub has_session: bool,
    pub is_online: bool,
    pub reconnected_flash: bool,
    pub current_track: Option<&'a VkTrack>,
    pub is_vk_mix_active: bool,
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
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub is_win10: bool,
}

pub struct UiD2dState {
    canvas: Option<HwndCanvas>,
    scene_hits: Vec<(D2D_RECT_F, HitTarget)>,
    overlay_hits: Vec<(D2D_RECT_F, HitTarget)>,
    cached_eq_overlay: Option<(D2D_RECT_F, f32)>,
    cached_mix_overlay: Option<(D2D_RECT_F, bool)>,
    cursor_x: f32,
    cursor_y: f32,
    modifiers: ModifiersState,
    active_drag: ActiveDrag,
    pending_titlebar_drag: Option<(f32, f32)>,
    drag_seek_ratio: f32,
    seek_guard_until: Option<Instant>,
    committed_seek_secs: f64,

    // Поиск с полной поддержкой кириллицы, UTF-8 границ и буфера обмена
    pub search_query: String,
    search_cursor_byte: usize,
    pub search_focused: bool,
    last_search_base: String,
    pub subbar_chips: Vec<(String, String)>,
    pub active_chip_idx: usize,

    // Инерционный скролл ProMotion + каскадная подгрузка страниц + плавное проявление треков
    pub scroll_y: f32,
    pub target_scroll_y: f32,
    scroll_dir_sign: f32,
    pub max_scroll_y: f32,
    row_reveal: HashMap<u32, f32>,
    pl_reveal: HashMap<u32, f32>,
    cascade_drop: HashMap<u32, f32>,
    load_more_latched_scroll: Option<f32>,
    hover_glows: HashMap<u32, f32>,

    // Плавные стеклянные переходы между разделами и скользящая плашка навигации (iOS VK Music style)
    outgoing_sec: Option<OutgoingSectionState>,
    pub sec_trans_t: f32,
    nav_pill_y: f32,
    nav_pill_initialized: bool,

    // Настройки, тосты и баннеры с пружинной прозрачностью
    pub settings_open: bool,
    settings_anim_t: f32,
    pub update_banner_dismissed: bool,
    update_anim_t: f32,
    offline_anim_t: f32,
    toast_text: String,
    toast_until: Option<Instant>,
    toast_anim_t: f32,
    last_titlebar_click: Option<(Instant, f32, f32)>,

    // Плавные анимации Direct2D (60-240 FPS VSync, работают непрерывно даже без мыши на окне!)
    current_palette: [[f32; 3]; 3],
    target_palette: [[f32; 3]; 3],
    pub wave_phase: f32,
    pub aura_phase: f32,
    smooth_wave_amp: f32,
    cover_play_scale: f32,
    loader_phase: f32,
    caret_phase: f32,
    last_frame_instant: Option<Instant>,

    // Двойной буфер кроссфейда обложки в плеере
    cur_cover_url: String,
    prev_cover_url: String,
    cover_fade: f32,

    // Плавное раскрытие окна без пересоздания текстур + мгновенная синхронизация лайков в «Моей музыке»
    pub window_rect_animating: bool,
    pending_scene_cache_cap: Option<(f32, f32)>,
    pub playing_alt_audio_key: Option<String>,
    like_gen: u64,
}

impl UiD2dState {
    pub fn new(initial_palette: RgbTriplet) -> Self {
        let pal_f = palette_to_f32(initial_palette);
        Self {
            canvas: None,
            scene_hits: Vec::with_capacity(96),
            overlay_hits: Vec::with_capacity(32),
            cached_eq_overlay: None,
            cached_mix_overlay: None,
            cursor_x: -100.0,
            cursor_y: -100.0,
            modifiers: ModifiersState::empty(),
            active_drag: ActiveDrag::None,
            pending_titlebar_drag: None,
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
            scroll_dir_sign: 1.0,
            max_scroll_y: 0.0,
            row_reveal: HashMap::with_capacity(48),
            pl_reveal: HashMap::with_capacity(24),
            cascade_drop: HashMap::with_capacity(32),
            load_more_latched_scroll: None,
            hover_glows: HashMap::with_capacity(64),
            outgoing_sec: None,
            sec_trans_t: 1.0,
            nav_pill_y: 148.0,
            nav_pill_initialized: false,
            settings_open: false,
            settings_anim_t: 0.0,
            update_banner_dismissed: false,
            update_anim_t: 0.0,
            offline_anim_t: 0.0,
            toast_text: String::new(),
            toast_until: None,
            toast_anim_t: 0.0,
            last_titlebar_click: None,
            current_palette: pal_f,
            target_palette: pal_f,
            wave_phase: 0.0,
            aura_phase: 0.0,
            smooth_wave_amp: 0.18,
            cover_play_scale: 0.94,
            loader_phase: 0.0,
            caret_phase: 0.0,
            last_frame_instant: None,
            cur_cover_url: String::new(),
            prev_cover_url: String::new(),
            cover_fade: 1.0,
            window_rect_animating: false,
            pending_scene_cache_cap: None,
            playing_alt_audio_key: None,
            like_gen: 0,
        }
    }

    pub fn attach_custom_canvas(&mut self, canvas: HwndCanvas) {
        self.canvas = Some(canvas);
    }

    pub fn settle_demo_animations(&mut self, cover_url: &str) {
        self.cur_cover_url = cover_url.to_string();
        self.prev_cover_url.clear();
        self.cover_fade = 1.0;
        self.cover_play_scale = 1.0;
        self.smooth_wave_amp = 1.0;
        if self.settings_open {
            self.settings_anim_t = 1.0;
        }
        self.last_frame_instant = None;
    }

    pub fn is_dragging(&self) -> bool {
        self.active_drag != ActiveDrag::None || self.pending_titlebar_drag.is_some()
    }

    pub fn preallocate_scene_cache(&mut self, min_dip_w: f32, min_dip_h: f32) {
        if let Some(ref c) = self.canvas {
            c.ensure_scene_cache_capacity(min_dip_w, min_dip_h);
        } else {
            self.pending_scene_cache_cap = Some((min_dip_w, min_dip_h));
        }
    }

    pub fn bump_like_generation(&mut self) {
        self.like_gen = self.like_gen.wrapping_add(1);
        if let Some(ref c) = self.canvas {
            c.invalidate_scene_cache();
        }
    }

    /// Плавное появление нового лайкнутого трека в самой первой строке «Моей музыки» без перезагрузки списка!
    pub fn notify_track_prepended_at_top(&mut self) {
        self.row_reveal.insert(0, 1.0);
        self.cascade_drop.insert(0, 0.02);
        self.bump_like_generation();
    }

    pub fn release_gpu_resources_for_tray(&mut self) {
        self.canvas = None;
        self.active_drag = ActiveDrag::None;
        self.pending_titlebar_drag = None;
        self.last_frame_instant = None;
        self.cursor_x = -200.0;
        self.cursor_y = -200.0;
        self.hover_glows.clear();
        self.window_rect_animating = false;
        self.pending_scene_cache_cap = None;
    }

    pub fn has_gpu_canvas(&self) -> bool {
        self.canvas.is_some()
    }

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

    /// Запускает стеклянный кроссфейд-слайд при переходе между разделами!
    pub fn begin_section_transition(
        &mut self,
        prev_kind: SectionKind,
        prev_view: Option<Arc<VkSectionView>>,
        next_kind: &SectionKind,
    ) {
        let prev_ord = section_order_index(&prev_kind);
        let next_ord = section_order_index(next_kind);
        let dir_sign = if next_ord >= prev_ord { 1.0 } else { -1.0 };

        if let Some(view) = prev_view {
            if prev_kind != *next_kind {
                self.outgoing_sec = Some(OutgoingSectionState {
                    kind: prev_kind,
                    view,
                    scroll_y: self.scroll_y,
                    dir_sign,
                });
                self.sec_trans_t = 0.0;
            }
        }
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
        self.scroll_dir_sign = 1.0;
        self.row_reveal.clear();
        self.pl_reveal.clear();
        self.cascade_drop.clear();
        self.load_more_latched_scroll = None;
    }

    /// Активирует каскадное появление сверху вниз для новой порции подгруженных треков бесконечной прокрутки!
    pub fn notify_tracks_appended(
        &mut self,
        first_new_idx: usize,
        new_total_len: usize,
        two_cols: bool,
    ) {
        self.load_more_latched_scroll = None;
        let cols = if two_cols { 2 } else { 1 };
        let first_row = first_new_idx / cols;
        let end_row = (new_total_len + cols - 1) / cols;
        for (stagger, r_idx) in (first_row..end_row).enumerate() {
            let r_u32 = r_idx as u32;
            self.row_reveal.insert(r_u32, 1.0);
            let start_p = -((stagger.min(14) as f32) * 0.115);
            self.cascade_drop.insert(r_u32, start_p);
        }
        if let Some(ref c) = self.canvas {
            c.invalidate_scene_cache();
        }
    }

    pub fn latch_load_more_until_scroll(&mut self) {
        self.load_more_latched_scroll = Some(self.target_scroll_y);
    }

    pub fn should_request_more_tracks(
        &self,
        can_load_more: bool,
        is_loading_more: bool,
        is_loading_section: bool,
    ) -> bool {
        if !can_load_more || is_loading_more || is_loading_section || self.max_scroll_y <= 32.0 {
            return false;
        }
        if let Some(latched) = self.load_more_latched_scroll {
            if self.target_scroll_y <= latched + 24.0 {
                return false;
            }
        }
        self.target_scroll_y >= (self.max_scroll_y - 360.0).max(16.0)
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

    pub fn upload_cover_ready(&mut self, key: String, w: u32, h: u32, bgra: &[u8]) {
        if let Some(ref mut c) = self.canvas {
            c.upload_premultiplied_bgra_bitmap_ready(key, w, h, bgra);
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

    /// Единая точка приёма символов `WM_CHAR` / IME в строке поиска (исключает дублирование с `WM_KEYDOWN`).
    pub fn on_ime_text(&mut self, text: &str) {
        if !self.search_focused {
            return;
        }
        if (self.modifiers.control_key() && !self.modifiers.alt_key()) || self.modifiers.super_key()
        {
            return;
        }
        let filtered: String = text
            .chars()
            .filter(|c| !matches!(c, '\r' | '\n' | '\t' | '\u{7f}') && !c.is_control())
            .collect();
        self.insert_search_filtered(&filtered);
    }

    fn insert_search_paste(&mut self, raw: &str) {
        let filtered: String = raw
            .chars()
            .map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c })
            .filter(|c| *c != '\u{7f}' && !c.is_control())
            .collect();
        self.insert_search_filtered(&filtered);
    }

    fn insert_search_filtered(&mut self, filtered: &str) {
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
        _text: Option<&str>,
        pressed: bool,
        is_fullscreen: bool,
    ) -> Option<UiAction> {
        if !pressed {
            return None;
        }
        let ctrl = self.modifiers.control_key() && !self.modifiers.alt_key();

        if !ctrl && !self.modifiers.alt_key() && !self.modifiers.super_key() {
            if matches!(physical_key, KeyCode::F11) {
                return Some(UiAction::ToggleFullscreen);
            }
        }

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
                        self.insert_search_paste(&clip);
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
            if is_fullscreen {
                return Some(UiAction::ToggleFullscreen);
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
            // Печатные символы (включая пробел) поступают строго один раз через `WindowEvent::ReceivedImeText`!
            return None;
        }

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
            self.scroll_dir_sign = if delta_y < 0.0 { 1.0 } else { -1.0 };
            self.target_scroll_y =
                (self.target_scroll_y - delta_y * 84.0).clamp(0.0, self.max_scroll_y);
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

        if let Some((sx, sy)) = self.pending_titlebar_drag {
            if (self.cursor_x - sx).hypot(self.cursor_y - sy) >= 3.5 {
                self.pending_titlebar_drag = None;
                self.last_titlebar_click = None;
                return Some(UiAction::DragWindow);
            }
        }

        match self.active_drag {
            ActiveDrag::None => None,
            ActiveDrag::Seek(r) => {
                self.drag_seek_ratio =
                    ((self.cursor_x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                None
            }
            ActiveDrag::Volume(r) => {
                let ratio =
                    ((self.cursor_x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                Some(UiAction::SetVolume(f64::from(ratio)))
            }
            ActiveDrag::Vibrancy(r) => {
                let ratio =
                    ((self.cursor_x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0);
                let vib = (10.0 + ratio * 90.0).round().clamp(10.0, 100.0) as u8;
                let mut next_fx = fx;
                next_fx.vibrancy = vib;
                Some(UiAction::SetFx(next_fx))
            }
            ActiveDrag::Scrollbar(r) => {
                let ratio = ((self.cursor_y - r.top) / (r.bottom - r.top).max(1.0)).clamp(0.0, 1.0);
                let next_s = ratio * self.max_scroll_y;
                self.scroll_dir_sign = if next_s >= self.scroll_y { 1.0 } else { -1.0 };
                self.target_scroll_y = next_s;
                self.scroll_y = next_s;
                None
            }
        }
    }

    pub fn on_cursor_left(&mut self, window: &Window) {
        // Убираем ховер-координату при уходе мыши за пределы окна, НЕ останавливая VSync-анимации!
        self.cursor_x = -200.0;
        self.cursor_y = -200.0;
        window.request_redraw();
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
            self.pending_titlebar_drag = None;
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

        if !is_mini && !is_maximized {
            if let Some(dir) = hit_resize_border(x, y, win_w, win_h) {
                return Some(UiAction::ResizeWindow(dir));
            }
        }

        let mut clicked_target: Option<HitTarget> = None;
        for (rect, target) in self
            .overlay_hits
            .iter()
            .rev()
            .chain(self.scene_hits.iter().rev())
        {
            if pt_in_rect(rect, x, y) {
                clicked_target = Some(target.clone());
                break;
            }
        }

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
                HitTarget::NoOp => return None,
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

        let tb_h = if is_mini { 32.0 } else { 46.0 };
        if y <= tb_h {
            if is_mini {
                return Some(UiAction::DragWindow);
            }
            let now = Instant::now();
            if let Some((prev_t, px, py)) = self.last_titlebar_click {
                if now.duration_since(prev_t) < Duration::from_millis(380)
                    && (x - px).hypot(y - py) <= 8.0
                {
                    self.last_titlebar_click = None;
                    self.pending_titlebar_drag = None;
                    return Some(UiAction::ToggleMaximize);
                }
            }
            self.last_titlebar_click = Some((now, x, y));
            self.pending_titlebar_drag = Some((x, y));
            return None;
        }

        None
    }

    /// Возвращает `(keep_animating, high_fps_needed)`:
    /// - `high_fps_needed == true` включает 120–240 FPS VSync во время скролла, переходов и наведения;
    /// - `high_fps_needed == false` при играющей музыке включает Eco-режим (20–28 FPS + кэш GPU-слоёв, ~0.1% ЦП / ~0.5% ГП)!
    pub fn render(
        &mut self,
        factories: &D2dSharedFactories,
        window: &Window,
        vm: &PlayerViewModel<'_>,
        cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
    ) -> (bool, bool) {
        let sz = window.inner_size();
        if sz.width == 0 || sz.height == 0 {
            return (false, false);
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
                if let Some((mw, mh)) = self.pending_scene_cache_cap.take() {
                    c.ensure_scene_cache_capacity(mw, mh);
                }
                self.canvas = Some(c);
            }
        }

        self.render_for_size(factories, win_w, win_h, vm, cover_req_tx)
    }

    pub fn render_for_size(
        &mut self,
        factories: &D2dSharedFactories,
        win_w: f32,
        win_h: f32,
        vm: &PlayerViewModel<'_>,
        cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
    ) -> (bool, bool) {
        let now = Instant::now();
        let dt = self
            .last_frame_instant
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.05))
            .unwrap_or(1.0 / 60.0);
        self.last_frame_instant = Some(now);

        // 1. Кроссфейд обложки и масштаб в такт Play/Pause (как в iOS Музыке)
        let next_cov = vm
            .current_track
            .map(|t| t.cover_url.as_str())
            .unwrap_or_default();
        if next_cov != self.cur_cover_url {
            self.prev_cover_url = std::mem::replace(&mut self.cur_cover_url, next_cov.to_string());
            self.cover_fade = 0.0;
        }
        if self.cover_fade < 1.0 {
            self.cover_fade = (self.cover_fade + dt * 4.5).min(1.0);
        }
        let target_cov_scale = if vm.is_playing { 1.0 } else { 0.93 };
        let cov_scale_diff = target_cov_scale - self.cover_play_scale;
        self.cover_play_scale += cov_scale_diff * (1.0 - (-dt * 10.0).exp());

        // 2. Плавный перелив палитры обложки
        let blend = 1.0 - (-dt * 2.2).exp();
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

        // 3. Аудио-волны, эквалайзеры и фоновое свечение (строго по модулю TAU с целыми гармониками!)
        let target_amp = if vm.is_playing { 1.0 } else { 0.0 };
        let amp_diff = target_amp - self.smooth_wave_amp;
        let amp_transitioning = amp_diff.abs() > 0.008;
        self.smooth_wave_amp += amp_diff * (1.0 - (-dt * 5.6).exp());

        if vm.is_playing || amp_transitioning {
            self.wave_phase = (self.wave_phase + dt * 1.65).rem_euclid(TAU);
            self.aura_phase = (self.aura_phase + dt * 0.55).rem_euclid(TAU);
        } else if color_transitioning {
            self.aura_phase = (self.aura_phase + dt * 0.25).rem_euclid(TAU);
        }

        if vm.is_buffering || vm.is_loading_section || vm.is_loading_more || !vm.has_session {
            self.loader_phase = (self.loader_phase + dt * 1.85).rem_euclid(TAU);
        }
        if self.search_focused {
            self.caret_phase = (self.caret_phase + dt * 2.0).rem_euclid(TAU);
        }

        // Каскадная анимация появления новых страниц треков сверху вниз
        if !self.cascade_drop.is_empty() {
            for prog in self.cascade_drop.values_mut() {
                *prog += dt * 3.8;
            }
            self.cascade_drop.retain(|_, p| *p < 1.0);
        }

        // 4. Стеклянный переход между разделами (250 мс)
        if self.sec_trans_t < 1.0 {
            self.sec_trans_t = (self.sec_trans_t + dt * 4.0).min(1.0);
            if self.sec_trans_t >= 1.0 {
                self.outgoing_sec = None;
            }
        }

        // 5. Пружинные переходы стеклянных поповеров и плашек (iOS Liquid Glass)
        let step_anim = |cur: &mut f32, open: bool, speed: f32| -> bool {
            let tgt = if open { 1.0 } else { 0.0 };
            let d = tgt - *cur;
            if d.abs() > 0.006 {
                *cur = (*cur + d * (1.0 - (-dt * speed).exp())).clamp(0.0, 1.0);
                true
            } else {
                *cur = tgt;
                false
            }
        };
        let settings_moving = step_anim(&mut self.settings_anim_t, self.settings_open, 18.0);
        let show_upd = !self.update_banner_dismissed
            && vm.update_state.map_or(false, |u| {
                matches!(u.status.as_str(), "available" | "downloading" | "error")
            });
        let upd_moving = step_anim(&mut self.update_anim_t, show_upd, 15.0);
        let show_off = !vm.is_online || vm.reconnected_flash;
        let off_moving = step_anim(&mut self.offline_anim_t, show_off, 15.0);

        if let Some(until) = self.toast_until {
            if now >= until {
                self.toast_until = None;
            }
        }
        let toast_moving = step_anim(&mut self.toast_anim_t, self.toast_until.is_some(), 16.0);
        if self.toast_anim_t <= 0.01 && self.toast_until.is_none() {
            self.toast_text.clear();
        }

        // 6. Плавная инерция прокрутки ProMotion
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, self.max_scroll_y);
        let scroll_diff = self.target_scroll_y - self.scroll_y;
        let scrolling_active = scroll_diff.abs() > 0.25;
        if scrolling_active {
            self.scroll_y += scroll_diff * (1.0 - (-dt * 18.5).exp());
        } else {
            self.scroll_y = self.target_scroll_y;
        }

        let pal = self.current_palette_u8();
        let vibrancy_norm = f32::from(vm.fx.vibrancy.clamp(10, 100)) / 100.0;

        let Some(ref c) = self.canvas else {
            return (false, false);
        };

        self.overlay_hits.clear();
        c.begin_draw();
        c.clear(rgba(4, 4, 8, 1.0));

        // ================= АТМОСФЕРНЫЙ ГРАДИЕНТ ЧЕРЕЗ 256x160 OFFSCREEN-КЭШ (-98% ГП!) =================
        if vm.fx.aura {
            c.draw_cached_aura_backdrop(pal, self.aura_phase, vibrancy_norm, win_w, win_h);
        }

        let effective_pos = if matches!(self.active_drag, ActiveDrag::Seek(_)) {
            f64::from(self.drag_seek_ratio) * vm.dur_secs
        } else if self.seek_guard_until.map_or(false, |until| {
            now < until && (vm.pos_secs - self.committed_seek_secs).abs() > 1.5
        }) {
            self.committed_seek_secs
        } else {
            vm.pos_secs
        };

        let mut reveal_still_moving = false;
        let mut pill_moving = false;
        let bitmaps_fading_pre = c.has_fading_bitmaps();

        if vm.is_mini_mode {
            self.scene_hits.clear();
            render_mini_player_layout(
                c,
                factories,
                &mut self.overlay_hits,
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
            let subbar_h = if self.subbar_chips.is_empty() {
                0.0
            } else {
                42.0
            };
            // Верхняя сцена теперь простирается до самого низа окна (`win_h`), чтобы треки проплывали прямо ПОД матовым стеклом плеера!
            let upper_h = win_h.max(80.0);
            let stage_rect = rect_f(
                side_w,
                46.0 + subbar_h,
                (win_w - side_w).max(100.0),
                (upper_h - 46.0 - subbar_h).max(40.0),
            );

            let hover_settling = self
                .hover_glows
                .values()
                .any(|&v| v > 0.015 && v < 0.985);
            let reveal_settling = self.row_reveal.values().any(|&v| v < 0.998)
                || self.pl_reveal.values().any(|&v| v < 0.998)
                || !self.cascade_drop.is_empty();

            let can_cache_upper = !self.window_rect_animating
                && self.sec_trans_t >= 0.999
                && !scrolling_active
                && !self.search_focused
                && vm.has_session
                && !vm.is_loading_section
                && !vm.is_loading_more
                && vm.section_error.is_none()
                && !bitmaps_fading_pre
                && !hover_settling
                && !reveal_settling
                && self.nav_pill_initialized
                && !(vm.is_vk_mix_active
                    && vm.is_playing
                    && matches!(vm.active_kind, SectionKind::General)
                    && self.scroll_y < 220.0);

            let mut scene_hash = 0u64;
            if can_cache_upper {
                let mut hasher = DefaultHasher::new();
                win_w.to_bits().hash(&mut hasher);
                upper_h.to_bits().hash(&mut hasher);
                self.scroll_y.to_bits().hash(&mut hasher);
                (self.cursor_x.round() as i32).hash(&mut hasher);
                (self.cursor_y.round() as i32).hash(&mut hasher);
                vm.active_kind.cache_key().hash(&mut hasher);
                vm.section
                    .map(|s| (Arc::as_ptr(s) as usize, s.tracks.len(), s.playlists.len()))
                    .hash(&mut hasher);
                self.active_chip_idx.hash(&mut hasher);
                self.search_query.hash(&mut hasher);
                self.settings_open.hash(&mut hasher);
                vm.can_go_back.hash(&mut hasher);
                vm.can_go_forward.hash(&mut hasher);
                vm.is_playing.hash(&mut hasher);
                vm.is_vk_mix_active.hash(&mut hasher);
                vm.can_load_more.hash(&mut hasher);
                vm.is_maximized.hash(&mut hasher);
                vm.is_fullscreen.hash(&mut hasher);
                self.like_gen.hash(&mut hasher);
                self.playing_alt_audio_key.hash(&mut hasher);
                if let Some(tr) = vm.current_track {
                    tr.owner_id.hash(&mut hasher);
                    tr.id.hash(&mut hasher);
                    tr.is_liked.hash(&mut hasher);
                }
                (pal[0][0] / 4, pal[0][1] / 4, pal[0][2] / 4).hash(&mut hasher);
                scene_hash = hasher.finish();
            }

            if can_cache_upper && c.try_blit_cached_scene(win_w, upper_h, scene_hash) {
                // Вся верхняя сцена отрисована за 1 вызов DrawBitmap! Дорисовываем только живые эквалайзеры трека и карточки VK Микс:
                if vm.is_playing {
                    if let Some((eq_r, eq_alpha)) = self.cached_eq_overlay {
                        c.push_clip(stage_rect);
                        c.draw_live_eq_bars(
                            eq_r.left + 20.0,
                            eq_r.top + 20.0,
                            self.wave_phase,
                            rgba(255, 255, 255, eq_alpha),
                        );
                        c.pop_clip();
                    }
                    if let Some((mix_r, compact_sb)) = self.cached_mix_overlay {
                        let mix_hov = pt_in_rect(&mix_r, self.cursor_x, self.cursor_y);
                        draw_vk_mix_sidebar_card(
                            c,
                            factories,
                            mix_r,
                            compact_sb,
                            mix_hov,
                            true,
                            true,
                            pal,
                            self.wave_phase,
                        );
                    }
                }
            } else if can_cache_upper {
                self.scene_hits.clear();
                self.cached_eq_overlay = None;
                self.cached_mix_overlay = None;
                let mut max_sc_out = self.max_scroll_y;
                let mut pill_mov_out = false;
                let mx = self.cursor_x;
                let my = self.cursor_y;
                let scroll_y = self.scroll_y;
                let scroll_dir = self.scroll_dir_sign;
                let wave_ph = self.wave_phase;
                let load_ph = self.loader_phase;
                let active_chip = self.active_chip_idx;
                let chips = &self.subbar_chips;
                let query = &self.search_query;
                let cur_b = self.search_cursor_byte;
                let focused = self.search_focused;
                let caret_ph = self.caret_phase;
                let set_open = self.settings_open;
                let cascade_ref = &self.cascade_drop;
                let scene_hits_ref = &mut self.scene_hits;
                let eq_out_ref = &mut self.cached_eq_overlay;
                let mix_out_ref = &mut self.cached_mix_overlay;
                let row_rev_ref = &mut self.row_reveal;
                let pl_rev_ref = &mut self.pl_reveal;
                let hov_ref = &mut self.hover_glows;
                let pill_y_ref = &mut self.nav_pill_y;
                let pill_init_ref = &mut self.nav_pill_initialized;
                let alt_key_opt = self.playing_alt_audio_key.as_deref();
                let can_shrink = !self.window_rect_animating;

                c.record_and_blit_scene(win_w, upper_h, scene_hash, true, can_shrink, |canvas| {
                    canvas.push_clip(stage_rect);
                    let (max_sc, _) = render_section_body(
                        canvas,
                        factories,
                        scene_hits_ref,
                        mx,
                        my,
                        stage_rect,
                        scroll_y,
                        scroll_dir,
                        vm.active_kind,
                        vm.section,
                        vm.is_loading_section,
                        vm.is_loading_more,
                        vm.section_error,
                        vm.has_session,
                        vm.current_track,
                        alt_key_opt,
                        vm.is_vk_mix_active,
                        vm.is_playing,
                        pal,
                        wave_ph,
                        load_ph,
                        dt,
                        true,
                        true,
                        eq_out_ref,
                        row_rev_ref,
                        pl_rev_ref,
                        cascade_ref,
                        hov_ref,
                        cover_req_tx,
                    );
                    max_sc_out = max_sc;
                    canvas.pop_clip();

                    render_subbar_chips(
                        canvas,
                        factories,
                        scene_hits_ref,
                        mx,
                        my,
                        side_w,
                        win_w,
                        subbar_h,
                        chips,
                        active_chip,
                    );

                    if side_w > 0.0 {
                        pill_mov_out = render_sidebar(
                            canvas,
                            factories,
                            scene_hits_ref,
                            mx,
                            my,
                            side_w,
                            win_h,
                            vm,
                            pal,
                            wave_ph,
                            dt,
                            true,
                            mix_out_ref,
                            pill_y_ref,
                            pill_init_ref,
                        );
                    }

                    render_titlebar(
                        canvas,
                        factories,
                        scene_hits_ref,
                        mx,
                        my,
                        win_w,
                        vm,
                        query,
                        cur_b,
                        focused,
                        caret_ph,
                        set_open,
                    );
                });

                self.max_scroll_y = max_sc_out;
                pill_moving = pill_mov_out;
                if pill_moving {
                    c.invalidate_scene_cache();
                }
                if vm.is_playing {
                    if let Some((eq_r, eq_alpha)) = self.cached_eq_overlay {
                        c.push_clip(stage_rect);
                        c.draw_live_eq_bars(
                            eq_r.left + 20.0,
                            eq_r.top + 20.0,
                            self.wave_phase,
                            rgba(255, 255, 255, eq_alpha),
                        );
                        c.pop_clip();
                    }
                    if let Some((mix_r, compact_sb)) = self.cached_mix_overlay {
                        let mix_hov = pt_in_rect(&mix_r, self.cursor_x, self.cursor_y);
                        draw_vk_mix_sidebar_card(
                            c,
                            factories,
                            mix_r,
                            compact_sb,
                            mix_hov,
                            true,
                            true,
                            pal,
                            self.wave_phase,
                        );
                    }
                }
            } else {
                // Живой интерактивный рендеринг 120–240 FPS во время скролла, каскада и переходов (также записывает текстуру для размытия под доком!)
                self.scene_hits.clear();
                self.cached_eq_overlay = None;
                self.cached_mix_overlay = None;

                let mut max_sc_out = self.max_scroll_y;
                let mut rev_anim_out = false;
                let mut pill_mov_out = false;
                let mx = self.cursor_x;
                let my = self.cursor_y;
                let scroll_y = self.scroll_y;
                let scroll_dir = self.scroll_dir_sign;
                let wave_ph = self.wave_phase;
                let load_ph = self.loader_phase;
                let sec_tr_t = self.sec_trans_t;
                let outgoing_ref = &self.outgoing_sec;
                let active_chip = self.active_chip_idx;
                let chips = &self.subbar_chips;
                let query = &self.search_query;
                let cur_b = self.search_cursor_byte;
                let focused = self.search_focused;
                let caret_ph = self.caret_phase;
                let set_open = self.settings_open;
                let cascade_ref = &self.cascade_drop;
                let scene_hits_ref = &mut self.scene_hits;
                let row_rev_ref = &mut self.row_reveal;
                let pl_rev_ref = &mut self.pl_reveal;
                let hov_ref = &mut self.hover_glows;
                let pill_y_ref = &mut self.nav_pill_y;
                let pill_init_ref = &mut self.nav_pill_initialized;
                let alt_key_opt = self.playing_alt_audio_key.as_deref();
                let can_shrink = !self.window_rect_animating;

                c.record_and_blit_scene(win_w, upper_h, 0, false, can_shrink, |canvas| {
                    canvas.push_clip(stage_rect);

                    let trans_ease = ease_out_cubic(sec_tr_t);
                    let mut in_slide_y = 0.0f32;

                    if let Some(ref out) = *outgoing_ref {
                        if trans_ease < 0.995 {
                            let out_alpha = (1.0 - trans_ease) * 0.82;
                            let out_slide_y = -out.dir_sign * 20.0 * trans_ease;
                            canvas.push_opacity_layer(0, stage_rect, out_alpha);
                            let mut dummy_hits = Vec::new();
                            let mut dummy_rev = HashMap::new();
                            let mut dummy_pl = HashMap::new();
                            let dummy_casc = HashMap::new();
                            let mut dummy_eq = None;
                            let _ = render_section_body(
                                canvas,
                                factories,
                                &mut dummy_hits,
                                -500.0,
                                -500.0,
                                stage_rect,
                                out.scroll_y - out_slide_y,
                                1.0,
                                &out.kind,
                                Some(&out.view),
                                false,
                                false,
                                None,
                                vm.has_session,
                                vm.current_track,
                                alt_key_opt,
                                vm.is_vk_mix_active,
                                vm.is_playing,
                                pal,
                                wave_ph,
                                load_ph,
                                dt,
                                false,
                                false,
                                &mut dummy_eq,
                                &mut dummy_rev,
                                &mut dummy_pl,
                                &dummy_casc,
                                hov_ref,
                                cover_req_tx,
                            );
                            canvas.pop_layer();
                            in_slide_y = out.dir_sign * 22.0 * (1.0 - trans_ease);
                        }
                    }

                    if trans_ease < 0.995 {
                        canvas.push_opacity_layer(1, stage_rect, trans_ease);
                    }
                    let mut unused_eq = None;
                    let (max_sc, rev_anim) = render_section_body(
                        canvas,
                        factories,
                        scene_hits_ref,
                        mx,
                        my,
                        stage_rect,
                        scroll_y - in_slide_y,
                        scroll_dir,
                        vm.active_kind,
                        vm.section,
                        vm.is_loading_section,
                        vm.is_loading_more,
                        vm.section_error,
                        vm.has_session,
                        vm.current_track,
                        alt_key_opt,
                        vm.is_vk_mix_active,
                        vm.is_playing,
                        pal,
                        wave_ph,
                        load_ph,
                        dt,
                        true,
                        false,
                        &mut unused_eq,
                        row_rev_ref,
                        pl_rev_ref,
                        cascade_ref,
                        hov_ref,
                        cover_req_tx,
                    );
                    if trans_ease < 0.995 {
                        canvas.pop_layer();
                    }
                    max_sc_out = max_sc;
                    rev_anim_out = rev_anim;

                    canvas.pop_clip();

                    render_subbar_chips(
                        canvas,
                        factories,
                        scene_hits_ref,
                        mx,
                        my,
                        side_w,
                        win_w,
                        subbar_h,
                        chips,
                        active_chip,
                    );

                    if side_w > 0.0 {
                        let mut unused_mix = None;
                        pill_mov_out = render_sidebar(
                            canvas,
                            factories,
                            scene_hits_ref,
                            mx,
                            my,
                            side_w,
                            win_h,
                            vm,
                            pal,
                            wave_ph,
                            dt,
                            false,
                            &mut unused_mix,
                            pill_y_ref,
                            pill_init_ref,
                        );
                    }

                    render_titlebar(
                        canvas,
                        factories,
                        scene_hits_ref,
                        mx,
                        my,
                        win_w,
                        vm,
                        query,
                        cur_b,
                        focused,
                        caret_ph,
                        set_open,
                    );
                });

                self.max_scroll_y = max_sc_out;
                reveal_still_moving = rev_anim_out;
                pill_moving = pill_mov_out;
            }

            // 5. Нижний док плеера с плавно растворяющимся к верху матовым размытием фона!
            render_bottom_dock(
                c,
                factories,
                &mut self.overlay_hits,
                self.cursor_x,
                self.cursor_y,
                win_w,
                win_h,
                vm,
                pal,
                vibrancy_norm,
                can_cache_upper,
                scene_hash,
                self.wave_phase,
                self.smooth_wave_amp,
                self.cover_play_scale,
                self.loader_phase,
                effective_pos,
                matches!(self.active_drag, ActiveDrag::Seek(_)),
                &self.cur_cover_url,
                &self.prev_cover_url,
                self.cover_fade,
                cover_req_tx,
            );

            // 6. Анимированный баннер офлайн / восстановления сети
            if self.offline_anim_t > 0.01 {
                render_offline_banner(
                    c,
                    factories,
                    &mut self.overlay_hits,
                    self.cursor_x,
                    self.cursor_y,
                    side_w,
                    win_w,
                    vm.is_online,
                    self.offline_anim_t,
                );
            }

            // 7. Анимированная стеклянная плашка обновления GitHub
            if self.update_anim_t > 0.01 {
                if let Some(upd) = vm.update_state {
                    render_update_banner(
                        c,
                        factories,
                        &mut self.overlay_hits,
                        self.cursor_x,
                        self.cursor_y,
                        win_w,
                        upd,
                        self.update_anim_t,
                    );
                }
            }

            // 8. Пружинный стеклянный лист настроек
            if self.settings_anim_t > 0.01 {
                render_settings_popover(
                    c,
                    factories,
                    &mut self.overlay_hits,
                    self.cursor_x,
                    self.cursor_y,
                    win_w,
                    vm,
                    self.settings_anim_t,
                    self.settings_open,
                );
            }
        }

        // Анимированный стеклянный тост
        if self.toast_anim_t > 0.01 && !self.toast_text.is_empty() {
            let ease = ease_out_cubic(self.toast_anim_t);
            let tw = factories
                .measure_text_width(&self.toast_text, &factories.fmt_nav)
                .clamp(120.0, win_w - 40.0)
                + 32.0;
            let base_ty = if vm.is_mini_mode { 38.0 } else { win_h - 142.0 };
            let ty = base_ty + (1.0 - ease) * 12.0;
            let tr = rect_f(win_w - tw - 18.0, ty, tw, 36.0);
            c.push_opacity_layer(0, tr, ease);
            c.draw_glass_panel(
                tr,
                12.0,
                rgba(22, 22, 34, 0.90),
                0.08,
                rgba(255, 255, 255, 0.24),
            );
            c.draw_text(
                &self.toast_text,
                &factories.fmt_nav,
                rect_f(tr.left + 14.0, tr.top, tw - 28.0, 36.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
            c.pop_layer();
        }

        if vm.is_win10 {
            c.stroke_round(
                rect_f(0.5, 0.5, win_w - 1.0, win_h - 1.0),
                0.0,
                1.0,
                rgba(255, 255, 255, 0.14),
            );
        }

        let bitmaps_fading = c.has_fading_bitmaps();
        if matches!(c.end_draw(), EndDrawOutcome::RecreateTarget) {
            self.canvas = None;
            return (true, true);
        }

        let hover_animating = self
            .hover_glows
            .values()
            .any(|&v| v > 0.015 && v < 0.985);

        let high_fps_needed = self.window_rect_animating
            || scrolling_active
            || self.sec_trans_t < 1.0
            || reveal_still_moving
            || !self.cascade_drop.is_empty()
            || pill_moving
            || hover_animating
            || settings_moving
            || upd_moving
            || off_moving
            || toast_moving
            || bitmaps_fading
            || self.cover_fade < 1.0
            || cov_scale_diff.abs() > 0.004
            || amp_transitioning
            || matches!(
                self.active_drag,
                ActiveDrag::Seek(_)
                    | ActiveDrag::Volume(_)
                    | ActiveDrag::Vibrancy(_)
                    | ActiveDrag::Scrollbar(_)
            );

        let keep_animating = high_fps_needed
            || vm.is_playing
            || vm.is_buffering
            || vm.is_loading_section
            || vm.is_loading_more
            || !vm.has_session
            || color_transitioning
            || self.search_focused;

        (keep_animating, high_fps_needed)
    }
}

fn section_order_index(k: &SectionKind) -> i32 {
    match k {
        SectionKind::General => 0,
        SectionKind::MyMusic => 1,
        SectionKind::Explore => 2,
        SectionKind::Updates => 3,
        SectionKind::Podcasts { .. } => 4,
        SectionKind::Radio => 5,
        SectionKind::Playlist { .. } => 6,
        SectionKind::Search { .. } => 7,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_subbar_chips(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    side_w: f32,
    win_w: f32,
    subbar_h: f32,
    chips: &[(String, String)],
    active_chip_idx: usize,
) {
    if subbar_h <= 0.0 || chips.is_empty() {
        return;
    }
    let sb_rect = rect_f(side_w, 46.0, win_w - side_w, subbar_h);
    c.draw_glass_panel(
        sb_rect,
        0.0,
        rgba(12, 12, 20, 0.78),
        0.03,
        rgba(255, 255, 255, 0.08),
    );
    let mut cx_chip = side_w + 18.0;
    for (idx, (label, _)) in chips.iter().enumerate() {
        let tw = factories.measure_text_width(label, &factories.fmt_small_bold);
        let cw = tw + 24.0;
        if cx_chip + cw > win_w - 14.0 {
            break;
        }
        let cr = rect_f(cx_chip, 53.0, cw, 28.0);
        let active = idx == active_chip_idx;
        let hov = pt_in_rect(&cr, mx, my);
        if active {
            c.fill_round(cr, 14.0, rgba(255, 255, 255, 1.0));
            c.draw_text(label, &factories.fmt_small_bold, cr, rgba(0, 0, 0, 1.0), 0);
        } else {
            c.draw_glass_panel(
                cr,
                14.0,
                rgba(255, 255, 255, if hov { 0.15 } else { 0.065 }),
                0.03,
                rgba(255, 255, 255, 0.14),
            );
            c.draw_text(
                label,
                &factories.fmt_small_bold,
                cr,
                rgba(224, 224, 236, 1.0),
                0,
            );
        }
        hits.push((cr, HitTarget::SubbarChip(idx)));
        cx_chip += cw + 8.0;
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
    c.draw_glass_panel(
        tb,
        0.0,
        rgba(11, 11, 18, 0.80),
        0.045,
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
    c.draw_glass_panel(
        beta_r,
        9.0,
        rgba(168, 85, 247, 0.24),
        0.06,
        rgba(216, 180, 254, 0.44),
    );
    c.draw_text(
        "BETA",
        &factories.fmt_beta,
        beta_r,
        rgba(243, 232, 255, 1.0),
        0,
    );

    let nav_items: [(f32, VectorIcon, bool, UiAction); 3] = [
        (188.0, VectorIcon::ChevronLeft, vm.can_go_back, UiAction::NavBack),
        (
            220.0,
            VectorIcon::ChevronRight,
            vm.can_go_forward,
            UiAction::NavForward,
        ),
        (252.0, VectorIcon::Refresh, true, UiAction::ReloadSection),
    ];
    for (bx, ico, enabled, act) in nav_items {
        let br = rect_f(bx, 8.0, 28.0, 30.0);
        let hov = enabled && pt_in_rect(&br, mx, my);
        if hov {
            c.fill_round(br, 8.0, rgba(255, 255, 255, 0.10));
        }
        c.draw_vector_icon(
            factories,
            ico,
            bx + 14.0,
            23.0,
            0.92,
            if !enabled {
                rgba(90, 90, 102, 0.48)
            } else if hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(166, 166, 182, 1.0)
            },
        );
        if enabled {
            hits.push((br, HitTarget::Action(act)));
        }
    }

    let right_controls_w = 216.0;
    let search_left = 292.0f32
        .max((win_w - 480.0) * 0.5)
        .min(win_w - right_controls_w - 150.0);
    let search_w = (win_w - right_controls_w - search_left - 12.0).clamp(130.0, 480.0);
    let sr = rect_f(search_left, 7.0, search_w, 32.0);
    c.draw_glass_panel(
        sr,
        11.0,
        rgba(255, 255, 255, if focused { 0.11 } else { 0.06 }),
        if focused { 0.05 } else { 0.025 },
        if focused {
            rgba(192, 132, 252, 0.65)
        } else {
            rgba(255, 255, 255, 0.14)
        },
    );

    c.draw_vector_icon(
        factories,
        VectorIcon::Search,
        sr.left + 17.5,
        sr.top + 16.0,
        0.92,
        if focused {
            rgba(216, 180, 254, 1.0)
        } else {
            rgba(144, 144, 162, 1.0)
        },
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
            rgba(112, 112, 128, 1.0),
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
        c.draw_vector_icon(
            factories,
            VectorIcon::WinClose,
            clr_r.left + 11.0,
            clr_r.top + 12.0,
            0.76,
            if clr_hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(154, 154, 170, 1.0)
            },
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
            1.5,
            rgba(216, 180, 254, 0.96),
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

    let mut wx = win_w - 212.0;
    let win_items: [(VectorIcon, HitTarget, bool, bool); 6] = [
        (
            VectorIcon::SettingsSliders,
            HitTarget::OpenSettings,
            settings_open,
            false,
        ),
        (
            VectorIcon::MiniPip,
            HitTarget::Action(UiAction::ToggleMiniMode),
            false,
            false,
        ),
        (
            VectorIcon::TrayDown,
            HitTarget::Action(UiAction::HideToTray),
            false,
            false,
        ),
        (
            VectorIcon::WinMinimize,
            HitTarget::Action(UiAction::MinimizeWindow),
            false,
            false,
        ),
        (
            if vm.is_maximized || vm.is_fullscreen {
                VectorIcon::WinRestore
            } else {
                VectorIcon::WinMaximize
            },
            HitTarget::Action(UiAction::ToggleMaximize),
            false,
            false,
        ),
        (
            VectorIcon::WinClose,
            HitTarget::Action(UiAction::HideToTray),
            false,
            true,
        ),
    ];
    for (ico, tgt, active, is_close) in win_items {
        let wr = rect_f(wx, 8.0, 33.0, 30.0);
        let hit_r = if is_close && (vm.is_maximized || vm.is_fullscreen) {
            rect_f(wx, 0.0, win_w - wx, 42.0)
        } else {
            wr
        };
        let hov = pt_in_rect(&hit_r, mx, my);
        if hov || active {
            c.fill_round(
                wr,
                7.5,
                if is_close && hov {
                    rgba(225, 29, 72, 1.0)
                } else {
                    rgba(255, 255, 255, 0.11)
                },
            );
        }
        c.draw_vector_icon(
            factories,
            ico,
            wx + 16.5,
            23.0,
            0.94,
            if hov || active {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(160, 160, 176, 1.0)
            },
        );
        hits.push((hit_r, tgt));
        wx += 34.0;
    }
}

#[inline]
fn ease_out_back(t: f32) -> f32 {
    let p = t.clamp(0.0, 1.0) - 1.0;
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * p * p * p + c1 * p * p
}

#[allow(clippy::too_many_arguments)]
fn draw_vk_mix_sidebar_card(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    mix_r: D2D_RECT_F,
    compact: bool,
    mix_hov: bool,
    is_mix_active: bool,
    is_playing: bool,
    pal: RgbTriplet,
    wave_phase: f32,
) {
    let live_anim = is_mix_active && is_playing;
    let side_w = mix_r.right + 10.0;
    let play_cx = if compact { side_w * 0.5 } else { 33.0 };

    c.draw_glass_panel(
        mix_r,
        14.0,
        if live_anim {
            rgba(
                pal[0][0],
                pal[0][1],
                pal[0][2],
                if mix_hov { 0.30 } else { 0.22 },
            )
        } else {
            rgba(
                pal[0][0],
                pal[0][1],
                pal[0][2],
                if mix_hov { 0.20 } else { 0.11 },
            )
        },
        if live_anim {
            0.10
        } else if mix_hov {
            0.08
        } else {
            0.05
        },
        rgba(
            255,
            255,
            255,
            if live_anim {
                if mix_hov {
                    0.50
                } else {
                    0.36
                }
            } else if mix_hov {
                0.34
            } else {
                0.20
            },
        ),
    );

    if live_anim {
        let card_w = mix_r.right - mix_r.left;
        c.push_clip(mix_r);
        // Точные целочисленные гармоники фазы (1x и 2x) для абсолютно бесшовного перелива!
        c.draw_cached_aura_blob(
            pal,
            0,
            mix_r,
            mix_r.left + card_w * (0.28 + wave_phase.sin() * 0.18),
            mix_r.top + 26.0,
            card_w * 0.58,
            38.0,
            0.38,
        );
        c.draw_cached_aura_blob(
            pal,
            1,
            mix_r,
            mix_r.left + card_w * (0.76 + (wave_phase * 2.0).cos() * 0.15),
            mix_r.top + 28.0,
            card_w * 0.50,
            34.0,
            0.32,
        );
        c.pop_clip();

        let pulse = (wave_phase * 2.0).sin() * 0.5 + 0.5;
        c.stroke_circle(
            play_cx,
            86.0,
            16.2 + pulse * 3.4,
            1.25,
            rgba(255, 255, 255, 0.34 * (1.0 - pulse * 0.65)),
        );
        c.fill_circle(
            play_cx,
            86.0,
            17.5,
            rgba(pal[0][0], pal[0][1], pal[0][2], 0.32),
        );
    }

    c.fill_circle(play_cx, 86.0, 15.0, rgba(255, 255, 255, 1.0));
    if live_anim {
        // Живой 4-полосный эквалайзер внутри белого круга (целочисленная гармоника 3x — без рывков!)
        let bar_w = 2.15;
        let step = 3.55;
        let eq_col = rgba(
            (u16::from(pal[0][0]) * 55 / 100) as u8,
            (u16::from(pal[0][1]) * 45 / 100) as u8,
            (u16::from(pal[0][2]) * 65 / 100).max(28) as u8,
            0.98,
        );
        for i in 0..4 {
            let fi = i as f32;
            let wv = (wave_phase * 3.0 + fi * 1.15).sin().abs();
            let bh = 4.2 + wv * 9.4;
            let bx = play_cx + (fi - 1.5) * step - bar_w * 0.5;
            c.fill_round(rect_f(bx, 86.0 - bh * 0.5, bar_w, bh), 1.1, eq_col);
        }
    } else {
        c.draw_play_triangle(factories, play_cx, 86.0, 6.8, rgba(0, 0, 0, 1.0));
    }

    if !compact {
        c.draw_text(
            "VK Микс",
            &factories.fmt_nav_bold,
            rect_f(56.0, 67.0, side_w - 68.0, 19.0),
            rgba(255, 255, 255, 1.0),
            -1,
        );
        if live_anim {
            let dot_pulse = 0.68 + 0.32 * (wave_phase * 2.0).cos().abs();
            c.fill_circle(119.0, 76.5, 3.3, rgba(52, 211, 153, dot_pulse));
        }
        let sub_label = if live_anim {
            "Волна в эфире • играет"
        } else if is_mix_active {
            "Волна на паузе"
        } else {
            "Моя умная волна"
        };
        c.draw_text(
            sub_label,
            &factories.fmt_small,
            rect_f(56.0, 85.0, side_w - 68.0, 18.0),
            if live_anim {
                rgba(233, 218, 255, 0.98)
            } else {
                rgba(176, 176, 194, 1.0)
            },
            -1,
        );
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
    pal: RgbTriplet,
    wave_phase: f32,
    dt: f32,
    defer_mix_overlay: bool,
    mix_overlay_out: &mut Option<(D2D_RECT_F, bool)>,
    nav_pill_y: &mut f32,
    nav_pill_init: &mut bool,
) -> bool {
    let sb = rect_f(0.0, 46.0, side_w, (win_h - 46.0).max(40.0));
    c.draw_glass_panel(
        sb,
        0.0,
        rgba(10, 10, 17, 0.64),
        0.035,
        rgba(255, 255, 255, 0.085),
    );

    let compact = side_w < 120.0;

    let mix_r = rect_f(10.0, 60.0, side_w - 20.0, 52.0);
    let mix_hov = my < win_h - 88.0 && pt_in_rect(&mix_r, mx, my);
    if defer_mix_overlay && vm.is_vk_mix_active && vm.is_playing {
        *mix_overlay_out = Some((mix_r, compact));
    } else {
        draw_vk_mix_sidebar_card(
            c,
            factories,
            mix_r,
            compact,
            mix_hov,
            vm.is_vk_mix_active,
            vm.is_playing,
            pal,
            wave_phase,
        );
    }
    let mix_act = if vm.is_vk_mix_active {
        UiAction::TogglePlay
    } else {
        UiAction::StartVkMix
    };
    hits.push((mix_r, HitTarget::Action(mix_act)));

    let mut ny = 126.0;
    if !compact {
        c.draw_text(
            "МУЗЫКА",
            &factories.fmt_sec_cap,
            rect_f(20.0, ny, side_w - 30.0, 18.0),
            rgba(104, 104, 122, 1.0),
            -1,
        );
        ny += 22.0;
    }

    let active_id = vm.active_kind.sidebar_id();
    let nav_defs: [(VectorIcon, &str, &str, SectionKind); 6] = [
        (VectorIcon::NavHome, "Главная", "general", SectionKind::General),
        (VectorIcon::NavMusic, "Моя музыка", "all", SectionKind::MyMusic),
        (
            VectorIcon::NavCompass,
            "Обзор и Чарты",
            "explore",
            SectionKind::Explore,
        ),
        (VectorIcon::NavSparkle, "Новинки", "updates", SectionKind::Updates),
        (
            VectorIcon::NavPodcast,
            "Подкасты и Книги",
            "podcasts",
            SectionKind::Podcasts {
                topic: "подкаст".into(),
            },
        ),
        (VectorIcon::NavRadio, "Радиостанции", "radio", SectionKind::Radio),
    ];

    // Вычисляем Y-координату каждой кнопки и анимируем скользящую стеклянную капсулу iOS!
    let mut item_ys = [0.0f32; 6];
    let mut scan_y = ny;
    let mut target_pill_y: Option<f32> = None;
    for (idx, (_, _, sid, _)) in nav_defs.iter().enumerate() {
        if idx == 4 && !compact {
            scan_y += 30.0;
        }
        item_ys[idx] = scan_y;
        if active_id == *sid {
            target_pill_y = Some(scan_y);
        }
        scan_y += 41.0;
    }

    let mut pill_moving = false;
    if let Some(ty) = target_pill_y {
        if !*nav_pill_init {
            *nav_pill_y = ty;
            *nav_pill_init = true;
        } else {
            let diff = ty - *nav_pill_y;
            if diff.abs() > 0.35 {
                *nav_pill_y += diff * (1.0 - (-dt * 20.0).exp());
                pill_moving = true;
            } else {
                *nav_pill_y = ty;
            }
        }
        let pill_r = rect_f(10.0, *nav_pill_y, side_w - 20.0, 38.0);
        c.draw_glass_panel(
            pill_r,
            11.5,
            rgba(255, 255, 255, 0.115),
            0.065,
            rgba(255, 255, 255, 0.22),
        );
        c.fill_round(
            rect_f(10.5, *nav_pill_y + 9.0, 3.0, 20.0),
            1.5,
            rgba(pal[0][0], pal[0][1], pal[0][2], 0.95),
        );
    }

    for (idx, (ico, title, sid, kind)) in nav_defs.into_iter().enumerate() {
        let row_y = item_ys[idx];
        if idx == 4 && !compact {
            c.draw_text(
                "ШОУ И ЭФИР",
                &factories.fmt_sec_cap,
                rect_f(20.0, row_y - 22.0, side_w - 30.0, 18.0),
                rgba(104, 104, 122, 1.0),
                -1,
            );
        }
        let nr = rect_f(10.0, row_y, side_w - 20.0, 38.0);
        let is_act = active_id == sid;
        let hov = my < win_h - 88.0 && pt_in_rect(&nr, mx, my);
        if !is_act && hov {
            c.fill_round(nr, 11.5, rgba(255, 255, 255, 0.06));
        }

        let col = if is_act || hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(164, 164, 180, 1.0)
        };
        if compact {
            c.draw_vector_icon(factories, ico, side_w * 0.5, row_y + 19.0, 0.96, col);
        } else {
            c.draw_vector_icon(factories, ico, 29.0, row_y + 19.0, 0.94, col);
            c.draw_text(
                title,
                if is_act {
                    &factories.fmt_nav_bold
                } else {
                    &factories.fmt_nav
                },
                rect_f(47.0, row_y, side_w - 60.0, 38.0),
                col,
                -1,
            );
        }
        hits.push((nr, HitTarget::Action(UiAction::Navigate(kind))));
    }

    let foot_top = (sb.bottom - 92.0 - 116.0).max(scan_y + 10.0);
    if foot_top + 104.0 <= sb.bottom - 88.0 {
        c.draw_line(
            pt2(12.0, foot_top),
            pt2(side_w - 12.0, foot_top),
            1.0,
            rgba(255, 255, 255, 0.08),
        );
        let foot_items: [(VectorIcon, &str, HitTarget, bool); 3] = [
            (
                VectorIcon::SettingsSliders,
                "Анимации и FX",
                HitTarget::OpenSettings,
                false,
            ),
            (
                VectorIcon::NavShortcut,
                "Ярлык на стол",
                HitTarget::Action(UiAction::CreateDesktopShortcut),
                false,
            ),
            (
                VectorIcon::NavAccount,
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
            let hov = my < win_h - 88.0 && pt_in_rect(&fr, mx, my);
            if hov {
                c.fill_round(
                    fr,
                    9.0,
                    if is_acc && vm.has_session {
                        rgba(225, 29, 72, 0.16)
                    } else {
                        rgba(255, 255, 255, 0.07)
                    },
                );
            }
            let col = if is_acc && hov && vm.has_session {
                rgba(253, 164, 175, 1.0)
            } else if hov {
                rgba(255, 255, 255, 1.0)
            } else {
                rgba(150, 150, 166, 1.0)
            };
            if compact {
                c.draw_vector_icon(factories, ico, side_w * 0.5, fy + 16.0, 0.88, col);
            } else {
                c.draw_vector_icon(factories, ico, 28.0, fy + 16.0, 0.84, col);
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

    pill_moving
}

#[allow(clippy::too_many_arguments)]
fn render_section_body(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    stage: D2D_RECT_F,
    scroll_y: f32,
    scroll_dir_sign: f32,
    active_kind: &SectionKind,
    section_opt: Option<&Arc<VkSectionView>>,
    is_loading_section: bool,
    is_loading_more: bool,
    section_error: Option<&str>,
    has_session: bool,
    current_track: Option<&VkTrack>,
    playing_alt_key: Option<&str>,
    is_vk_mix_active: bool,
    is_playing: bool,
    pal: RgbTriplet,
    wave_phase: f32,
    loader_phase: f32,
    dt: f32,
    interactive: bool,
    defer_eq_overlay: bool,
    eq_overlay_out: &mut Option<(D2D_RECT_F, f32)>,
    row_reveal: &mut HashMap<u32, f32>,
    pl_reveal: &mut HashMap<u32, f32>,
    cascade_drop: &HashMap<u32, f32>,
    hover_glows: &mut HashMap<u32, f32>,
    cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
) -> (f32, bool) {
    let stage_w = stage.right - stage.left;
    let stage_h = stage.bottom - stage.top;
    let vis_bottom = (stage.bottom - 88.0).max(stage.top + 40.0);
    let in_visible_stage = interactive && my >= stage.top && my < vis_bottom;
    let content_pad = (stage_w * 0.025).clamp(16.0, 28.0);
    let inner_w = (stage_w - content_pad * 2.0 - 10.0).min(1460.0);
    let base_x = stage.left + (stage_w - inner_w) * 0.5;

    let has_tracks = section_opt.map_or(false, |s| !s.tracks.is_empty());
    let has_playlists = section_opt.map_or(false, |s| !s.playlists.is_empty());

    if !has_session && !has_tracks && !has_playlists {
        let cx = stage.left + stage_w * 0.5;
        let cy = stage.top + (stage_h - 88.0).max(120.0) * 0.48;
        c.draw_brand_squircle(
            rect_f(cx - 41.0, cy - 110.0, 82.0, 82.0),
            24.0,
            Some(loader_phase),
        );
        c.draw_text(
            "Добро пожаловать в VK Музыку",
            &factories.fmt_h1,
            rect_f(cx - 220.0, cy - 14.0, 440.0, 26.0),
            rgba(255, 255, 255, 1.0),
            0,
        );
        c.draw_text(
            "Нативный клиент на чистом Rust • Жидкое стекло и плавные переходы",
            &factories.fmt_track_sub,
            rect_f(cx - 260.0, cy + 14.0, 520.0, 22.0),
            rgba(158, 158, 176, 1.0),
            0,
        );
        let btn = rect_f(cx - 115.0, cy + 50.0, 230.0, 38.0);
        let hov = in_visible_stage && pt_in_rect(&btn, mx, my);
        c.fill_round(
            btn,
            12.0,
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
        if interactive {
            hits.push((btn, HitTarget::Action(UiAction::LoginOrSwitchAccount)));
        }
        return (0.0, false);
    }

    if !has_tracks && !has_playlists {
        let cx = stage.left + stage_w * 0.5;
        let cy = stage.top + (stage_h - 88.0).max(120.0) * 0.46;
        c.draw_brand_squircle(
            rect_f(cx - 41.0, cy - 96.0, 82.0, 82.0),
            24.0,
            if section_error.is_some() {
                None
            } else {
                Some(loader_phase)
            },
        );

        if let Some(err) = section_error {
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
                16.0,
                rgba(30, 15, 24, 0.86),
                0.05,
                rgba(251, 113, 133, 0.42),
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
            c.fill_round(b_retry, 9.5, rgba(255, 255, 255, 1.0));
            c.draw_text("Повторить", &factories.fmt_small_bold, b_retry, rgba(0, 0, 0, 1.0), 0);
            c.draw_glass_panel(
                b_log,
                9.5,
                rgba(255, 255, 255, 0.08),
                0.03,
                rgba(255, 255, 255, 0.18),
            );
            c.draw_text(
                "Открыть лог",
                &factories.fmt_small_bold,
                b_log,
                rgba(255, 255, 255, 1.0),
                0,
            );
            if interactive {
                hits.push((b_retry, HitTarget::Action(UiAction::ReloadSection)));
                hits.push((b_log, HitTarget::Action(UiAction::OpenLogFile)));
            }
        } else {
            c.draw_text(
                "Загружаем медиатеку ВК...",
                &factories.fmt_h1,
                rect_f(cx - 210.0, cy + 2.0, 420.0, 26.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
            c.draw_text(
                "Синхронизация плейлистов и треков в память",
                &factories.fmt_track_sub,
                rect_f(cx - 230.0, cy + 30.0, 460.0, 22.0),
                rgba(154, 154, 172, 1.0),
                0,
            );
        }
        return (0.0, false);
    }

    let Some(sec) = section_opt else {
        return (0.0, false);
    };

    let mut any_reveal_anim = false;
    let mut cur_y = stage.top + 18.0 - scroll_y;

    // Заголовок активного раздела
    let head_r = rect_f(base_x, cur_y, inner_w, 30.0);
    if head_r.bottom >= stage.top && head_r.top <= stage.bottom {
        c.draw_text(
            &sec.title,
            &factories.fmt_h1,
            rect_f(base_x, cur_y, inner_w - 180.0, 30.0),
            rgba(255, 255, 255, 1.0),
            -1,
        );
        if is_loading_section {
            let sync_r = rect_f(base_x + inner_w - 148.0, cur_y + 3.0, 148.0, 24.0);
            c.draw_glass_panel(
                sync_r,
                12.0,
                rgba(168, 85, 247, 0.16),
                0.05,
                rgba(192, 132, 252, 0.34),
            );
            c.draw_text(
                "• Синхронизация",
                &factories.fmt_small_bold,
                sync_r,
                rgba(233, 213, 255, 1.0),
                0,
            );
        }
    }
    cur_y += 40.0;

    // Стеклянный живой баннер «Слушать VK Микс» на Главной (целые гармоники фазы + состояние игры)
    if sec.has_vk_mix_hero {
        let hero_h = 166.0;
        let hero_r = rect_f(base_x, cur_y, inner_w, hero_h);
        if hero_r.bottom >= stage.top && hero_r.top <= stage.bottom {
            let hov = in_visible_stage && pt_in_rect(&hero_r, mx, my);
            let h_glow = update_hover_glow(hover_glows, 900_001, hov, dt);
            let mix_live = is_vk_mix_active && is_playing;
            c.draw_glass_panel(
                hero_r,
                18.0,
                rgba(16, 16, 25, 0.68 + h_glow * 0.08),
                0.065 + h_glow * 0.05,
                rgba(
                    255,
                    255,
                    255,
                    if mix_live {
                        0.26 + h_glow * 0.18
                    } else {
                        0.13 + h_glow * 0.18
                    },
                ),
            );
            c.draw_cached_aura_blob(
                pal,
                0,
                hero_r,
                hero_r.left + inner_w * (0.28 + wave_phase.sin() * 0.06),
                hero_r.top + hero_h * 0.5,
                inner_w * 0.38,
                hero_h * 0.98,
                0.30 + h_glow * 0.08,
            );
            c.draw_cached_aura_blob(
                pal,
                1,
                hero_r,
                hero_r.left + inner_w * (0.74 + wave_phase.cos() * 0.06),
                hero_r.top + hero_h * 0.55,
                inner_w * 0.36,
                hero_h * 0.92,
                0.25 + h_glow * 0.08,
            );
            let hcx = hero_r.left + inner_w * 0.5;
            let hcy = hero_r.top + 56.0 - h_glow * 2.0;
            if mix_live {
                let ring_p = (wave_phase * 2.0).sin() * 0.5 + 0.5;
                c.stroke_circle(
                    hcx,
                    hcy,
                    26.5 + ring_p * 5.0,
                    1.4,
                    rgba(255, 255, 255, 0.34 * (1.0 - ring_p * 0.65)),
                );
            }
            c.fill_circle(hcx, hcy, 24.0 + h_glow * 1.5, rgba(255, 255, 255, 1.0));
            if mix_live {
                c.draw_pause_bars(hcx, hcy, 15.0, rgba(0, 0, 0, 1.0));
            } else {
                c.draw_play_triangle(factories, hcx, hcy, 10.5, rgba(0, 0, 0, 1.0));
            }
            c.draw_text(
                if mix_live {
                    "VK Микс в эфире"
                } else {
                    "Слушать VK Микс"
                },
                &factories.fmt_h1,
                rect_f(hcx - 160.0, hero_r.top + 92.0, 320.0, 24.0),
                rgba(255, 255, 255, 1.0),
                0,
            );
            c.draw_text(
                if mix_live {
                    "Персональная волна подстраивается под вас в реальном времени"
                } else {
                    "Персональный поток треков под ваше настроение"
                },
                &factories.fmt_track_sub,
                rect_f(hcx - 240.0, hero_r.top + 118.0, 480.0, 20.0),
                rgba(182, 182, 198, 1.0),
                0,
            );
            if interactive {
                let hero_act = if is_vk_mix_active {
                    UiAction::TogglePlay
                } else {
                    UiAction::StartVkMix
                };
                hits.push((hero_r, HitTarget::Action(hero_act)));
            }
        }
        cur_y += hero_h + 22.0;
    }

    // Плейлисты и подборки со стеклянным подсвечиванием и плавным появлением при скролле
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
        let card_h = card_w + 46.0;
        let shown = sec.playlists.len().min(cols * 2);
        let rows_count = (shown + cols - 1) / cols;

        for row in 0..rows_count {
            let base_ry = cur_y + (row as f32) * (card_h + 14.0);
            if base_ry + card_h >= stage.top - 20.0 && base_ry <= stage.bottom + 20.0 {
                for col in 0..cols {
                    let pidx = row * cols + col;
                    if pidx >= shown {
                        break;
                    }
                    let rev = if interactive {
                        let entry = pl_reveal.entry(pidx as u32).or_insert_with(|| {
                            (0.28 - (col as f32) * 0.04).clamp(0.05, 0.28)
                        });
                        if *entry < 0.998 {
                            *entry = (*entry + dt * 4.6).min(1.0);
                            any_reveal_anim = true;
                        }
                        ease_out_cubic(*entry)
                    } else {
                        1.0
                    };

                    let pl = &sec.playlists[pidx];
                    let rx = base_x + (col as f32) * (card_w + gap);
                    let slide_y = scroll_dir_sign * (1.0 - rev) * 14.0;
                    let ry = base_ry + slide_y;

                    let raw_hit = rect_f(rx, base_ry, card_w, card_h);
                    let hov = in_visible_stage && pt_in_rect(&raw_hit, mx, my);
                    let h_glow = update_hover_glow(hover_glows, 800_000 + pidx as u32, hov, dt);
                    let lift_y = -h_glow * 3.0;

                    if h_glow > 0.01 {
                        c.draw_glass_panel(
                            rect_f(rx - 6.0, ry + lift_y - 6.0, card_w + 12.0, card_h + 10.0),
                            15.0,
                            rgba(255, 255, 255, 0.065 * h_glow * rev),
                            0.04 * h_glow * rev,
                            rgba(255, 255, 255, 0.16 * h_glow * rev),
                        );
                    }

                    let cov_r = rect_f(rx, ry + lift_y, card_w, card_w);
                    c.fill_round(cov_r, 12.0, rgba(22, 22, 32, 0.85 * rev));
                    if !pl.cover_url.is_empty() {
                        let bkey = format!("144:{}", pl.cover_url);
                        if let Some((bmp, bfade)) = c.get_bitmap_with_fade(&bkey) {
                            if bfade < 0.99 {
                                c.draw_brand_squircle(cov_r, 12.0, None);
                            }
                            c.draw_bitmap(&bmp, cov_r, rev * bfade);
                        } else {
                            if c.mark_url_pending(bkey) {
                                let _ = cover_req_tx.send((pl.cover_url.clone(), 144));
                            }
                            c.draw_brand_squircle(cov_r, 12.0, None);
                        }
                    } else {
                        c.draw_brand_squircle(cov_r, 12.0, None);
                    }
                    c.stroke_round(cov_r, 12.0, 1.0, rgba(255, 255, 255, 0.11 * rev));
                    c.draw_text(
                        &pl.title,
                        &factories.fmt_small_bold,
                        rect_f(rx, ry + lift_y + card_w + 5.0, card_w, 18.0),
                        rgba(246, 246, 250, rev),
                        -1,
                    );
                    c.draw_text(
                        &pl.subtitle,
                        &factories.fmt_small,
                        rect_f(rx, ry + lift_y + card_w + 22.0, card_w, 17.0),
                        rgba(144, 144, 162, rev),
                        -1,
                    );
                    if interactive {
                        hits.push((raw_hit, HitTarget::Action(UiAction::OpenPlaylist(pl.clone()))));
                    }
                }
            }
        }
        cur_y += (rows_count as f32) * (card_h + 14.0) + 12.0;
    }

    // Стеклянная подложка списка треков + каскадная подгрузка + scroll-reveal проявление строк!
    if !sec.tracks.is_empty() {
        let cap_title = if matches!(active_kind, SectionKind::Radio) {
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

        let two_cols = matches!(active_kind, SectionKind::General) && inner_w >= 760.0;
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

        if interactive {
            let min_keep = first_vis_row.saturating_sub(4) as u32;
            let max_keep = (end_row + 4) as u32;
            row_reveal.retain(|&idx, _| {
                (idx >= min_keep && idx <= max_keep) || cascade_drop.contains_key(&idx)
            });
        }

        let cur_playing_key = current_track.map(|t| t.audio_key());

        for r_idx in first_vis_row..end_row {
            let mut drop_y = 0.0f32;
            let mut casc_inset = 0.0f32;
            let mut casc_alpha = 1.0f32;
            let mut casc_shimmer = 0.0f32;

            if let Some(&raw_c) = cascade_drop.get(&(r_idx as u32)) {
                if raw_c <= 0.001 {
                    continue;
                }
                let cp = raw_c.clamp(0.0, 1.0);
                let c_back = ease_out_back(cp);
                let c_cub = ease_out_cubic(cp);
                drop_y = -(1.0 - c_back) * 36.0;
                casc_inset = (1.0 - c_cub).max(0.0) * 14.0;
                casc_alpha = cp;
                casc_shimmer = (1.0 - cp) * 0.16;
                any_reveal_anim = true;
            }

            let rev = if interactive {
                let entry = row_reveal.entry(r_idx as u32).or_insert_with(|| {
                    let rel = r_idx.saturating_sub(first_vis_row).min(8) as f32;
                    (0.24 - rel * 0.025).clamp(0.04, 0.24)
                });
                if *entry < 0.998 {
                    *entry = (*entry + dt * 5.2).min(1.0);
                    any_reveal_anim = true;
                }
                ease_out_cubic(*entry)
            } else {
                1.0
            };

            let base_ry = cur_y + (r_idx as f32) * row_h;
            let slide_y = scroll_dir_sign * (1.0 - rev) * 15.0 + drop_y;
            let inset_x = (1.0 - rev) * 7.0 + casc_inset;
            let ry = base_ry + slide_y;
            let alpha = ((0.12 + 0.88 * rev) * casc_alpha).clamp(0.0, 1.0);

            for c_idx in 0..cols {
                let tidx = r_idx * cols + c_idx;
                if tidx >= sec.tracks.len() {
                    break;
                }
                let tr = &sec.tracks[tidx];
                let rx = base_x + (c_idx as f32) * (col_w + col_gap) + inset_x * 0.5;
                let draw_w = (col_w - inset_x).max(60.0);
                let row_rect = rect_f(rx, ry, draw_w, row_h - 4.0);
                let hit_rect = rect_f(
                    base_x + (c_idx as f32) * (col_w + col_gap),
                    base_ry,
                    col_w,
                    row_h - 4.0,
                );

                let tr_key = tr.audio_key();
                let is_cur = cur_playing_key.as_deref() == Some(tr_key.as_str())
                    || playing_alt_key == Some(tr_key.as_str());
                let hov = in_visible_stage && pt_in_rect(&hit_rect, mx, my);
                let h_glow = update_hover_glow(hover_glows, tidx as u32, hov, dt);

                if is_cur {
                    c.draw_glass_panel(
                        row_rect,
                        12.0,
                        rgba(pal[0][0], pal[0][1], pal[0][2], 0.18 * alpha),
                        0.06 * alpha,
                        rgba(pal[0][0], pal[0][1], pal[0][2], 0.42 * alpha),
                    );
                } else if h_glow > 0.01 || rev < 0.96 || casc_shimmer > 0.01 {
                    let gleam = ((1.0 - rev) * 0.06 + h_glow * 0.085 + casc_shimmer) * alpha;
                    if gleam > 0.006 {
                        c.draw_glass_panel(
                            row_rect,
                            12.0,
                            rgba(255, 255, 255, gleam.min(0.28)),
                            0.035 * h_glow * alpha,
                            rgba(
                                255,
                                255,
                                255,
                                (0.14 * h_glow + (1.0 - rev) * 0.08 + casc_shimmer * 1.4)
                                    .min(0.45)
                                    * alpha,
                            ),
                        );
                    }
                }

                let cov_r = rect_f(rx + 7.0, ry + 5.0, 40.0, 40.0);
                c.fill_round(cov_r, 8.5, rgba(22, 22, 32, 0.9 * alpha));
                if !tr.cover_url.is_empty() {
                    let bkey = format!("64:{}", tr.cover_url);
                    if let Some((bmp, bfade)) = c.get_bitmap_with_fade(&bkey) {
                        if bfade < 0.99 {
                            c.draw_brand_squircle(cov_r, 8.5, None);
                        }
                        c.draw_bitmap(&bmp, cov_r, alpha * bfade);
                    } else {
                        if c.mark_url_pending(bkey) {
                            let _ = cover_req_tx.send((tr.cover_url.clone(), 64));
                        }
                        c.draw_brand_squircle(cov_r, 8.5, None);
                    }
                } else {
                    c.draw_brand_squircle(cov_r, 8.5, None);
                }

                if is_cur {
                    c.fill_round(cov_r, 8.5, rgba(0, 0, 0, 0.52 * alpha));
                    if is_playing {
                        if defer_eq_overlay {
                            *eq_overlay_out = Some((cov_r, alpha));
                        } else {
                            c.draw_live_eq_bars(
                                rx + 27.0,
                                ry + 25.0,
                                wave_phase,
                                rgba(255, 255, 255, alpha),
                            );
                        }
                    } else {
                        c.draw_play_triangle(
                            factories,
                            rx + 27.0,
                            ry + 25.0,
                            7.5,
                            rgba(255, 255, 255, alpha),
                        );
                    }
                } else if h_glow > 0.15 {
                    c.fill_round(cov_r, 8.5, rgba(0, 0, 0, 0.38 * h_glow * alpha));
                    c.draw_play_triangle(
                        factories,
                        rx + 27.0,
                        ry + 25.0,
                        7.2,
                        rgba(255, 255, 255, h_glow * alpha),
                    );
                }

                let heart_r = rect_f(hit_rect.right - 78.0, base_ry + 11.0, 28.0, 28.0);
                let heart_hov = in_visible_stage && pt_in_rect(&heart_r, mx, my);
                let meta_w = (draw_w - 140.0).max(40.0);

                c.draw_text(
                    &tr.title,
                    &factories.fmt_track_title,
                    rect_f(rx + 58.0, ry + 6.0, meta_w, 20.0),
                    if is_cur {
                        rgba(243, 232, 255, alpha)
                    } else {
                        rgba(246, 246, 250, alpha)
                    },
                    -1,
                );
                c.draw_text(
                    &tr.artist,
                    &factories.fmt_track_sub,
                    rect_f(rx + 58.0, ry + 25.0, meta_w, 18.0),
                    rgba(148, 148, 166, alpha),
                    -1,
                );

                if !tr.is_live_radio && (hov || tr.is_liked) {
                    c.draw_heart_icon(
                        factories,
                        row_rect.right - 64.0,
                        ry + 25.0,
                        0.76,
                        tr.is_liked,
                        if tr.is_liked {
                            rgba(244, 63, 94, alpha)
                        } else if heart_hov {
                            rgba(255, 255, 255, alpha)
                        } else {
                            rgba(150, 150, 168, alpha * h_glow.max(0.4))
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
                        rgba(52, 211, 153, alpha)
                    } else {
                        rgba(136, 136, 152, alpha)
                    },
                    1,
                );

                if interactive {
                    if !tr.is_live_radio && heart_hov {
                        hits.push((heart_r, HitTarget::Action(UiAction::ToggleTrackLike(tidx))));
                    } else {
                        hits.push((hit_rect, HitTarget::Action(UiAction::PlaySectionTrack(tidx))));
                    }
                }
            }
        }

        cur_y += (total_rows as f32) * row_h + 18.0;

        if is_loading_more {
            let lcx = base_x + inner_w * 0.5;
            let pill = rect_f(lcx - 118.0, cur_y, 236.0, 36.0);
            if pill.bottom >= stage.top && pill.top <= stage.bottom {
                c.draw_glass_panel(
                    pill,
                    18.0,
                    rgba(20, 18, 34, 0.78),
                    0.06,
                    rgba(192, 132, 252, 0.36),
                );
                c.draw_spinner_arc(
                    factories,
                    pill.left + 22.0,
                    pill.top + 18.0,
                    8.0,
                    loader_phase * 2.0,
                    2.0,
                    rgba(192, 132, 252, 0.96),
                );
                c.draw_text(
                    "Подгружаем ещё треки...",
                    &factories.fmt_small_bold,
                    rect_f(pill.left + 38.0, pill.top, 188.0, 36.0),
                    rgba(236, 228, 255, 0.96),
                    -1,
                );
            }
            cur_y += 46.0;
        }
    }

    // Дополнительный нижний отступ 108px, чтобы при скролле треки плавно уходили под полупрозрачный док, а последний трек поднимался выше него!
    cur_y += 108.0;

    let total_content_h = (cur_y + scroll_y) - stage.top;
    let max_scroll = (total_content_h - stage_h).max(0.0);

    if interactive && max_scroll > 8.0 {
        let vis_sb_h = (stage_h - 92.0 - 12.0).max(40.0);
        let sb_track = rect_f(stage.right - 8.0, stage.top + 6.0, 5.0, vis_sb_h);
        let track_h = sb_track.bottom - sb_track.top;
        let thumb_h = ((stage_h / total_content_h) * track_h).clamp(28.0, track_h);
        let thumb_y =
            sb_track.top + (scroll_y / max_scroll).clamp(0.0, 1.0) * (track_h - thumb_h);
        c.fill_round(
            rect_f(sb_track.left, thumb_y, 5.0, thumb_h),
            2.5,
            rgba(255, 255, 255, 0.24),
        );
        hits.push((
            rect_f(stage.right - 14.0, sb_track.top, 14.0, track_h),
            HitTarget::ScrollbarTrack(sb_track),
        ));
    }

    (max_scroll, any_reveal_anim)
}

fn update_hover_glow(map: &mut HashMap<u32, f32>, key: u32, hovered: bool, dt: f32) -> f32 {
    if map.len() > 256 && !hovered {
        map.retain(|_, v| *v > 0.02);
    }
    let cur = map.get(&key).copied().unwrap_or(0.0);
    if !hovered && cur <= 0.005 {
        return 0.0;
    }
    let tgt = if hovered { 1.0 } else { 0.0 };
    let speed = if hovered { 16.0 } else { 11.0 };
    let next = (cur + (tgt - cur) * (1.0 - (-dt * speed).exp())).clamp(0.0, 1.0);
    if next <= 0.005 && !hovered {
        map.remove(&key);
        0.0
    } else {
        map.insert(key, next);
        next
    }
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
    can_reuse_eco_blur: bool,
    scene_hash: u64,
    wave_phase: f32,
    smooth_wave_amp: f32,
    cover_scale: f32,
    loader_phase: f32,
    pos_secs: f64,
    dragging_seek: bool,
    cur_cover: &str,
    prev_cover: &str,
    cover_fade: f32,
    cover_req_tx: &std::sync::mpsc::Sender<(String, u32)>,
) {
    let dock = rect_f(0.0, win_h - 92.0, win_w, 92.0);
    // Невидимый щит кликов в начале overlay_hits: пустая область дока не пропускает клики в треки под стеклом!
    hits.push((dock, HitTarget::NoOp));

    c.draw_progressive_frosted_dock_backdrop(
        factories,
        win_w,
        win_h,
        vm.fx.aura,
        can_reuse_eco_blur,
        scene_hash,
        pal,
        wave_phase,
        smooth_wave_amp,
        vibrancy_norm,
        vm.fx.waves,
    );

    // Дышащая обложка с мягким ореолом в стиле iOS 18 Музыки
    let cov_sz = 54.0 * cover_scale;
    let cov_pad = (54.0 - cov_sz) * 0.5;
    let cov_r = rect_f(18.0 + cov_pad, dock.top + 19.0 + cov_pad, cov_sz, cov_sz);
    if vm.is_playing {
        c.draw_cached_aura_blob(
            pal,
            0,
            rect_f(4.0, dock.top + 4.0, 84.0, 84.0),
            45.0,
            dock.top + 46.0,
            38.0,
            38.0,
            0.35,
        );
    }
    c.fill_round(cov_r, 11.0, rgba(16, 16, 22, 1.0));
    draw_crossfaded_cover(c, cov_r, 11.0, cur_cover, prev_cover, cover_fade, cover_req_tx);
    c.stroke_round(cov_r, 11.0, 1.0, rgba(255, 255, 255, 0.15));
    if vm.is_buffering {
        c.draw_spinner_arc(
            factories,
            cov_r.left + cov_sz * 0.5,
            cov_r.top + cov_sz * 0.5,
            13.0,
            loader_phase * 2.0,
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
        rgba(158, 158, 174, 1.0),
        -1,
    );

    if vm.current_track.map_or(false, |t| !t.is_live_radio) {
        let heart_x = 84.0
            + title_w.max(
                factories
                    .measure_text_width(artist_str, &factories.fmt_track_sub)
                    .min(left_max_w),
            )
            + 8.0;
        let hr = rect_f(heart_x.min(84.0 + left_max_w + 6.0), dock.top + 31.0, 28.0, 28.0);
        let h_hov = pt_in_rect(&hr, mx, my);
        if h_hov {
            c.fill_round(hr, 8.0, rgba(255, 255, 255, 0.09));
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
                rgba(144, 144, 160, 1.0)
            },
        );
        hits.push((hr, HitTarget::Action(UiAction::ToggleCurrentLike)));
    }

    let cx = win_w * 0.5;
    let cy_btn = dock.top + 31.0;

    // 1. Современные векторные кнопки управления (Shuffle, -15с в дуге, Prev, Next, +30с в дуге, Repeat)
    #[derive(Clone, Copy)]
    enum DockBtnGlyph {
        Shuffle,
        Rewind15,
        Prev,
        Next,
        Forward30,
        Repeat,
    }
    let ctrl_defs: [(f32, f32, DockBtnGlyph, bool, UiAction); 6] = [
        (cx - 128.0, 30.0, DockBtnGlyph::Shuffle, vm.shuffle, UiAction::ToggleShuffle),
        (cx - 90.0, 32.0, DockBtnGlyph::Rewind15, false, UiAction::SeekRelative(-15.0)),
        (cx - 52.0, 28.0, DockBtnGlyph::Prev, false, UiAction::PrevTrack),
        (cx + 24.0, 28.0, DockBtnGlyph::Next, false, UiAction::NextTrack),
        (cx + 58.0, 32.0, DockBtnGlyph::Forward30, false, UiAction::SeekRelative(30.0)),
        (cx + 98.0, 30.0, DockBtnGlyph::Repeat, vm.repeat, UiAction::ToggleRepeat),
    ];
    for (bx, bw, glyph, act_flag, action) in ctrl_defs {
        let br = rect_f(bx, cy_btn - 15.0, bw, 30.0);
        let hov = pt_in_rect(&br, mx, my);
        if act_flag {
            c.draw_glass_panel(
                br,
                9.5,
                rgba(pal[0][0], pal[0][1], pal[0][2], if hov { 0.34 } else { 0.24 }),
                0.08,
                rgba(255, 255, 255, 0.32),
            );
            // Акцентная светящаяся точка активного режима (как в iOS Музыке)
            c.fill_circle(br.left + bw * 0.5, br.bottom - 3.0, 1.8, rgba(255, 255, 255, 0.96));
        } else if hov {
            c.fill_round(br, 9.5, rgba(255, 255, 255, 0.105));
        }
        let col = if act_flag || hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(176, 176, 192, 1.0)
        };
        let bcx = br.left + bw * 0.5;
        match glyph {
            DockBtnGlyph::Shuffle => {
                c.draw_vector_icon(factories, VectorIcon::Shuffle, bcx, cy_btn - 0.5, 0.96, col);
            }
            DockBtnGlyph::Repeat => {
                c.draw_vector_icon(factories, VectorIcon::Repeat, bcx, cy_btn - 0.5, 0.96, col);
            }
            DockBtnGlyph::Prev => {
                c.draw_skip_icon(factories, bcx, cy_btn, false, col);
            }
            DockBtnGlyph::Next => {
                c.draw_skip_icon(factories, bcx, cy_btn, true, col);
            }
            DockBtnGlyph::Rewind15 => {
                c.draw_vector_icon(factories, VectorIcon::RewindArc, bcx, cy_btn + 0.5, 1.04, col);
                c.draw_text(
                    "15",
                    &factories.fmt_micro_bold,
                    rect_f(br.left, cy_btn - 6.5, bw, 14.0),
                    col,
                    0,
                );
            }
            DockBtnGlyph::Forward30 => {
                c.draw_vector_icon(factories, VectorIcon::ForwardArc, bcx, cy_btn + 0.5, 1.04, col);
                c.draw_text(
                    "30",
                    &factories.fmt_micro_bold,
                    rect_f(br.left, cy_btn - 6.5, bw, 14.0),
                    col,
                    0,
                );
            }
        }
        hits.push((br, HitTarget::Action(action)));
    }

    let play_r = rect_f(cx - 20.0, cy_btn - 20.0, 40.0, 40.0);
    let play_hov = pt_in_rect(&play_r, mx, my);
    c.fill_circle(
        cx,
        cy_btn,
        if play_hov { 21.0 } else { 20.0 },
        rgba(255, 255, 255, 1.0),
    );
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
            23.8,
            loader_phase * 2.0,
            2.3,
            rgba(168, 85, 247, 1.0),
        );
    }
    hits.push((play_r, HitTarget::Action(UiAction::TogglePlay)));

    let seek_w = (win_w * 0.36).clamp(180.0, 460.0);
    let seek_rail = rect_f(cx - seek_w * 0.5, dock.top + 68.0, seek_w, 4.5);
    let seek_hit = rect_f(seek_rail.left, dock.top + 58.0, seek_w, 22.0);
    let seek_hov = pt_in_rect(&seek_hit, mx, my) || dragging_seek;

    c.draw_text(
        &format_time(pos_secs),
        &factories.fmt_small,
        rect_f(seek_rail.left - 46.0, dock.top + 60.0, 40.0, 20.0),
        rgba(146, 146, 162, 1.0),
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
        rgba(146, 146, 162, 1.0),
        -1,
    );

    let rail_h = if seek_hov { 6.2 } else { 4.2 };
    let rail_y = dock.top + 70.0 - rail_h * 0.5;
    c.fill_round(
        rect_f(seek_rail.left, rail_y, seek_w, rail_h),
        rail_h * 0.5,
        rgba(255, 255, 255, 0.17),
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
        c.fill_circle(
            seek_rail.left + fill_w,
            dock.top + 70.0,
            6.4,
            rgba(255, 255, 255, 1.0),
        );
        let hover_ratio = ((mx - seek_rail.left) / seek_w).clamp(0.0, 1.0);
        let tip_secs = if dragging_seek {
            pos_secs
        } else {
            f64::from(hover_ratio) * vm.dur_secs
        };
        let tip_x = (seek_rail.left
            + (if dragging_seek { ratio } else { hover_ratio }) * seek_w
            - 24.0)
            .clamp(seek_rail.left, seek_rail.right - 48.0);
        let tip_r = rect_f(tip_x, dock.top + 38.0, 48.0, 20.0);
        c.draw_glass_panel(
            tip_r,
            6.5,
            rgba(20, 20, 32, 0.92),
            0.06,
            rgba(255, 255, 255, 0.24),
        );
        c.draw_text(
            &format_time(tip_secs),
            &factories.fmt_tiny_bold,
            tip_r,
            rgba(255, 255, 255, 1.0),
            0,
        );
    }
    hits.push((seek_hit, HitTarget::SeekBar(seek_rail)));

    let mut rx = win_w - 18.0;
    let eff_vol = if vm.muted {
        0.0
    } else {
        vm.volume.clamp(0.0, 1.0)
    };

    let pct_r = rect_f(rx - 32.0, dock.top + 34.0, 32.0, 24.0);
    c.draw_text(
        &format!("{}%", (eff_vol * 100.0).round() as u32),
        &factories.fmt_small,
        pct_r,
        rgba(154, 154, 170, 1.0),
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
    let mute_hov = pt_in_rect(&mute_r, mx, my);
    if mute_hov {
        c.fill_round(mute_r, 8.0, rgba(255, 255, 255, 0.09));
    }
    let vol_icon = if eff_vol < 0.01 {
        VectorIcon::VolumeMute
    } else if eff_vol < 0.50 {
        VectorIcon::VolumeLow
    } else {
        VectorIcon::VolumeHigh
    };
    c.draw_vector_icon(
        factories,
        vol_icon,
        mute_r.left + 14.0,
        mute_r.top + 14.0,
        0.94,
        if mute_hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(176, 176, 192, 1.0)
        },
    );
    hits.push((mute_r, HitTarget::Action(UiAction::ToggleMute)));
    rx -= 32.0;

    if win_w >= 860.0 {
        let sleep_act = vm.sleep_minutes_left.is_some();
        let sleep_w = if sleep_act { 48.0 } else { 30.0 };
        let sleep_r = rect_f(rx - sleep_w, dock.top + 32.0, sleep_w, 28.0);
        let sleep_hov = pt_in_rect(&sleep_r, mx, my);
        c.draw_glass_panel(
            sleep_r,
            8.0,
            if sleep_act {
                rgba(168, 85, 247, if sleep_hov { 0.36 } else { 0.26 })
            } else {
                rgba(255, 255, 255, if sleep_hov { 0.14 } else { 0.07 })
            },
            0.04,
            if sleep_act {
                rgba(216, 180, 254, 0.45)
            } else {
                rgba(255, 255, 255, 0.15)
            },
        );
        let sleep_col = if sleep_act {
            rgba(243, 232, 255, 1.0)
        } else if sleep_hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(182, 182, 198, 1.0)
        };
        if let Some(m) = vm.sleep_minutes_left {
            c.draw_vector_icon(
                factories,
                VectorIcon::SleepMoon,
                sleep_r.left + 11.0,
                sleep_r.top + 14.0,
                0.76,
                sleep_col,
            );
            c.draw_text(
                &format!("{m}м"),
                &factories.fmt_tiny_bold,
                rect_f(sleep_r.left + 20.0, sleep_r.top, sleep_w - 23.0, 28.0),
                sleep_col,
                0,
            );
        } else {
            c.draw_vector_icon(
                factories,
                VectorIcon::SleepMoon,
                sleep_r.left + sleep_w * 0.5,
                sleep_r.top + 14.0,
                0.90,
                sleep_col,
            );
        }
        hits.push((sleep_r, HitTarget::Action(UiAction::CycleSleepTimer)));
        rx -= sleep_w + 5.0;

        let sp_r = rect_f(rx - 36.0, dock.top + 32.0, 34.0, 28.0);
        let sp_hov = pt_in_rect(&sp_r, mx, my);
        let sp_act = (vm.playback_rate - 1.0).abs() > 0.01;
        c.draw_glass_panel(
            sp_r,
            8.0,
            if sp_act {
                rgba(255, 255, 255, 0.96)
            } else {
                rgba(255, 255, 255, if sp_hov { 0.14 } else { 0.075 })
            },
            0.035,
            rgba(255, 255, 255, 0.16),
        );
        c.draw_text(
            &format!("{}x", vm.playback_rate),
            &factories.fmt_tiny_bold,
            sp_r,
            if sp_act {
                rgba(0, 0, 0, 1.0)
            } else {
                rgba(236, 236, 246, 1.0)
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
            pal,
            wave_phase,
            smooth_wave_amp,
            vibrancy_norm,
        );
    }

    c.draw_glass_panel(
        rect_f(0.0, 0.0, win_w, 32.0),
        0.0,
        rgba(8, 8, 14, 0.74),
        0.04,
        rgba(255, 255, 255, 0.09),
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
    c.draw_vector_icon(
        factories,
        VectorIcon::WinMaximize,
        b_expand.left + 14.0,
        b_expand.top + 13.0,
        0.85,
        rgba(235, 235, 245, 1.0),
    );
    c.draw_vector_icon(
        factories,
        VectorIcon::WinClose,
        b_close.left + 14.0,
        b_close.top + 13.0,
        0.85,
        rgba(235, 235, 245, 1.0),
    );
    hits.push((b_expand, HitTarget::Action(UiAction::ToggleMiniMode)));
    hits.push((b_close, HitTarget::Action(UiAction::HideToTray)));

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
        rgba(158, 158, 174, 1.0),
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
            loader_phase * 2.0,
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

#[allow(clippy::too_many_arguments)]
fn render_settings_popover(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    vm: &PlayerViewModel<'_>,
    anim_t: f32,
    interactive: bool,
) {
    let ease = ease_out_cubic(anim_t);
    let drop_y = (1.0 - ease) * -10.0;
    let pop = rect_f(win_w - 342.0, 54.0 + drop_y, 328.0, 336.0);

    c.push_opacity_layer(0, pop, ease);
    c.draw_glass_panel(
        pop,
        18.0,
        rgba(16, 16, 26, 0.92),
        0.075,
        rgba(255, 255, 255, 0.22),
    );

    c.draw_text(
        "Настройки и диагностика",
        &factories.fmt_nav_bold,
        rect_f(pop.left + 16.0, pop.top + 12.0, 240.0, 24.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    let cls = rect_f(pop.right - 36.0, pop.top + 11.0, 24.0, 24.0);
    c.draw_vector_icon(
        factories,
        VectorIcon::WinClose,
        cls.left + 12.0,
        cls.top + 12.0,
        0.82,
        rgba(170, 170, 186, 1.0),
    );
    c.draw_line(
        pt2(pop.left + 16.0, pop.top + 42.0),
        pt2(pop.right - 16.0, pop.top + 42.0),
        1.0,
        rgba(255, 255, 255, 0.08),
    );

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
        rgba(136, 136, 152, 1.0),
        -1,
    );
    draw_toggle_switch(c, r_waves.right - 36.0, r_waves.top + 9.0, vm.fx.waves);

    let r_aura = rect_f(pop.left + 16.0, pop.top + 96.0, 296.0, 38.0);
    c.draw_text(
        "Атмосферное свечение",
        &factories.fmt_small_bold,
        rect_f(r_aura.left, r_aura.top, 230.0, 20.0),
        rgba(240, 240, 246, 1.0),
        -1,
    );
    c.draw_text(
        "Жидкий градиент обложки на фоне",
        &factories.fmt_small,
        rect_f(r_aura.left, r_aura.top + 18.0, 230.0, 17.0),
        rgba(136, 136, 152, 1.0),
        -1,
    );
    draw_toggle_switch(c, r_aura.right - 36.0, r_aura.top + 9.0, vm.fx.aura);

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
    c.fill_circle(
        vib_rail.left + vib_fw,
        vib_rail.top + 2.2,
        6.0,
        rgba(255, 255, 255, 1.0),
    );

    let cache_box = rect_f(pop.left + 16.0, pop.top + 190.0, 296.0, 48.0);
    c.draw_glass_panel(
        cache_box,
        12.0,
        rgba(255, 255, 255, 0.055),
        0.03,
        rgba(255, 255, 255, 0.12),
    );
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
    let clr_hov = interactive && pt_in_rect(&clr_btn, mx, my);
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

    let log_btn = rect_f(pop.left + 16.0, pop.top + 248.0, 296.0, 30.0);
    let log_hov = interactive && pt_in_rect(&log_btn, mx, my);
    c.draw_glass_panel(
        log_btn,
        8.5,
        rgba(255, 255, 255, if log_hov { 0.15 } else { 0.065 }),
        0.03,
        rgba(255, 255, 255, 0.14),
    );
    c.draw_text(
        "Открыть файл лога (vkm-player.log)",
        &factories.fmt_small_bold,
        log_btn,
        rgba(235, 235, 245, 1.0),
        0,
    );

    c.draw_text(
        &format!("Версия v{APP_VERSION}"),
        &factories.fmt_small,
        rect_f(pop.left + 16.0, pop.top + 292.0, 145.0, 28.0),
        rgba(148, 148, 164, 1.0),
        -1,
    );
    let upd_btn = rect_f(pop.right - 156.0, pop.top + 292.0, 140.0, 28.0);
    let upd_hov = interactive && pt_in_rect(&upd_btn, mx, my);
    c.fill_round(
        upd_btn,
        8.0,
        if upd_hov {
            rgba(255, 255, 255, 1.0)
        } else {
            rgba(255, 255, 255, 0.09)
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

    c.pop_layer();

    if interactive {
        hits.push((cls, HitTarget::CloseSettings));
        let mut fx_w = vm.fx.clone();
        fx_w.waves = !fx_w.waves;
        hits.push((r_waves, HitTarget::Action(UiAction::SetFx(fx_w))));
        let mut fx_a = vm.fx.clone();
        fx_a.aura = !fx_a.aura;
        hits.push((r_aura, HitTarget::Action(UiAction::SetFx(fx_a))));
        hits.push((
            rect_f(vib_rail.left, vib_rail.top - 10.0, 296.0, 24.0),
            HitTarget::VibrancyBar(vib_rail),
        ));
        hits.push((clr_btn, HitTarget::Action(UiAction::ClearCache)));
        hits.push((log_btn, HitTarget::Action(UiAction::OpenLogFile)));
        hits.push((upd_btn, HitTarget::Action(UiAction::CheckUpdates)));
    }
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
    anim_t: f32,
) {
    let ease = ease_out_cubic(anim_t);
    let bw = (win_w - side_w - 40.0).clamp(280.0, 540.0);
    let bx = side_w + ((win_w - side_w) - bw) * 0.5;
    let br = rect_f(bx, 56.0 - (1.0 - ease) * 14.0, bw, 52.0);

    c.push_opacity_layer(0, br, ease);
    c.draw_glass_panel(
        br,
        14.0,
        rgba(22, 16, 26, 0.90),
        0.06,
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
            "Доступны сохранённые треки и разделы из памяти"
        },
        &factories.fmt_small,
        rect_f(br.left + 16.0, br.top + 26.0, bw - 120.0, 18.0),
        rgba(174, 174, 190, 1.0),
        -1,
    );
    if !reconnected {
        let rb = rect_f(br.right - 98.0, br.top + 12.0, 84.0, 28.0);
        if pt_in_rect(&rb, mx, my) {
            c.fill_round(rb, 8.0, rgba(255, 255, 255, 1.0));
            c.draw_text("Повторить", &factories.fmt_tiny_bold, rb, rgba(0, 0, 0, 1.0), 0);
        } else {
            c.fill_round(rb, 8.0, rgba(255, 255, 255, 0.11));
            c.draw_text("Повторить", &factories.fmt_tiny_bold, rb, rgba(255, 255, 255, 1.0), 0);
        }
        if anim_t > 0.5 {
            hits.push((rb, HitTarget::Action(UiAction::ReloadSection)));
        }
    }
    c.pop_layer();
}

#[allow(clippy::too_many_arguments)]
fn render_update_banner(
    c: &HwndCanvas,
    factories: &D2dSharedFactories,
    hits: &mut Vec<(D2D_RECT_F, HitTarget)>,
    mx: f32,
    my: f32,
    win_w: f32,
    upd: &UpdateStatePayload,
    anim_t: f32,
) {
    let ease = ease_out_cubic(anim_t);
    let ub = rect_f(win_w - 372.0, 56.0 - (1.0 - ease) * 12.0, 354.0, 146.0);
    c.push_opacity_layer(0, ub, ease);
    c.draw_glass_panel(
        ub,
        18.0,
        rgba(18, 16, 30, 0.92),
        0.07,
        rgba(168, 115, 255, 0.52),
    );
    let ver = upd.latest_version.as_deref().unwrap_or(APP_VERSION);
    c.draw_text(
        &format!("Доступно обновление v{ver}"),
        &factories.fmt_nav_bold,
        rect_f(ub.left + 15.0, ub.top + 12.0, 295.0, 22.0),
        rgba(255, 255, 255, 1.0),
        -1,
    );
    let cls = rect_f(ub.right - 34.0, ub.top + 10.0, 24.0, 24.0);
    c.draw_vector_icon(
        factories,
        VectorIcon::WinClose,
        cls.left + 12.0,
        cls.top + 12.0,
        0.82,
        rgba(170, 170, 186, 1.0),
    );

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
        c.fill_brand_round(rect_f(rail.left, rail.top, 324.0 * (pct / 100.0), 6.0), 3.0, 1.0);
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
        c.fill_brand_round(b_inst, 9.5, if hov { 1.0 } else { 0.92 });
        c.draw_text(
            "Установить и перезапустить",
            &factories.fmt_small_bold,
            b_inst,
            rgba(255, 255, 255, 1.0),
            0,
        );
        c.fill_round(b_lat, 9.5, rgba(255, 255, 255, 0.08));
        c.draw_text(
            "Позже",
            &factories.fmt_small_bold,
            b_lat,
            rgba(200, 200, 214, 1.0),
            0,
        );
        if anim_t > 0.5 {
            hits.push((b_inst, HitTarget::Action(UiAction::InstallUpdate)));
            hits.push((b_lat, HitTarget::DismissUpdateBanner));
        }
    }
    if anim_t > 0.5 {
        hits.push((cls, HitTarget::DismissUpdateBanner));
    }
    c.pop_layer();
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
        if let Some((pbmp, _)) = c.get_bitmap_with_fade(&pkey) {
            c.draw_bitmap(&pbmp, dst, 1.0);
        }
    }
    if !cur_url.is_empty() {
        let ckey = format!("144:{cur_url}");
        if let Some((cbmp, bfade)) = c.get_bitmap_with_fade(&ckey) {
            c.draw_bitmap(&cbmp, dst, fade.min(bfade));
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
