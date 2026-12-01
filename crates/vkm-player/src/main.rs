#![cfg_attr(not(test), windows_subsystem = "windows")]

mod smtc;

use std::borrow::Cow;
use std::cell::RefCell;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon as TaoIcon, ResizeDirection, Window, WindowBuilder};
use tray_icon::{
    Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use url::Url;
use vkm_core::logger::{
    global_log_path, init_global_logger, log_error, log_info, log_warn, reveal_log_file_in_os,
};
use vkm_core::nav_guard::{
    is_auth_host, is_challenge_url, NavAction, NavigationGuard, ALLOWED_MUSIC_PREFIXES,
    VK_SOCIAL_HOSTS,
};
use vkm_core::palette::RgbTriplet;
use vkm_core::state::{
    create_windows_shortcut, detect_windows_os_profile, AppPaths, AppState, LastTrackSnapshot,
    WindowBounds, APP_USER_MODEL_ID, APP_VERSION, AUMID_REG_SUBKEY,
};
use vkm_core::turbo_cache::TurboCache;
use vkm_core::updater::{
    check_github_latest_release, download_and_verify_installer, spawn_auto_update, UpdateInfo,
    UpdateStatePayload,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, POINT, RECT,
};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, GetForegroundWindow, GetWindowRect, SetForegroundWindow, ShowWindow,
    SystemParametersInfoW, SPI_GETWORKAREA, SW_RESTORE,
};
use wry::{
    http::{Request, Response, StatusCode},
    BackgroundThrottlingPolicy, PageLoadEvent, Rect as WryRect, RequestAsyncResponder, WebContext,
    WebView, WebViewBuilder, WebViewBuilderExtWindows,
};

static SHELL_CSS: &str = include_str!("../ui/shell.css");
static VK_CLEAN_CSS: &str = include_str!("../ui/vk-clean.css");
static VK_MEDIA_HOOK_JS: &str = include_str!("../ui/vk-media-hook.js");
static VK_PRELOAD_JS: &str = include_str!("../ui/vk-preload.js");
static UI_TRAY_HTML: &[u8] = include_bytes!("../ui/tray.html");
static EMBEDDED_TRAY_PNG: &[u8] = include_bytes!("../../../assets/tray.png");
static EMBEDDED_APP_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

const CHROME_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

const WEBVIEW_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,HardwareMediaKeyHandling,SystemMediaTransportControls --enable-features=msWebView2EnableDraggableRegions,MediaSessionService,BackForwardCache --autoplay-policy=no-user-gesture-required --disk-cache-size=1073741824 --media-cache-size=536870912 --enable-gpu-rasterization --enable-zero-copy";

const SELFTEST_MOCK_VK_HTML: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"></head><body>
  <div id="spa_root"><div id="spa_layout_content"><div>
    <section id="dup-top-player" class="vkuiInternalGroup">
      <img id="decoy-inline-cov" alt="" />
      <span>Stale Inline Song</span>
      <button id="vk-shuf-btn" data-testactive="false"><svg class="vkuiIcon--shuffle_20"></svg></button>
      <button id="vk-rep-btn" data-testactive="false"><svg class="vkuiIcon--repeat_20"></svg></button>
      <button id="vk-inline-add-btn"><svg class="vkuiIcon--add_20"></svg></button>
      <svg class="vkuiIcon--volume_24"></svg>
    </section>
    <section id="main-tabs-sec" class="vkuiInternalGroup" style="height: 2400px;">
      <div role="tablist">
        <a role="tab" href="?section=general" onclick="event.preventDefault()">Главная</a>
        <a role="tab" href="?section=all" onclick="event.preventDefault()">Моя музыка</a>
      </div>
      <div id="mock-vkmix-hero">
        <span>Слушать VK Микс</span>
        <button id="mock-vkmix-btn" type="button"><svg class="vkuiIcon--play_28"></svg></button>
      </div>
      <div role="group">
        <button id="btn-upload" aria-label="Загрузить аудиозапись">Upload</button>
        <button id="btn-transfer" aria-label="Перенос из других сервисов">Transfer</button>
      </div>
      <div data-testentitytag="audio" data-audio-id="100_1" id="track-1">
        <div role="button"><span>&#12501;&#12463;&#12525;&#12454;</span></div>
        <a href="/artist/synth" id="t1-artist-link" onclick="event.preventDefault()">Turbo Artist</a>
      </div>
      <div data-testentitytag="audio" data-audio-id="100_2" id="track-2">
        <img id="t2-cov" alt="" />
        <div role="button"><span>Track Two</span></div>
      </div>
    </section>
  </div></div></div>
  <script>
    (() => {
      const c = document.createElement('canvas');
      c.width = 24; c.height = 24;
      const g = c.getContext('2d');
      g.fillStyle = '#14c85a';
      g.fillRect(0, 0, 12, 24);
      g.fillStyle = '#00e5a8';
      g.fillRect(12, 0, 12, 24);
      document.getElementById('t2-cov').src = c.toDataURL('image/png');

      const d = document.createElement('canvas');
      d.width = 16; d.height = 16;
      const dg = d.getContext('2d');
      dg.fillStyle = '#ff1122';
      dg.fillRect(0, 0, 16, 16);
      document.getElementById('decoy-inline-cov').src = d.toDataURL('image/png');
    })();
    window.__stats = { shufClicks: 0, inlineAddClicks: 0 };
    const sb = document.getElementById('vk-shuf-btn');
    sb.onclick = () => {
      window.__stats.shufClicks++;
      const cur = sb.getAttribute('data-testactive') === 'true';
      sb.setAttribute('data-testactive', cur ? 'false' : 'true');
    };
    document.getElementById('vk-inline-add-btn').onclick = () => {
      window.__stats.inlineAddClicks++;
    };
    document.getElementById('track-2').addEventListener('click', () => {
      sb.setAttribute('data-testactive', 'false');
    });
  </script>
</body></html>"#;

const SELFTEST_MOCK_LOGIN_HTML: &str = r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"></head><body>
  <div id="vkid-wrap" class="PageWrapper_wrapper__PDTaL Footer_pageWrapper__Mx_Ii SignUp_card">
    <svg class="QRCode_svg" viewBox="0 0 100 100"><rect width="100" height="100" fill="#000"/></svg>
    <button id="qr-confirm">Войти по QR</button>
  </div>
</body></html>"##;

const SELFTEST_MOCK_CHALLENGE_HTML: &str = r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"></head><body>
  <header id="raw-vk-header">Raw VK Header</header>
  <div class="modal" id="ch-card">
    <h2>Подтвердите, что вы не робот</h2>
    <button id="ch-btn">Продолжить</button>
  </div>
</body></html>"##;

const OFFLINE_SHELL_HTML: &str = r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>VK Музыка</title></head><body style="background:#000;margin:0;"></body></html>"##;

#[derive(Debug)]
pub(crate) enum UserEvent {
    MainIpc(String),
    TrayIpc(String),
    TrayClick(TrayIconEvent),
    CloseTrayPopup,
    MainNavigateTo(String),
    MainPageLoaded(String),
    OpenChallengePopup(String),
    CloseChallengeModal { completed: bool },
    RpcReply { req_id: u64, result: Value },
    PaletteSynced(RgbTriplet),
    SmtcControl(String),
    SmtcThumbnailReady {
        seq: u64,
        stream_ref: windows::Storage::Streams::RandomAccessStreamReference,
    },
    UpdateState(UpdateStatePayload),
    UpdateLatestInfo(Option<UpdateInfo>),
    LaunchDownloadedUpdate { exe_path: PathBuf, latest_version: String },
    NetworkStatusChanged(bool),
    VerifyStartupCookies,
    RunSelfTestStep(u8),
    SelfTestCompleted(Result<(), String>),
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn apply_dwm_window_theme(hwnd: HWND, is_win11: bool, round_corners: bool) {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const _ as _, 4);
        if is_win11 {
            let pref: i32 = if round_corners { 2 } else { 1 };
            let _ = DwmSetWindowAttribute(hwnd, 33, &pref as *const _ as _, 4);
        }
    }
}

fn get_primary_work_area() -> RECT {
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

fn decode_png_rgba(png_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(png_bytes).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

fn parse_resize_dir(dir: &str) -> Option<ResizeDirection> {
    match dir {
        "North" => Some(ResizeDirection::North),
        "South" => Some(ResizeDirection::South),
        "East" => Some(ResizeDirection::East),
        "West" => Some(ResizeDirection::West),
        "NorthEast" => Some(ResizeDirection::NorthEast),
        "NorthWest" => Some(ResizeDirection::NorthWest),
        "SouthEast" => Some(ResizeDirection::SouthEast),
        "SouthWest" => Some(ResizeDirection::SouthWest),
        _ => None,
    }
}

/// Проверяет доступность `vk.ru:443` (с приоритетом IPv4 и жестким лимитом времени на DNS + TCP в отдельном потоке,
/// чтобы недоступный DNS при выключенном Wi-Fi никогда не задерживал открытие окна!).
fn check_internet_reachable(timeout_ms: u64) -> bool {
    let (tx, rx) = mpsc::channel();
    let per_conn = Duration::from_millis((timeout_ms / 2).clamp(300, 900));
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
            let fallback_ips: [SocketAddr; 2] = [
                SocketAddr::from(([8, 8, 8, 8], 53)),
                SocketAddr::from(([1, 1, 1, 1], 443)),
            ];
            for addr in fallback_ips {
                if TcpStream::connect_timeout(&addr, Duration::from_millis(450)).is_ok() {
                    ok = true;
                    break;
                }
            }
        }
        let _ = tx.send(ok);
    });
    rx.recv_timeout(Duration::from_millis(timeout_ms)).unwrap_or(false)
}

fn is_music_session_url(raw_url: &str) -> bool {
    let Ok(u) = Url::parse(raw_url) else {
        return false;
    };
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    if host == "vkm.localhost" {
        return u.path().starts_with("/__selftest__") || u.path().starts_with("/offline-shell");
    }
    let path = u.path().to_ascii_lowercase();
    VK_SOCIAL_HOSTS.contains(&host.as_str())
        && ALLOWED_MUSIC_PREFIXES.iter().any(|pref| path.starts_with(pref))
}

fn has_vk_auth_cookies(wv: &WebView) -> bool {
    let check_url = |u: &str| -> bool {
        wv.cookies_for_url(u)
            .map(|list| {
                list.iter().any(|c| {
                    let name = c.name();
                    let val = c.value();
                    matches!(name, "remixsid" | "remixnsid" | "remixdsid")
                        && !val.is_empty()
                        && val != "DELETED"
                        && val.len() > 10
                })
            })
            .unwrap_or(false)
    };
    check_url("https://vk.ru/") || check_url("https://vk.com/")
}

fn emit_to_preload(wv: &WebView, channel: &str, payload: &Value) {
    if let (Ok(ch_js), Ok(pay_js)) = (serde_json::to_string(channel), serde_json::to_string(payload)) {
        let _ = wv.evaluate_script(&format!(
            "window.__vkmRustEmit && window.__vkmRustEmit({ch_js}, {pay_js});"
        ));
    }
}

fn deliver_rpc_reply(wv: &WebView, req_id: u64, result: &Value) {
    if let Ok(res_js) = serde_json::to_string(result) {
        let _ = wv.evaluate_script(&format!(
            "window.__vkmRustDeliverRpc && window.__vkmRustDeliverRpc({req_id}, {res_js});"
        ));
    }
}

fn build_full_init_script(
    is_win10: bool,
    is_win11: bool,
    section_snapshots: &Value,
    cached_vk_css: &str,
    last_track: &Option<LastTrackSnapshot>,
    initial_volume: f64,
    initial_online: bool,
) -> String {
    debug_assert!(
        VK_PRELOAD_JS.contains("/* __VKM_MEDIA_HOOK_SPLICE__ */"),
        "VK_PRELOAD_JS must contain __VKM_MEDIA_HOOK_SPLICE__ placeholder"
    );
    let log_file_str = global_log_path()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let boot_assets = json!({
        "appVersion": APP_VERSION,
        "isBeta": APP_VERSION.contains("beta"),
        "logFilePath": log_file_str,
        "isWin10": is_win10,
        "isWin11": is_win11,
        "vkCleanCss": VK_CLEAN_CSS,
        "shellCss": SHELL_CSS,
        "cachedVkCss": cached_vk_css,
        "hookJs": "/* spliced */",
        "sectionSnapshots": section_snapshots,
        "lastTrack": last_track,
        "initialVolume": initial_volume,
        "initialOnline": initial_online
    });
    let assets_json = serde_json::to_string(&boot_assets).unwrap_or_else(|_| "{}".to_string());
    let full_preload = VK_PRELOAD_JS.replacen("/* __VKM_MEDIA_HOOK_SPLICE__ */", VK_MEDIA_HOOK_JS, 1);
    format!("window.__VKM_BOOT_ASSETS__ = {assets_json};\n{full_preload}")
}

