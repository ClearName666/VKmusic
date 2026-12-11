#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio_engine;
mod auth_modal;
mod d2d_kit;
mod demo_screenshots;
mod smtc;
mod tray_menu;
mod ui_d2d;

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{
    ElementState, Event, MouseButton as TaoMouseButton, MouseScrollDelta, StartCause, WindowEvent,
};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::{
    EventLoopBuilderExtWindows, WindowBuilderExtWindows, WindowExtWindows,
};
use tao::window::{Icon as TaoIcon, Window, WindowBuilder};
use tray_icon::{
    Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
};
use vkm_core::logger::{
    global_log_path, init_global_logger, log_error, log_info, log_warn, reveal_log_file_in_os,
};
use vkm_core::palette::{extract_vibrant_palette_from_bytes, RgbTriplet, DEFAULT_PALETTE};
use vkm_core::state::{
    create_windows_shortcut, detect_windows_os_profile, AppPaths, AppState, LastTrackSnapshot,
    APP_USER_MODEL_ID, APP_VERSION, AUMID_REG_SUBKEY,
};
use vkm_core::turbo_cache::TurboCache;
use vkm_core::updater::{
    check_github_latest_release, download_and_verify_installer, spawn_auto_update, UpdateInfo,
    UpdateStatePayload,
};
use vkm_core::vk_api::{
    SectionKind, SectionPageCursor, VkApiClient, VkApiError, VkPlaylist, VkSectionView, VkTrack,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, POINT, RECT,
};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetCursorPos, GetForegroundWindow, GetWindowRect,
    IsIconic, IsWindowVisible, PostMessageW, RegisterWindowMessageW, SetForegroundWindow,
    SetWindowPos, ShowWindow, SystemParametersInfoW, ASFW_ANY, HWND_TOP, MSG, SPI_GETWORKAREA,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE,
};

use audio_engine::AudioEngine;
use auth_modal::{
    count_own_webview2_children, mark_migration_completed, reap_child_webview2_processes_and_trim,
    AuthModalMode, EphemeralAuthModal,
};
use d2d_kit::{decode_rounded_cover_bgra, D2dSharedFactories};
use smtc::SmtcManager;
use tray_menu::{TrayAction, TrayMenuD2d, TraySnapshot, TRAY_LOGICAL_H, TRAY_LOGICAL_W};
use ui_d2d::{PlayerViewModel, UiAction, UiD2dState};

static EMBEDDED_TRAY_PNG: &[u8] = include_bytes!("../../../assets/tray.png");
static EMBEDDED_APP_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\VKMusicRustSingleInstanceMutex";
const MAIN_WINDOW_TITLE: &str = "VK Музыка";
const SECTION_RAM_TTL: Duration = Duration::from_secs(600);

#[derive(Debug)]
pub(crate) enum UserEvent {
    WakeUi,
    ShowExistingWindow,
    StartupTrimMemory,
    TrayClick(TrayIconEvent),
    CloseTrayPopup,
    SectionLoaded {
        req_seq: u64,
        kind: SectionKind,
        background_warm: bool,
        result: Result<VkSectionView, VkApiError>,
    },
    SectionMoreLoaded {
        req_seq: u64,
        kind: SectionKind,
        sent_offset: u32,
        result: Result<(Vec<VkTrack>, SectionPageCursor), VkApiError>,
    },
    VkMixBatchLoaded {
        start_immediately: bool,
        result: Result<Vec<VkTrack>, VkApiError>,
    },
    LikeApiFinished {
        orig_key: String,
        track: VkTrack,
        requested_like: bool,
        result: Result<Option<(i64, i64)>, VkApiError>,
    },
    CoverBitmapReady {
        bmp_key: String,
        raw_url: String,
        w: u32,
        h: u32,
        bgra: Vec<u8>,
        palette: Option<RgbTriplet>,
    },
    AudioStateChanged,
    AudioTrackEnded {
        seq: u64,
    },
    AudioTrackFailed {
        seq: u64,
        reason: String,
    },
    SmtcControl(String),
    SmtcSeek(f64),
    SmtcThumbnailReady {
        seq: u64,
        stream_ref: windows::Storage::Streams::RandomAccessStreamReference,
    },
    AuthModalPageLoaded(String),
    PollAuthModal,
    ReapAuthWebViewChildren,
    NetworkStatusChanged(bool),
    ClearReconnectedFlash,
    SleepTimerTick,
    UpdateState(UpdateStatePayload),
    UpdateLatestInfo(Option<UpdateInfo>),
    LaunchDownloadedUpdate {
        exe_path: PathBuf,
        latest_version: String,
    },
    RunSelfTestStep(u8),
    SelfTestCompleted(Result<(), String>),
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) fn apply_dwm_window_theme(hwnd: HWND, is_win11: bool, round_corners: bool) {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const _ as _, 4);
        if is_win11 {
            let pref: i32 = if round_corners { 2 } else { 1 };
            let _ = DwmSetWindowAttribute(hwnd, 33, &pref as *const _ as _, 4);
        }
    }
}

pub(crate) fn get_primary_work_area() -> RECT {
    unsafe {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as _, 0);
        rc
    }
}

pub(crate) fn trim_process_memory() {
    use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

pub(crate) fn measure_working_set_bytes() -> usize {
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).as_bool() {
            pmc.WorkingSetSize
        } else {
            0
        }
    }
}

fn is_hwnd_visible_and_restored(raw_hwnd: isize) -> bool {
    if raw_hwnd == 0 {
        return false;
    }
    unsafe { IsWindowVisible(raw_hwnd as _) != 0 && IsIconic(raw_hwnd as _) == 0 }
}

fn decode_png_rgba(png_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(png_bytes).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

fn acquire_single_instance_mutex(
    is_self_test: bool,
    wm_show_existing: u32,
) -> Option<*mut core::ffi::c_void> {
    if is_self_test {
        return None;
    }
    unsafe {
        let name = wide(SINGLE_INSTANCE_MUTEX_NAME);
        let h = CreateMutexW(null_mut(), 0, name.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            let title = wide(MAIN_WINDOW_TITLE);
            let existing = FindWindowW(core::ptr::null(), title.as_ptr());
            if !existing.is_null() {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let posted = if wm_show_existing != 0 {
                    PostMessageW(existing, wm_show_existing, 0, 0) != 0
                } else {
                    false
                };
                if !posted {
                    let _ = ShowWindow(existing, SW_RESTORE);
                    let _ = SetForegroundWindow(existing);
                }
            }
            std::process::exit(0);
        }
        Some(h)
    }
}

fn close_mutex_atomically(holder: &AtomicIsize) {
    let raw = holder.swap(0, Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            CloseHandle(raw as _);
        }
    }
}

fn register_aumid_for_windows_smtc(paths: &AppPaths) {
    let icon_target = if paths.icon_ico_path.exists() {
        paths.icon_ico_path.clone()
    } else {
        let fallback_png = paths.portable_data_dir.join("app-icon.png");
        if !fallback_png.exists() {
            let _ = fs::write(&fallback_png, EMBEDDED_APP_PNG);
        }
        fallback_png
    };

    unsafe {
        let aumid_w = wide(APP_USER_MODEL_ID);
        let _ = SetCurrentProcessExplicitAppUserModelID(aumid_w.as_ptr());

        let mut hkey: HKEY = null_mut();
        let subkey_w = wide(AUMID_REG_SUBKEY);
        if RegCreateKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr(), &mut hkey) == 0 && !hkey.is_null() {
            let disp_name = wide("DisplayName");
            let disp_val = wide("VK Музыка");
            let _ = RegSetValueExW(
                hkey,
                disp_name.as_ptr(),
                0,
                REG_SZ,
                disp_val.as_ptr() as *const u8,
                (disp_val.len() * 2) as u32,
            );
            let icon_name = wide("IconUri");
            let icon_val = wide(&icon_target.to_string_lossy());
            let _ = RegSetValueExW(
                hkey,
                icon_name.as_ptr(),
                0,
                REG_SZ,
                icon_val.as_ptr() as *const u8,
                (icon_val.len() * 2) as u32,
            );
            RegCloseKey(hkey);
        }
    }
}

fn check_internet_reachable(timeout_ms: u64) -> bool {
    let (tx, rx) = mpsc::channel();
    let per_conn = Duration::from_millis((timeout_ms / 2).clamp(280, 850));
    thread::spawn(move || {
        let mut ok = false;
        if let Ok(iter) = ("vk.ru", 443).to_socket_addrs() {
            let mut addrs: Vec<SocketAddr> = iter.collect();
            addrs.sort_by_key(|a| !a.is_ipv4());
            for addr in addrs.into_iter().take(3) {
                if TcpStream::connect_timeout(&addr, per_conn).is_ok() {
                    ok = true;
                    break;
                }
            }
        }
        if !ok {
            for addr in [
                SocketAddr::from(([8, 8, 8, 8], 53)),
                SocketAddr::from(([1, 1, 1, 1], 443)),
            ] {
                if TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok() {
                    ok = true;
                    break;
                }
            }
        }
        let _ = tx.send(ok);
    });
    rx.recv_timeout(Duration::from_millis(timeout_ms))
        .unwrap_or(false)
}

#[derive(Clone, Copy)]
enum WindowSizeMode {
    Normal,
    MaximizedWorkArea { restore_rect: RECT },
    FullscreenMonitor { restore_rect: RECT },
}