fn layout_challenge_bounds(main_window: &Window) -> WryRect {
    let scale = main_window.scale_factor();
    let log_sz = main_window.inner_size().to_logical::<f64>(scale);
    let card_w = (log_sz.width - 32.0).clamp(320.0, 448.0);
    let card_h = (log_sz.height - 128.0).clamp(320.0, 486.0);
    let x = ((log_sz.width - card_w) / 2.0).max(16.0).round();
    let y = 108.0;
    WryRect {
        position: LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(card_w, card_h).into(),
    }
}

fn handle_vkm_protocol(req: Request<Vec<u8>>, responder: RequestAsyncResponder) {
    let uri = req.uri().to_string();
    let path = Url::parse(&uri)
        .ok()
        .map(|u| u.path().to_string())
        .unwrap_or_else(|| "/".to_string());

    let (mime, bytes): (&str, &'static [u8]) = match path.as_str() {
        "/tray.html" => ("text/html; charset=utf-8", UI_TRAY_HTML),
        "/__selftest__" => ("text/html; charset=utf-8", SELFTEST_MOCK_VK_HTML.as_bytes()),
        "/offline-shell" => ("text/html; charset=utf-8", OFFLINE_SHELL_HTML.as_bytes()),
        "/login" => ("text/html; charset=utf-8", SELFTEST_MOCK_LOGIN_HTML.as_bytes()),
        "/challenge.html" => ("text/html; charset=utf-8", SELFTEST_MOCK_CHALLENGE_HTML.as_bytes()),
        _ => ("text/plain; charset=utf-8", b"Not Found"),
    };

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .body(Cow::Borrowed(bytes))
        .unwrap();
    responder.respond(resp);
}

/// Следит за кликом вне всплывающего меню трея (с защитой 400 мс после открытия по ПКМ, чтобы панель НЕ исчезала мгновенно!)
fn spawn_tray_outside_click_watcher(
    tray_hwnd_val: isize,
    open_flag: Arc<AtomicBool>,
    proxy: EventLoopProxy<UserEvent>,
) {
    thread::spawn(move || {
        // Даём пользователю спокойно отпустить ПКМ по иконке трея и перевести курсор на меню
        thread::sleep(Duration::from_millis(420));

        while open_flag.load(Ordering::SeqCst) {
            unsafe {
                let hwnd = tray_hwnd_val as HWND;
                let mut rc: RECT = std::mem::zeroed();
                if GetWindowRect(hwnd, &mut rc) != 0 {
                    let mut pt: POINT = std::mem::zeroed();
                    let _ = GetCursorPos(&mut pt);
                    let inside = pt.x >= rc.left
                        && pt.x <= rc.right
                        && pt.y >= rc.top
                        && pt.y <= rc.bottom;

                    let l_down = (GetAsyncKeyState(i32::from(VK_LBUTTON)) as u16 & 0x8000) != 0;
                    let r_down = (GetAsyncKeyState(i32::from(VK_RBUTTON)) as u16 & 0x8000) != 0;

                    if !inside && (l_down || r_down) {
                        open_flag.store(false, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::CloseTrayPopup);
                        break;
                    }

                    let fg = GetForegroundWindow();
                    if !inside && !fg.is_null() && fg != hwnd {
                        open_flag.store(false, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::CloseTrayPopup);
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(55));
        }
    });
}

struct PlayerRuntime {
    paths: AppPaths,
    app_state: AppState,
    nav_guard: Arc<Mutex<NavigationGuard>>,
    turbo_cache: TurboCache,
    is_mini_mode: bool,
    is_online: Arc<AtomicBool>,
    in_music_session: Arc<Mutex<bool>>,
    challenge_open: bool,
    normal_size: LogicalSize<f64>,
    latest_update: Option<UpdateInfo>,
    update_downloading: Arc<AtomicBool>,
    after_update_toast_pending: bool,
    queued_action: Value,
    tray_popup_open_flag: Arc<AtomicBool>,
    tray_state_json: Value,
    smtc: Option<smtc::SmtcManager>,
}

fn acquire_single_instance_mutex(after_update: bool) -> Option<HWND> {
    let mutex_name = wide("Local\\VKMusicRustSingleInstance_v2");
    let max_attempts = if after_update { 25 } else { 1 };
    for attempt in 0..max_attempts {
        unsafe {
            let h = CreateMutexW(null(), 1, mutex_name.as_ptr());
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // КРИТИЧНО: немедленно закрываем дескриптор ДО сна, чтобы наш собственный процесс
                // не удерживал ядерный мьютекс предыдущего процесса при перезапуске после обновления!
                if !h.is_null() {
                    CloseHandle(h);
                }
                if attempt + 1 < max_attempts {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                }
                let existing = FindWindowW(null(), wide("VK Музыка").as_ptr());
                if !existing.is_null() {
                    ShowWindow(existing, SW_RESTORE);
                    SetForegroundWindow(existing);
                }
                return None;
            }
            return Some(h);
        }
    }
    None
}

fn close_mutex_atomically(holder: &AtomicIsize) {
    let raw = holder.swap(0, Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            CloseHandle(raw as HWND);
        }
    }
}