unsafe fn monitor_rects_for_hwnd(raw_hwnd: isize) -> Option<(RECT, RECT)> {
    let hwnd = raw_hwnd as HWND;
    let hmon: HMONITOR = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    if hmon.is_null() {
        return None;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(hmon, &mut mi) == 0 {
        return None;
    }
    Some((mi.rcWork, mi.rcMonitor))
}

unsafe fn validated_restore_rect(r: RECT, fallback_work: RECT) -> RECT {
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w >= 420 && h >= 360 && !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null() {
        return r;
    }
    let fw = (fallback_work.right - fallback_work.left).max(640);
    let fh = (fallback_work.bottom - fallback_work.top).max(480);
    let rw = w.clamp(640, (fw - 48).max(640));
    let rh = h.clamp(480, (fh - 48).max(480));
    let rx = fallback_work.left + (fw - rw) / 2;
    let ry = fallback_work.top + (fh - rh) / 2;
    RECT {
        left: rx,
        top: ry,
        right: rx + rw,
        bottom: ry + rh,
    }
}

#[inline]
fn ease_out_quint(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv * inv * inv
}

#[inline]
fn lerp_rect(from: RECT, to: RECT, ease: f32) -> RECT {
    let e = ease.clamp(0.0, 1.0);
    let lerp_i = |a: i32, b: i32| -> i32 { (a as f32 + ((b - a) as f32) * e).round() as i32 };
    RECT {
        left: lerp_i(from.left, to.left),
        top: lerp_i(from.top, to.top),
        right: lerp_i(from.right, to.right),
        bottom: lerp_i(from.bottom, to.bottom),
    }
}

#[derive(Clone, Copy)]
struct WindowRectAnim {
    from: RECT,
    to: RECT,
    started_at: Instant,
    duration: Duration,
    round_corners_at_end: bool,
}

#[derive(Clone)]
struct TrackLikeSync {
    track: VkTrack,
    desired_liked: bool,
    confirmed_liked: bool,
    in_flight: bool,
    own_pair: Option<(i64, i64)>,
}

#[derive(Clone)]
struct RecentLikeMutation {
    track: VkTrack,
    liked: bool,
    own_pair: Option<(i64, i64)>,
    updated_at: Instant,
}

unsafe fn set_hwnd_rect(raw_hwnd: isize, r: RECT, visible: bool) {
    let mut flags = SWP_NOZORDER | SWP_FRAMECHANGED;
    if visible {
        flags |= SWP_SHOWWINDOW;
    } else {
        flags |= SWP_NOACTIVATE;
    }
    let _ = SetWindowPos(
        raw_hwnd as HWND,
        HWND_TOP,
        r.left,
        r.top,
        (r.right - r.left).max(100),
        (r.bottom - r.top).max(100),
        flags,
    );
}

unsafe fn set_hwnd_rect_anim(raw_hwnd: isize, r: RECT) {
    let _ = SetWindowPos(
        raw_hwnd as HWND,
        HWND_TOP,
        r.left,
        r.top,
        (r.right - r.left).max(100),
        (r.bottom - r.top).max(100),
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
    );
}

fn upgrade_legacy_section_cursor(view: &mut VkSectionView, kind: &SectionKind) {
    if view.cursor.can_load_more || view.tracks.is_empty() {
        return;
    }
    match kind {
        SectionKind::General | SectionKind::Explore => {
            view.cursor.can_load_more = true;
        }
        SectionKind::MyMusic | SectionKind::Playlist { .. } => {
            if view.cursor.next_offset == 0 && view.tracks.len() >= 100 {
                view.cursor.next_offset = view.tracks.len() as u32;
                view.cursor.can_load_more = true;
            }
        }
        SectionKind::Search { .. } | SectionKind::Podcasts { .. } => {
            if view.cursor.next_offset == 0 {
                view.cursor.next_offset = view.tracks.len() as u32;
                view.cursor.can_load_more = true;
            }
        }
        _ => {}
    }
}

struct RamSectionEntry {
    view: Arc<VkSectionView>,
    fetched_at: Option<Instant>,
}

struct AppController {
    paths: AppPaths,
    app_state: AppState,
    turbo_cache: TurboCache,
    vk_api: VkApiClient,
    audio: AudioEngine,
    smtc: Option<SmtcManager>,
    ui: UiD2dState,
    tray_menu: TrayMenuD2d,
    auth_modal: Option<EphemeralAuthModal>,

    // Быстрый оперативный кэш списков разделов и баннеров в ОЗУ (~0.8-1.5 МБ -> переключение вкладок за 0.001 мс!)
    ram_sections: HashMap<String, RamSectionEntry>,
    did_warm_secondary_sections: bool,

    active_kind: SectionKind,
    nav_back_stack: Vec<SectionKind>,
    nav_fwd_stack: Vec<SectionKind>,
    section_req_seq: u64,
    load_more_seq: u64,
    active_section: Option<Arc<VkSectionView>>,
    is_loading_section: bool,
    is_loading_more: bool,
    section_error: Option<String>,

    queue: Vec<VkTrack>,
    queue_idx: usize,
    is_vk_mix_queue: bool,
    fetching_vk_mix: bool,
    current_track: Option<VkTrack>,
    rng_state: u64,

    // Мгновенное добавление треков наверх «Моей музыки» без перезагрузки и сквозная синхронизация ID лайков
    liked_rev_map: HashMap<String, String>,
    like_sync_map: HashMap<String, TrackLikeSync>,
    recent_like_mutations: HashMap<String, RecentLikeMutation>,

    window_visible: bool,
    is_mini_mode: bool,
    window_mode: WindowSizeMode,
    window_anim: Option<WindowRectAnim>,
    suppress_bounds_capture: bool,
    normal_size: LogicalSize<f64>,
    is_online: bool,
    reconnected_flash: bool,
    sleep_deadline: Option<Instant>,
    sleep_preset_mins: u32,
    cache_size_label: String,
    latest_update_info: Option<UpdateInfo>,
    update_state: Option<UpdateStatePayload>,
    is_win11: bool,
    is_win10: bool,
    is_self_test: bool,
    selftest_wav_path: Option<PathBuf>,
    selftest_handsfree_frames: u32,
    selftest_phase_start: f32,
}

impl AppController {
    fn current_palette(&self) -> RgbTriplet {
        self.ui.current_palette_u8()
    }

    fn is_effectively_maximized(&self, main_window: &Window) -> bool {
        !matches!(self.window_mode, WindowSizeMode::Normal) || main_window.is_maximized()
    }

    fn refresh_cache_label(&mut self) {
        self.cache_size_label = self.turbo_cache.get_cache_stats().formatted;
    }

    /// Загружает сохранённые разделы с SSD в `ram_sections` один раз при старте (~1 МБ в памяти, 0 фризов при кликах!).
    fn preload_cached_sections_into_ram(&mut self) {
        for kind in [
            SectionKind::General,
            SectionKind::MyMusic,
            SectionKind::Explore,
            SectionKind::Updates,
            SectionKind::Radio,
            SectionKind::Podcasts {
                topic: "подкаст".into(),
            },
        ] {
            let key = kind.cache_key();
            if let Some(mut view) = self.turbo_cache.load_typed_section::<VkSectionView>(&key) {
                upgrade_legacy_section_cursor(&mut view, &kind);
                self.ram_sections.insert(
                    key,
                    RamSectionEntry {
                        view: Arc::new(view),
                        fetched_at: None,
                    },
                );
            }
        }
    }

    fn request_section_load(
        &mut self,
        kind: SectionKind,
        push_history: bool,
        force_network: bool,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        let prev_kind = self.active_kind.clone();
        if push_history && prev_kind != kind {
            self.nav_back_stack.push(prev_kind.clone());
            if self.nav_back_stack.len() > 24 {
                self.nav_back_stack.remove(0);
            }
            self.nav_fwd_stack.clear();
        }

        // Сбрасываем предыдущую подгрузку страницы при смене раздела
        self.is_loading_more = false;
        self.load_more_seq = self.load_more_seq.wrapping_add(1);

        // Запускаем плавный стеклянный iOS-переход между старым и новым разделом!
        self.ui
            .begin_section_transition(prev_kind, self.active_section.clone(), &kind);

        self.active_kind = kind.clone();
        self.ui.configure_chips_for_section(&kind);
        self.section_error = None;

        let key = kind.cache_key();
        let mut fresh_in_ram = false;

        // 1. Мгновенная выдача из ОЗУ за 0.001 мс (без чтения диска и без перезагрузки списка!)
        if let Some(entry) = self.ram_sections.get(&key) {
            self.active_section = Some(entry.view.clone());
            if let Some(t) = entry.fetched_at {
                if t.elapsed() < SECTION_RAM_TTL {
                    fresh_in_ram = true;
                }
            }
        } else if let Some(mut disk_view) =
            self.turbo_cache.load_typed_section::<VkSectionView>(&key)
        {
            upgrade_legacy_section_cursor(&mut disk_view, &kind);
            let arc_v = Arc::new(disk_view);
            self.active_section = Some(arc_v.clone());
            self.ram_sections.insert(
                key.clone(),
                RamSectionEntry {
                    view: arc_v,
                    fetched_at: None,
                },
            );
        } else {
            self.active_section = None;
        }

        if self.is_self_test || !self.vk_api.has_session() {
            self.is_loading_section = false;
            return;
        }

        // Если список уже свежий в памяти и пользователь не нажал «Обновить» — вообще не дергаем сеть!
        if fresh_in_ram && !force_network {
            self.is_loading_section = false;
            return;
        }

        self.section_req_seq = self.section_req_seq.wrapping_add(1);
        let req_seq = self.section_req_seq;
        self.is_loading_section = true;

        let api = self.vk_api.clone();
        let p = proxy.clone();
        let k = kind.clone();
        thread::spawn(move || {
            let result = api.fetch_section(&k);
            let _ = p.send_event(UserEvent::SectionLoaded {
                req_seq,
                kind: k,
                background_warm: false,
                result,
            });
        });
    }

    /// Фоновый прогрев соседних вкладок в ОЗУ после загрузки Главной, чтобы переходы в Мою музыку и Обзор были мгновенными!
    fn maybe_warm_secondary_sections(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        if self.did_warm_secondary_sections || self.is_self_test || !self.vk_api.has_session() {
            return;
        }
        self.did_warm_secondary_sections = true;
        let api = self.vk_api.clone();
        let p = proxy.clone();
        let missing: Vec<SectionKind> = [
            SectionKind::MyMusic,
            SectionKind::Explore,
            SectionKind::Radio,
        ]
        .into_iter()
        .filter(|k| {
            self.ram_sections
                .get(&k.cache_key())
                .and_then(|e| e.fetched_at)
                .is_none()
        })
        .collect();

        if missing.is_empty() {
            return;
        }

        thread::spawn(move || {
            thread::sleep(Duration::from_millis(600));
            for k in missing {
                let res = api.fetch_section(&k);
                let _ = p.send_event(UserEvent::SectionLoaded {
                    req_seq: 0,
                    kind: k,
                    background_warm: true,
                    result: res,
                });
                thread::sleep(Duration::from_millis(350));
            }
            thread::sleep(Duration::from_millis(600));
            let _ = p.send_event(UserEvent::StartupTrimMemory);
        });
    }

    fn play_queue_at(&mut self, idx: usize, proxy: &EventLoopProxy<UserEvent>) {
        if idx >= self.queue.len() {
            return;
        }
        self.queue_idx = idx;
        let track = self.queue[idx].clone();
        let prefetch = self.queue.get(idx + 1).cloned();

        self.current_track = Some(track.clone());
        self.refresh_playing_alt_key();
        if track.cover_url.is_empty() {
            self.ui.set_target_palette(DEFAULT_PALETTE);
        } else if let Some(pal) = self.turbo_cache.get_palette(&track.cover_url) {
            self.ui.set_target_palette(pal);
        }

        self.audio.play_track(track.clone(), prefetch);
        self.sync_smtc();
        self.persist_last_track(&track);

        if self.is_vk_mix_queue && !self.fetching_vk_mix && idx + 2 >= self.queue.len() {
            self.spawn_vk_mix_fetch(false, proxy);
        }
    }

    fn spawn_vk_mix_fetch(&mut self, start_immediately: bool, proxy: &EventLoopProxy<UserEvent>) {
        if self.is_self_test || !self.vk_api.has_session() {
            return;
        }
        self.fetching_vk_mix = true;
        let api = self.vk_api.clone();
        let p = proxy.clone();
        thread::spawn(move || {
            let result = api.fetch_vk_mix_batch(10);
            let _ = p.send_event(UserEvent::VkMixBatchLoaded {
                start_immediately,
                result,
            });
        });
    }

    fn best_available_tracks(&self) -> Vec<VkTrack> {
        if let Some(ref sec) = self.active_section {
            if !sec.tracks.is_empty() {
                return sec.tracks.clone();
            }
        }
        for key in ["v4:my_music", "v4:general", "v4:explore"] {
            if let Some(entry) = self.ram_sections.get(key) {
                if !entry.view.tracks.is_empty() {
                    return entry.view.tracks.clone();
                }
            }
        }
        Vec::new()
    }

    fn start_or_toggle_playback(
        &mut self,
        force_play: Option<bool>,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        if self.current_track.is_none() {
            if force_play != Some(false) {
                self.advance_track(true, false, proxy);
            }
            return;
        }
        if self.audio.current_seq() == 0 {
            if force_play == Some(false) {
                return;
            }
            let Some(tr) = self.current_track.clone() else {
                return;
            };
            let pool = self.best_available_tracks();
            self.is_vk_mix_queue = false;
            if let Some(idx) = pool.iter().position(|t| t.audio_key() == tr.audio_key()) {
                self.queue = pool;
                self.play_queue_at(idx, proxy);
            } else {
                let mut q = Vec::with_capacity(1 + pool.len());
                q.push(tr);
                q.extend(pool);
                self.queue = q;
                self.play_queue_at(0, proxy);
            }
            return;
        }
        match force_play {
            Some(true) => self.audio.set_playing(true),
            Some(false) => self.audio.set_playing(false),
            None => self.audio.toggle_play(),
        }
        self.sync_smtc();
    }

    fn advance_track(&mut self, forward: bool, natural_end: bool, proxy: &EventLoopProxy<UserEvent>) {
        if self.queue.is_empty() {
            let pool = self.best_available_tracks();
            if !pool.is_empty() {
                self.queue = pool;
                self.play_queue_at(0, proxy);
            }
            return;
        }

        // Если при первом холодном старте очередь содержала только 1 сохранённый трек, автоматически расширяем её списком раздела!
        if self.queue.len() <= 1 && !self.is_vk_mix_queue {
            let pool = self.best_available_tracks();
            if pool.len() > 1 {
                if let Some(cur) = self.current_track.as_ref() {
                    let cur_key = cur.audio_key();
                    if let Some(idx) = pool.iter().position(|t| t.audio_key() == cur_key) {
                        self.queue = pool;
                        self.queue_idx = idx;
                    } else {
                        let mut q = Vec::with_capacity(1 + pool.len());
                        q.push(cur.clone());
                        q.extend(pool);
                        self.queue = q;
                        self.queue_idx = 0;
                    }
                } else {
                    self.queue = pool;
                    self.queue_idx = 0;
                }
            }
        }

        if natural_end && self.app_state.repeat {
            self.play_queue_at(self.queue_idx.min(self.queue.len() - 1), proxy);
            return;
        }

        let len = self.queue.len();
        let next_idx = if self.app_state.shuffle && len > 1 && forward {
            self.rng_state = self
                .rng_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let mut pick = (self.rng_state >> 33) as usize % len;
            if pick == self.queue_idx {
                pick = (pick + 1) % len;
            }
            pick
        } else if forward {
            if self.queue_idx + 1 < len {
                self.queue_idx + 1
            } else if self.is_vk_mix_queue {
                self.spawn_vk_mix_fetch(true, proxy);
                return;
            } else {
                0
            }
        } else if self.audio.current_pos_secs() > 3.5 {
            self.audio.seek_seconds(0.0);
            self.sync_smtc();
            return;
        } else if self.queue_idx > 0 {
            self.queue_idx - 1
        } else {
            len - 1
        };

        self.play_queue_at(next_idx, proxy);
    }

    fn persist_last_track(&mut self, tr: &VkTrack) {
        self.app_state.last_track = Some(LastTrackSnapshot {
            audio_id: tr.audio_key(),
            owner_id: tr.owner_id,
            track_id: tr.id,
            access_key: tr.access_key.clone(),
            stream_url: tr.stream_url.clone(),
            title: tr.title.clone(),
            artist: tr.artist.clone(),
            cover: tr.cover_url.clone(),
            duration: f64::from(tr.duration),
            is_liked: tr.is_liked,
            palette: Some(self.current_palette()),
        });
        self.app_state.save(&self.paths.state_file);
    }

    fn maybe_trigger_infinite_scroll(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        if self.is_self_test || self.is_mini_mode || !self.vk_api.has_session() {
            return;
        }
        let can_more = self
            .active_section
            .as_ref()
            .map_or(false, |s| s.cursor.can_load_more && s.tracks.len() < 900);
        if self
            .ui
            .should_request_more_tracks(can_more, self.is_loading_more, self.is_loading_section)
        {
            self.spawn_load_more_tracks(proxy);
        }
    }

    fn spawn_load_more_tracks(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        let Some(ref sec) = self.active_section else {
            return;
        };
        if !sec.cursor.can_load_more || self.is_loading_more || self.is_loading_section {
            return;
        }
        self.is_loading_more = true;
        self.load_more_seq = self.load_more_seq.wrapping_add(1);
        let req_seq = self.load_more_seq;
        let kind = self.active_kind.clone();
        let cursor = sec.cursor.clone();
        let api = self.vk_api.clone();
        let p = proxy.clone();

        let sent_offset = cursor.next_offset;
        thread::spawn(move || {
            let result = api.fetch_section_more(&kind, &cursor);
            let _ = p.send_event(UserEvent::SectionMoreLoaded {
                req_seq,
                kind,
                sent_offset,
                result,
            });
        });
    }

    fn effective_duration_secs(&self) -> f64 {
        let ad = self.audio.duration_secs();
        if ad > 0.5 && ad.is_finite() {
            ad
        } else {
            self.current_track
                .as_ref()
                .map_or(0.0, |t| f64::from(t.duration))
        }
    }

    fn sync_smtc(&mut self) {
        let dur = self.effective_duration_secs();
        let pos = self.audio.current_pos_secs();
        let rate = self.app_state.playback_rate;
        if let Some(ref mut smtc) = self.smtc {
            smtc.sync_track(
                self.current_track.as_ref(),
                self.audio.is_playing(),
                self.audio.is_buffering(),
                pos,
                dur,
                rate,
            );
        }
    }

    fn sync_smtc_timeline_only(&mut self) {
        if self.current_track.is_none() {
            return;
        }
        let dur = self.effective_duration_secs();
        let pos = self.audio.current_pos_secs();
        if let Some(ref mut smtc) = self.smtc {
            smtc.sync_timeline(self.current_track.as_ref(), pos, dur);
        }
    }

    fn cancel_window_anim(&mut self) {
        self.window_anim = None;
        self.ui.window_rect_animating = false;
    }

    fn sync_normal_bounds_from_rect(&mut self, main_window: &Window, r: RECT) {
        let pw = (r.right - r.left).max(100);
        let ph = (r.bottom - r.top).max(100);
        let scale = main_window.scale_factor();
        let lw = (f64::from(pw) / scale).round().max(480.0) as u32;
        let lh = (f64::from(ph) / scale).round().max(420.0) as u32;
        self.normal_size = LogicalSize::new(f64::from(lw), f64::from(lh));
        self.app_state.bounds.width = lw;
        self.app_state.bounds.height = lh;
        if r.left > -10000 && r.top > -10000 {
            self.app_state.bounds.x = Some((f64::from(r.left) / scale).round() as i32);
            self.app_state.bounds.y = Some((f64::from(r.top) / scale).round() as i32);
        }
    }

    fn start_window_rect_anim(
        &mut self,
        main_window: &Window,
        from: RECT,
        to: RECT,
        duration: Duration,
        round_corners_at_end: bool,
    ) {
        let scale = main_window.scale_factor();
        let max_pw = (from.right - from.left).max(to.right - to.left).max(100);
        let max_ph = (from.bottom - from.top).max(to.bottom - to.top).max(100);
        self.ui.preallocate_scene_cache(
            (f64::from(max_pw) / scale) as f32,
            (f64::from(max_ph) / scale) as f32,
        );
        self.suppress_bounds_capture = true;
        self.ui.window_rect_animating = true;
        self.window_anim = Some(WindowRectAnim {
            from,
            to,
            started_at: Instant::now(),
            duration,
            round_corners_at_end,
        });
    }

    fn step_window_rect_anim(&mut self, main_window: &Window) {
        let Some(anim) = self.window_anim else {
            return;
        };
        let raw_t = (anim.started_at.elapsed().as_secs_f32()
            / anim.duration.as_secs_f32().max(0.001))
        .clamp(0.0, 1.0);
        let hwnd = main_window.hwnd() as isize;
        if raw_t >= 1.0 {
            self.window_anim = None;
            self.ui.window_rect_animating = false;
            apply_dwm_window_theme(hwnd as _, self.is_win11, anim.round_corners_at_end);
            unsafe {
                set_hwnd_rect_anim(hwnd, anim.to);
            }
            self.ui.on_resize(main_window);
            if matches!(self.window_mode, WindowSizeMode::Normal) && !self.is_mini_mode {
                self.sync_normal_bounds_from_rect(main_window, anim.to);
            }
        } else {
            let cur_r = lerp_rect(anim.from, anim.to, ease_out_quint(raw_t));
            unsafe {
                set_hwnd_rect_anim(hwnd, cur_r);
            }
            self.ui.on_resize(main_window);
        }
    }

    fn unmaximize_immediately(&mut self, main_window: &Window) {
        self.cancel_window_anim();
        if main_window.is_maximized() {
            main_window.set_maximized(false);
        }
        let restore_rect = match self.window_mode {
            WindowSizeMode::MaximizedWorkArea { restore_rect }
            | WindowSizeMode::FullscreenMonitor { restore_rect } => restore_rect,
            WindowSizeMode::Normal => return,
        };
        let hwnd = main_window.hwnd() as isize;
        let (rc_work, _) = unsafe { monitor_rects_for_hwnd(hwnd) }
            .unwrap_or_else(|| (get_primary_work_area(), get_primary_work_area()));
        let target = unsafe { validated_restore_rect(restore_rect, rc_work) };
        self.window_mode = WindowSizeMode::Normal;
        apply_dwm_window_theme(hwnd as _, self.is_win11, true);
        unsafe { set_hwnd_rect(hwnd, target, self.window_visible) };
        self.ui.on_resize(main_window);
    }

    fn toggle_maximize_work_area(&mut self, main_window: &Window) {
        if self.is_mini_mode {
            self.toggle_mini_mode(main_window);
        }
        if main_window.is_maximized() {
            main_window.set_maximized(false);
        }
        let hwnd = main_window.hwnd() as isize;
        let (rc_work, _) = unsafe { monitor_rects_for_hwnd(hwnd) }
            .unwrap_or_else(|| (get_primary_work_area(), get_primary_work_area()));
        let mut live_cur = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 820,
        };
        unsafe {
            let _ = GetWindowRect(hwnd as _, &mut live_cur);
        }

        match self.window_mode {
            WindowSizeMode::MaximizedWorkArea { restore_rect }
            | WindowSizeMode::FullscreenMonitor { restore_rect } => {
                let target = unsafe { validated_restore_rect(restore_rect, rc_work) };
                self.window_mode = WindowSizeMode::Normal;
                apply_dwm_window_theme(hwnd as _, self.is_win11, true);
                if self.is_self_test || !self.window_visible {
                    self.cancel_window_anim();
                    unsafe { set_hwnd_rect(hwnd, target, self.window_visible) };
                    self.ui.on_resize(main_window);
                } else {
                    self.start_window_rect_anim(
                        main_window,
                        live_cur,
                        target,
                        Duration::from_millis(200),
                        true,
                    );
                }
            }
            WindowSizeMode::Normal => {
                let saved_restore = self.window_anim.as_ref().map(|a| a.to).unwrap_or(live_cur);
                self.window_mode = WindowSizeMode::MaximizedWorkArea {
                    restore_rect: saved_restore,
                };
                if self.is_self_test || !self.window_visible {
                    self.cancel_window_anim();
                    apply_dwm_window_theme(hwnd as _, self.is_win11, false);
                    unsafe { set_hwnd_rect(hwnd, rc_work, self.window_visible) };
                    self.ui.on_resize(main_window);
                } else {
                    self.start_window_rect_anim(
                        main_window,
                        live_cur,
                        rc_work,
                        Duration::from_millis(200),
                        false,
                    );
                }
            }
        }
        main_window.request_redraw();
    }

    fn toggle_fullscreen_monitor(&mut self, main_window: &Window) {
        if self.is_mini_mode {
            self.toggle_mini_mode(main_window);
        }
        if main_window.is_maximized() {
            main_window.set_maximized(false);
        }
        let hwnd = main_window.hwnd() as isize;
        let (rc_work, rc_mon) = unsafe { monitor_rects_for_hwnd(hwnd) }
            .unwrap_or_else(|| (get_primary_work_area(), get_primary_work_area()));
        let mut live_cur = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 820,
        };
        unsafe {
            let _ = GetWindowRect(hwnd as _, &mut live_cur);
        }

        match self.window_mode {
            WindowSizeMode::FullscreenMonitor { restore_rect } => {
                let target = unsafe { validated_restore_rect(restore_rect, rc_work) };
                self.window_mode = WindowSizeMode::Normal;
                apply_dwm_window_theme(hwnd as _, self.is_win11, true);
                if self.is_self_test || !self.window_visible {
                    self.cancel_window_anim();
                    unsafe { set_hwnd_rect(hwnd, target, self.window_visible) };
                    self.ui.on_resize(main_window);
                } else {
                    self.start_window_rect_anim(
                        main_window,
                        live_cur,
                        target,
                        Duration::from_millis(200),
                        true,
                    );
                }
            }
            WindowSizeMode::MaximizedWorkArea { restore_rect } => {
                self.window_mode = WindowSizeMode::FullscreenMonitor { restore_rect };
                if self.is_self_test || !self.window_visible {
                    self.cancel_window_anim();
                    apply_dwm_window_theme(hwnd as _, self.is_win11, false);
                    unsafe { set_hwnd_rect(hwnd, rc_mon, self.window_visible) };
                    self.ui.on_resize(main_window);
                } else {
                    self.start_window_rect_anim(
                        main_window,
                        live_cur,
                        rc_mon,
                        Duration::from_millis(165),
                        false,
                    );
                }
            }
            WindowSizeMode::Normal => {
                let saved_restore = self.window_anim.as_ref().map(|a| a.to).unwrap_or(live_cur);
                self.window_mode = WindowSizeMode::FullscreenMonitor {
                    restore_rect: saved_restore,
                };
                if self.is_self_test || !self.window_visible {
                    self.cancel_window_anim();
                    apply_dwm_window_theme(hwnd as _, self.is_win11, false);
                    unsafe { set_hwnd_rect(hwnd, rc_mon, self.window_visible) };
                    self.ui.on_resize(main_window);
                } else {
                    self.start_window_rect_anim(
                        main_window,
                        live_cur,
                        rc_mon,
                        Duration::from_millis(200),
                        false,
                    );
                }
            }
        }
        main_window.request_redraw();
    }

    fn restore_for_titlebar_drag_if_maximized(&mut self, main_window: &Window) {
        self.cancel_window_anim();
        let restore_rect = match self.window_mode {
            WindowSizeMode::MaximizedWorkArea { restore_rect }
            | WindowSizeMode::FullscreenMonitor { restore_rect } => restore_rect,
            WindowSizeMode::Normal => return,
        };
        let hwnd = main_window.hwnd() as isize;
        let (rc_work, _) = unsafe { monitor_rects_for_hwnd(hwnd) }
            .unwrap_or_else(|| (get_primary_work_area(), get_primary_work_area()));
        let valid = unsafe { validated_restore_rect(restore_rect, rc_work) };
        let rw = (valid.right - valid.left).max(480);
        let rh = (valid.bottom - valid.top).max(420);

        let mut pt = POINT {
            x: rc_work.left + 300,
            y: rc_work.top + 20,
        };
        let mut cur_win = rc_work;
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = GetWindowRect(hwnd as _, &mut cur_win);
        }
        let cur_w = (cur_win.right - cur_win.left).max(1) as f64;
        let ratio = ((pt.x - cur_win.left) as f64 / cur_w).clamp(0.12, 0.88);
        let nx = (pt.x - (f64::from(rw) * ratio).round() as i32)
            .clamp(rc_work.left, (rc_work.right - rw).max(rc_work.left));
        let ny = (pt.y - 20).max(rc_work.top);

        let target = RECT {
            left: nx,
            top: ny,
            right: nx + rw,
            bottom: ny + rh,
        };
        self.window_mode = WindowSizeMode::Normal;
        apply_dwm_window_theme(hwnd as _, self.is_win11, true);
        unsafe {
            set_hwnd_rect(hwnd, target, self.window_visible);
        }
        self.sync_normal_bounds_from_rect(main_window, target);
        self.ui.on_resize(main_window);
    }

    fn enter_tray_mode(&mut self, main_window: &Window, tray_window: &Window) {
        log_info(
            "TRAY",
            "Entering background tray sleep mode (releasing D2D swapchain & trimming RAM)",
        );
        let hwnd = main_window.hwnd() as isize;
        self.suppress_bounds_capture = true;
        self.window_visible = false;
        self.tray_menu.close(tray_window);

        if let Some(anim) = self.window_anim.take() {
            self.ui.window_rect_animating = false;
            apply_dwm_window_theme(hwnd as _, self.is_win11, anim.round_corners_at_end);
            unsafe {
                set_hwnd_rect_anim(hwnd, anim.to);
            }
            if matches!(self.window_mode, WindowSizeMode::Normal) && !self.is_mini_mode {
                self.sync_normal_bounds_from_rect(main_window, anim.to);
            }
        }

        // Синхронно отпускаем мышиный захват `tao` и принудительно скрываем `HWND`, исключая рассинхрон `WindowFlags::VISIBLE`!
        unsafe {
            let _ = ReleaseCapture();
        }
        main_window.set_visible(false);
        unsafe {
            let _ = ShowWindow(hwnd as _, SW_HIDE);
        }

        self.ui.release_gpu_resources_for_tray();
        self.turbo_cache.trim_ram();
        self.app_state.save(&self.paths.state_file);
        trim_process_memory();
    }

    fn restore_from_tray_mode(&mut self, main_window: &Window) {
        log_info(
            "TRAY",
            "Restoring player window from tray (waking native Direct2D VSync loop)",
        );
        self.window_visible = true;
        let hwnd = main_window.hwnd() as isize;
        unsafe {
            if IsIconic(hwnd as _) != 0 {
                let _ = ShowWindow(hwnd as _, SW_RESTORE);
            }
        }
        if main_window.is_minimized() {
            main_window.set_minimized(false);
        }

        let (rc_work, rc_mon) = unsafe { monitor_rects_for_hwnd(hwnd) }
            .unwrap_or_else(|| (get_primary_work_area(), get_primary_work_area()));
        let (target, round_corners) = match self.window_mode {
            WindowSizeMode::MaximizedWorkArea { .. } => (rc_work, false),
            WindowSizeMode::FullscreenMonitor { .. } => (rc_mon, false),
            WindowSizeMode::Normal => {
                let mut cur = RECT {
                    left: 100,
                    top: 100,
                    right: 1380,
                    bottom: 920,
                };
                unsafe {
                    let _ = GetWindowRect(hwnd as _, &mut cur);
                }
                let valid = if self.is_mini_mode {
                    cur
                } else {
                    unsafe { validated_restore_rect(cur, rc_work) }
                };
                (valid, true)
            }
        };

        apply_dwm_window_theme(hwnd as _, self.is_win11, round_corners);

        if self.is_self_test || self.is_mini_mode {
            self.cancel_window_anim();
            unsafe {
                set_hwnd_rect_anim(hwnd, target);
            }
            main_window.set_visible(true);
            unsafe {
                let _ = ShowWindow(
                    hwnd as _,
                    if self.is_self_test {
                        SW_SHOWNOACTIVATE
                    } else {
                        SW_SHOW
                    },
                );
            }
            if !self.is_self_test {
                unsafe {
                    let _ = SetForegroundWindow(hwnd as _);
                }
                main_window.set_focus();
            }
            self.ui.on_resize(main_window);
            self.ui.on_restore_from_tray(main_window);
            return;
        }

        let scale = main_window.scale_factor();
        let min_pw = (480.0 * scale).ceil() as i32;
        let min_ph = (420.0 * scale).ceil() as i32;
        let to_w = target.right - target.left;
        let to_h = target.bottom - target.top;
        let from_w = (((to_w as f32) * 0.95).round() as i32)
            .max(min_pw)
            .min(to_w);
        let from_h = (((to_h as f32) * 0.95).round() as i32)
            .max(min_ph)
            .min(to_h);
        let dx = (to_w - from_w) / 2;
        let dy = (to_h - from_h) / 2;
        let from = RECT {
            left: target.left + dx,
            top: target.top + dy,
            right: target.left + dx + from_w,
            bottom: target.top + dy + from_h,
        };

        self.start_window_rect_anim(
            main_window,
            from,
            target,
            Duration::from_millis(155),
            round_corners,
        );
        unsafe {
            set_hwnd_rect_anim(hwnd, from);
        }
        main_window.set_visible(true);
        unsafe {
            let _ = ShowWindow(hwnd as _, SW_SHOW);
            let _ = SetForegroundWindow(hwnd as _);
        }
        main_window.set_focus();
        self.ui.on_resize(main_window);
        self.ui.on_restore_from_tray(main_window);
    }

    fn toggle_mini_mode(&mut self, main_window: &Window) {
        if let Some(anim) = self.window_anim.take() {
            self.ui.window_rect_animating = false;
            if !self.is_mini_mode && matches!(self.window_mode, WindowSizeMode::Normal) {
                unsafe {
                    set_hwnd_rect(main_window.hwnd() as isize, anim.to, self.window_visible);
                }
            }
        }
        if !self.is_mini_mode && self.is_effectively_maximized(main_window) {
            if !matches!(self.window_mode, WindowSizeMode::Normal) {
                self.unmaximize_immediately(main_window);
            } else {
                main_window.set_maximized(false);
            }
        }
        self.is_mini_mode = !self.is_mini_mode;
        if self.is_mini_mode {
            main_window.set_resizable(true);
            main_window.set_min_inner_size(Some(LogicalSize::new(400.0, 154.0)));
            main_window.set_always_on_top(true);
            main_window.set_inner_size(LogicalSize::new(404.0, 156.0));
            main_window.set_resizable(false);
        } else {
            main_window.set_resizable(true);
            main_window.set_always_on_top(false);
            main_window.set_min_inner_size(Some(LogicalSize::new(480.0, 420.0)));
            main_window.set_inner_size(self.normal_size);
        }
        self.ui.on_resize(main_window);
        main_window.request_redraw();
    }

    fn canonical_orig_key(&self, track: &VkTrack) -> String {
        let k = track.audio_key();
        self.liked_rev_map.get(&k).cloned().unwrap_or(k)
    }

    fn refresh_playing_alt_key(&mut self) {
        let alt = self.current_track.as_ref().and_then(|cur| {
            let k = cur.audio_key();
            if let Some(&(uid, own_id)) = self.app_state.liked_id_map.get(&k) {
                Some(format!("{uid}_{own_id}"))
            } else {
                self.liked_rev_map.get(&k).cloned()
            }
        });
        self.ui.playing_alt_audio_key = alt;
    }

    fn tracks_match_for_like(
        &self,
        cand: &VkTrack,
        orig_key: &str,
        target: &VkTrack,
        own_pair: Option<(i64, i64)>,
        allow_meta_fallback: bool,
    ) -> bool {
        let ck = cand.audio_key();
        if ck == orig_key || self.canonical_orig_key(cand) == orig_key {
            return true;
        }
        if let Some((uid, own_id)) = own_pair {
            if cand.owner_id == uid && cand.id == own_id {
                return true;
            }
        }
        if let Some(&(uid, own_id)) = self.app_state.liked_id_map.get(orig_key) {
            if cand.owner_id == uid && cand.id == own_id {
                return true;
            }
        }
        if allow_meta_fallback && cand.duration.abs_diff(target.duration) <= 2 {
            if cand.title.trim().to_lowercase() == target.title.trim().to_lowercase()
                && cand.artist.trim().to_lowercase() == target.artist.trim().to_lowercase()
            {
                return true;
            }
        }
        false
    }

    fn resolve_known_own_pair(&self, track: &VkTrack, orig_key: &str) -> Option<(i64, i64)> {
        if let Some(&pair) = self.app_state.liked_id_map.get(orig_key) {
            return Some(pair);
        }
        if let Some(ref sync) = self.like_sync_map.get(orig_key) {
            if sync.own_pair.is_some() {
                return sync.own_pair;
            }
        }
        let my_uid = self.vk_api.user_id();
        if let Some(uid) = my_uid {
            if track.owner_id == uid {
                return Some((uid, track.id));
            }
            if let Some(entry) = self.ram_sections.get("v4:my_music") {
                for cand in &entry.view.tracks {
                    if cand.owner_id == uid
                        && self.tracks_match_for_like(cand, orig_key, track, None, true)
                    {
                        return Some((uid, cand.id));
                    }
                }
            }
        }
        None
    }

    /// Программно и мгновенно (`0 мс`) обновляет статус `is_liked` во всех разделах и ставит трек на 1-е место «Моей музыки» без обновления страницы!
    fn apply_like_mutation(
        &mut self,
        orig_key: &str,
        track: &VkTrack,
        liked: bool,
        own_pair: Option<(i64, i64)>,
        show_feedback: bool,
    ) {
        if let Some((uid, own_id)) = own_pair {
            let own_key = format!("{uid}_{own_id}");
            if own_key != orig_key {
                self.app_state
                    .record_liked_id_pair(orig_key.to_string(), uid, own_id);
                self.liked_rev_map.insert(own_key, orig_key.to_string());
            }
        }

        let mut persist_cur: Option<VkTrack> = None;
        if let Some(ref cur) = self.current_track {
            if self.tracks_match_for_like(cur, orig_key, track, own_pair, false) {
                let mut updated_cur = cur.clone();
                updated_cur.is_liked = liked;
                self.current_track = Some(updated_cur.clone());
                persist_cur = Some(updated_cur);
            }
        }
        if let Some(ref updated) = persist_cur {
            self.persist_last_track(updated);
        }

        for i in 0..self.queue.len() {
            let matched =
                self.tracks_match_for_like(&self.queue[i], orig_key, track, own_pair, false);
            if matched {
                self.queue[i].is_liked = liked;
            }
        }

        // 1. Мгновенная вставка наверх (индекс 0) или удаление из раздела «Моя музыка» (`v4:my_music`)
        let my_key = SectionKind::MyMusic.cache_key();
        let (mut my_view, my_fetched_at) = if let Some(entry) = self.ram_sections.get(&my_key) {
            ((*entry.view).clone(), entry.fetched_at)
        } else if let Some(mut disk_v) =
            self.turbo_cache.load_typed_section::<VkSectionView>(&my_key)
        {
            upgrade_legacy_section_cursor(&mut disk_v, &SectionKind::MyMusic);
            (disk_v, None)
        } else {
            (
                VkSectionView {
                    section_key: my_key.clone(),
                    title: "Моя музыка".to_string(),
                    has_vk_mix_hero: false,
                    playlists: Vec::new(),
                    tracks: Vec::new(),
                    cursor: SectionPageCursor::default(),
                },
                None,
            )
        };

        let mut my_changed = false;
        let mut prepended_top = false;
        if liked {
            let mut my_tr = track.clone();
            my_tr.is_liked = true;
            if let Some((uid, own_id)) = own_pair {
                my_tr.owner_id = uid;
                my_tr.id = own_id;
                my_tr.access_key.clear();
            }

            let existing_pos = my_view
                .tracks
                .iter()
                .position(|t| self.tracks_match_for_like(t, orig_key, track, own_pair, false))
                .or_else(|| {
                    my_view
                        .tracks
                        .iter()
                        .position(|t| self.tracks_match_for_like(t, orig_key, track, own_pair, true))
                });

            match existing_pos {
                Some(0) => {
                    let prev = &my_view.tracks[0];
                    if my_tr.stream_url.is_empty() && !prev.stream_url.is_empty() {
                        my_tr.stream_url = prev.stream_url.clone();
                        my_tr.is_hls = prev.is_hls;
                    }
                    if my_tr.cover_url.is_empty() && !prev.cover_url.is_empty() {
                        my_tr.cover_url = prev.cover_url.clone();
                    }
                    if prev.id != my_tr.id
                        || prev.owner_id != my_tr.owner_id
                        || !prev.is_liked
                    {
                        my_view.tracks[0] = my_tr;
                        my_changed = true;
                    }
                }
                Some(pos) => {
                    let prev = my_view.tracks.remove(pos);
                    if my_tr.stream_url.is_empty() && !prev.stream_url.is_empty() {
                        my_tr.stream_url = prev.stream_url.clone();
                        my_tr.is_hls = prev.is_hls;
                    }
                    if my_tr.cover_url.is_empty() && !prev.cover_url.is_empty() {
                        my_tr.cover_url = prev.cover_url.clone();
                    }
                    my_view.tracks.insert(0, my_tr);
                    my_changed = true;
                    prepended_top = true;
                }
                None => {
                    my_view.tracks.insert(0, my_tr);
                    my_view.cursor.next_offset = my_view.cursor.next_offset.saturating_add(1);
                    if let Some(ref mut tot) = my_view.cursor.total_count {
                        *tot = tot.saturating_add(1);
                    }
                    my_changed = true;
                    prepended_top = true;
                }
            }
        } else {
            let rem_pos = my_view
                .tracks
                .iter()
                .position(|t| self.tracks_match_for_like(t, orig_key, track, own_pair, false))
                .or_else(|| {
                    my_view
                        .tracks
                        .iter()
                        .position(|t| self.tracks_match_for_like(t, orig_key, track, own_pair, true))
                });
            if let Some(pos) = rem_pos {
                my_view.tracks.remove(pos);
                my_view.cursor.next_offset = my_view.cursor.next_offset.saturating_sub(1);
                if let Some(ref mut tot) = my_view.cursor.total_count {
                    *tot = tot.saturating_sub(1);
                }
                my_changed = true;
            }
        }

        if my_changed {
            self.turbo_cache.save_typed_section(&my_key, &my_view);
            let arc_my = Arc::new(my_view);
            self.ram_sections.insert(
                my_key.clone(),
                RamSectionEntry {
                    view: arc_my.clone(),
                    fetched_at: my_fetched_at,
                },
            );
            if self.active_kind == SectionKind::MyMusic {
                self.active_section = Some(arc_my);
                if show_feedback && prepended_top {
                    self.ui.notify_track_prepended_at_top();
                }
            }
        }

        // 2. Обновляем флаг `is_liked` во всех остальных закэшированных в ОЗУ разделах (сохраняем на SSD только изменённые!)
        let other_keys: Vec<String> = self
            .ram_sections
            .keys()
            .filter(|k| *k != &my_key)
            .cloned()
            .collect();
        for sec_k in other_keys {
            let needs_update = self.ram_sections.get(&sec_k).map_or(false, |entry| {
                entry.view.tracks.iter().any(|t| {
                    t.is_liked != liked
                        && self.tracks_match_for_like(t, orig_key, track, own_pair, false)
                })
            });
            if needs_update {
                if let Some(entry) = self.ram_sections.get(&sec_k) {
                    let fetched_at = entry.fetched_at;
                    let mut cloned = (*entry.view).clone();
                    for i in 0..cloned.tracks.len() {
                        if self.tracks_match_for_like(
                            &cloned.tracks[i],
                            orig_key,
                            track,
                            own_pair,
                            false,
                        ) {
                            cloned.tracks[i].is_liked = liked;
                        }
                    }
                    self.turbo_cache.save_typed_section(&sec_k, &cloned);
                    let arc_v = Arc::new(cloned);
                    self.ram_sections.insert(
                        sec_k.clone(),
                        RamSectionEntry {
                            view: arc_v.clone(),
                            fetched_at,
                        },
                    );
                    if self.active_kind.cache_key() == sec_k {
                        self.active_section = Some(arc_v);
                    }
                }
            }
        }

        self.recent_like_mutations
            .retain(|_, m| m.updated_at.elapsed() < Duration::from_secs(45));
        self.recent_like_mutations.insert(
            orig_key.to_string(),
            RecentLikeMutation {
                track: track.clone(),
                liked,
                own_pair,
                updated_at: Instant::now(),
            },
        );

        self.refresh_playing_alt_key();
        self.ui.bump_like_generation();
        self.sync_smtc();
        if show_feedback {
            self.ui.show_toast(if liked {
                "Добавлено в Мою музыку ♥"
            } else {
                "Убрано из Моей музыки"
            });
        }
    }

    fn reconcile_tracks_with_recent_likes(&mut self, tracks: &mut [VkTrack]) {
        self.recent_like_mutations
            .retain(|_, m| m.updated_at.elapsed() < Duration::from_secs(45));
        if self.recent_like_mutations.is_empty() {
            return;
        }
        let snapshot: Vec<(String, RecentLikeMutation)> = self
            .recent_like_mutations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for t in tracks.iter_mut() {
            for (orig_k, mut_item) in &snapshot {
                if self.tracks_match_for_like(
                    t,
                    orig_k,
                    &mut_item.track,
                    mut_item.own_pair,
                    false,
                ) {
                    t.is_liked = mut_item.liked;
                }
            }
        }
    }

    fn reconcile_fetched_section(&mut self, kind: &SectionKind, view: &mut VkSectionView) {
        self.recent_like_mutations
            .retain(|_, m| m.updated_at.elapsed() < Duration::from_secs(45));
        if self.recent_like_mutations.is_empty() {
            return;
        }
        let mut snapshot: Vec<(String, RecentLikeMutation)> = self
            .recent_like_mutations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        snapshot.sort_by_key(|(_, m)| m.updated_at);

        if *kind == SectionKind::MyMusic {
            for (orig_k, m) in snapshot {
                if m.liked {
                    let mut my_tr = m.track.clone();
                    my_tr.is_liked = true;
                    if let Some((uid, own_id)) = m.own_pair {
                        my_tr.owner_id = uid;
                        my_tr.id = own_id;
                        my_tr.access_key.clear();
                    }
                    let pos = view.tracks.iter().position(|t| {
                        self.tracks_match_for_like(t, &orig_k, &m.track, m.own_pair, true)
                    });
                    if pos.is_none() {
                        view.tracks.insert(0, my_tr);
                        view.cursor.next_offset = view.cursor.next_offset.saturating_add(1);
                        if let Some(ref mut tot) = view.cursor.total_count {
                            *tot = tot.saturating_add(1);
                        }
                    }
                } else if let Some(pos) = view.tracks.iter().position(|t| {
                    self.tracks_match_for_like(t, &orig_k, &m.track, m.own_pair, true)
                }) {
                    view.tracks.remove(pos);
                    view.cursor.next_offset = view.cursor.next_offset.saturating_sub(1);
                    if let Some(ref mut tot) = view.cursor.total_count {
                        *tot = tot.saturating_sub(1);
                    }
                }
            }
        } else {
            self.reconcile_tracks_with_recent_likes(&mut view.tracks);
        }
    }

    fn spawn_like_rpc(
        &self,
        orig_key: String,
        track: VkTrack,
        target_like: bool,
        mapped_own_id: Option<i64>,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        let api = self.vk_api.clone();
        let p = proxy.clone();
        thread::spawn(move || {
            let result = api.set_track_liked(&track, target_like, mapped_own_id);
            let _ = p.send_event(UserEvent::LikeApiFinished {
                orig_key,
                track,
                requested_like: target_like,
                result,
            });
        });
    }

    fn trigger_toggle_like(&mut self, track: VkTrack, proxy: &EventLoopProxy<UserEvent>) {
        if track.is_live_radio {
            return;
        }
        if !self.is_self_test && !self.vk_api.has_session() {
            self.ui
                .show_toast("Войдите в аккаунт ВК, чтобы добавлять музыку");
            let _ = proxy.send_event(UserEvent::WakeUi);
            return;
        }
        let orig_key = self.canonical_orig_key(&track);
        let known_pair = self.resolve_known_own_pair(&track, &orig_key);
        let target_like = self
            .like_sync_map
            .get(&orig_key)
            .map(|s| !s.desired_liked)
            .unwrap_or(!track.is_liked);

        self.apply_like_mutation(&orig_key, &track, target_like, known_pair, true);
        let _ = proxy.send_event(UserEvent::WakeUi);

        if self.is_self_test {
            return;
        }

        let should_spawn = if let Some(sync) = self.like_sync_map.get_mut(&orig_key) {
            sync.desired_liked = target_like;
            sync.track = track.clone();
            if sync.own_pair.is_none() {
                sync.own_pair = known_pair;
            }
            if !sync.in_flight {
                sync.in_flight = true;
                true
            } else {
                false
            }
        } else {
            self.like_sync_map.insert(
                orig_key.clone(),
                TrackLikeSync {
                    track: track.clone(),
                    desired_liked: target_like,
                    confirmed_liked: track.is_liked,
                    in_flight: true,
                    own_pair: known_pair,
                },
            );
            true
        };

        if should_spawn {
            self.spawn_like_rpc(
                orig_key,
                track,
                target_like,
                known_pair.map(|(_, id)| id),
                proxy,
            );
        }
    }

    fn open_auth_modal(
        &mut self,
        mode: AuthModalMode,
        elwt: &EventLoopWindowTarget<UserEvent>,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        if self.auth_modal.is_some() {
            return;
        }
        match EphemeralAuthModal::open(mode, elwt, &self.paths, self.is_win11, proxy.clone()) {
            Ok(modal) => {
                self.auth_modal = Some(modal);
                let p = proxy.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(260));
                    let _ = p.send_event(UserEvent::PollAuthModal);
                });
            }
            Err(e) => {
                log_error("AUTH_MODAL", format!("Failed to open ephemeral WebView2: {e}"));
                self.ui
                    .show_toast("Не удалось открыть окно входа (проверьте WebView2 Runtime)");
            }
        }
    }

    fn close_auth_modal(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        if let Some(modal) = self.auth_modal.take() {
            drop(modal);
            let p = proxy.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                let _ = p.send_event(UserEvent::ReapAuthWebViewChildren);
            });
        }
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--capture-demo-screenshots") {
        let out_dir = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("docs/screenshots"));
        unsafe {
            let _ = windows_sys::Win32::System::Com::CoInitializeEx(core::ptr::null(), 2);
        }
        let factories =
            D2dSharedFactories::new().expect("Initialize Direct2D factories for screenshots");
        if let Err(e) = demo_screenshots::export_clean_demo_screenshots(&factories, &out_dir) {
            eprintln!("Screenshot export failed: {e}");
            std::process::exit(1);
        }
        println!("Exported clean demo screenshots to {}", out_dir.display());
        std::process::exit(0);
    }

    let is_self_test = args.iter().any(|a| a == "--self-test");
    let start_hidden = args.iter().any(|a| a == "--hidden") && !is_self_test;

    let wm_show_existing = unsafe {
        RegisterWindowMessageW(wide("VKMusic.Rust.ShowExistingWindow").as_ptr())
    };
    let raw_mutex = acquire_single_instance_mutex(is_self_test, wm_show_existing);
    let mutex_holder = Arc::new(AtomicIsize::new(raw_mutex.map(|p| p as isize).unwrap_or(0)));

    let custom_test_dir = if is_self_test {
        let d = env::temp_dir().join(format!("vkm-pure-rust-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        Some(d)
    } else {
        None
    };

    let os_profile = detect_windows_os_profile();
    let paths = AppPaths::resolve(custom_test_dir.clone());
    let logger = init_global_logger(&paths.portable_data_dir);
    log_info(
        "BOOT",
        format!(
            "Starting VK Music v{APP_VERSION} (100% Pure Rust Direct2D VSync + Liquid Glass, build={}, win11={}, self_test={is_self_test}, log={})",
            os_profile.build_number,
            os_profile.is_win11,
            logger.log_path().display()
        ),
    );

    if !is_self_test {
        register_aumid_for_windows_smtc(&paths);
    }

    let app_state = AppState::load(&paths.state_file);
    let turbo_cache = TurboCache::new(&paths.portable_data_dir, &paths.webview_data_dir);
    let vk_api = VkApiClient::new(&paths.session_vault_file);

    let factories = D2dSharedFactories::new().expect("Initialize Direct2D & DirectWrite factories");

    let msg_hook_proxy: Arc<OnceLock<EventLoopProxy<UserEvent>>> = Arc::new(OnceLock::new());
    let hook_proxy_ref = msg_hook_proxy.clone();
    let mut el_builder = EventLoopBuilder::<UserEvent>::with_user_event();
    el_builder.with_msg_hook(move |raw_msg| {
        if wm_show_existing != 0 && !raw_msg.is_null() {
            let msg = unsafe { &*(raw_msg as *const MSG) };
            if msg.message == wm_show_existing {
                if let Some(p) = hook_proxy_ref.get() {
                    let _ = p.send_event(UserEvent::ShowExistingWindow);
                }
                return true;
            }
        }
        false
    });
    let event_loop = el_builder.build();
    let proxy = event_loop.create_proxy();
    let _ = msg_hook_proxy.set(proxy.clone());

    let app_icon = fs::read(&paths.app_root_dir.join("assets").join("icon.png"))
        .ok()
        .or_else(|| Some(EMBEDDED_APP_PNG.to_vec()))
        .and_then(|b| decode_png_rgba(&b))
        .and_then(|(rgba_b, w, h)| TaoIcon::from_rgba(rgba_b, w, h).ok());

    let normal_size = LogicalSize::new(
        f64::from(app_state.bounds.width.clamp(480, 3840)),
        f64::from(app_state.bounds.height.clamp(420, 2160)),
    );

    let mut wb = WindowBuilder::new()
        .with_title(MAIN_WINDOW_TITLE)
        .with_inner_size(normal_size)
        .with_min_inner_size(LogicalSize::new(480.0, 420.0))
        .with_decorations(false)
        .with_resizable(true)
        .with_visible(!start_hidden);

    if is_self_test {
        wb = wb
            .with_inner_size(LogicalSize::new(640.0, 460.0))
            .with_position(LogicalPosition::new(28.0, 28.0))
            .with_focused(false)
            .with_skip_taskbar(true)
            .with_always_on_top(true);
    } else if let (Some(x), Some(y)) = (app_state.bounds.x, app_state.bounds.y) {
        wb = wb.with_position(LogicalPosition::new(f64::from(x), f64::from(y)));
    }
    if let Some(ref ic) = app_icon {
        wb = wb.with_window_icon(Some(ic.clone()));
    }

    let main_window = wb.build(&event_loop).expect("Create main Direct2D window");
    let main_hwnd = main_window.hwnd() as isize;
    apply_dwm_window_theme(main_hwnd as _, os_profile.is_win11, true);

    let tray_popup_window = WindowBuilder::new()
        .with_title("VK Музыка Меню")
        .with_inner_size(LogicalSize::new(
            f64::from(TRAY_LOGICAL_W),
            f64::from(TRAY_LOGICAL_H),
        ))
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_visible(false)
        .build(&event_loop)
        .expect("Create native Direct2D tray popup window");
    let tray_hwnd = tray_popup_window.hwnd() as isize;
    apply_dwm_window_theme(tray_hwnd as _, os_profile.is_win11, true);

    let tray_open_flag = Arc::new(AtomicBool::new(false));
    {
        let flag_watch = tray_open_flag.clone();
        let proxy_watch = proxy.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(65));
            if !flag_watch.load(Ordering::Relaxed) {
                continue;
            }
            unsafe {
                let fg = GetForegroundWindow() as isize;
                let mouse_down = (GetAsyncKeyState(i32::from(VK_LBUTTON)) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(i32::from(VK_RBUTTON)) as u16 & 0x8000) != 0;
                if fg != 0 && fg != tray_hwnd {
                    let _ = proxy_watch.send_event(UserEvent::CloseTrayPopup);
                    continue;
                }
                if mouse_down {
                    let mut pt = POINT { x: 0, y: 0 };
                    let mut rc = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    if GetCursorPos(&mut pt) != 0 && GetWindowRect(tray_hwnd as _, &mut rc) != 0 {
                        let inside = pt.x >= rc.left
                            && pt.x <= rc.right
                            && pt.y >= rc.top
                            && pt.y <= rc.bottom;
                        if !inside {
                            let _ = proxy_watch.send_event(UserEvent::CloseTrayPopup);
                        }
                    }
                }
            }
        });
    }

    let mut _tray_icon_handle = if !is_self_test {
        let tray_bytes = fs::read(&paths.tray_png_path)
            .ok()
            .unwrap_or_else(|| EMBEDDED_TRAY_PNG.to_vec());
        if let Some((rgba_b, w, h)) = decode_png_rgba(&tray_bytes) {
            if let Ok(ic) = TrayIconImg::from_rgba(rgba_b, w, h) {
                let proxy_tray = proxy.clone();
                TrayIconEvent::set_event_handler(Some(move |ev| {
                    let _ = proxy_tray.send_event(UserEvent::TrayClick(ev));
                }));
                TrayIconBuilder::new()
                    .with_tooltip("VK Музыка")
                    .with_icon(ic)
                    .build()
                    .ok()
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let audio = AudioEngine::new(
        proxy.clone(),
        turbo_cache.clone(),
        vk_api.clone(),
        app_state.volume,
        app_state.muted,
        app_state.playback_rate,
    );

    let smtc = match SmtcManager::new(main_hwnd, proxy.clone(), turbo_cache.clone(), EMBEDDED_APP_PNG)
    {
        Ok(mgr) => Some(mgr),
        Err(e) => {
            log_warn("SMTC", format!("SMTC init skipped: {e}"));
            None
        }
    };

    // 3 легких фоновых потока декодирования скруглённых обложек (чтобы скролл был мгновенным!)
    let (cover_req_tx, cover_req_rx) = mpsc::channel::<(String, u32)>();
    {
        let rx_shared = Arc::new(Mutex::new(cover_req_rx));
        let in_flight: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        for worker_id in 0..3 {
            let rx_w = rx_shared.clone();
            let inf_w = in_flight.clone();
            let tc_w = turbo_cache.clone();
            let proxy_w = proxy.clone();
            thread::Builder::new()
                .name(format!("vkm-cov-{worker_id}"))
                .spawn(move || loop {
                    let job = rx_w.lock().ok().and_then(|g| g.recv().ok());
                    let Some((url, size_px)) = job else { break };
                    let bmp_key = format!("{size_px}:{url}");
                    if let Ok(mut set) = inf_w.lock() {
                        if !set.insert(bmp_key.clone()) {
                            continue;
                        }
                    }
                    if let Some((_, bytes, pal_opt)) = tc_w.fetch_or_cache_image(&url) {
                        let radius = if size_px <= 64 { 12.0 } else { 18.0 };
                        if let Some((w, h, bgra)) = decode_rounded_cover_bgra(&bytes, size_px, radius)
                        {
                            let pal =
                                pal_opt.or_else(|| extract_vibrant_palette_from_bytes(&bytes));
                            let _ = proxy_w.send_event(UserEvent::CoverBitmapReady {
                                bmp_key: bmp_key.clone(),
                                raw_url: url,
                                w,
                                h,
                                bgra,
                                palette: pal,
                            });
                        }
                    }
                    if let Ok(mut set) = inf_w.lock() {
                        set.remove(&bmp_key);
                    }
                })
                .expect("spawn cover worker");
        }
    }

    let initial_palette = app_state
        .last_track
        .as_ref()
        .and_then(|t| t.palette)
        .unwrap_or(DEFAULT_PALETTE);

    let restored_track = app_state.last_track.as_ref().and_then(|snap| {
        if snap.title.is_empty() {
            return None;
        }
        Some(VkTrack {
            id: snap.track_id,
            owner_id: snap.owner_id,
            access_key: snap.access_key.clone(),
            title: snap.title.clone(),
            artist: snap.artist.clone(),
            duration: snap.duration.max(0.0) as u32,
            cover_url: snap.cover.clone(),
            stream_url: snap.stream_url.clone(),
            is_hls: snap.stream_url.contains(".m3u8"),
            is_liked: snap.is_liked,
            is_explicit: false,
            is_live_radio: false,
        })
    });

    let online_now = if is_self_test {
        true
    } else {
        check_internet_reachable(900)
    };
    let net_state_atom = Arc::new(AtomicBool::new(online_now));

    if !is_self_test {
        let net_atom_bg = net_state_atom.clone();
        let proxy_net = proxy.clone();
        thread::spawn(move || loop {
            let prev = net_atom_bg.load(Ordering::Relaxed);
            thread::sleep(Duration::from_millis(if prev { 9000 } else { 3000 }));
            let cur = check_internet_reachable(1200);
            if cur != prev {
                net_atom_bg.store(cur, Ordering::Relaxed);
                let _ = proxy_net.send_event(UserEvent::NetworkStatusChanged(cur));
            }
        });

        let proxy_trim = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(1200));
            let _ = proxy_trim.send_event(UserEvent::StartupTrimMemory);
        });

        let proxy_upd = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(3500));
            if let Ok(Some(info)) = check_github_latest_release(APP_VERSION) {
                let _ = proxy_upd.send_event(UserEvent::UpdateState(UpdateStatePayload {
                    status: "available".into(),
                    current_version: Some(info.current_version.clone()),
                    latest_version: Some(info.latest_version.clone()),
                    title: Some(info.title.clone()),
                    notes: Some(info.notes.clone()),
                    percent: None,
                    message: None,
                }));
                let _ = proxy_upd.send_event(UserEvent::UpdateLatestInfo(Some(info)));
            }
        });

        let proxy_sleep = proxy.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(5));
            let _ = proxy_sleep.send_event(UserEvent::SleepTimerTick);
        });
    }

    let should_migrate_legacy = paths.should_migrate_legacy_webview_cookies(is_self_test);

    let mut liked_rev_map = HashMap::with_capacity(app_state.liked_id_map.len());
    for (orig_k, &(uid, own_id)) in &app_state.liked_id_map {
        liked_rev_map.insert(format!("{uid}_{own_id}"), orig_k.clone());
    }

    let mut ctrl = AppController {
        paths,
        app_state,
        turbo_cache,
        vk_api,
        audio,
        smtc,
        ui: UiD2dState::new(initial_palette),
        tray_menu: TrayMenuD2d::new(tray_open_flag),
        auth_modal: None,
        ram_sections: HashMap::with_capacity(12),
        did_warm_secondary_sections: false,
        active_kind: SectionKind::General,
        nav_back_stack: Vec::new(),
        nav_fwd_stack: Vec::new(),
        section_req_seq: 0,
        load_more_seq: 0,
        active_section: None,
        is_loading_section: false,
        is_loading_more: false,
        section_error: None,
        queue: Vec::new(),
        queue_idx: 0,
        is_vk_mix_queue: false,
        fetching_vk_mix: false,
        current_track: restored_track,
        rng_state: 0x9E37_79B9_7F4A_7C15 ^ (std::process::id() as u64),
        liked_rev_map,
        like_sync_map: HashMap::new(),
        recent_like_mutations: HashMap::new(),
        window_visible: !start_hidden,
        is_mini_mode: false,
        window_mode: WindowSizeMode::Normal,
        window_anim: None,
        suppress_bounds_capture: false,
        normal_size,
        is_online: online_now,
        reconnected_flash: false,
        sleep_deadline: None,
        sleep_preset_mins: 0,
        cache_size_label: "0.0 МБ".to_string(),
        latest_update_info: None,
        update_state: None,
        is_win11: os_profile.is_win11,
        is_win10: os_profile.is_win10,
        is_self_test,
        selftest_wav_path: None,
        selftest_handsfree_frames: 0,
        selftest_phase_start: 0.0,
    };

    ctrl.refresh_playing_alt_key();
    ctrl.refresh_cache_label();
    ctrl.preload_cached_sections_into_ram();
    ctrl.request_section_load(SectionKind::General, false, true, &proxy);

    if is_self_test {
        let p = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            let _ = p.send_event(UserEvent::RunSelfTestStep(1));
        });
    }

    let mut did_init_migration = false;
    let main_win_id = main_window.id();
    let tray_win_id = tray_popup_window.id();
    let mut main_keep_animating = true;
    let mut main_high_fps = true;
    let mut window_focused = !is_self_test;
    let mut interaction_boost_until = Instant::now() + Duration::from_millis(1200);
    let mut next_frame_at = Instant::now();
    let mut tray_keep_animating = false;

    event_loop.run(move |event, elwt, control_flow| {
        if !did_init_migration {
            did_init_migration = true;
            if should_migrate_legacy {
                log_info(
                    "BOOT",
                    "Found legacy webview2-profile Cookies -> running one-time silent DPAPI migration",
                );
                ctrl.open_auth_modal(AuthModalMode::SilentCookieMigration, elwt, &proxy);
            }
        }

        if !ctrl.window_visible && is_hwnd_visible_and_restored(main_hwnd) {
            ctrl.restore_from_tray_mode(&main_window);
            main_keep_animating = true;
            main_high_fps = true;
            interaction_boost_until = Instant::now() + Duration::from_millis(900);
            next_frame_at = Instant::now();
        }

        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if ctrl.window_visible && !main_window.is_minimized() {
                    main_window.request_redraw();
                }
                if ctrl.tray_menu.is_open() && tray_keep_animating {
                    tray_popup_window.request_redraw();
                }
            }

            Event::WindowEvent {
                window_id, event, ..
            } => {
                if window_id == main_win_id {
                    if !ctrl.window_visible
                        && matches!(
                            event,
                            WindowEvent::Resized(_)
                                | WindowEvent::Moved(_)
                                | WindowEvent::MouseInput { .. }
                                | WindowEvent::CursorMoved { .. }
                                | WindowEvent::CursorLeft { .. }
                                | WindowEvent::MouseWheel { .. }
                                | WindowEvent::KeyboardInput { .. }
                                | WindowEvent::ReceivedImeText(_)
                        )
                    {
                        return;
                    }
                    match event {
                        WindowEvent::CloseRequested => {
                            ctrl.enter_tray_mode(&main_window, &tray_popup_window);
                            main_keep_animating = false;
                        }
                        WindowEvent::Focused(focused) => {
                            window_focused = focused;
                            if focused && ctrl.window_visible {
                                interaction_boost_until = Instant::now() + Duration::from_millis(800);
                                next_frame_at = Instant::now();
                                main_keep_animating = true;
                                main_window.request_redraw();
                            }
                        }
                        WindowEvent::Resized(phys_sz) => {
                            ctrl.ui.on_resize(&main_window);
                            if !ctrl.is_mini_mode
                                && !ctrl.suppress_bounds_capture
                                && ctrl.window_anim.is_none()
                                && !ctrl.is_effectively_maximized(&main_window)
                                && phys_sz.width > 100
                                && phys_sz.height > 100
                            {
                                let scale = main_window.scale_factor();
                                let lw = (f64::from(phys_sz.width) / scale).round() as u32;
                                let lh = (f64::from(phys_sz.height) / scale).round() as u32;
                                ctrl.normal_size = LogicalSize::new(f64::from(lw), f64::from(lh));
                                ctrl.app_state.bounds.width = lw;
                                ctrl.app_state.bounds.height = lh;
                            }
                            interaction_boost_until = Instant::now() + Duration::from_millis(900);
                            next_frame_at = Instant::now();
                            main_keep_animating = true;
                            main_window.request_redraw();
                        }
                        WindowEvent::Moved(pos) => {
                            if !ctrl.is_mini_mode
                                && !ctrl.suppress_bounds_capture
                                && ctrl.window_anim.is_none()
                                && !ctrl.is_effectively_maximized(&main_window)
                                && pos.x > -10000
                                && pos.y > -10000
                            {
                                let scale = main_window.scale_factor();
                                ctrl.app_state.bounds.x =
                                    Some((f64::from(pos.x) / scale).round() as i32);
                                ctrl.app_state.bounds.y =
                                    Some((f64::from(pos.y) / scale).round() as i32);
                            }
                        }
                        WindowEvent::ScaleFactorChanged { .. } => {
                            ctrl.ui.on_resize(&main_window);
                            interaction_boost_until = Instant::now() + Duration::from_millis(900);
                            next_frame_at = Instant::now();
                            main_keep_animating = true;
                            main_window.request_redraw();
                        }
                        WindowEvent::ModifiersChanged(m) => {
                            ctrl.ui.on_modifiers_changed(m);
                        }
                        WindowEvent::ReceivedImeText(ime_txt) => {
                            ctrl.ui.on_ime_text(&ime_txt);
                            interaction_boost_until = Instant::now() + Duration::from_millis(900);
                            next_frame_at = Instant::now();
                            main_keep_animating = true;
                            main_window.request_redraw();
                        }
                        WindowEvent::KeyboardInput { event: kev, .. } => {
                            let pressed = kev.state == ElementState::Pressed;
                            let is_fs =
                                matches!(ctrl.window_mode, WindowSizeMode::FullscreenMonitor { .. });
                            interaction_boost_until = Instant::now() + Duration::from_millis(900);
                            next_frame_at = Instant::now();
                            main_keep_animating = true;
                            if let Some(act) = ctrl.ui.on_key_event(
                                &main_window,
                                kev.physical_key,
                                &kev.logical_key,
                                kev.text.as_deref(),
                                pressed,
                                is_fs,
                            ) {
                                dispatch_ui_action(
                                    act,
                                    &mut ctrl,
                                    &main_window,
                                    &tray_popup_window,
                                    elwt,
                                    &proxy,
                                );
                            }
                        }
                        WindowEvent::CursorMoved { position, .. } => {
                            let fx = ctrl.app_state.fx.clone();
                            interaction_boost_until = Instant::now() + Duration::from_millis(750);
                            next_frame_at = Instant::now();
                            main_keep_animating = true;
                            if let Some(act) =
                                ctrl.ui
                                    .on_cursor_moved(&main_window, position.x, position.y, fx)
                            {
                                dispatch_ui_action(
                                    act,
                                    &mut ctrl,
                                    &main_window,
                                    &tray_popup_window,
                                    elwt,
                                    &proxy,
                                );
                            }
                        }
                        WindowEvent::CursorLeft { .. } => {
                            // При уходе курсора с окна мгновенно сбрасываем ховер и переводим рендер в бережный Eco-режим!
                            main_keep_animating = true;
                            ctrl.ui.on_cursor_left(&main_window);
                        }
                        WindowEvent::MouseInput {
                            state,
                            button: TaoMouseButton::Left,
                            ..
                        } => {
                            let pressed = state == ElementState::Pressed;
                            let dur = ctrl.effective_duration_secs();
                            let fx = ctrl.app_state.fx.clone();
                            let is_mini = ctrl.is_mini_mode;
                            let is_max = ctrl.is_effectively_maximized(&main_window);
                            if ctrl.ui.settings_open && pressed {
                                ctrl.refresh_cache_label();
                            }
                            interaction_boost_until = Instant::now() + Duration::from_millis(900);
                            next_frame_at = Instant::now();
                            main_keep_animating = true;
                            if let Some(act) = ctrl
                                .ui
                                .on_mouse_input(&main_window, pressed, dur, fx, is_mini, is_max)
                            {
                                dispatch_ui_action(
                                    act,
                                    &mut ctrl,
                                    &main_window,
                                    &tray_popup_window,
                                    elwt,
                                    &proxy,
                                );
                            }
                        }
                        WindowEvent::MouseInput {
                            state: ElementState::Pressed,
                            button: TaoMouseButton::Other(btn_id @ (1 | 2)),
                            ..
                        } => {
                            if !ctrl.is_mini_mode && !ctrl.ui.is_dragging() {
                                interaction_boost_until =
                                    Instant::now() + Duration::from_millis(900);
                                next_frame_at = Instant::now();
                                main_keep_animating = true;
                                let nav_act = if btn_id == 1 {
                                    UiAction::NavBack
                                } else {
                                    UiAction::NavForward
                                };
                                dispatch_ui_action(
                                    nav_act,
                                    &mut ctrl,
                                    &main_window,
                                    &tray_popup_window,
                                    elwt,
                                    &proxy,
                                );
                            }
                        }
                        WindowEvent::MouseWheel { delta, .. } => {
                            let dy = match delta {
                                MouseScrollDelta::LineDelta(_, y) => y,
                                MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 40.0,
                                _ => 0.0,
                            };
                            if dy.abs() > 0.001 {
                                interaction_boost_until = Instant::now() + Duration::from_millis(900);
                                next_frame_at = Instant::now();
                                main_keep_animating = true;
                                let is_mini = ctrl.is_mini_mode;
                                let vol = ctrl.app_state.volume;
                                if let Some(act) =
                                    ctrl.ui.on_mouse_wheel(&main_window, dy, is_mini, vol)
                                {
                                    dispatch_ui_action(
                                        act,
                                        &mut ctrl,
                                        &main_window,
                                        &tray_popup_window,
                                        elwt,
                                        &proxy,
                                    );
                                }
                                ctrl.maybe_trigger_infinite_scroll(&proxy);
                            }
                        }
                        _ => {}
                    }
                } else if window_id == tray_win_id {
                    match event {
                        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                            ctrl.tray_menu.on_resize(&tray_popup_window);
                        }
                        WindowEvent::CursorMoved { position, .. } => {
                            tray_keep_animating = true;
                            if let Some(tact) = ctrl
                                .tray_menu
                                .on_cursor_moved(&tray_popup_window, position.x, position.y)
                            {
                                dispatch_tray_action(
                                    tact,
                                    &mut ctrl,
                                    &main_window,
                                    &tray_popup_window,
                                    &mutex_holder,
                                    &proxy,
                                );
                            }
                        }
                        WindowEvent::MouseInput {
                            state,
                            button: TaoMouseButton::Left,
                            ..
                        } => {
                            tray_keep_animating = true;
                            let was_vis = ctrl.window_visible;
                            if let Some(tact) = ctrl
                                .tray_menu
                                .on_mouse_input(&tray_popup_window, state == ElementState::Pressed)
                            {
                                dispatch_tray_action(
                                    tact,
                                    &mut ctrl,
                                    &main_window,
                                    &tray_popup_window,
                                    &mutex_holder,
                                    &proxy,
                                );
                                if !was_vis && ctrl.window_visible {
                                    main_keep_animating = true;
                                    main_high_fps = true;
                                    interaction_boost_until =
                                        Instant::now() + Duration::from_millis(900);
                                    next_frame_at = Instant::now();
                                }
                            }
                        }
                        _ => {}
                    }
                } else if ctrl.auth_modal.as_ref().map(|m| m.window.id()) == Some(window_id) {
                    if matches!(event, WindowEvent::CloseRequested) {
                        ctrl.close_auth_modal(&proxy);
                    }
                }
            }

            // АДАПТИВНАЯ ПЛАВНОСТЬ ProMotion VSync (60–240 FPS при действиях) + ECO-РЕЖИМ (20–26 FPS на 2-м мониторе / в покое):
            Event::MainEventsCleared => {
                if !ctrl.window_visible {
                    main_keep_animating = false;
                    main_high_fps = false;
                } else if ctrl.window_anim.is_none() {
                    ctrl.suppress_bounds_capture = false;
                }

                let main_active = ctrl.window_visible && !main_window.is_minimized();
                let anim_rect_active = ctrl.window_anim.is_some();
                let now = Instant::now();

                if main_active && (main_keep_animating || anim_rect_active) {
                    let in_boost =
                        now < interaction_boost_until || main_high_fps || anim_rect_active;
                    if anim_rect_active || now >= next_frame_at {
                        main_window.request_redraw();
                        if in_boost {
                            *control_flow = ControlFlow::Poll;
                        } else {
                            let eco_ms = if window_focused { 38 } else { 50 };
                            next_frame_at = now + Duration::from_millis(eco_ms);
                            *control_flow = ControlFlow::WaitUntil(next_frame_at);
                        }
                    } else {
                        *control_flow = ControlFlow::WaitUntil(next_frame_at);
                    }
                } else if ctrl.tray_menu.is_open() && tray_keep_animating {
                    tray_popup_window.request_redraw();
                    *control_flow = ControlFlow::Poll;
                } else if main_active && ctrl.audio.is_playing() {
                    *control_flow = ControlFlow::WaitUntil(now + Duration::from_millis(200));
                } else {
                    *control_flow = ControlFlow::Wait;
                }
            }

            Event::RedrawRequested(wid) => {
                if wid == main_win_id && ctrl.window_visible {
                    if main_window.is_minimized() {
                        main_keep_animating = false;
                        return;
                    }
                    ctrl.step_window_rect_anim(&main_window);
                    let sleep_mins = ctrl.sleep_deadline.and_then(|dl| {
                        let now = Instant::now();
                        if dl > now {
                            Some(((dl.duration_since(now).as_secs() + 59) / 60) as u32)
                        } else {
                            None
                        }
                    });
                    let dur_secs = ctrl.effective_duration_secs();
                    let can_load_more = ctrl
                        .active_section
                        .as_ref()
                        .map_or(false, |s| s.cursor.can_load_more && s.tracks.len() < 900);
                    let is_max = matches!(ctrl.window_mode, WindowSizeMode::MaximizedWorkArea { .. })
                        || main_window.is_maximized();
                    let is_fs = matches!(ctrl.window_mode, WindowSizeMode::FullscreenMonitor { .. });
                    let vm = PlayerViewModel {
                        active_kind: &ctrl.active_kind,
                        can_go_back: !ctrl.nav_back_stack.is_empty(),
                        can_go_forward: !ctrl.nav_fwd_stack.is_empty(),
                        section: ctrl.active_section.as_ref(),
                        is_loading_section: ctrl.is_loading_section,
                        is_loading_more: ctrl.is_loading_more,
                        can_load_more,
                        section_error: ctrl.section_error.as_deref(),
                        has_session: ctrl.vk_api.has_session() || ctrl.is_self_test,
                        is_online: ctrl.is_online,
                        reconnected_flash: ctrl.reconnected_flash,
                        current_track: ctrl.current_track.as_ref(),
                        is_vk_mix_active: ctrl.is_vk_mix_queue && ctrl.current_track.is_some(),
                        is_playing: ctrl.audio.is_playing(),
                        is_buffering: ctrl.audio.is_buffering(),
                        pos_secs: ctrl.audio.current_pos_secs(),
                        dur_secs,
                        volume: ctrl.app_state.volume,
                        muted: ctrl.app_state.muted,
                        playback_rate: ctrl.app_state.playback_rate,
                        shuffle: ctrl.app_state.shuffle,
                        repeat: ctrl.app_state.repeat,
                        sleep_minutes_left: sleep_mins,
                        fx: ctrl.app_state.fx.clone(),
                        cache_size_label: &ctrl.cache_size_label,
                        update_state: ctrl.update_state.as_ref(),
                        is_mini_mode: ctrl.is_mini_mode,
                        is_maximized: is_max,
                        is_fullscreen: is_fs,
                        is_win10: ctrl.is_win10,
                    };

                    let frame_t0 = Instant::now();
                    let (keep_anim, high_fps_ui) =
                        ctrl.ui.render(&factories, &main_window, &vm, &cover_req_tx);
                    let frame_t1 = Instant::now();
                    let anim_rect_active = ctrl.window_anim.is_some();
                    main_keep_animating = keep_anim || anim_rect_active;
                    main_high_fps = high_fps_ui || anim_rect_active;
                    ctrl.maybe_trigger_infinite_scroll(&proxy);

                    let in_boost =
                        frame_t1 < interaction_boost_until || high_fps_ui || anim_rect_active;
                    if anim_rect_active {
                        next_frame_at = frame_t1;
                    } else if in_boost {
                        let elapsed = frame_t1.duration_since(frame_t0);
                        if elapsed < Duration::from_micros(3800) {
                            next_frame_at = frame_t0 + Duration::from_micros(6944);
                        } else {
                            next_frame_at = frame_t1;
                        }
                    } else {
                        let eco_ms = if window_focused { 38 } else { 50 };
                        next_frame_at = frame_t0 + Duration::from_millis(eco_ms);
                    }
                    if ctrl.is_self_test {
                        ctrl.selftest_handsfree_frames =
                            ctrl.selftest_handsfree_frames.saturating_add(1);
                    }
                } else if wid == tray_win_id && ctrl.tray_menu.is_open() {
                    let title = ctrl
                        .current_track
                        .as_ref()
                        .map(|t| t.title.as_str())
                        .unwrap_or("VK Музыка");
                    let artist = ctrl
                        .current_track
                        .as_ref()
                        .map(|t| t.artist.as_str())
                        .unwrap_or("Готов к воспроизведению");
                    let cov = ctrl
                        .current_track
                        .as_ref()
                        .map(|t| t.cover_url.as_str())
                        .unwrap_or("");
                    let snap = TraySnapshot {
                        title,
                        artist,
                        cover_key: cov,
                        is_playing: ctrl.audio.is_playing(),
                        is_buffering: ctrl.audio.is_buffering(),
                        is_liked: ctrl.current_track.as_ref().map_or(false, |t| t.is_liked),
                        volume: ctrl.app_state.volume,
                        muted: ctrl.app_state.muted,
                        window_visible: ctrl.window_visible,
                        is_mini_mode: ctrl.is_mini_mode,
                        fx_enabled: ctrl.app_state.fx.waves || ctrl.app_state.fx.aura,
                        vibrancy: ctrl.app_state.fx.vibrancy,
                        palette: ctrl.current_palette(),
                    };
                    tray_keep_animating = ctrl
                        .tray_menu
                        .render(&factories, &tray_popup_window, &snap, &cover_req_tx);
                }
            }

            Event::UserEvent(uev) => match uev {
                UserEvent::WakeUi => {
                    if ctrl.window_visible {
                        main_keep_animating = true;
                        main_window.request_redraw();
                    }
                    if ctrl.tray_menu.is_open() {
                        tray_keep_animating = true;
                        tray_popup_window.request_redraw();
                    }
                }

                UserEvent::ShowExistingWindow => {
                    ctrl.tray_menu.close(&tray_popup_window);
                    ctrl.restore_from_tray_mode(&main_window);
                    main_keep_animating = true;
                    main_high_fps = true;
                    interaction_boost_until = Instant::now() + Duration::from_millis(900);
                    next_frame_at = Instant::now();
                }

                UserEvent::StartupTrimMemory => {
                    // В открытом окне сохраняем тёплый кэш разделов, 512 обложек и Direct2D-слоёв в ОЗУ (до ~120 МБ),
                    // чтобы не нагружать ЦП повторной подкачкой страниц! Полный сброс ОЗУ делаем только в трее или свыше 135 МБ.
                    let cur_bytes = measure_working_set_bytes();
                    if !ctrl.window_visible || cur_bytes > 135 * 1024 * 1024 {
                        trim_process_memory();
                    }
                    let mb = (measure_working_set_bytes() as f64) / (1024.0 * 1024.0);
                    log_info("MEMORY", format!("Active RAM cache check: {mb:.2} MB"));
                }

                UserEvent::TrayClick(tev) => match tev {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                    | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => {
                        ctrl.tray_menu.close(&tray_popup_window);
                        if ctrl.window_visible && !main_window.is_minimized() {
                            ctrl.enter_tray_mode(&main_window, &tray_popup_window);
                            main_keep_animating = false;
                        } else {
                            ctrl.restore_from_tray_mode(&main_window);
                            main_keep_animating = true;
                            main_high_fps = true;
                            interaction_boost_until = Instant::now() + Duration::from_millis(900);
                            next_frame_at = Instant::now();
                        }
                    }
                    TrayIconEvent::Click {
                        button: MouseButton::Right,
                        button_state: MouseButtonState::Up,
                        ..
                    } => {
                        if ctrl.tray_menu.is_open() {
                            ctrl.tray_menu.close(&tray_popup_window);
                            tray_keep_animating = false;
                        } else {
                            ctrl.tray_menu.open_near_cursor(&tray_popup_window);
                            tray_keep_animating = true;
                        }
                    }
                    _ => {}
                },

                UserEvent::CloseTrayPopup => {
                    ctrl.tray_menu.close(&tray_popup_window);
                    tray_keep_animating = false;
                }

                UserEvent::SectionLoaded {
                    req_seq,
                    kind,
                    background_warm,
                    result,
                } => {
                    if background_warm {
                        if let Ok(mut view) = result {
                            ctrl.reconcile_fetched_section(&kind, &mut view);
                            ctrl.turbo_cache.save_typed_section(&kind.cache_key(), &view);
                            let arc_v = Arc::new(view);
                            ctrl.ram_sections.insert(
                                kind.cache_key(),
                                RamSectionEntry {
                                    view: arc_v.clone(),
                                    fetched_at: Some(Instant::now()),
                                },
                            );
                            if ctrl.active_kind == kind && ctrl.active_section.is_none() {
                                ctrl.active_section = Some(arc_v);
                                main_keep_animating = true;
                            }
                        }
                        return;
                    }

                    if req_seq != ctrl.section_req_seq {
                        return;
                    }
                    ctrl.is_loading_section = false;
                    match result {
                        Ok(mut view) => {
                            ctrl.section_error = None;
                            ctrl.reconcile_fetched_section(&kind, &mut view);
                            ctrl.turbo_cache.save_typed_section(&kind.cache_key(), &view);
                            let arc_v = Arc::new(view);
                            ctrl.ram_sections.insert(
                                kind.cache_key(),
                                RamSectionEntry {
                                    view: arc_v.clone(),
                                    fetched_at: Some(Instant::now()),
                                },
                            );
                            ctrl.active_section = Some(arc_v);
                            ctrl.refresh_cache_label();
                            ctrl.maybe_warm_secondary_sections(&proxy);
                            if measure_working_set_bytes() > 135 * 1024 * 1024 {
                                let p_trim = proxy.clone();
                                thread::spawn(move || {
                                    thread::sleep(Duration::from_millis(900));
                                    let _ = p_trim.send_event(UserEvent::StartupTrimMemory);
                                });
                            }
                        }
                        Err(VkApiError::ChallengeRequired { redirect_uri }) => {
                            log_warn("VK_API", "VK requested interactive security challenge");
                            ctrl.open_auth_modal(
                                AuthModalMode::SecurityChallenge { url: redirect_uri },
                                elwt,
                                &proxy,
                            );
                        }
                        Err(VkApiError::Unauthorized(msg)) => {
                            log_warn("VK_API", format!("Session unauthorized: {msg}"));
                            ctrl.section_error = Some(format!(
                                "Сессия устарела ({msg}). Нажмите «Сменить аккаунт» слева внизу для входа."
                            ));
                        }
                        Err(e) => {
                            log_warn("VK_API", format!("Section load error: {e}"));
                            if ctrl.active_section.is_none() {
                                ctrl.section_error = Some(e.to_string());
                            } else {
                                ctrl.ui.show_toast("Показаны сохранённые треки из памяти");
                            }
                        }
                    }
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::SectionMoreLoaded {
                    req_seq,
                    kind,
                    sent_offset,
                    result,
                } => {
                    if req_seq != ctrl.load_more_seq || ctrl.active_kind != kind {
                        return;
                    }
                    ctrl.is_loading_more = false;
                    match result {
                        Ok((mut more_tracks, mut next_cursor)) => {
                            ctrl.reconcile_tracks_with_recent_likes(&mut more_tracks);
                            if let Some(ref cur_sec) = ctrl.active_section {
                                let offset_delta =
                                    i64::from(cur_sec.cursor.next_offset) - i64::from(sent_offset);
                                if offset_delta != 0 {
                                    next_cursor.next_offset =
                                        (i64::from(next_cursor.next_offset) + offset_delta)
                                            .max(0) as u32;
                                }
                                let mut cloned = (**cur_sec).clone();
                                let mut existing: HashSet<String> =
                                    cloned.tracks.iter().map(|t| t.audio_key()).collect();
                                let first_new_idx = cloned.tracks.len();
                                let mut appended = Vec::new();
                                for tr in more_tracks {
                                    if cloned.tracks.len() >= 900 {
                                        next_cursor.can_load_more = false;
                                        break;
                                    }
                                    if existing.insert(tr.audio_key()) {
                                        appended.push(tr.clone());
                                        cloned.tracks.push(tr);
                                    }
                                }
                                cloned.cursor = next_cursor;
                                let new_total = cloned.tracks.len();
                                let arc_v = Arc::new(cloned);
                                ctrl.ram_sections.insert(
                                    kind.cache_key(),
                                    RamSectionEntry {
                                        view: arc_v.clone(),
                                        fetched_at: Some(Instant::now()),
                                    },
                                );
                                ctrl.active_section = Some(arc_v);

                                if !appended.is_empty() {
                                    if !ctrl.is_vk_mix_queue && !ctrl.queue.is_empty() {
                                        ctrl.queue.extend(appended);
                                    }
                                    let win_dip_w = (main_window.inner_size().width as f64)
                                        / main_window.scale_factor();
                                    let two_cols =
                                        matches!(kind, SectionKind::General) && win_dip_w >= 1000.0;
                                    ctrl.ui.notify_tracks_appended(
                                        first_new_idx,
                                        new_total,
                                        two_cols,
                                    );
                                    interaction_boost_until =
                                        Instant::now() + Duration::from_millis(900);
                                    next_frame_at = Instant::now();
                                } else {
                                    ctrl.ui.latch_load_more_until_scroll();
                                }
                            }
                        }
                        Err(VkApiError::ChallengeRequired { redirect_uri }) => {
                            ctrl.ui.latch_load_more_until_scroll();
                            ctrl.open_auth_modal(
                                AuthModalMode::SecurityChallenge { url: redirect_uri },
                                elwt,
                                &proxy,
                            );
                        }
                        Err(e) => {
                            log_warn("VK_API", format!("Pagination fetch_section_more error: {e}"));
                            ctrl.ui.latch_load_more_until_scroll();
                        }
                    }
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::VkMixBatchLoaded {
                    start_immediately,
                    result,
                } => {
                    ctrl.fetching_vk_mix = false;
                    match result {
                        Ok(mut tracks) if !tracks.is_empty() => {
                            ctrl.reconcile_tracks_with_recent_likes(&mut tracks);
                            if start_immediately {
                                ctrl.is_vk_mix_queue = true;
                                ctrl.queue = tracks;
                                ctrl.play_queue_at(0, &proxy);
                                ctrl.ui.show_toast("Персональная волна VK Микс запущена");
                            } else {
                                ctrl.queue.extend(tracks);
                            }
                        }
                        Ok(_) => {
                            if start_immediately {
                                ctrl.ui.show_toast("VK Микс пока пуст — выберите любой трек");
                            }
                        }
                        Err(VkApiError::ChallengeRequired { redirect_uri }) => {
                            ctrl.open_auth_modal(
                                AuthModalMode::SecurityChallenge { url: redirect_uri },
                                elwt,
                                &proxy,
                            );
                        }
                        Err(e) => {
                            log_warn("VK_MIX", format!("VK Mix fetch failed: {e}"));
                            if start_immediately {
                                ctrl.ui.show_toast(format!("Ошибка VK Микс: {e}"));
                            }
                        }
                    }
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::LikeApiFinished {
                    orig_key,
                    track,
                    requested_like,
                    result,
                } => {
                    match result {
                        Ok(own_pair_opt) => {
                            if requested_like {
                                if let Some((uid, own_id)) = own_pair_opt {
                                    ctrl.app_state.record_liked_id_pair(
                                        orig_key.clone(),
                                        uid,
                                        own_id,
                                    );
                                    ctrl.liked_rev_map
                                        .insert(format!("{uid}_{own_id}"), orig_key.clone());
                                    ctrl.app_state.save(&ctrl.paths.state_file);
                                }
                            }

                            let mut follow_up: Option<(VkTrack, bool, Option<i64>)> = None;
                            let mut upgrade_now = false;
                            if let Some(sync) = ctrl.like_sync_map.get_mut(&orig_key) {
                                sync.confirmed_liked = requested_like;
                                if own_pair_opt.is_some() {
                                    sync.own_pair = own_pair_opt;
                                }
                                if sync.desired_liked != sync.confirmed_liked {
                                    sync.in_flight = true;
                                    follow_up = Some((
                                        sync.track.clone(),
                                        sync.desired_liked,
                                        sync.own_pair.map(|(_, id)| id),
                                    ));
                                } else {
                                    sync.in_flight = false;
                                    upgrade_now = requested_like && own_pair_opt.is_some();
                                }
                            } else if requested_like && own_pair_opt.is_some() {
                                upgrade_now = true;
                            }

                            if upgrade_now {
                                ctrl.apply_like_mutation(
                                    &orig_key,
                                    &track,
                                    true,
                                    own_pair_opt,
                                    false,
                                );
                            }
                            if let Some((f_track, f_like, f_own_id)) = follow_up {
                                ctrl.spawn_like_rpc(orig_key, f_track, f_like, f_own_id, &proxy);
                            }
                        }
                        Err(err) => {
                            let mut rollback: Option<(VkTrack, bool, Option<(i64, i64)>)> = None;
                            if let Some(sync) = ctrl.like_sync_map.get_mut(&orig_key) {
                                sync.in_flight = false;
                                if sync.desired_liked == requested_like {
                                    sync.desired_liked = sync.confirmed_liked;
                                    rollback = Some((
                                        sync.track.clone(),
                                        sync.confirmed_liked,
                                        sync.own_pair,
                                    ));
                                }
                            }
                            if let Some((rb_tr, rb_liked, rb_pair)) = rollback {
                                ctrl.apply_like_mutation(
                                    &orig_key, &rb_tr, rb_liked, rb_pair, false,
                                );
                            }
                            match err {
                                VkApiError::ChallengeRequired { redirect_uri } => {
                                    ctrl.open_auth_modal(
                                        AuthModalMode::SecurityChallenge { url: redirect_uri },
                                        elwt,
                                        &proxy,
                                    );
                                }
                                other => {
                                    log_warn("VK_LIKE", format!("set_track_liked error: {other}"));
                                    ctrl.ui.show_toast(format!(
                                        "Не удалось синхронизировать Мою музыку: {other}"
                                    ));
                                }
                            }
                        }
                    }
                    if ctrl.window_visible {
                        main_keep_animating = true;
                        main_window.request_redraw();
                    }
                    if ctrl.tray_menu.is_open() {
                        tray_keep_animating = true;
                        tray_popup_window.request_redraw();
                    }
                }

                UserEvent::CoverBitmapReady {
                    bmp_key,
                    raw_url,
                    w,
                    h,
                    bgra,
                    palette,
                } => {
                    if ctrl.window_visible || ctrl.is_self_test {
                        ctrl.ui.upload_cover(bmp_key.clone(), w, h, &bgra);
                        main_keep_animating = true;
                    }
                    if ctrl.tray_menu.is_open() {
                        ctrl.tray_menu.upload_cover(bmp_key, w, h, &bgra);
                        tray_keep_animating = true;
                        tray_popup_window.request_redraw();
                    }
                    if let Some(pal) = palette {
                        if ctrl
                            .current_track
                            .as_ref()
                            .map_or(false, |t| t.cover_url == raw_url)
                        {
                            ctrl.ui.set_target_palette(pal);
                            main_keep_animating = true;
                        }
                    }
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::AudioStateChanged => {
                    ctrl.sync_smtc();
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                    if ctrl.tray_menu.is_open() {
                        tray_keep_animating = true;
                        tray_popup_window.request_redraw();
                    }
                }

                UserEvent::AudioTrackEnded { seq } => {
                    if seq == ctrl.audio.current_seq() && !ctrl.is_self_test {
                        ctrl.advance_track(true, true, &proxy);
                        main_keep_animating = true;
                    }
                }

                UserEvent::AudioTrackFailed { seq, reason } => {
                    if seq == ctrl.audio.current_seq() {
                        ctrl.ui.show_toast(format!("Пропуск трека: {reason}"));
                        if !ctrl.is_self_test && ctrl.queue.len() > 1 {
                            ctrl.advance_track(true, false, &proxy);
                        }
                    }
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::SmtcControl(cmd) => {
                    match cmd.as_str() {
                        "play" => ctrl.start_or_toggle_playback(Some(true), &proxy),
                        "pause" => ctrl.start_or_toggle_playback(Some(false), &proxy),
                        "next" => ctrl.advance_track(true, false, &proxy),
                        "prev" => ctrl.advance_track(false, false, &proxy),
                        "ffwd" => ctrl.audio.seek_relative(15.0),
                        "rewind" => ctrl.audio.seek_relative(-15.0),
                        _ => {}
                    }
                    ctrl.sync_smtc();
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::SmtcSeek(secs) => {
                    ctrl.audio.seek_seconds(secs);
                    ctrl.sync_smtc();
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::SmtcThumbnailReady { seq, stream_ref } => {
                    if let Some(ref smtc) = ctrl.smtc {
                        smtc.apply_thumbnail(seq, stream_ref);
                    }
                }

                UserEvent::AuthModalPageLoaded(url) => {
                    let mut should_close = false;
                    if let Some(ref modal) = ctrl.auth_modal {
                        let cookies = modal.extract_vk_cookies();
                        match modal.mode {
                            AuthModalMode::SilentCookieMigration => {
                                mark_migration_completed(&ctrl.paths.migration_marker_file);
                                if EphemeralAuthModal::has_authenticated_cookies(&cookies) {
                                    let _ = ctrl.vk_api.update_cookies_and_persist(cookies);
                                    log_info(
                                        "AUTH_MODAL",
                                        "Legacy cookies migrated to DPAPI vault seamlessly!",
                                    );
                                }
                                should_close = true;
                            }
                            AuthModalMode::InteractiveLogin => {
                                if EphemeralAuthModal::has_authenticated_cookies(&cookies)
                                    && (url.contains("/audios")
                                        || url.contains("vk.ru/feed")
                                        || url.contains("vk.ru/al_feed"))
                                {
                                    let _ = ctrl.vk_api.update_cookies_and_persist(cookies);
                                    should_close = true;
                                }
                            }
                            AuthModalMode::SecurityChallenge { .. } => {
                                if !url.contains("captcha")
                                    && !url.contains("not_robot")
                                    && url.contains("vk.")
                                {
                                    if EphemeralAuthModal::has_authenticated_cookies(&cookies) {
                                        let _ = ctrl.vk_api.update_cookies_and_persist(cookies);
                                    }
                                    should_close = true;
                                }
                            }
                        }
                    }
                    if should_close {
                        ctrl.close_auth_modal(&proxy);
                        ctrl.request_section_load(ctrl.active_kind.clone(), false, true, &proxy);
                        main_keep_animating = true;
                        main_window.request_redraw();
                    }
                }

                UserEvent::PollAuthModal => {
                    let mut done = false;
                    let mut keep_polling = false;
                    if let Some(ref modal) = ctrl.auth_modal {
                        let cookies = modal.extract_vk_cookies();
                        match modal.mode {
                            AuthModalMode::SilentCookieMigration => {
                                mark_migration_completed(&ctrl.paths.migration_marker_file);
                                if EphemeralAuthModal::has_authenticated_cookies(&cookies) {
                                    let _ = ctrl.vk_api.update_cookies_and_persist(cookies);
                                    done = true;
                                } else if modal.created_at.elapsed() > Duration::from_millis(1200) {
                                    done = true;
                                } else {
                                    keep_polling = true;
                                }
                            }
                            AuthModalMode::InteractiveLogin => {
                                if EphemeralAuthModal::has_authenticated_cookies(&cookies) {
                                    let _ = ctrl.vk_api.update_cookies_and_persist(cookies);
                                    done = true;
                                } else {
                                    keep_polling = true;
                                }
                            }
                            AuthModalMode::SecurityChallenge { .. } => {
                                keep_polling = true;
                            }
                        }
                    }
                    if done {
                        ctrl.close_auth_modal(&proxy);
                        ctrl.request_section_load(ctrl.active_kind.clone(), false, true, &proxy);
                        main_keep_animating = true;
                        main_window.request_redraw();
                    } else if keep_polling {
                        let p = proxy.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(600));
                            let _ = p.send_event(UserEvent::PollAuthModal);
                        });
                    }
                }

                UserEvent::ReapAuthWebViewChildren => {
                    reap_child_webview2_processes_and_trim();
                }

                UserEvent::NetworkStatusChanged(online) => {
                    let was_offline = !ctrl.is_online;
                    ctrl.is_online = online;
                    if online && was_offline {
                        ctrl.reconnected_flash = true;
                        ctrl.request_section_load(ctrl.active_kind.clone(), false, true, &proxy);
                        let p = proxy.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(2400));
                            let _ = p.send_event(UserEvent::ClearReconnectedFlash);
                        });
                    }
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::ClearReconnectedFlash => {
                    ctrl.reconnected_flash = false;
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::SleepTimerTick => {
                    if let Some(dl) = ctrl.sleep_deadline {
                        if Instant::now() >= dl {
                            ctrl.sleep_deadline = None;
                            ctrl.sleep_preset_mins = 0;
                            ctrl.audio.set_playing(false);
                            ctrl.sync_smtc();
                            ctrl.ui.show_toast("Таймер сна остановил воспроизведение");
                            main_keep_animating = true;
                            if ctrl.window_visible {
                                main_window.request_redraw();
                            }
                        }
                    }
                    ctrl.sync_smtc_timeline_only();
                }

                UserEvent::UpdateState(st) => {
                    ctrl.ui.update_banner_dismissed = false;
                    ctrl.update_state = Some(st);
                    main_keep_animating = true;
                    if ctrl.window_visible {
                        main_window.request_redraw();
                    }
                }

                UserEvent::UpdateLatestInfo(info) => {
                    ctrl.latest_update_info = info;
                }

                UserEvent::LaunchDownloadedUpdate {
                    exe_path,
                    latest_version,
                } => {
                    let is_portable = !ctrl.paths.is_installed_build;
                    let pass_dir = Some(ctrl.paths.app_root_dir.as_path());
                    let _ = _tray_icon_handle.take();
                    ctrl.tray_menu.close(&tray_popup_window);
                    main_window.set_visible(false);
                    close_mutex_atomically(&mutex_holder);

                    match spawn_auto_update(&exe_path, pass_dir, is_portable) {
                        Ok(()) => std::process::exit(0),
                        Err(e) => {
                            if let Some(h) = acquire_single_instance_mutex(false, wm_show_existing)
                            {
                                mutex_holder.store(h as isize, Ordering::SeqCst);
                            }
                            main_window.set_visible(true);
                            ctrl.update_state = Some(UpdateStatePayload {
                                status: "error".into(),
                                current_version: Some(APP_VERSION.into()),
                                latest_version: Some(latest_version),
                                title: None,
                                notes: None,
                                percent: None,
                                message: Some(e),
                            });
                            main_keep_animating = true;
                            main_window.request_redraw();
                        }
                    }
                }

                UserEvent::RunSelfTestStep(step) => {
                    main_keep_animating = true;
                    run_pure_rust_self_test_step(
                        step,
                        &mut ctrl,
                        &factories,
                        &main_window,
                        &tray_popup_window,
                        &cover_req_tx,
                        proxy.clone(),
                    );
                }

                UserEvent::SelfTestCompleted(result) => {
                    ctrl.audio.stop();
                    if let Some(ref wav) = ctrl.selftest_wav_path {
                        let _ = fs::remove_file(wav);
                    }
                    if let Some(ref d) = custom_test_dir {
                        let _ = fs::remove_dir_all(d);
                    }
                    close_mutex_atomically(&mutex_holder);
                    let rep_path = env::temp_dir().join("vkm-selftest-report.txt");
                    match result {
                        Ok(()) => {
                            let ws_mb = (measure_working_set_bytes() as f64) / (1024.0 * 1024.0);
                            let msg = format!(
                                "ALL PURE-RUST v{APP_VERSION} E2E SELF-TESTS PASSED! (handsfree_vsync_frames={}, sec_trans_t={:.2}, tray_ram={ws_mb:.2} MB, webview2_children=0)",
                                ctrl.selftest_handsfree_frames,
                                ctrl.ui.sec_trans_t
                            );
                            let _ = fs::write(&rep_path, &msg);
                            println!("{msg}");
                            std::process::exit(0);
                        }
                        Err(e) => {
                            let msg = format!("PURE-RUST E2E SELF-TEST FAILED: {e}");
                            let _ = fs::write(&rep_path, &msg);
                            eprintln!("{msg}");
                            std::process::exit(1);
                        }
                    }
                }
            },

            Event::LoopDestroyed => {
                close_mutex_atomically(&mutex_holder);
            }

            _ => {}
        }
    });
}