fn cleanup_stale_old_binaries(app_root_dir: &std::path::Path) {
    if let Ok(entries) = fs::read_dir(app_root_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.file_name()
                .and_then(|n| n.to_str())
                .map_or(false, |s| s.ends_with(".old"))
            {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

fn register_aumid_for_windows_smtc(paths: &AppPaths) {
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        let subkey_w = wide(AUMID_REG_SUBKEY);
        if RegCreateKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr(), &mut hkey) == 0 && !hkey.is_null() {
            let set_sz = |name: &str, val: &str| {
                let n_w = wide(name);
                let v_w = wide(val);
                let _ = RegSetValueExW(
                    hkey,
                    n_w.as_ptr(),
                    0,
                    REG_SZ,
                    v_w.as_ptr() as *const u8,
                    (v_w.len() * 2) as u32,
                );
            };
            set_sz("DisplayName", "VK Музыка");
            let icon_target = if paths.icon_ico_path.exists() {
                paths.icon_ico_path.clone()
            } else {
                env::current_exe().unwrap_or_default()
            };
            let icon_str = icon_target.to_string_lossy();
            if !icon_str.is_empty() {
                set_sz("IconUri", &icon_str);
            }
            let _ = RegCloseKey(hkey);
        }
    }

    // Всегда создаем/обновляем ярлык в меню «Пуск» с PKEY_AppUserModel_ID, чтобы системный плеер Windows 10/11
    // отображал название «VK Музыка» и фирменную иконку вместо «Неизвестное приложение» (и для установленной, и для портативной сборки).
    if let (Ok(exe), Some(appdata)) = (env::current_exe(), env::var_os("APPDATA").map(PathBuf::from)) {
        let start_lnk = appdata
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("VK Музыка.lnk");
        let work = exe.parent().unwrap_or(exe.as_path());
        let ok = create_windows_shortcut(&start_lnk, &exe, work, "VK Музыка");
        log_info(
            "AUMID",
            format!("Start Menu shortcut synced ok={ok} path={}", start_lnk.display()),
        );
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = SetCurrentProcessExplicitAppUserModelID(wide(APP_USER_MODEL_ID).as_ptr());
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let is_self_test = args.iter().any(|a| a == "--self-test");
    let is_after_update = args.iter().any(|a| a == "--after-update");

    let mutex_holder = Arc::new(AtomicIsize::new(0));
    if !is_self_test {
        let Some(h) = acquire_single_instance_mutex(is_after_update) else {
            return;
        };
        mutex_holder.store(h as isize, Ordering::SeqCst);
    }

    let custom_test_dir = if is_self_test {
        let d = env::temp_dir().join(format!("vkm-rust-selftest-{}", std::process::id()));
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
            "=== VK Music v{APP_VERSION} starting (win_build={}, is_win11={}, installed={}, self_test={is_self_test}, log={}) ===",
            os_profile.build_number,
            os_profile.is_win11,
            paths.is_installed_build,
            logger.log_path().display()
        ),
    );
    if !is_self_test {
        cleanup_stale_old_binaries(&paths.app_root_dir);
        register_aumid_for_windows_smtc(&paths);
    }
    let mut app_state = AppState::load(&paths.state_file);
    let turbo_cache = TurboCache::new(&paths.portable_data_dir, &paths.webview_data_dir);

    if is_self_test {
        turbo_cache.set_palette(
            "https://example.com/cov.jpg",
            [[100, 50, 200], [10, 180, 250], [255, 40, 120]],
        );
        turbo_cache.set_cached_vk_css(
            "/* vkm-css-hash:selftest */\n#mir-test-box { min-height: 42px; }\n".to_string(),
        );
        turbo_cache.set_section_snapshot(
            "general",
            json!({
                "version": 3,
                "domHtml": "<section class=\"vkuiInternalGroup\"><div id=\"mir-test-box\">Cached Synthwave</div><div data-testentitytag=\"audio\" data-audio-id=\"100_1\"><div role=\"button\"><span>Cached Track One</span></div></div></section>",
                "inlineCss": "",
                "trackKeys": ["100_1"],
                "playlistKeys": []
            }),
        );
        // Непустая красная 1x1 PNG-обложка у прошлого трека, чтобы проверить отсутствие залипания обложки после рестарта!
        app_state.last_track = Some(LastTrackSnapshot {
            audio_id: "100_99".to_string(),
            title: "Cached Last Song".to_string(),
            artist: "Turbo Artist".to_string(),
            cover: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==".to_string(),
            duration: 185.0,
            is_liked: true,
            palette: Some([[210, 115, 145], [190, 140, 125], [180, 95, 120]]),
        });
        let _ = fs::write(
            turbo_cache.turbo_dir().join("selftest_audio.bin"),
            vec![7u8; 600 * 1024],
        );
    }

    // Проверяем реальное наличие файла кук в профиле WebView2 (или сохраненного кэша разделов при офлайн-старте!)
    let cookies_db_exists = paths
        .webview_data_dir
        .join("EBWebView")
        .join("Default")
        .join("Network")
        .join("Cookies")
        .exists();
    let boot_snapshots_val = json!(turbo_cache.get_all_section_snapshots());
    let cached_vk_css_str = turbo_cache.get_cached_vk_css();
    let has_cached_content = boot_snapshots_val
        .as_object()
        .map_or(false, |m| !m.is_empty())
        || app_state.last_track.is_some();
    let likely_authed = (app_state.webview_authenticated || app_state.user_id.is_some()) && cookies_db_exists;
    let initial_online = if is_self_test {
        true
    } else {
        check_internet_reachable(1200)
    };
    let shared_online = Arc::new(AtomicBool::new(initial_online));

    let nav_guard = Arc::new(Mutex::new(NavigationGuard::new(
        app_state.user_id.as_deref(),
    )));
    let in_music_session = Arc::new(Mutex::new(likely_authed));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_icon = decode_png_rgba(EMBEDDED_APP_PNG)
        .and_then(|(rgba, w, h)| TaoIcon::from_rgba(rgba, w, h).ok());

    let init_w = f64::from(app_state.bounds.width.max(920));
    let init_h = f64::from(app_state.bounds.height.max(620));

    let main_window = WindowBuilder::new()
        .with_title("VK Музыка")
        .with_inner_size(LogicalSize::new(init_w, init_h))
        .with_min_inner_size(LogicalSize::new(480.0, 420.0))
        .with_decorations(false)
        .with_visible(false)
        .with_window_icon(window_icon)
        .build(&event_loop)
        .expect("Failed to create VK Music main window");

    apply_dwm_window_theme(main_window.hwnd() as HWND, os_profile.is_win11, true);

    let tray_popup_window = WindowBuilder::new()
        .with_title("VK Музыка — Меню трея")
        .with_inner_size(LogicalSize::new(288.0, 352.0))
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_visible(false)
        .build(&event_loop)
        .expect("Failed to create tray popup window");

    apply_dwm_window_theme(tray_popup_window.hwnd() as HWND, os_profile.is_win11, true);

    let mut web_context = WebContext::new(Some(paths.webview_data_dir.clone()));

    let phys_size = main_window.inner_size();
    let full_bounds = WryRect {
        position: PhysicalPosition::new(0, 0).into(),
        size: PhysicalSize::new(phys_size.width, phys_size.height).into(),
    };
    let hidden_bounds = WryRect {
        position: PhysicalPosition::new(0, 0).into(),
        size: PhysicalSize::new(1, 1).into(),
    };

    let init_script = build_full_init_script(
        os_profile.is_win10 || is_self_test,
        os_profile.is_win11,
        &boot_snapshots_val,
        &cached_vk_css_str,
        &app_state.last_track,
        app_state.volume,
        initial_online,
    );

    let start_url = if is_self_test {
        "http://vkm.localhost/__selftest__".to_string()
    } else if !initial_online && (likely_authed || has_cached_content) {
        "http://vkm.localhost/offline-shell".to_string()
    } else {
        nav_guard
            .lock()
            .map(|g| g.get_startup_url(likely_authed))
            .unwrap_or_else(|_| "https://vk.ru/login".to_string())
    };

    // 1. Главный WebView с ТОЧНЫМ эталонным интерфейсом v1.1.0 (#vkm-neon-shell + нативное аудио и обложки)
    let proxy_main_ipc = proxy.clone();
    let proxy_main_nav = proxy.clone();
    let proxy_main_popup = proxy.clone();
    let proxy_main_load = proxy.clone();
    let guard_nav = nav_guard.clone();
    let in_music_nav = in_music_session.clone();
    let guard_popup = nav_guard.clone();
    let in_music_popup = in_music_session.clone();

    let main_webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_bounds(full_bounds)
        .with_background_color((0, 0, 0, 255))
        .with_visible(true)
        .with_autoplay(true)
        .with_hotkeys_zoom(false)
        .with_user_agent(CHROME_USER_AGENT)
        .with_additional_browser_args(WEBVIEW_BROWSER_ARGS)
        .with_background_throttling(BackgroundThrottlingPolicy::Disabled)
        .with_initialization_script_for_main_only(&init_script, true)
        .with_asynchronous_custom_protocol("vkm".to_string(), move |_id, req, responder| {
            handle_vkm_protocol(req, responder);
        })
        .with_ipc_handler(move |req: Request<String>| {
            let _ = proxy_main_ipc.send_event(UserEvent::MainIpc(req.body().clone()));
        })
        .with_navigation_handler(move |url: String| {
            if url.starts_with("http://vkm.localhost") || url == "about:blank" {
                return true;
            }
            let in_music = in_music_nav.lock().map(|b| *b).unwrap_or(false);
            if !in_music {
                return url.starts_with("https://") || url.starts_with("http://");
            }

            let decision = guard_nav
                .lock()
                .map(|mut g| g.evaluate_url(&url, true, true))
                .unwrap_or(vkm_core::nav_guard::NavDecision {
                    action: NavAction::Allow,
                    mode: None,
                    target: None,
                });

            match decision.action {
                NavAction::Allow => true,
                NavAction::ChallengePopup => {
                    if let Some(target) = decision.target {
                        let _ = proxy_main_nav.send_event(UserEvent::OpenChallengePopup(target));
                    }
                    false
                }
                NavAction::RedirectMusic | NavAction::RedirectLogin => {
                    if let Some(target) = decision.target {
                        let _ = proxy_main_nav.send_event(UserEvent::MainNavigateTo(target));
                    }
                    false
                }
                NavAction::Block => false,
            }
        })
        .with_new_window_req_handler(move |url: String| {
            let in_music = in_music_popup.lock().map(|b| *b).unwrap_or(false);
            if is_challenge_url(&url) {
                if in_music {
                    let _ = proxy_main_popup.send_event(UserEvent::OpenChallengePopup(url));
                } else {
                    let _ = proxy_main_popup.send_event(UserEvent::MainNavigateTo(url));
                }
                return false;
            }

            if let Ok(parsed) = Url::parse(&url) {
                let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
                let path = parsed.path().to_ascii_lowercase();
                if is_auth_host(&host) || path.starts_with("/login") || path.starts_with("/auth") {
                    if !in_music {
                        let _ = proxy_main_popup.send_event(UserEvent::MainNavigateTo(url));
                    } else {
                        let _ = proxy_main_popup.send_event(UserEvent::OpenChallengePopup(url));
                    }
                    return false;
                }
            }

            if let Ok(mut g) = guard_popup.lock() {
                let dec = g.evaluate_url(&url, true, true);
                if dec.action == NavAction::Allow && dec.mode.as_deref() == Some("music") {
                    let _ = proxy_main_popup.send_event(UserEvent::MainNavigateTo(url));
                }
            }
            false
        })
        .with_on_page_load_handler(move |ev, url| {
            if matches!(ev, PageLoadEvent::Finished) {
                let _ = proxy_main_load.send_event(UserEvent::MainPageLoaded(url));
            }
        })
        .with_url(&start_url)
        .build_as_child(&main_window)
        .expect("Failed to create main VK Music WebView");

    // 2. Встроенный дочерний WebView для чистой внутренней карточки «Подтвердите, что вы не робот» (по цепочке 1->2->...)
    let proxy_ch_nav = proxy.clone();
    let proxy_ch_ipc = proxy.clone();
    let challenge_webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_bounds(hidden_bounds)
        .with_background_color((13, 13, 20, 255))
        .with_visible(false)
        .with_hotkeys_zoom(false)
        .with_user_agent(CHROME_USER_AGENT)
        .with_additional_browser_args(WEBVIEW_BROWSER_ARGS)
        .with_initialization_script_for_main_only(&init_script, true)
        .with_asynchronous_custom_protocol("vkm".to_string(), move |_id, req, responder| {
            handle_vkm_protocol(req, responder);
        })
        .with_ipc_handler(move |req: Request<String>| {
            if let Ok(msg) = serde_json::from_str::<Value>(req.body()) {
                let channel = msg.get("channel").and_then(|v| v.as_str()).unwrap_or("");
                if channel == "vkm:challenge-done" {
                    let _ = proxy_ch_ipc.send_event(UserEvent::CloseChallengeModal { completed: true });
                } else if channel == "vkm:close-challenge-modal" {
                    let _ = proxy_ch_ipc.send_event(UserEvent::CloseChallengeModal { completed: false });
                }
            }
        })
        .with_navigation_handler(move |next_url: String| {
            if next_url == "about:blank" || next_url.starts_with("http://vkm.localhost") {
                return true;
            }
            if let Ok(parsed) = Url::parse(&next_url) {
                let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
                let lower_path = parsed.path().to_ascii_lowercase();
                if is_challenge_url(&next_url)
                    || is_auth_host(&host)
                    || lower_path.starts_with("/login")
                    || lower_path.starts_with("/auth")
                    || lower_path.starts_with("/restore")
                {
                    return true;
                }
                if VK_SOCIAL_HOSTS.contains(&host.as_str()) {
                    let _ = proxy_ch_nav.send_event(UserEvent::CloseChallengeModal { completed: true });
                    return false;
                }
            }
            false
        })
        .with_url("about:blank")
        .build_as_child(&main_window)
        .expect("Failed to create embedded challenge WebView");

    // 3. WebView кастомного всплывающего меню системного трея
    let proxy_tray_ipc = proxy.clone();
    let tray_webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_background_color((10, 10, 15, 255))
        .with_hotkeys_zoom(false)
        .with_additional_browser_args(WEBVIEW_BROWSER_ARGS)
        .with_asynchronous_custom_protocol("vkm".to_string(), move |_id, req, responder| {
            handle_vkm_protocol(req, responder);
        })
        .with_ipc_handler(move |req: Request<String>| {
            let _ = proxy_tray_ipc.send_event(UserEvent::TrayIpc(req.body().clone()));
        })
        .with_url("http://vkm.localhost/tray.html")
        .build(&tray_popup_window)
        .expect("Failed to create tray popup WebView");

    let mut tray_icon_handle: Option<TrayIcon> = if !is_self_test {
        let proxy_tray_ev = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |ev| {
            let _ = proxy_tray_ev.send_event(UserEvent::TrayClick(ev));
        }));

        decode_png_rgba(EMBEDDED_TRAY_PNG)
            .and_then(|(rgba, w, h)| TrayIconImg::from_rgba(rgba, w, h).ok())
            .and_then(|ico| {
                TrayIconBuilder::new()
                    .with_tooltip("VK Музыка")
                    .with_icon(ico)
                    .with_menu_on_left_click(false)
                    .build()
                    .ok()
            })
    } else {
        None
    };

    let mut smtc_manager = match smtc::SmtcManager::new(
        main_window.hwnd(),
        proxy.clone(),
        EMBEDDED_APP_PNG,
    ) {
        Ok(mgr) => Some(mgr),
        Err(err) => {
            log_warn("SMTC", format!("Native SMTC init fallback: {err}"));
            None
        }
    };
    if let (Some(ref mut mgr), Some(ref lt)) = (&mut smtc_manager, &app_state.last_track) {
        let mut init_map = serde_json::Map::new();
        init_map.insert("title".to_string(), json!(lt.title));
        init_map.insert("artist".to_string(), json!(lt.artist));
        init_map.insert("cover".to_string(), json!(lt.cover));
        init_map.insert("isPlaying".to_string(), json!(false));
        init_map.insert("isBuffering".to_string(), json!(false));
        mgr.sync_from_media_payload(&init_map, &turbo_cache, &proxy);
    }

    let rt = Rc::new(RefCell::new(PlayerRuntime {
        paths,
        app_state: app_state.clone(),
        nav_guard,
        turbo_cache,
        is_mini_mode: false,
        is_online: Arc::clone(&shared_online),
        in_music_session,
        challenge_open: false,
        normal_size: LogicalSize::new(init_w, init_h),
        latest_update: None,
        update_downloading: Arc::new(AtomicBool::new(false)),
        after_update_toast_pending: is_after_update,
        queued_action: Value::Null,
        tray_popup_open_flag: Arc::new(AtomicBool::new(false)),
        tray_state_json: json!({
            "title": app_state.last_track.as_ref().map(|t| t.title.as_str()).unwrap_or("VK Музыка"),
            "artist": app_state.last_track.as_ref().map(|t| t.artist.as_str()).unwrap_or("Готов к воспроизведению"),
            "cover": app_state.last_track.as_ref().map(|t| t.cover.as_str()).unwrap_or(""),
            "isPlaying": false,
            "isBuffering": false,
            "isLiked": app_state.last_track.as_ref().map(|t| t.is_liked).unwrap_or(false),
            "volume": app_state.volume,
            "isMiniMode": false,
            "windowVisible": !is_self_test,
            "fxEnabled": true,
            "auraIntensity": app_state.fx.vibrancy,
            "palette": app_state.last_track.as_ref().and_then(|t| t.palette).unwrap_or([[138, 56, 255], [0, 185, 255], [255, 42, 138]]),
        }),
        smtc: smtc_manager,
    }));

    if !is_self_test {
        let p_cookie = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(250));
            let _ = p_cookie.send_event(UserEvent::VerifyStartupCookies);
        });

        // Непрерывный легкий мониторинг интернета с общим AtomicBool и антидребезгом (2 сбоя подряд для offline, 1 успех для online)
        let p_net = proxy.clone();
        let net_flag = Arc::clone(&shared_online);
        thread::spawn(move || {
            let mut consecutive_failures = 0u8;
            loop {
                thread::sleep(Duration::from_millis(3500));
                let probe_ok = check_internet_reachable(1100);
                let prev = net_flag.load(Ordering::SeqCst);
                if probe_ok {
                    consecutive_failures = 0;
                    if !prev {
                        net_flag.store(true, Ordering::SeqCst);
                        let _ = p_net.send_event(UserEvent::NetworkStatusChanged(true));
                    }
                } else {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    if prev && consecutive_failures >= 2 {
                        net_flag.store(false, Ordering::SeqCst);
                        let _ = p_net.send_event(UserEvent::NetworkStatusChanged(false));
                    }
                }
            }
        });

        // Фоновая проверка обновлений на GitHub (сначала сохраняем UpdateLatestInfo, затем показываем плашку выбора пользователю!)
        let p_upd = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(3));
            if let Ok(Some(info)) = check_github_latest_release(APP_VERSION) {
                let state_msg = UpdateStatePayload {
                    status: "available".to_string(),
                    current_version: Some(info.current_version.clone()),
                    latest_version: Some(info.latest_version.clone()),
                    title: Some(info.title.clone()),
                    notes: Some(info.notes.clone()),
                    percent: None,
                    message: None,
                };
                let _ = p_upd.send_event(UserEvent::UpdateLatestInfo(Some(info)));
                let _ = p_upd.send_event(UserEvent::UpdateState(state_msg));
            }
        });
    } else {
        let p_test = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(420));
            let _ = p_test.send_event(UserEvent::RunSelfTestStep(1));
        });
    }

    let main_win_id = main_window.id();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                if !is_self_test {
                    main_window.set_visible(true);
                    main_window.set_focus();
                }
            }

            Event::WindowEvent { window_id, event, .. } => {
                if window_id == main_win_id {
                    match event {
                        WindowEvent::Resized(new_size) => {
                            if new_size.width > 0 && new_size.height > 0 {
                                let _ = main_webview.set_bounds(WryRect {
                                    position: PhysicalPosition::new(0, 0).into(),
                                    size: PhysicalSize::new(new_size.width, new_size.height).into(),
                                });
                                let ch_open = {
                                    let mut r = rt.borrow_mut();
                                    if !r.is_mini_mode && !main_window.is_maximized() && !main_window.is_minimized() {
                                        let scale = main_window.scale_factor();
                                        let log_sz = new_size.to_logical::<f64>(scale);
                                        if log_sz.width >= 480.0 && log_sz.height >= 420.0 {
                                            r.normal_size = log_sz;
                                            r.app_state.bounds = WindowBounds {
                                                x: None,
                                                y: None,
                                                width: log_sz.width.round() as u32,
                                                height: log_sz.height.round() as u32,
                                            };
                                        }
                                    }
                                    r.challenge_open
                                };
                                if ch_open {
                                    let _ = challenge_webview.set_bounds(layout_challenge_bounds(&main_window));
                                }
                            }
                        }
                        WindowEvent::CloseRequested => {
                            close_tray_popup(&tray_popup_window, &rt.borrow());
                            enter_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                        }
                        _ => {}
                    }
                }
            }

            Event::UserEvent(ue) => match ue {
                UserEvent::VerifyStartupCookies => {
                    let authed = has_vk_auth_cookies(&main_webview);
                    let cur_url = main_webview.url().unwrap_or_default();
                    if authed && cur_url.contains("/login") {
                        let mut r = rt.borrow_mut();
                        r.app_state.webview_authenticated = true;
                        r.app_state.save(&r.paths.state_file);
                        if let Ok(mut im) = r.in_music_session.lock() {
                            *im = true;
                        };
                        if let Ok(g) = r.nav_guard.lock() {
                            let _ = main_webview.load_url(&g.get_music_home_url());
                        };
                    }
                }

                UserEvent::NetworkStatusChanged(now_online) => {
                    log_info("NETWORK", format!("Network reachability changed: online={now_online}"));
                    rt.borrow().is_online.store(now_online, Ordering::SeqCst);
                    emit_to_preload(&main_webview, "vkm:network-status", &json!({ "online": now_online }));
                    if now_online {
                        let cur_url = main_webview.url().unwrap_or_default();
                        if cur_url.contains("vkm.localhost/offline-shell") {
                            let target = rt
                                .borrow()
                                .nav_guard
                                .lock()
                                .map(|g| g.get_music_home_url())
                                .unwrap_or_else(|_| "https://vk.ru/audio".to_string());
                            log_info("NETWORK", format!("Reconnecting from offline-shell -> {target}"));
                            let _ = main_webview.load_url(&target);
                        }
                    }
                }

                UserEvent::MainPageLoaded(url) => {
                    log_info("NAV_LOADED", format!("MainPageLoaded url={url}"));
                    if is_self_test {
                        return;
                    }
                    if url.starts_with("chrome-error://") {
                        log_error(
                            "NAV_ERROR",
                            format!("Chromium error page intercepted ({url}), redirecting to /offline-shell?error=network_failed"),
                        );
                        rt.borrow().is_online.store(false, Ordering::SeqCst);
                        let _ = main_webview.load_url("http://vkm.localhost/offline-shell?error=network_failed");
                        return;
                    }

                    // Всегда актуализируем сетевой статус на новой странице (исправляет замороженный initialOnline: false после выхода из офлайна!)
                    let cur_online = rt.borrow().is_online.load(Ordering::SeqCst);
                    emit_to_preload(&main_webview, "vkm:network-status", &json!({ "online": cur_online }));

                    let uid_found = rt
                        .borrow()
                        .nav_guard
                        .lock()
                        .ok()
                        .and_then(|mut g| g.extract_user_id_from_url(&url));

                    if let Some(uid) = uid_found {
                        let mut r = rt.borrow_mut();
                        r.app_state.user_id = Some(uid);
                        r.app_state.save(&r.paths.state_file);
                    }

                    if is_music_session_url(&url) {
                        let (show_updated_toast, queued_act) = {
                            let mut r = rt.borrow_mut();
                            let toast = r.after_update_toast_pending;
                            r.after_update_toast_pending = false;
                            (toast, r.queued_action.clone())
                        };
                        if show_updated_toast {
                            emit_to_preload(
                                &main_webview,
                                "vkm:after-update",
                                &json!({ "version": APP_VERSION }),
                            );
                        }
                        if !queued_act.is_null() && !url.contains("vkm.localhost/offline-shell") {
                            rt.borrow_mut().queued_action = Value::Null;
                            if let Some(act_type) = queued_act.get("type").and_then(|v| v.as_str()) {
                                if act_type == "mix" {
                                    emit_to_preload(&main_webview, "vkm:command", &json!({ "type": "play-vk-mix" }));
                                } else if act_type == "href" {
                                    if let Some(href) = queued_act.get("href").and_then(|v| v.as_str()) {
                                        if let Ok(joined) = Url::parse("https://vk.ru").and_then(|b| b.join(href)) {
                                            let _ = main_webview.load_url(joined.as_str());
                                        }
                                    }
                                }
                            }
                        }

                        let p_uid = proxy.clone();
                        main_webview
                            .evaluate_script_with_callback(
                                "(window.vk && Number(window.vk.id) > 0) ? String(window.vk.id) : ''",
                                move |res| {
                                    let uid: String = serde_json::from_str(&res).unwrap_or_default();
                                    if !uid.is_empty() {
                                        let _ = p_uid.send_event(UserEvent::MainIpc(
                                            json!({ "kind": "send", "channel": "set-known-uid", "payload": uid }).to_string(),
                                        ));
                                    }
                                },
                            )
                            .ok();
                        return;
                    }

                    if is_challenge_url(&url) {
                        return;
                    }

                    // Как только QR/VK ID вход завершился и ВК перенаправил на /feed или /, мгновенно переходим в личную Музыку!
                    if let Ok(parsed) = Url::parse(&url) {
                        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
                        let path_lower = parsed.path().to_ascii_lowercase();
                        let is_login_route = path_lower.starts_with("/login")
                            || path_lower.starts_with("/al_login")
                            || path_lower.starts_with("/join")
                            || path_lower.starts_with("/restore")
                            || path_lower.starts_with("/auth");
                        if VK_SOCIAL_HOSTS.contains(&host.as_str()) && !is_login_route {
                            let cookie_authed = has_vk_auth_cookies(&main_webview);
                            let p_nav = proxy.clone();
                            let guard_clone = rt.borrow().nav_guard.clone();
                            main_webview
                                .evaluate_script_with_callback(
                                    "(window.vk && window.vk.id && Number(window.vk.id) > 0) ? String(window.vk.id) : ''",
                                    move |res| {
                                        let uid: String = serde_json::from_str(&res).unwrap_or_default();
                                        if !uid.is_empty() || cookie_authed {
                                            if !uid.is_empty() {
                                                let _ = p_nav.send_event(UserEvent::MainIpc(
                                                    json!({ "kind": "send", "channel": "set-known-uid", "payload": uid }).to_string(),
                                                ));
                                            }
                                            let target = if let Ok(mut g) = guard_clone.lock() {
                                                if !uid.is_empty() {
                                                    g.set_known_user_id(&uid);
                                                }
                                                g.get_music_home_url()
                                            } else {
                                                "https://vk.ru/audio".to_string()
                                            };
                                            let _ = p_nav.send_event(UserEvent::MainNavigateTo(target));
                                        }
                                    },
                                )
                                .ok();
                        }
                    }
                }

                UserEvent::MainNavigateTo(target_url) => {
                    let _ = main_webview.load_url(&target_url);
                }

                UserEvent::OpenChallengePopup(challenge_url) => {
                    if !is_self_test && !main_window.is_visible() {
                        restore_from_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                    }
                    rt.borrow_mut().challenge_open = true;
                    emit_to_preload(&main_webview, "vkm:challenge-modal", &json!({ "open": true }));
                    let bounds = layout_challenge_bounds(&main_window);
                    let _ = challenge_webview.set_bounds(bounds);
                    let _ = challenge_webview.set_visible(true);
                    let _ = challenge_webview.load_url(&challenge_url);
                    let _ = challenge_webview.focus();
                }

                UserEvent::CloseChallengeModal { completed } => {
                    rt.borrow_mut().challenge_open = false;
                    let _ = challenge_webview.set_visible(false);
                    let _ = challenge_webview.set_bounds(WryRect {
                        position: PhysicalPosition::new(0, 0).into(),
                        size: PhysicalSize::new(1, 1).into(),
                    });
                    let _ = challenge_webview.load_url("about:blank");
                    emit_to_preload(&main_webview, "vkm:challenge-modal", &json!({ "open": false }));
                    if completed {
                        emit_to_preload(&main_webview, "vkm:challenge-completed", &json!(true));
                    }
                }

                UserEvent::MainIpc(raw) => {
                    let Ok(msg) = serde_json::from_str::<Value>(&raw) else { return; };
                    let kind = msg.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let channel = msg.get("channel").and_then(|v| v.as_str()).unwrap_or("");
                    let payload = msg.get("payload").cloned().unwrap_or(Value::Null);

                    if kind == "send" {
                        match channel {
                            "window-drag" => {
                                let _ = main_window.drag_window();
                            }
                            "window-resize" => {
                                if let Some(dir_s) = payload.as_str() {
                                    if let Some(dir) = parse_resize_dir(dir_s) {
                                        let _ = main_window.drag_resize_window(dir);
                                    }
                                }
                            }
                            "window-control" => {
                                match payload.as_str().unwrap_or("") {
                                    "minimize" => main_window.set_minimized(true),
                                    "maximize" => {
                                        let is_mini = rt.borrow().is_mini_mode;
                                        if is_mini {
                                            toggle_mini_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                                        } else {
                                            main_window.set_maximized(!main_window.is_maximized());
                                        }
                                    }
                                    "hide-to-tray" => {
                                        close_tray_popup(&tray_popup_window, &rt.borrow());
                                        enter_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                                    }
                                    "toggle-mini" => {
                                        toggle_mini_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                                    }
                                    _ => {}
                                }
                            }
                            "guest-detected" => {
                                let mut r = rt.borrow_mut();
                                r.app_state.webview_authenticated = false;
                                r.app_state.save(&r.paths.state_file);
                                if let Ok(mut im) = r.in_music_session.lock() {
                                    *im = false;
                                };
                            }
                            "set-known-uid" => {
                                if let Some(uid) = payload.as_str() {
                                    let mut r = rt.borrow_mut();
                                    let changed = r
                                        .nav_guard
                                        .lock()
                                        .map(|mut g| g.set_known_user_id(uid))
                                        .unwrap_or(false);
                                    if changed {
                                        r.app_state.user_id = Some(uid.to_string());
                                        r.app_state.webview_authenticated = true;
                                        if let Ok(mut im) = r.in_music_session.lock() {
                                            *im = true;
                                        }
                                        r.app_state.save(&r.paths.state_file);
                                    }
                                }
                            }
                            "save-section-snapshot" => {
                                if let (Some(key), Some(snap)) = (
                                    payload.get("key").and_then(|v| v.as_str()),
                                    payload.get("snapshot"),
                                ) {
                                    rt.borrow().turbo_cache.set_section_snapshot(key, snap.clone());
                                }
                            }
                            "save-queued-action" => {
                                rt.borrow_mut().queued_action = payload;
                            }
                            "cache-vk-stylesheets" => {
                                if let Ok(urls) = serde_json::from_value::<Vec<String>>(payload) {
                                    if !urls.is_empty() {
                                        let tc = rt.borrow().turbo_cache.clone();
                                        thread::spawn(move || {
                                            let _ = tc.fetch_and_cache_vk_stylesheets(&urls);
                                        });
                                    }
                                }
                            }
                            "save-last-track" => {
                                if let Ok(lt) = serde_json::from_value::<LastTrackSnapshot>(payload.clone()) {
                                    let mut r = rt.borrow_mut();
                                    r.app_state.last_track = Some(lt);
                                    r.app_state.save(&r.paths.state_file);
                                }
                            }
                            "vkm:probe-network" => {
                                let p = proxy.clone();
                                let net_flag = rt.borrow().is_online.clone();
                                thread::spawn(move || {
                                    let now_online = check_internet_reachable(1100);
                                    net_flag.store(now_online, Ordering::SeqCst);
                                    let _ = p.send_event(UserEvent::NetworkStatusChanged(now_online));
                                });
                            }
                            "cache-cover-palette" => {
                                if let (Some(u), Some(arr)) = (
                                    payload.get("url").and_then(|v| v.as_str()),
                                    payload.get("palette"),
                                ) {
                                    if let Ok(colors) = serde_json::from_value::<RgbTriplet>(arr.clone()) {
                                        rt.borrow().turbo_cache.set_palette(u, colors);
                                    }
                                }
                            }
                            "vkm:log" => {
                                let lvl = payload.get("level").and_then(|v| v.as_str()).unwrap_or("INFO");
                                let stg = payload.get("stage").and_then(|v| v.as_str()).unwrap_or("JS");
                                let msg_txt = payload.get("message").and_then(|v| v.as_str()).unwrap_or("");
                                if !msg_txt.is_empty() {
                                    let full_stage = format!("JS:{stg}");
                                    match lvl.to_ascii_uppercase().as_str() {
                                        "ERROR" => log_error(&full_stage, msg_txt),
                                        "WARN" => log_warn(&full_stage, msg_txt),
                                        _ => log_info(&full_stage, msg_txt),
                                    }
                                }
                            }
                            "vkm:open-log-file" => {
                                if let Some(p) = global_log_path() {
                                    let _ = reveal_log_file_in_os(p);
                                }
                            }
                            "sync-media-main" => {
                                if let Some(obj) = payload.as_object() {
                                    let mut r = rt.borrow_mut();
                                    for (k, v) in obj {
                                        r.tray_state_json[k] = v.clone();
                                    }
                                    if let Some(vol) = obj.get("volume").and_then(|v| v.as_f64()) {
                                        r.app_state.volume = vol;
                                    }
                                    if let Some(ai) = obj.get("auraIntensity").and_then(|v| v.as_f64()) {
                                        r.app_state.fx.vibrancy = (ai.round() as u8).clamp(10, 100);
                                    }
                                    let tc_clone = r.turbo_cache.clone();
                                    if let Some(ref mut smtc) = r.smtc {
                                        smtc.sync_from_media_payload(obj, &tc_clone, &proxy);
                                    }
                                    if let Some(ref tray) = tray_icon_handle {
                                        let t = r.tray_state_json["title"].as_str().unwrap_or("");
                                        let a = r.tray_state_json["artist"].as_str().unwrap_or("");
                                        let has_track = !t.is_empty() && t != "VK Музыка" && t != "VK Музыка готова";
                                        let tip = if has_track {
                                            if a.is_empty() { t.to_string() } else { format!("{a} — {t}") }
                                        } else {
                                            "VK Музыка".to_string()
                                        };
                                        let _ = tray.set_tooltip(Some(&tip));
                                    }
                                    if tray_popup_window.is_visible() {
                                        if let Ok(arg) = serde_json::to_string(&r.tray_state_json) {
                                            let _ = tray_webview.evaluate_script(&format!(
                                                "window.__vkmTraySync && window.__vkmTraySync({arg});"
                                            ));
                                        }
                                    }
                                }
                            }
                            "vkm:close-challenge-modal" => {
                                let _ = proxy.send_event(UserEvent::CloseChallengeModal { completed: false });
                            }
                            "vkm:check-updates" => {
                                emit_to_preload(
                                    &main_webview,
                                    "vkm:update-state",
                                    &json!({ "status": "checking", "currentVersion": APP_VERSION }),
                                );
                                let p = proxy.clone();
                                thread::spawn(move || match check_github_latest_release(APP_VERSION) {
                                    Ok(Some(info)) => {
                                        let state_msg = UpdateStatePayload {
                                            status: "available".to_string(),
                                            current_version: Some(info.current_version.clone()),
                                            latest_version: Some(info.latest_version.clone()),
                                            title: Some(info.title.clone()),
                                            notes: Some(info.notes.clone()),
                                            percent: None,
                                            message: None,
                                        };
                                        let _ = p.send_event(UserEvent::UpdateLatestInfo(Some(info)));
                                        let _ = p.send_event(UserEvent::UpdateState(state_msg));
                                    }
                                    Ok(None) => {
                                        let _ = p.send_event(UserEvent::UpdateState(UpdateStatePayload {
                                            status: "up-to-date".to_string(),
                                            current_version: Some(APP_VERSION.to_string()),
                                            latest_version: None,
                                            title: None,
                                            notes: None,
                                            percent: None,
                                            message: None,
                                        }));
                                    }
                                    Err(err) => {
                                        let _ = p.send_event(UserEvent::UpdateState(UpdateStatePayload {
                                            status: "error".to_string(),
                                            current_version: Some(APP_VERSION.to_string()),
                                            latest_version: None,
                                            title: None,
                                            notes: None,
                                            percent: None,
                                            message: Some(err),
                                        }));
                                    }
                                });
                            }
                            "vkm:install-update" => {
                                let (maybe_info, ud_dir, dl_flag) = {
                                    let r = rt.borrow();
                                    (
                                        r.latest_update.clone(),
                                        r.paths.portable_data_dir.clone(),
                                        r.update_downloading.clone(),
                                    )
                                };
                                let Some(info) = maybe_info else {
                                    emit_to_preload(
                                        &main_webview,
                                        "vkm:update-state",
                                        &json!({
                                            "status": "error",
                                            "currentVersion": APP_VERSION,
                                            "message": "Сначала выполните проверку обновлений."
                                        }),
                                    );
                                    return;
                                };
                                if dl_flag.swap(true, Ordering::SeqCst) {
                                    return;
                                }
                                let p = proxy.clone();
                                thread::spawn(move || {
                                    let latest_v = info.latest_version.clone();
                                    let p_prog = p.clone();
                                    let res = download_and_verify_installer(&info, &ud_dir, move |pct| {
                                        let _ = p_prog.send_event(UserEvent::UpdateState(
                                            UpdateStatePayload {
                                                status: "downloading".to_string(),
                                                current_version: None,
                                                latest_version: Some(latest_v.clone()),
                                                title: None,
                                                notes: None,
                                                percent: Some(pct),
                                                message: None,
                                            },
                                        ));
                                    });
                                    dl_flag.store(false, Ordering::SeqCst);
                                    match res {
                                        Ok(exe_path) => {
                                            let _ = p.send_event(UserEvent::UpdateState(
                                                UpdateStatePayload {
                                                    status: "installing".to_string(),
                                                    current_version: None,
                                                    latest_version: Some(info.latest_version.clone()),
                                                    title: None,
                                                    notes: None,
                                                    percent: Some(100),
                                                    message: None,
                                                },
                                            ));
                                            let _ = p.send_event(UserEvent::LaunchDownloadedUpdate {
                                                exe_path,
                                                latest_version: info.latest_version,
                                            });
                                        }
                                        Err(e) => {
                                            let _ = p.send_event(UserEvent::UpdateState(
                                                UpdateStatePayload {
                                                    status: "error".to_string(),
                                                    current_version: Some(APP_VERSION.to_string()),
                                                    latest_version: Some(info.latest_version),
                                                    title: None,
                                                    notes: None,
                                                    percent: None,
                                                    message: Some(e),
                                                },
                                            ));
                                        }
                                    }
                                });
                            }
                            _ => {}
                        }
                    } else if kind == "invoke" {
                        let req_id = msg.get("reqId").and_then(|v| v.as_u64()).unwrap_or(0);
                        match channel {
                            "sample-cover-colors" => {
                                let cover_url = payload.as_str().unwrap_or("").to_string();
                                if cover_url.is_empty() {
                                    deliver_rpc_reply(&main_webview, req_id, &Value::Null);
                                } else {
                                    let tc = rt.borrow().turbo_cache.clone();
                                    if let Some(hit) = tc.get_palette(&cover_url) {
                                        rt.borrow_mut().tray_state_json["palette"] = json!(hit);
                                        deliver_rpc_reply(&main_webview, req_id, &json!(hit));
                                    } else {
                                        let p = proxy.clone();
                                        thread::spawn(move || {
                                            let res = tc
                                                .fetch_or_cache_image(&cover_url)
                                                .and_then(|(_, _, pal)| pal);
                                            if let Some(colors) = res {
                                                let _ = p.send_event(UserEvent::PaletteSynced(colors));
                                                let _ = p.send_event(UserEvent::RpcReply {
                                                    req_id,
                                                    result: json!(colors),
                                                });
                                            } else {
                                                let _ = p.send_event(UserEvent::RpcReply {
                                                    req_id,
                                                    result: Value::Null,
                                                });
                                            }
                                        });
                                    }
                                }
                            }
                            "vkm:get-cache-stats" => {
                                let stats = rt.borrow().turbo_cache.get_cache_stats();
                                deliver_rpc_reply(&main_webview, req_id, &json!(stats));
                            }
                            "get-latest-mirror-bundle" => {
                                let tc = rt.borrow().turbo_cache.clone();
                                deliver_rpc_reply(
                                    &main_webview,
                                    req_id,
                                    &json!({
                                        "snapshots": tc.get_all_section_snapshots(),
                                        "cachedVkCss": tc.get_cached_vk_css()
                                    }),
                                );
                            }
                            "vkm:clear-cache" => {
                                let tc = rt.borrow().turbo_cache.clone();
                                let p = proxy.clone();
                                thread::spawn(move || {
                                    let after = tc.clear_all_caches();
                                    let _ = p.send_event(UserEvent::RpcReply {
                                        req_id,
                                        result: json!(after),
                                    });
                                });
                            }
                            "create-desktop-shortcut" => {
                                let mut created = false;
                                if let (Ok(exe), Some(up)) =
                                    (env::current_exe(), env::var_os("USERPROFILE").map(PathBuf::from))
                                {
                                    let work = exe.parent().unwrap_or(exe.as_path());
                                    let lnk = up.join("Desktop").join("VK Музыка.lnk");
                                    created = create_windows_shortcut(
                                        &lnk,
                                        &exe,
                                        work,
                                        "VK Музыка — Десктопный плеер",
                                    );
                                }
                                deliver_rpc_reply(&main_webview, req_id, &json!({ "created": created }));
                            }
                            "logout-vk" => {
                                {
                                    let mut r = rt.borrow_mut();
                                    r.challenge_open = false;
                                    r.app_state.user_id = None;
                                    r.app_state.last_track = None;
                                    r.app_state.webview_authenticated = false;
                                    r.app_state.save(&r.paths.state_file);
                                    let _ = r.turbo_cache.clear_all_caches();
                                    if let Ok(mut g) = r.nav_guard.lock() {
                                        g.clear_known_user_id();
                                    }
                                    if let Ok(mut im) = r.in_music_session.lock() {
                                        *im = false;
                                    };
                                }
                                let _ = challenge_webview.set_visible(false);
                                let _ = main_webview.clear_all_browsing_data();
                                let _ = main_webview.load_url("https://vk.ru/login");
                                deliver_rpc_reply(&main_webview, req_id, &json!({ "ok": true }));
                            }
                            _ => {
                                deliver_rpc_reply(&main_webview, req_id, &Value::Null);
                            }
                        }
                    }
                }

                UserEvent::RpcReply { req_id, result } => {
                    deliver_rpc_reply(&main_webview, req_id, &result);
                }

                UserEvent::PaletteSynced(colors) => {
                    let mut r = rt.borrow_mut();
                    r.tray_state_json["palette"] = json!(colors);
                    if tray_popup_window.is_visible() {
                        if let Ok(arg) = serde_json::to_string(&r.tray_state_json) {
                            let _ = tray_webview.evaluate_script(&format!(
                                "window.__vkmTraySync && window.__vkmTraySync({arg});"
                            ));
                        }
                    }
                }

                UserEvent::TrayClick(ev) => {
                    if let TrayIconEvent::Click {
                        button,
                        button_state: MouseButtonState::Up,
                        position,
                        ..
                    } = ev
                    {
                        match button {
                            MouseButton::Left => {
                                close_tray_popup(&tray_popup_window, &rt.borrow());
                                if main_window.is_visible() {
                                    enter_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                                } else {
                                    restore_from_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                                }
                            }
                            MouseButton::Right => {
                                if tray_popup_window.is_visible() {
                                    close_tray_popup(&tray_popup_window, &rt.borrow());
                                } else {
                                    emit_to_preload(&main_webview, "vkm:request-sync", &json!(true));
                                    let wa = get_primary_work_area();
                                    let scale: f64 = tray_popup_window.scale_factor();
                                    let pw = (288.0_f64 * scale).round() as i32;
                                    let ph = (352.0_f64 * scale).round() as i32;
                                    let cx = position.x.round() as i32;
                                    let cy = position.y.round() as i32;
                                    let x = (cx - pw / 2).clamp(wa.left + 10, wa.right - pw - 10);
                                    let y = (cy - ph - 12).clamp(wa.top + 10, wa.bottom - ph - 12);
                                    tray_popup_window.set_outer_position(PhysicalPosition::new(x, y));

                                    let open_flag = {
                                        let mut r = rt.borrow_mut();
                                        r.tray_state_json["windowVisible"] = json!(main_window.is_visible());
                                        if let Ok(arg) = serde_json::to_string(&r.tray_state_json) {
                                            let _ = tray_webview.evaluate_script(&format!(
                                                "window.__vkmTraySync && window.__vkmTraySync({arg});"
                                            ));
                                        }
                                        r.tray_popup_open_flag.store(true, Ordering::SeqCst);
                                        r.tray_popup_open_flag.clone()
                                    };

                                    tray_popup_window.set_visible(true);
                                    unsafe {
                                        SetForegroundWindow(tray_popup_window.hwnd() as HWND);
                                    }
                                    tray_popup_window.set_focus();

                                    spawn_tray_outside_click_watcher(
                                        tray_popup_window.hwnd() as isize,
                                        open_flag,
                                        proxy.clone(),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }

                UserEvent::CloseTrayPopup => {
                    close_tray_popup(&tray_popup_window, &rt.borrow());
                }

                UserEvent::TrayIpc(raw) => {
                    let Ok(msg) = serde_json::from_str::<Value>(&raw) else { return; };
                    let action = msg.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    match action {
                        "tray-ready" => {
                            let r = rt.borrow();
                            if let Ok(arg) = serde_json::to_string(&r.tray_state_json) {
                                let _ = tray_webview.evaluate_script(&format!(
                                    "window.__vkmTraySync && window.__vkmTraySync({arg});"
                                ));
                            }
                        }
                        "prev" | "toggle-play" | "next" | "toggle-like" => {
                            emit_to_preload(&main_webview, "vkm:command", &json!({ "type": action }));
                        }
                        "set-volume" => {
                            if let Some(v) = msg.get("value").and_then(|x| x.as_f64()) {
                                let cl = v.clamp(0.0, 1.0);
                                rt.borrow_mut().tray_state_json["volume"] = json!(cl);
                                emit_to_preload(
                                    &main_webview,
                                    "vkm:command",
                                    &json!({ "type": "set-volume", "volume": cl }),
                                );
                            }
                        }
                        "toggle-window" => {
                            close_tray_popup(&tray_popup_window, &rt.borrow());
                            if main_window.is_visible() {
                                enter_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                            } else {
                                restore_from_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                            }
                        }
                        "toggle-mini" => {
                            close_tray_popup(&tray_popup_window, &rt.borrow());
                            if !main_window.is_visible() {
                                restore_from_tray_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                            }
                            toggle_mini_mode(&main_window, &main_webview, &mut rt.borrow_mut());
                        }
                        "toggle-fx" => {
                            emit_to_preload(&main_webview, "vkm:command", &json!({ "type": "toggle-fx" }));
                        }
                        "close-menu" => {
                            close_tray_popup(&tray_popup_window, &rt.borrow());
                        }
                        "quit" => {
                            close_tray_popup(&tray_popup_window, &rt.borrow());
                            {
                                let r = rt.borrow();
                                r.app_state.save(&r.paths.state_file);
                            }
                            *control_flow = ControlFlow::Exit;
                        }
                        _ => {}
                    }
                }

                UserEvent::SmtcControl(cmd) => {
                    emit_to_preload(&main_webview, "vkm:command", &json!({ "type": cmd }));
                }

                UserEvent::SmtcThumbnailReady { seq, stream_ref } => {
                    if let Some(ref smtc) = rt.borrow().smtc {
                        smtc.apply_thumbnail(seq, stream_ref);
                    }
                }

                UserEvent::UpdateState(payload) => {
                    emit_to_preload(&main_webview, "vkm:update-state", &json!(payload));
                }

                UserEvent::UpdateLatestInfo(info) => {
                    rt.borrow_mut().latest_update = info;
                }

                UserEvent::LaunchDownloadedUpdate { exe_path, latest_version } => {
                    let (app_root, is_inst) = {
                        let r = rt.borrow();
                        r.app_state.save(&r.paths.state_file);
                        (r.paths.app_root_dir.clone(), r.paths.is_installed_build)
                    };
                    let root_str = app_root.to_string_lossy().to_ascii_lowercase();
                    let in_cargo_target = root_str.contains("\\target\\debug") || root_str.contains("\\target\\release");
                    let pass_dir = if is_inst || !in_cargo_target {
                        Some(app_root.as_path())
                    } else {
                        None
                    };
                    let is_portable = !is_inst && !in_cargo_target;

                    // Освобождаем иконку трея, скрываем окна и закрываем мьютекс ПЕРЕД запуском установщика,
                    // чтобы перезапущенный VK Music.exe гарантированно стартовал с первой же миллисекунды!
                    let _ = tray_icon_handle.take();
                    close_tray_popup(&tray_popup_window, &rt.borrow());
                    main_window.set_visible(false);
                    close_mutex_atomically(&mutex_holder);

                    match spawn_auto_update(&exe_path, pass_dir, is_portable) {
                        Ok(()) => {
                            std::process::exit(0);
                        }
                        Err(e) => {
                            if let Some(h) = acquire_single_instance_mutex(false) {
                                mutex_holder.store(h as isize, Ordering::SeqCst);
                            }
                            main_window.set_visible(true);
                            emit_to_preload(
                                &main_webview,
                                "vkm:update-state",
                                &json!({
                                    "status": "error",
                                    "currentVersion": APP_VERSION,
                                    "latestVersion": latest_version,
                                    "message": e
                                }),
                            );
                        }
                    }
                }

                UserEvent::RunSelfTestStep(step) => {
                    run_e2e_self_test_step(
                        step,
                        &main_window,
                        &main_webview,
                        &challenge_webview,
                        &mut rt.borrow_mut(),
                        proxy.clone(),
                    );
                }

                UserEvent::SelfTestCompleted(result) => {
                    if let Some(ref d) = custom_test_dir {
                        let _ = fs::remove_dir_all(d);
                    }
                    close_mutex_atomically(&mutex_holder);
                    match result {
                        Ok(()) => {
                            println!("ALL RUST v2.0 E2E SELF-TESTS PASSED!");
                            std::process::exit(0);
                        }
                        Err(e) => {
                            eprintln!("RUST E2E SELF-TEST FAILED: {e}");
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

fn close_tray_popup(tray_popup_window: &Window, r: &PlayerRuntime) {
    r.tray_popup_open_flag.store(false, Ordering::SeqCst);
    tray_popup_window.set_visible(false);
}

fn enter_tray_mode(main_window: &Window, main_webview: &WebView, r: &mut PlayerRuntime) {
    // Скрываем нативное окно ОС, НО оставляем дочерний WebView активным внутри скрытого окна,
    // чтобы React/MediaSession ВК мгновенно обновляли треки и обложки в трее (наши 2D-холсты и CSS засыпают через vkm:visibility -> 0% ЦП/ГП!).
    log_info("TRAY", "Entering background tray sleep mode");
    main_window.set_visible(false);
    emit_to_preload(main_webview, "vkm:visibility", &json!({ "hidden": true, "traySleep": true }));
    r.tray_state_json["windowVisible"] = json!(false);
    r.app_state.save(&r.paths.state_file);
}

fn restore_from_tray_mode(main_window: &Window, main_webview: &WebView, r: &mut PlayerRuntime) {
    log_info("TRAY", "Restoring player window from background tray mode");
    let _ = main_webview.set_visible(true);
    main_window.set_visible(true);
    main_window.set_minimized(false);
    let phys = main_window.inner_size();
    if phys.width > 0 && phys.height > 0 {
        let _ = main_webview.set_bounds(WryRect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(phys.width, phys.height).into(),
        });
    }
    main_window.set_focus();
    emit_to_preload(main_webview, "vkm:visibility", &json!({ "hidden": false, "traySleep": false }));
    emit_to_preload(main_webview, "vkm:request-sync", &json!(true));
    r.tray_state_json["windowVisible"] = json!(true);
}

fn toggle_mini_mode(main_window: &Window, main_webview: &WebView, r: &mut PlayerRuntime) {
    r.is_mini_mode = !r.is_mini_mode;
    r.tray_state_json["isMiniMode"] = json!(r.is_mini_mode);
    if r.is_mini_mode {
        if main_window.is_maximized() {
            main_window.set_maximized(false);
        }
        main_window.set_resizable(true);
        main_window.set_min_inner_size(Some(LogicalSize::new(400.0, 154.0)));
        main_window.set_always_on_top(true);
        main_window.set_inner_size(LogicalSize::new(404.0, 156.0));
        main_window.set_resizable(false);
    } else {
        main_window.set_resizable(true);
        main_window.set_always_on_top(false);
        main_window.set_min_inner_size(Some(LogicalSize::new(480.0, 420.0)));
        main_window.set_inner_size(r.normal_size);
    }
    emit_to_preload(main_webview, "vkm:mini-mode", &json!(r.is_mini_mode));
}

/// Полный 8-этапный E2E-тест эталонного интерфейса v1.1.0 на движке Rust (`--self-test`).
fn run_e2e_self_test_step(
    step: u8,
    main_window: &Window,
    main_webview: &WebView,
    challenge_webview: &WebView,
    rt: &mut PlayerRuntime,
    proxy: EventLoopProxy<UserEvent>,
) {
    match step {
        1 => {
            // Тест 1: Эталонная оболочка #vkm-neon-shell, отсутствие Очереди ВК, скрытие Переноса, двойной буфер обложки
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const host = document.getElementById('vkm-neon-shell');
                        if (!host || !host.shadowRoot) return JSON.stringify({ err: 'no-shell' });
                        const sr = host.shadowRoot;
                        return JSON.stringify({
                            hasQueueBtn: !!sr.getElementById('c-queue'),
                            hasFakeHeroMix: !!sr.getElementById('hero-mix'),
                            hasDualCover: !!(sr.getElementById('p-cover-a') && sr.getElementById('p-cover-b')),
                            transferDisp: getComputedStyle(document.getElementById('btn-transfer')).display,
                            hasWin10Class: sr.querySelector('.shell').classList.contains('win10')
                        });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 1 JSON: {unq}"))));
                            return;
                        };
                        if v["hasQueueBtn"] != json!(false) || v["hasFakeHeroMix"] != json!(false) {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err("Unexpected queue or fake hero-mix".into())));
                            return;
                        }
                        if v["hasDualCover"] != json!(true) || v["transferDisp"] != json!("none") || v["hasWin10Class"] != json!(true) {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 1 UI check failed: {v}"))));
                            return;
                        }
                        let _ = p.send_event(UserEvent::RunSelfTestStep(2));
                    },
                )
                .unwrap();
        }
        2 => {
            // Тест 2: Мини-плеер поверх окон + плашка обновления 64% + Лайк + удержание Shuffle после клика на трек
            toggle_mini_mode(main_window, main_webview, rt);
            emit_to_preload(
                main_webview,
                "vkm:update-state",
                &json!({
                    "status": "downloading",
                    "latestVersion": "2.1.0",
                    "percent": 64
                }),
            );
            emit_to_preload(main_webview, "vkm:command", &json!({ "type": "toggle-like" }));
            emit_to_preload(main_webview, "vkm:command", &json!({ "type": "toggle-shuffle" }));

            let p = proxy.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                let _ = p.send_event(UserEvent::RunSelfTestStep(3));
            });
        }
        3 => {
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const sr = document.getElementById('vkm-neon-shell').shadowRoot;
                        const htmlOv = getComputedStyle(document.documentElement).overflow;
                        const spaDisp = getComputedStyle(document.getElementById('spa_root')).display;
                        const ambDisp = getComputedStyle(document.getElementById('vkm-ambient-bg')).display;
                        const waveDisp = getComputedStyle(sr.getElementById('wave-canvas')).display;
                        const updFill = sr.getElementById('ub-prog-fill').style.width;
                        document.querySelector('#track-2 [role="button"]').click();
                        return JSON.stringify({ htmlOv, spaDisp, ambDisp, waveDisp, updFill });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 3 JSON: {unq}"))));
                            return;
                        };
                        if v["htmlOv"] != json!("hidden")
                            || v["spaDisp"] != json!("none")
                            || v["ambDisp"] != json!("block")
                            || v["waveDisp"] != json!("block")
                            || v["updFill"] != json!("64%")
                        {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 3 check failed: {v}"))));
                            return;
                        }
                        let p2 = p.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(550));
                            let _ = p2.send_event(UserEvent::RunSelfTestStep(4));
                        });
                    },
                )
                .unwrap();
        }
        4 => {
            // Тест 4:
            //  - Умная дифф-подгрузка (.vkm-smart-added ТОЛЬКО у нового трека #track-2)
            //  - Стресс-тест гонки MediaSession -> audio.loadstart -> loadedmetadata (НЕ откатывает обложку к прошлому треку или decoy-inline!)
            //  - Переключение на трек БЕЗ обложки (#track-1) обязано сбросить старую зеленую обложку и вернуть нейтральную палитру!
            //  - Плашка выбора обновления (status: "available" -> спрашивает пользователя "Установить и перезапустить")
            toggle_mini_mode(main_window, main_webview, rt);
            let before = rt.turbo_cache.get_cache_stats();
            let after = rt.turbo_cache.clear_all_caches();
            if after.bytes >= before.bytes || rt.turbo_cache.turbo_dir().join("selftest_audio.bin").exists() {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err("TurboCache clear failed".into())));
                return;
            }
            emit_to_preload(
                main_webview,
                "vkm:update-state",
                &json!({
                    "status": "available",
                    "currentVersion": APP_VERSION,
                    "latestVersion": "2.1.0",
                    "notes": "Тестовое обновление"
                }),
            );

            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const sr = document.getElementById('vkm-neon-shell').shadowRoot;
                        const track1Animated = document.getElementById('track-1').classList.contains('vkm-smart-added');
                        const track2Animated = document.getElementById('track-2').classList.contains('vkm-smart-added');
                        const mirrorUnmounted = !document.getElementById('vkm-dom-mirror');

                        // 1. Воспроизводим точную реальную гонку ВК: MediaSession ставится при клике, а через мгновение стреляет audio loadstart + loadedmetadata!
                        const t2Src = document.getElementById('t2-cov').src;
                        navigator.mediaSession.metadata = new MediaMetadata({
                            title: 'Track Two',
                            artist: 'Emerald Synth',
                            artwork: [{ src: t2Src, sizes: '160x160', type: 'image/png' }]
                        });
                        const a = new Audio();
                        a.dispatchEvent(new Event('loadstart'));
                        a.dispatchEvent(new Event('loadedmetadata'));

                        // Имитируем быстрые переключения Главная <-> Моя музыка и клик по ссылке артиста другого трека
                        document.getElementById('t1-artist-link').click();
                        sr.querySelector('.nav-btn[data-sec="all"]').click();
                        sr.querySelector('.nav-btn[data-sec="general"]').click();

                        const stayedSettled = document.documentElement.classList.contains('vkm-content-settled');
                        const titleAfterLoadstart = sr.getElementById('p-title').textContent;
                        const palAfterT2 = window.__vkmDebugPalette ? window.__vkmDebugPalette() : null;
                        const targetG = palAfterT2 && palAfterT2.target ? palAfterT2.target[0][1] : 0;
                        const targetR = palAfterT2 && palAfterT2.target ? palAfterT2.target[0][0] : 255;

                        // 2. Теперь кликаем на трек БЕЗ обложки (#track-1) — старая обложка НЕ должна зацикливаться, и сразу включается индикатор загрузки!
                        document.querySelector('#track-1 [role="button"]').click();
                        const loadingShownOnSwitch = sr.getElementById('c-play').classList.contains('loading');
                        const coverClearedOnCoverless =
                            !sr.getElementById('p-cover-a').classList.contains('visible') &&
                            !sr.getElementById('p-cover-b').classList.contains('visible');
                        const palAfterCoverless = window.__vkmDebugPalette ? window.__vkmDebugPalette() : null;
                        const resetToNeutralB = palAfterCoverless && palAfterCoverless.target ? palAfterCoverless.target[0][2] : 0;

                        // 3. Проверяем ползунок «Сочность градиента» (#aura-range): обязан менять прозрачность И фона приложения, И нижних аудио-волн!
                        const auraInp = sr.getElementById('aura-range');
                        auraInp.value = '20';
                        auraInp.dispatchEvent(new Event('input', { bubbles: true }));
                        const ambOp20 = parseFloat(document.getElementById('vkm-ambient-bg').style.opacity || '0');
                        const waveOp20 = parseFloat(sr.getElementById('wave-canvas').style.opacity || '0');
                        auraInp.value = '100';
                        auraInp.dispatchEvent(new Event('input', { bubbles: true }));
                        const ambOp100 = parseFloat(document.getElementById('vkm-ambient-bg').style.opacity || '0');
                        const waveOp100 = parseFloat(sr.getElementById('wave-canvas').style.opacity || '0');
                        const vibrancyAffectsBoth = ambOp100 > ambOp20 + 0.3 && waveOp100 > waveOp20 + 0.4;

                        // 4. Подготавливаем <audio> для проверки перетаскивания таймлайна, снятия спиннера на playing и переключения VK Микс / трея БЕЗ клика по строке!
                        window.__selftestAudio = a;
                        Object.defineProperty(a, 'duration', { value: 200, configurable: true });
                        a.currentTime = 12;
                        a.dispatchEvent(new Event('loadedmetadata'));
                        a.dispatchEvent(new Event('playing'));

                        // Имитируем запуск «Слушать VK Микс» и смену трека кнопкой «Вперёд» (мутация верхней полосы ВК без клика по списку треков!)
                        let rowClicksDuringMixNext = 0;
                        document.getElementById('track-1').addEventListener('click', () => { rowClicksDuringMixNext++; });
                        document.getElementById('track-2').addEventListener('click', () => { rowClicksDuringMixNext++; });
                        window.__getMixRowClicks = () => rowClicksDuringMixNext;
                        document.getElementById('mock-vkmix-btn').click();
                        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'next' } }));
                        const inlineSpan = document.querySelector('#dup-top-player span');
                        if (inlineSpan) inlineSpan.textContent = 'VK Mix Wave Track';
                        a.dispatchEvent(new Event('playing'));

                        // 5. Проверяем плашку запроса обновления с кнопкой «Установить и перезапустить»
                        const updPromptVisible = !sr.getElementById('update-banner').classList.contains('hidden');
                        const updBtnText = sr.getElementById('ub-install').textContent;

                        const addClicks = window.__stats.inlineAddClicks;
                        const shufActive = document.getElementById('vk-shuf-btn').getAttribute('data-testactive');
                        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'set-volume', volume: 0.43 } }));
                        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'toggle-repeat' } }));
                        a.volume = 1.0;

                        return JSON.stringify({
                            track1Animated,
                            track2Animated,
                            mirrorUnmounted,
                            stayedSettled,
                            titleAfterLoadstart,
                            loadingShownOnSwitch,
                            vibrancyAffectsBoth,
                            coverClearedOnCoverless,
                            resetToNeutralB,
                            updPromptVisible,
                            updBtnText,
                            addClicks,
                            shufActive,
                            loopFlag: a.loop,
                            gain: Number(a.volume.toFixed(4)),
                            targetG,
                            targetR
                        });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 4 JSON: {unq}"))));
                            return;
                        };
                        if v["track1Animated"] != json!(false)
                            || v["track2Animated"] != json!(true)
                            || v["mirrorUnmounted"] != json!(true)
                            || v["stayedSettled"] != json!(true)
                            || v["titleAfterLoadstart"] != json!("Track Two")
                            || v["loadingShownOnSwitch"] != json!(true)
                            || v["vibrancyAffectsBoth"] != json!(true)
                            || v["coverClearedOnCoverless"] != json!(true)
                            || v["resetToNeutralB"] != json!(255)
                            || v["updPromptVisible"] != json!(true)
                            || v["updBtnText"] != json!("Установить и перезапустить")
                        {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 4 regression check failed: {v}"))));
                            return;
                        }
                        if v["addClicks"] != json!(1) || v["shufActive"] != json!("true") || v["loopFlag"] != json!(true) {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 4 audio/shuffle failed: {v}"))));
                            return;
                        }
                        let tg = v["targetG"].as_i64().unwrap_or(0);
                        let tr = v["targetR"].as_i64().unwrap_or(255);
                        if tg < 190 || tg <= tr {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Cover palette did not change to green: {v}"))));
                            return;
                        }
                        let gain = v["gain"].as_f64().unwrap_or(0.0);
                        if (gain - 0.1849).abs() > 0.002 {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Volume hook failed: {gain}"))));
                            return;
                        }
                        let p2 = p.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(160));
                            let _ = p2.send_event(UserEvent::RunSelfTestStep(10));
                        });
                    },
                )
                .unwrap();
        }
        10 => {
            // Тест 10 (v2.0.4):
            //  - Подтверждаем, что смена трека в VK Микс / через кнопки Вперёд-Назад обновила название И в плеере, И в Rust tray_state_json БЕЗ клика по строке!
            //  - Подтверждаем, что спиннер загрузки снялся после playing
            //  - Проверяем ведение ползунка таймлайна мышкой (pointerdown -> pointermove -> pointerup)
            //  - Проверяем in-place мутацию MediaMetadata.prototype.title (как делает SMTC/плеер ВК)
            let tray_title_after_mix = rt.tray_state_json["title"].as_str().unwrap_or("").to_string();
            if tray_title_after_mix != "VK Mix Wave Track" {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "Tray title did not sync on non-row VK Mix switch: got '{tray_title_after_mix}'"
                ))));
                return;
            }
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const sr = document.getElementById('vkm-neon-shell').shadowRoot;
                        const uiTitle = sr.getElementById('p-title').textContent;
                        const loadingCleared = !sr.getElementById('c-play').classList.contains('loading');
                        const mixRowClicks = window.__getMixRowClicks ? window.__getMixRowClicks() : 99;

                        // Перетаскиваем ползунок таймлайна с 10% до 50% длительности (200 сек -> 100 сек = 1:40)
                        const bar = sr.getElementById('seek-bar');
                        const rect = bar.getBoundingClientRect();
                        const xStart = rect.left + rect.width * 0.10;
                        const xMid = rect.left + rect.width * 0.50;
                        const yMid = rect.top + rect.height * 0.50;
                        bar.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 1, clientX: xStart, clientY: yMid }));
                        window.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, button: 0, pointerId: 1, clientX: xMid, clientY: yMid }));
                        const draggingClassActive = bar.classList.contains('dragging');
                        const timeDuringDrag = sr.getElementById('t-cur').textContent;
                        window.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, button: 0, pointerId: 1, clientX: xMid, clientY: yMid }));
                        const audioSeekedTo = window.__selftestAudio ? window.__selftestAudio.currentTime : -1;

                        // Теперь имитируем in-place мутацию свойств MediaMetadata (без пересоздания объекта!)
                        const md = new MediaMetadata({ title: 'Initial MD', artist: 'Artist A', artwork: [] });
                        navigator.mediaSession.metadata = md;
                        md.title = 'InPlace Switched Song';
                        md.artist = 'SMTC Artist';

                        return JSON.stringify({
                            uiTitle,
                            loadingCleared,
                            mixRowClicks,
                            draggingClassActive,
                            timeDuringDrag,
                            audioSeekedTo
                        });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 10 JSON: {unq}"))));
                            return;
                        };
                        let seeked_t = v["audioSeekedTo"].as_f64().unwrap_or(-1.0);
                        if v["uiTitle"] != json!("VK Mix Wave Track")
                            || v["loadingCleared"] != json!(true)
                            || v["mixRowClicks"] != json!(0)
                            || v["draggingClassActive"] != json!(true)
                            || v["timeDuringDrag"] != json!("1:40")
                            || (seeked_t - 100.0).abs() > 2.5
                        {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 10 v2.0.4 check failed: {v}"))));
                            return;
                        }
                        let p2 = p.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(120));
                            let _ = p2.send_event(UserEvent::RunSelfTestStep(11));
                        });
                    },
                )
                .unwrap();
        }
        11 => {
            let tray_title_inplace = rt.tray_state_json["title"].as_str().unwrap_or("").to_string();
            if tray_title_inplace != "InPlace Switched Song" {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(format!(
                    "In-place MediaMetadata mutation did not sync to tray: got '{tray_title_inplace}'"
                ))));
                return;
            }
            if rt.smtc.is_none() {
                let _ = proxy.send_event(UserEvent::SelfTestCompleted(Err(
                    "Native WinRT SmtcManager failed to initialize in self-test!".into(),
                )));
                return;
            }
            // Уводим плеер в фоновый режим системного трея для проверки отсутствия зависания rAF и таймлайна
            enter_tray_mode(main_window, main_webview, rt);
            let p = proxy.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(120));
                let _ = p.send_event(UserEvent::RunSelfTestStep(12));
            });
        }
        12 => {
            // Имитируем подмену <audio> через document.createElement('audio') во время долгой работы в трее, затем пробуждаем окно
            let _ = main_webview.evaluate_script(
                r#"
                (() => {
                    const swapped = document.createElement('audio');
                    let internalTime = 42;
                    let syncMutated = false;
                    Object.defineProperty(swapped, 'duration', { configurable: true, get: () => 240 });
                    Object.defineProperty(swapped, 'paused', { configurable: true, get: () => false });
                    Object.defineProperty(swapped, 'ended', { configurable: true, get: () => false });
                    Object.defineProperty(swapped, 'readyState', { configurable: true, get: () => 4 });
                    Object.defineProperty(swapped, 'currentSrc', { configurable: true, get: () => 'blob:https://vk.ru/mse-test' });
                    Object.defineProperty(swapped, 'currentTime', {
                        configurable: true,
                        get: () => internalTime,
                        set: (v) => { syncMutated = true; internalTime = v; }
                    });
                    window.__swappedTrayAudio = swapped;
                    window.__getMseSyncMutated = () => syncMutated;
                    window.__resetMseSyncMutated = () => { syncMutated = false; };
                    window.__lastSeekToArg = -1;
                    navigator.mediaSession.setActionHandler('seekto', (d) => {
                        window.__lastSeekToArg = d && typeof d.seekTime === 'number' ? d.seekTime : -2;
                    });
                    document.body.appendChild(swapped);
                    swapped.dispatchEvent(new Event('playing', { bubbles: false }));
                    swapped.dispatchEvent(new Event('timeupdate', { bubbles: false }));
                })();
                "#,
            );
            restore_from_tray_mode(main_window, main_webview, rt);
            let p = proxy.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(180));
                let _ = p.send_event(UserEvent::RunSelfTestStep(13));
            });
        }
        13 => {
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const sr = document.getElementById('vkm-neon-shell').shadowRoot;
                        const rafAlive = !!(window.__vkmShellRef && window.__vkmShellRef.isVisualLoopRunning());
                        const timeAfterTrayWake = sr.getElementById('t-cur').textContent;

                        // Проверяем перемотку на потоке MSE (blob:) при наличии vkHandlers.seekto:
                        // должен вызываться ТОЛЬКО seekto без синхронной записи в audio.currentTime!
                        window.__resetMseSyncMutated();
                        const bar = sr.getElementById('seek-bar');
                        const rect = bar.getBoundingClientRect();
                        const xTarget = rect.left + rect.width * 0.50;
                        const yMid = rect.top + rect.height * 0.50;
                        bar.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 2, clientX: xTarget, clientY: yMid }));
                        window.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, button: 0, pointerId: 2, clientX: xTarget, clientY: yMid }));
                        const seekHandlerTime = window.__lastSeekToArg;
                        const syncMutatedDuringMseSeek = window.__getMseSyncMutated();
                        const uiTimeOptimistic = sr.getElementById('t-cur').textContent;

                        // Проверяем бета-маркировку, стеклянный стиль и экран диагностики ошибок с анимированным логотипом
                        const betaBadge = sr.getElementById('tb-beta-pill') ? sr.getElementById('tb-beta-pill').textContent : '';
                        const verLabel = sr.getElementById('sp-ver-label') ? sr.getElementById('sp-ver-label').textContent : '';
                        const hasOpenLogBtn = !!sr.getElementById('sp-open-log');
                        const titlebarBlur = getComputedStyle(sr.querySelector('.titlebar')).backdropFilter || getComputedStyle(sr.querySelector('.titlebar')).webkitBackdropFilter || '';

                        window.__vkmShellRef.showCurtainDiagnosticError('Сбой теста', 'Тестовая причина ошибки');
                        const errVisible = !sr.getElementById('cc-err-box').classList.contains('hidden');
                        const errReasonTxt = sr.getElementById('cc-err-reason').textContent;
                        const hasLogoBars = sr.querySelectorAll('#cc-logo-orb .vkm-logo-squircle i').length === 5;
                        window.__vkmShellRef.setCurtainSettled(true);

                        return JSON.stringify({
                            rafAlive,
                            timeAfterTrayWake,
                            seekHandlerTime,
                            syncMutatedDuringMseSeek,
                            uiTimeOptimistic,
                            betaBadge,
                            verLabel,
                            hasOpenLogBtn,
                            hasGlassBlur: titlebarBlur.includes('blur'),
                            errVisible,
                            errReasonTxt,
                            hasLogoBars
                        });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 13 JSON: {unq}"))));
                            return;
                        };
                        let st = v["seekHandlerTime"].as_f64().unwrap_or(-1.0);
                        if v["rafAlive"] != json!(true)
                            || v["timeAfterTrayWake"] != json!("0:42")
                            || (st - 120.0).abs() > 2.5
                            || v["syncMutatedDuringMseSeek"] != json!(false)
                            || v["uiTimeOptimistic"] != json!("2:00")
                            || v["betaBadge"] != json!("BETA")
                            || !v["verLabel"].as_str().unwrap_or("").contains("beta")
                            || v["hasOpenLogBtn"] != json!(true)
                            || v["hasGlassBlur"] != json!(true)
                            || v["errVisible"] != json!(true)
                            || v["errReasonTxt"] != json!("Тестовая причина ошибки")
                            || v["hasLogoBars"] != json!(true)
                        {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!(
                                "Step 13 v2.0.5-beta verification failed: {v}"
                            ))));
                            return;
                        }
                        let _ = p.send_event(UserEvent::RunSelfTestStep(5));
                    },
                )
                .unwrap();
        }
        5 => {
            // Тест 5: Внутренняя модальная плашка «Подтвердите, что вы не робот» строго внутри интерфейса плеера (без вылета из аккаунта!)
            let _ = proxy.send_event(UserEvent::OpenChallengePopup(
                "http://vkm.localhost/challenge.html".to_string(),
            ));
            let p = proxy.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(320));
                let _ = p.send_event(UserEvent::RunSelfTestStep(6));
            });
        }
        6 => {
            let p = proxy.clone();
            challenge_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const rawHeaderDisp = getComputedStyle(document.getElementById('raw-vk-header')).display;
                        const modalBg = getComputedStyle(document.getElementById('ch-card')).borderRadius;
                        window.close();
                        return JSON.stringify({ rawHeaderDisp, modalBg });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 6 JSON: {unq}"))));
                            return;
                        };
                        if v["rawHeaderDisp"] != json!("none") || v["modalBg"] != json!("20px") {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Challenge CSS failed: {v}"))));
                            return;
                        }
                        let p2 = p.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(180));
                            let _ = p2.send_event(UserEvent::RunSelfTestStep(7));
                        });
                    },
                )
                .unwrap();
        }
        7 => {
            // Проверяем, что после подтверждения плашка закрылась и показала тост «Проверка успешно пройдена!», после чего тестируем экран QR-входа
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const sr = document.getElementById('vkm-neon-shell').shadowRoot;
                        return JSON.stringify({
                            backdropHidden: sr.getElementById('challenge-backdrop').classList.contains('hidden'),
                            toastTxt: sr.getElementById('toast').textContent
                        });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 7 JSON: {unq}"))));
                            return;
                        };
                        if v["backdropHidden"] != json!(true) || v["toastTxt"] != json!("Проверка успешно пройдена!") {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Challenge close check failed: {v}"))));
                            return;
                        }
                        // Переходим на офлайн-оболочку для проверки мгновенного показа кэшированных баннеров/треков и анимированного баннера офлайна!
                        let _ = p.send_event(UserEvent::MainNavigateTo("http://vkm.localhost/offline-shell".into()));
                        let p2 = p.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(360));
                            let _ = p2.send_event(UserEvent::RunSelfTestStep(8));
                        });
                    },
                )
                .unwrap();
        }
        8 => {
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const sr = document.getElementById('vkm-neon-shell').shadowRoot;
                        const obHidden = sr.getElementById('offline-banner').classList.contains('hidden-state');
                        const obTitle = sr.getElementById('ob-title').textContent;
                        const mir = document.getElementById('vkm-dom-mirror');
                        const stageHtml = mir ? mir.innerHTML : '';
                        const mirBox = document.getElementById('mir-test-box');
                        const mirMinH = mirBox ? getComputedStyle(mirBox).minHeight : '';
                        const curtainSettled = sr.getElementById('content-curtain').classList.contains('settled');
                        const lastSongTitle = sr.getElementById('p-title').textContent;
                        return JSON.stringify({
                            obHidden,
                            obTitle,
                            curtainSettled,
                            mirMinH,
                            hasCachedPlaylist: stageHtml.includes('Cached Synthwave'),
                            hasCachedTrack: stageHtml.includes('Cached Track One'),
                            lastSongTitle
                        });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 8 JSON: {unq}"))));
                            return;
                        };
                        if v["obHidden"] != json!(false)
                            || v["obTitle"] != json!("Нет подключения к интернету")
                            || v["curtainSettled"] != json!(true)
                            || v["mirMinH"] != json!("42px")
                            || v["hasCachedPlaylist"] != json!(true)
                            || v["hasCachedTrack"] != json!(true)
                            || v["lastSongTitle"] != json!("Cached Last Song")
                        {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Offline cache mirror check failed: {v}"))));
                            return;
                        }
                        let _ = p.send_event(UserEvent::MainNavigateTo("http://vkm.localhost/login".into()));
                        let p2 = p.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(350));
                            let _ = p2.send_event(UserEvent::RunSelfTestStep(9));
                        });
                    },
                )
                .unwrap();
        }
        9 => {
            let p = proxy.clone();
            main_webview
                .evaluate_script_with_callback(
                    r#"
                    (() => {
                        const hasPlayerShellOnLogin = !!document.getElementById('vkm-neon-shell');
                        const hasCleanAuthBar = !!document.getElementById('vkm-auth-titlebar');
                        const qrVisible = getComputedStyle(document.getElementById('vkid-wrap')).display !== 'none';
                        return JSON.stringify({ hasPlayerShellOnLogin, hasCleanAuthBar, qrVisible });
                    })()
                    "#,
                    move |res| {
                        let unq: String = serde_json::from_str(&res).unwrap_or(res);
                        let Ok(v) = serde_json::from_str::<Value>(&unq) else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Step 9 JSON: {unq}"))));
                            return;
                        };
                        if v["hasPlayerShellOnLogin"] != json!(false) {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err("Player bar must NOT render on login screen!".into())));
                            return;
                        }
                        if v["hasCleanAuthBar"] != json!(true) || v["qrVisible"] != json!(true) {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!("Login screen check failed: {v}"))));
                            return;
                        }
                        let Some(log_path) = global_log_path() else {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err("global_log_path missing".into())));
                            return;
                        };
                        let log_txt = fs::read_to_string(log_path).unwrap_or_default();
                        if !log_txt.contains("[BOOT]")
                            || !log_txt.contains("[SMTC]")
                            || !log_txt.contains("[TRAY]")
                            || !log_txt.contains("[JS:SEEK]")
                        {
                            let _ = p.send_event(UserEvent::SelfTestCompleted(Err(format!(
                                "Diagnostic log missing expected stage entries! Log content:\n{log_txt}"
                            ))));
                            return;
                        }
                        let _ = p.send_event(UserEvent::SelfTestCompleted(Ok(())));
                    },
                )
                .unwrap();
        }
        _ => {}
    }
}