fn dispatch_ui_action(
    action: UiAction,
    ctrl: &mut AppController,
    main_window: &Window,
    tray_window: &Window,
    elwt: &EventLoopWindowTarget<UserEvent>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    match action {
        UiAction::Navigate(kind) => {
            ctrl.request_section_load(kind, true, false, proxy);
        }
        UiAction::NavBack => {
            if let Some(prev) = ctrl.nav_back_stack.pop() {
                ctrl.nav_fwd_stack.push(ctrl.active_kind.clone());
                ctrl.request_section_load(prev, false, false, proxy);
            }
        }
        UiAction::NavForward => {
            if let Some(fwd) = ctrl.nav_fwd_stack.pop() {
                ctrl.nav_back_stack.push(ctrl.active_kind.clone());
                ctrl.request_section_load(fwd, false, false, proxy);
            }
        }
        UiAction::ReloadSection => {
            ctrl.request_section_load(ctrl.active_kind.clone(), false, true, proxy);
        }
        UiAction::StartVkMix => {
            if !ctrl.vk_api.has_session() {
                ctrl.open_auth_modal(AuthModalMode::InteractiveLogin, elwt, proxy);
            } else {
                ctrl.spawn_vk_mix_fetch(true, proxy);
            }
        }
        UiAction::PlaySectionTrack(idx) => {
            if let Some(ref sec) = ctrl.active_section {
                if idx < sec.tracks.len() {
                    ctrl.is_vk_mix_queue = false;
                    ctrl.queue = sec.tracks.clone();
                    ctrl.play_queue_at(idx, proxy);
                }
            }
        }
        UiAction::ToggleTrackLike(idx) => {
            if let Some(tr) = ctrl
                .active_section
                .as_ref()
                .and_then(|s| s.tracks.get(idx))
                .cloned()
            {
                ctrl.trigger_toggle_like(tr, proxy);
            }
        }
        UiAction::OpenPlaylist(pl) => {
            ctrl.request_section_load(
                SectionKind::Playlist {
                    owner_id: pl.owner_id,
                    playlist_id: pl.id,
                    access_key: pl.access_key,
                    title: pl.title,
                },
                true,
                false,
                proxy,
            );
        }
        UiAction::TogglePlay => {
            ctrl.start_or_toggle_playback(None, proxy);
        }
        UiAction::PrevTrack => {
            ctrl.advance_track(false, false, proxy);
        }
        UiAction::NextTrack => {
            ctrl.advance_track(true, false, proxy);
        }
        UiAction::SeekSeconds(s) => {
            ctrl.audio.seek_seconds(s);
            ctrl.sync_smtc();
        }
        UiAction::SeekRelative(d) => {
            ctrl.audio.seek_relative(d);
            ctrl.sync_smtc();
        }
        UiAction::ToggleCurrentLike => {
            if let Some(tr) = ctrl.current_track.clone() {
                ctrl.trigger_toggle_like(tr, proxy);
            }
        }
        UiAction::ToggleShuffle => {
            ctrl.app_state.shuffle = !ctrl.app_state.shuffle;
            ctrl.app_state.save(&ctrl.paths.state_file);
            ctrl.ui.show_toast(if ctrl.app_state.shuffle {
                "Перемешивание включено"
            } else {
                "Перемешивание выключено"
            });
        }
        UiAction::ToggleRepeat => {
            ctrl.app_state.repeat = !ctrl.app_state.repeat;
            ctrl.app_state.save(&ctrl.paths.state_file);
            ctrl.ui.show_toast(if ctrl.app_state.repeat {
                "Повтор трека включён"
            } else {
                "Повтор трека выключен"
            });
        }
        UiAction::CycleSpeed => {
            const RATES: [f64; 5] = [1.0, 1.25, 1.5, 2.0, 0.75];
            let pos = RATES
                .iter()
                .position(|r| (*r - ctrl.app_state.playback_rate).abs() < 0.02)
                .unwrap_or(0);
            let next_r = RATES[(pos + 1) % RATES.len()];
            ctrl.app_state.playback_rate = next_r;
            ctrl.audio.set_playback_rate(next_r);
            ctrl.sync_smtc();
            ctrl.app_state.save(&ctrl.paths.state_file);
        }
        UiAction::CycleSleepTimer => {
            const MINS: [u32; 5] = [0, 15, 30, 45, 60];
            let pos = MINS
                .iter()
                .position(|&m| m == ctrl.sleep_preset_mins)
                .unwrap_or(0);
            let next_m = MINS[(pos + 1) % MINS.len()];
            ctrl.sleep_preset_mins = next_m;
            if next_m == 0 {
                ctrl.sleep_deadline = None;
                ctrl.ui.show_toast("Таймер сна отключён");
            } else {
                ctrl.sleep_deadline =
                    Some(Instant::now() + Duration::from_secs(u64::from(next_m) * 60));
                ctrl.ui.show_toast(format!("Таймер сна: через {next_m} мин."));
            }
        }
        UiAction::ToggleMute => {
            ctrl.app_state.muted = !ctrl.app_state.muted;
            ctrl.audio.set_volume(ctrl.app_state.volume, ctrl.app_state.muted);
            ctrl.app_state.save(&ctrl.paths.state_file);
        }
        UiAction::SetVolume(v) => {
            ctrl.app_state.volume = v.clamp(0.0, 1.0);
            ctrl.app_state.muted = false;
            ctrl.audio.set_volume(ctrl.app_state.volume, false);
            ctrl.app_state.save(&ctrl.paths.state_file);
        }
        UiAction::SetFx(fx) => {
            ctrl.app_state.fx = fx;
            ctrl.app_state.save(&ctrl.paths.state_file);
        }
        UiAction::ClearCache => {
            ctrl.ram_sections.clear();
            let stats = ctrl.audio.clear_caches_safely(&ctrl.turbo_cache);
            ctrl.cache_size_label = stats.formatted;
            ctrl.ui
                .show_toast("Кэш треков и обложек очищен (аккаунт сохранён)");
        }
        UiAction::OpenLogFile => {
            if let Some(p) = global_log_path() {
                let _ = reveal_log_file_in_os(p);
                ctrl.ui.show_toast("Открыт лог vkm-player.log");
            }
        }
        UiAction::CheckUpdates => {
            ctrl.ui.show_toast("Проверяем обновления на GitHub...");
            let p = proxy.clone();
            thread::spawn(move || match check_github_latest_release(APP_VERSION) {
                Ok(Some(info)) => {
                    let _ = p.send_event(UserEvent::UpdateState(UpdateStatePayload {
                        status: "available".into(),
                        current_version: Some(info.current_version.clone()),
                        latest_version: Some(info.latest_version.clone()),
                        title: Some(info.title.clone()),
                        notes: Some(info.notes.clone()),
                        percent: None,
                        message: None,
                    }));
                    let _ = p.send_event(UserEvent::UpdateLatestInfo(Some(info)));
                }
                Ok(None) => {
                    let _ = p.send_event(UserEvent::UpdateState(UpdateStatePayload {
                        status: "up-to-date".into(),
                        current_version: Some(APP_VERSION.into()),
                        latest_version: Some(APP_VERSION.into()),
                        title: None,
                        notes: None,
                        percent: None,
                        message: None,
                    }));
                }
                Err(e) => {
                    log_warn("UPDATER", e);
                }
            });
        }
        UiAction::InstallUpdate => {
            let Some(info) = ctrl.latest_update_info.clone() else {
                return;
            };
            let data_dir = ctrl.paths.portable_data_dir.clone();
            let p = proxy.clone();
            thread::spawn(move || {
                let p_prog = p.clone();
                let lv = info.latest_version.clone();
                match download_and_verify_installer(&info, &data_dir, move |pct| {
                    let _ = p_prog.send_event(UserEvent::UpdateState(UpdateStatePayload {
                        status: "downloading".into(),
                        current_version: Some(APP_VERSION.into()),
                        latest_version: Some(lv.clone()),
                        title: None,
                        notes: None,
                        percent: Some(pct),
                        message: None,
                    }));
                }) {
                    Ok(exe_path) => {
                        let _ = p.send_event(UserEvent::LaunchDownloadedUpdate {
                            exe_path,
                            latest_version: info.latest_version,
                        });
                    }
                    Err(e) => {
                        let _ = p.send_event(UserEvent::UpdateState(UpdateStatePayload {
                            status: "error".into(),
                            current_version: Some(APP_VERSION.into()),
                            latest_version: Some(info.latest_version),
                            title: None,
                            notes: None,
                            percent: None,
                            message: Some(e),
                        }));
                    }
                }
            });
        }
        UiAction::CreateDesktopShortcut => {
            if let Ok(exe) = env::current_exe() {
                let desktop = env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("Desktop")
                    .join("VK Музыка.lnk");
                let work = exe.parent().unwrap_or(&ctrl.paths.app_root_dir);
                if create_windows_shortcut(&desktop, &exe, work, "VK Музыка") {
                    ctrl.ui.show_toast("Ярлык создан на Рабочем столе!");
                }
            }
        }
        UiAction::LoginOrSwitchAccount => {
            if ctrl.vk_api.has_session() {
                ctrl.audio.stop();
                ctrl.vk_api.clear_session();
                ctrl.ram_sections.clear();
                ctrl.active_section = None;
                ctrl.app_state.liked_id_map.clear();
                ctrl.liked_rev_map.clear();
                ctrl.like_sync_map.clear();
                ctrl.recent_like_mutations.clear();
                ctrl.ui.playing_alt_audio_key = None;
                ctrl.app_state.save(&ctrl.paths.state_file);
            }
            ctrl.open_auth_modal(AuthModalMode::InteractiveLogin, elwt, proxy);
        }
        UiAction::DragWindow => {
            ctrl.restore_for_titlebar_drag_if_maximized(main_window);
            let _ = main_window.drag_window();
        }
        UiAction::ResizeWindow(dir) => {
            let _ = main_window.drag_resize_window(dir);
        }
        UiAction::MinimizeWindow => {
            main_window.set_minimized(true);
        }
        UiAction::ToggleMaximize => {
            ctrl.toggle_maximize_work_area(main_window);
        }
        UiAction::ToggleFullscreen => {
            ctrl.toggle_fullscreen_monitor(main_window);
        }
        UiAction::HideToTray => {
            ctrl.enter_tray_mode(main_window, tray_window);
        }
        UiAction::ToggleMiniMode => {
            ctrl.toggle_mini_mode(main_window);
        }
    }
    if ctrl.window_visible {
        main_window.request_redraw();
    }
}

fn dispatch_tray_action(
    action: TrayAction,
    ctrl: &mut AppController,
    main_window: &Window,
    tray_window: &Window,
    mutex_holder: &AtomicIsize,
    proxy: &EventLoopProxy<UserEvent>,
) {
    match action {
        TrayAction::Prev => ctrl.advance_track(false, false, proxy),
        TrayAction::TogglePlay => {
            ctrl.start_or_toggle_playback(None, proxy);
        }
        TrayAction::Next => ctrl.advance_track(true, false, proxy),
        TrayAction::ToggleLike => {
            if let Some(tr) = ctrl.current_track.clone() {
                ctrl.trigger_toggle_like(tr, proxy);
            }
        }
        TrayAction::SetVolume(v) => {
            ctrl.app_state.volume = v.clamp(0.0, 1.0);
            ctrl.app_state.muted = false;
            ctrl.audio.set_volume(ctrl.app_state.volume, false);
            ctrl.app_state.save(&ctrl.paths.state_file);
        }
        TrayAction::ToggleWindow => {
            ctrl.tray_menu.close(tray_window);
            if ctrl.window_visible && !main_window.is_minimized() {
                ctrl.enter_tray_mode(main_window, tray_window);
            } else {
                ctrl.restore_from_tray_mode(main_window);
            }
        }
        TrayAction::ToggleMini => {
            ctrl.tray_menu.close(tray_window);
            if !ctrl.window_visible {
                ctrl.restore_from_tray_mode(main_window);
            }
            ctrl.toggle_mini_mode(main_window);
        }
        TrayAction::ToggleFx => {
            let next_on = !(ctrl.app_state.fx.waves || ctrl.app_state.fx.aura);
            ctrl.app_state.fx.waves = next_on;
            ctrl.app_state.fx.aura = next_on;
            ctrl.app_state.save(&ctrl.paths.state_file);
        }
        TrayAction::Quit => {
            ctrl.tray_menu.close(tray_window);
            ctrl.app_state.save(&ctrl.paths.state_file);
            ctrl.audio.stop();
            close_mutex_atomically(mutex_holder);
            std::process::exit(0);
        }
    }
    if ctrl.window_visible {
        main_window.request_redraw();
    }
    if ctrl.tray_menu.is_open() {
        tray_window.request_redraw();
    }
}

/// Полный нативный E2E самотест `v2.1.1-beta`:
/// Проверяет непрерывность VSync-анимаций БЕЗ движения мыши (`CursorLeft`), стеклянные iOS-переходы разделов,
/// хранение разделов в `ram_sections` за `0 мс`, scroll-reveal треков, WinRT Audio + Seek, трей и лимит ОЗУ!
fn run_pure_rust_self_test_step(
    step: u8,
    ctrl: &mut AppController,
    factories: &D2dSharedFactories,
    main_window: &Window,
    tray_window: &Window,
    cover_req_tx: &mpsc::Sender<(String, u32)>,
    proxy: EventLoopProxy<UserEvent>,
) {
    match step {
        1 => {
            let wv_cnt = count_own_webview2_children();
            if wv_cnt != 0 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Expected 0 child msedgewebview2.exe processes, found {wv_cnt}"
                ))));
                return;
            }

            let general_view = Arc::new(VkSectionView {
                section_key: "v4:general".into(),
                title: "Главная".into(),
                has_vk_mix_hero: true,
                playlists: vec![VkPlaylist {
                    id: 10,
                    owner_id: -100,
                    access_key: String::new(),
                    title: "Фонк и Драйв".into(),
                    subtitle: "25 треков".into(),
                    cover_url: String::new(),
                    count: 25,
                }],
                tracks: (1..=30)
                    .map(|i| VkTrack {
                        id: i,
                        owner_id: 100,
                        access_key: String::new(),
                        title: format!("フクロウ Track #{i}"),
                        artist: "LONOWN & riserayss".into(),
                        duration: 156,
                        cover_url: String::new(),
                        stream_url: String::new(),
                        is_hls: false,
                        is_liked: i % 2 == 0,
                        is_explicit: false,
                        is_live_radio: false,
                    })
                    .collect(),
                cursor: SectionPageCursor {
                    section_id: "gen_test".into(),
                    next_from: Some("page2".into()),
                    next_offset: 30,
                    total_count: Some(100),
                    can_load_more: true,
                    mix_fallback_pages: 0,
                },
            });

            let my_music_view = Arc::new(VkSectionView {
                section_key: "v4:my_music".into(),
                title: "Моя музыка".into(),
                has_vk_mix_hero: false,
                playlists: Vec::new(),
                tracks: vec![VkTrack {
                    id: 99,
                    owner_id: 100,
                    access_key: String::new(),
                    title: "Emerald Glass".into(),
                    artist: "VK iOS Style".into(),
                    duration: 192,
                    cover_url: String::new(),
                    stream_url: String::new(),
                    is_hls: false,
                    is_liked: true,
                    is_explicit: true,
                    is_live_radio: false,
                }],
                cursor: SectionPageCursor::default(),
            });

            // Регрессионная проверка бесшовности анимации при переходе фазы через TAU:
            for layer in 0..3 {
                let y0 = d2d_kit::eval_wave_offset_y(layer, 0.42, 1280.0, 0.0, 0.9);
                let y_tau =
                    d2d_kit::eval_wave_offset_y(layer, 0.42, 1280.0, std::f32::consts::TAU, 0.9);
                if (y0 - y_tau).abs() > 1e-4 {
                    let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                        "Wave TAU loop discontinuity on layer={layer}: {y0} vs {y_tau}"
                    ))));
                    return;
                }
            }

            // Регрессионная проверка отсутствия двойных букв и пробелов в поиске (`WM_KEYDOWN` + `WM_CHAR`):
            ctrl.ui.search_query.clear();
            ctrl.ui.search_focused = true;
            let _ = ctrl.ui.on_key_event(
                main_window,
                tao::keyboard::KeyCode::KeyA,
                &tao::keyboard::Key::Character("а"),
                Some("а"),
                true,
                false,
            );
            ctrl.ui.on_ime_text("а");
            let _ = ctrl.ui.on_key_event(
                main_window,
                tao::keyboard::KeyCode::Space,
                &tao::keyboard::Key::Space,
                Some(" "),
                true,
                false,
            );
            ctrl.ui.on_ime_text(" ");
            ctrl.ui.on_ime_text("б\r\n");
            if ctrl.ui.search_query != "а б" {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Search input duplication bug: expected 'а б', got '{}'",
                    ctrl.ui.search_query
                ))));
                return;
            }
            ctrl.ui.search_query.clear();

            // Проверка каскадной подгрузки и развёртывания на весь экран без рамок:
            ctrl.ui.notify_tracks_appended(30, 42, true);
            let orig_sz = main_window.inner_size();
            ctrl.toggle_maximize_work_area(main_window);
            let max_sz = main_window.inner_size();
            ctrl.toggle_maximize_work_area(main_window);
            let rest_sz = main_window.inner_size();
            if max_sz.width <= orig_sz.width || rest_sz.width != orig_sz.width {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Borderless maximize/restore failed: orig={:?}, max={:?}, restored={:?}",
                    orig_sz, max_sz, rest_sz
                ))));
                return;
            }

            ctrl.ram_sections.insert(
                "v4:general".into(),
                RamSectionEntry {
                    view: general_view.clone(),
                    fetched_at: Some(Instant::now()),
                },
            );
            ctrl.ram_sections.insert(
                "v4:my_music".into(),
                RamSectionEntry {
                    view: my_music_view,
                    fetched_at: Some(Instant::now()),
                },
            );

            ctrl.active_section = Some(general_view.clone());
            ctrl.current_track = Some(general_view.tracks[0].clone());
            ctrl.queue.clear();
            ctrl.app_state.shuffle = false;

            // Регрессионная проверка мгновенного программного добавления трека наверх «Моей музыки» без перезагрузки списка:
            let unliked_tr1 = general_view.tracks[0].clone();
            ctrl.trigger_toggle_like(unliked_tr1, &proxy);
            let my_after_like = ctrl
                .ram_sections
                .get("v4:my_music")
                .map(|e| e.view.clone())
                .ok_or_else(|| "MyMusic missing after like".to_string());
            match my_after_like {
                Ok(v) => {
                    if v.tracks.len() != 2
                        || v.tracks[0].id != 1
                        || !v.tracks[0].is_liked
                        || v.cursor.next_offset != 1
                    {
                        let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                            "Instant MyMusic prepend failed: len={}, top_id={:?}, offset={}",
                            v.tracks.len(),
                            v.tracks.first().map(|t| t.id),
                            v.cursor.next_offset
                        ))));
                        return;
                    }
                    // Снятие лайка обязано мгновенно убрать трек сверху «Моей музыки»:
                    ctrl.trigger_toggle_like(v.tracks[0].clone(), &proxy);
                }
                Err(e) => {
                    let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(e)));
                    return;
                }
            }
            if ctrl
                .ram_sections
                .get("v4:my_music")
                .map_or(true, |e| e.view.tracks.len() != 1 || e.view.tracks[0].id != 99)
            {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(
                    "Instant MyMusic unlike removal failed".into(),
                )));
                return;
            }

            // Проверка кривой плавного раскрытия окна (`ease_out_quint` + `lerp_rect`):
            let r_from = RECT {
                left: 200,
                top: 120,
                right: 1000,
                bottom: 720,
            };
            let r_to = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            };
            let r_mid = lerp_rect(r_from, r_to, ease_out_quint(0.5));
            let r_end = lerp_rect(r_from, r_to, ease_out_quint(1.0));
            if r_mid.right <= r_from.right
                || r_mid.right >= r_to.right
                || r_end.right != r_to.right
                || r_end.bottom != r_to.bottom
            {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(
                    "Smooth WindowRectAnim interpolation check failed".into(),
                )));
                return;
            }

            // Регрессионная проверка первого запуска: старт с сохранённого трека + «Следующий трек» обязан переключить на Track #2!
            ctrl.start_or_toggle_playback(Some(true), &proxy);
            ctrl.advance_track(true, false, &proxy);
            if ctrl.current_track.as_ref().map(|t| t.id) != Some(2) || ctrl.queue.len() != 30 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Cold-start NextTrack bug: expected Track #2 in 30-track queue, got id={:?}, len={}",
                    ctrl.current_track.as_ref().map(|t| t.id),
                    ctrl.queue.len()
                ))));
                return;
            }

            ctrl.ui.settings_open = true;
            ctrl.ui.search_focused = true;
            ctrl.ui.on_ime_text("Привет ВК Музыка");
            ctrl.ui.search_focused = false;

            // Имитируем увод курсора мыши за пределы окна!
            ctrl.ui.on_cursor_left(main_window);

            // Запускаем локальный PCM WAV в реальном WinRT MediaPlayer, чтобы is_playing == true!
            let wav_path = ctrl.turbo_cache.audio_dir().join("selftest_tone.wav");
            let sr: u32 = 8000;
            let samples: u32 = 20000; // 2.5s
            let data_len = samples * 2;
            let mut wav = Vec::with_capacity((44 + data_len) as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_len).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&sr.to_le_bytes());
            wav.extend_from_slice(&(sr * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_len.to_le_bytes());
            for _ in 0..samples {
                wav.extend_from_slice(&0i16.to_le_bytes());
            }
            fs::write(&wav_path, &wav).unwrap();
            ctrl.selftest_wav_path = Some(wav_path.clone());

            ctrl.audio.set_volume(0.0, true);
            ctrl.audio.play_local_file(wav_path, "audio/wav");
            ctrl.sync_smtc();

            ctrl.selftest_handsfree_frames = 0;
            ctrl.selftest_phase_start = ctrl.ui.wave_phase;
            main_window.request_redraw();

            // Ждём 360 мс БЕЗ каких-либо событий мыши — MainEventsCleared обязан сам крутить VSync-кадры!
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(360));
                let _ = proxy.send_event(UserEvent::RunSelfTestStep(2));
            });
        }

        2 => {
            if !ctrl.audio.is_playing() {
                let log_dump = global_log_path()
                    .and_then(|p| fs::read_to_string(p).ok())
                    .unwrap_or_default();
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "WinRT AudioEngine did not enter Playing state (buffering={}, pos={:.3}, dur={:.3})\nLOG:\n{}",
                    ctrl.audio.is_buffering(),
                    ctrl.audio.current_pos_secs(),
                    ctrl.audio.duration_secs(),
                    log_dump
                ))));
                return;
            }
            // Проверка №1: VSync-цикл крутится сам при убранной с окна мышке!
            if ctrl.selftest_handsfree_frames < 4
                || (ctrl.ui.wave_phase - ctrl.selftest_phase_start).abs() < 0.05
            {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Hands-free VSync loop stalled without mouse movement! frames={}, phase_delta={:.4}",
                    ctrl.selftest_handsfree_frames,
                    (ctrl.ui.wave_phase - ctrl.selftest_phase_start).abs()
                ))));
                return;
            }

            // Проверка №2: Мгновенный переход в «Мою музыку» из `ram_sections` со стеклянным переходом (sec_trans_t == 0.0)
            ctrl.request_section_load(SectionKind::MyMusic, true, false, &proxy);
            if ctrl.active_section.as_ref().map(|s| s.title.as_str()) != Some("Моя музыка")
                || ctrl.is_loading_section
                || ctrl.ui.sec_trans_t > 0.01
            {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(
                    "In-memory section switch or glass transition failed".into(),
                )));
                return;
            }

            // Проверка №3: Инерционный скролл и перемотка аудио
            let _ = ctrl.ui.on_mouse_wheel(main_window, -3.0, false, 0.0);
            ctrl.audio.seek_seconds(0.75);

            ctrl.toggle_mini_mode(main_window);
            ctrl.tray_menu.open_flag.store(true, Ordering::SeqCst);
            let snap = TraySnapshot {
                title: "Emerald Glass",
                artist: "VK iOS Style",
                cover_key: "",
                is_playing: true,
                is_buffering: false,
                is_liked: true,
                volume: 0.8,
                muted: false,
                window_visible: false,
                is_mini_mode: true,
                fx_enabled: true,
                vibrancy: 72,
                palette: DEFAULT_PALETTE,
            };
            let _ = ctrl.tray_menu.render(factories, tray_window, &snap, cover_req_tx);
            ctrl.tray_menu.close(tray_window);
            ctrl.toggle_mini_mode(main_window);

            thread::spawn(move || {
                thread::sleep(Duration::from_millis(320));
                let _ = proxy.send_event(UserEvent::RunSelfTestStep(3));
            });
        }

        3 => {
            if ctrl.ui.sec_trans_t < 0.70 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Glass section transition did not advance: sec_trans_t={:.3}",
                    ctrl.ui.sec_trans_t
                ))));
                return;
            }

            let pos = ctrl.audio.current_pos_secs();
            if pos < 0.60 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "AudioEngine seek failed: expected >= 0.60s, got {pos:.2}s"
                ))));
                return;
            }

            let cleared = ctrl.audio.clear_caches_safely(&ctrl.turbo_cache);
            if cleared.bytes != 0 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Safe cache clear while playing left {} bytes",
                    cleared.bytes
                ))));
                return;
            }

            // Регрессионная проверка закрытия на крестик без ложного повторного открытия (включая цикл повторного показа!):
            ctrl.enter_tray_mode(main_window, tray_window);
            if ctrl.window_visible
                || is_hwnd_visible_and_restored(main_window.hwnd() as isize)
                || ctrl.ui.has_gpu_canvas()
            {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(
                    "First enter_tray_mode failed to hide HWND or release GPU swapchain".into(),
                )));
                return;
            }
            // Имитируем внешнее пробуждение `ShowWindow` (ярлык 2-го экземпляра) и повторное нажатие на крестик `×`:
            unsafe {
                let _ = ShowWindow(main_window.hwnd() as _, SW_SHOWNOACTIVATE);
            }
            ctrl.restore_from_tray_mode(main_window);
            ctrl.enter_tray_mode(main_window, tray_window);
            if ctrl.window_visible
                || is_hwnd_visible_and_restored(main_window.hwnd() as isize)
                || ctrl.ui.has_gpu_canvas()
            {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(
                    "Second enter_tray_mode after external ShowWindow failed to hide HWND".into(),
                )));
                return;
            }

            let wv_after = count_own_webview2_children();
            if wv_after != 0 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Found {wv_after} child msedgewebview2.exe processes"
                ))));
                return;
            }

            trim_process_memory();
            let ws_mb = (measure_working_set_bytes() as f64) / (1024.0 * 1024.0);
            println!(
                "  [Self-Test] Pure-Rust VSync + RAM Sections Working Set = {ws_mb:.2} MB (child WebView2 = 0)"
            );
            if ws_mb > 25.0 {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Working Set {ws_mb:.2} MB exceeded 25 MB budget"
                ))));
                return;
            }

            let _ = proxy.send_event(UserEvent::SelfTestCompleted(Ok(())));
        }

        _ => {}
    }
}
