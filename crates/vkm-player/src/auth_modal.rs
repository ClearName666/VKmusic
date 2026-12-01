use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Instant;

use tao::dpi::LogicalSize;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use vkm_core::logger::{log_info, log_warn};
use vkm_core::session_vault::StoredCookie;
use vkm_core::state::AppPaths;
use vkm_core::vk_api::CHROME_UA;
use wry::{PageLoadEvent, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

use crate::{apply_dwm_window_theme, trim_process_memory, UserEvent};

const AUTH_WEBVIEW_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,HardwareMediaKeyHandling,SystemMediaTransportControls --autoplay-policy=user-gesture-required";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthModalMode {
    SilentCookieMigration,
    InteractiveLogin,
    SecurityChallenge { url: String },
}

pub struct EphemeralAuthModal {
    pub mode: AuthModalMode,
    pub window: Window,
    pub webview: WebView,
    pub _web_context: WebContext,
    pub created_at: Instant,
}

impl EphemeralAuthModal {
    pub fn open(
        mode: AuthModalMode,
        elwt: &EventLoopWindowTarget<UserEvent>,
        paths: &AppPaths,
        is_win11: bool,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        let _ = fs::create_dir_all(&paths.webview_data_dir);
        let is_silent = matches!(mode, AuthModalMode::SilentCookieMigration);
        let (w, h, title, start_url) = match &mode {
            AuthModalMode::SilentCookieMigration => (
                12.0,
                12.0,
                "VK Музыка",
                "about:blank".to_string(),
            ),
            AuthModalMode::InteractiveLogin => (
                480.0,
                650.0,
                "Вход в VK Музыку",
                "https://vk.ru/audios0".to_string(),
            ),
            AuthModalMode::SecurityChallenge { url } => (
                480.0,
                560.0,
                "Проверка безопасности ВК",
                url.clone(),
            ),
        };

        let win = WindowBuilder::new()
            .with_title(title)
            .with_inner_size(LogicalSize::new(w, h))
            .with_visible(!is_silent)
            .with_resizable(!is_silent)
            .with_always_on_top(!is_silent)
            .build(elwt)
            .map_err(|e| format!("Auth WindowBuilder failed: {e}"))?;

        if !is_silent {
            use tao::platform::windows::WindowExtWindows;
            apply_dwm_window_theme(win.hwnd() as _, is_win11, true);
        }

        let mut web_context = WebContext::new(Some(paths.webview_data_dir.clone()));
        let proxy_load = proxy.clone();
        let webview = WebViewBuilder::with_web_context(&mut web_context)
            .with_user_agent(CHROME_UA)
            .with_additional_browser_args(AUTH_WEBVIEW_ARGS)
            .with_url(&start_url)
            .with_on_page_load_handler(move |ev, url| {
                if matches!(ev, PageLoadEvent::Finished) {
                    let _ = proxy_load.send_event(UserEvent::AuthModalPageLoaded(url));
                }
            })
            .build(&win)
            .map_err(|e| format!("Auth WebViewBuilder failed: {e}"))?;

        log_info("AUTH_MODAL", format!("Opened ephemeral WebView2 modal mode={mode:?}"));

        Ok(Self {
            mode,
            window: win,
            webview,
            _web_context: web_context,
            created_at: Instant::now(),
        })
    }

    /// Извлекает все куки ВК со всех 4 доменов (`login.vk.ru`, `vk.ru`, `login.vk.com`, `vk.com`).
    pub fn extract_vk_cookies(&self) -> Vec<StoredCookie> {
        let mut out = Vec::new();
        if let Ok(all) = self.webview.cookies() {
            for c in all {
                let dom = c.domain().unwrap_or_default().to_string();
                if dom.contains("vk.") {
                    out.push(StoredCookie {
                        name: c.name().to_string(),
                        value: c.value().to_string(),
                        domain: dom,
                    });
                }
            }
        }
        for (url, fallback_dom) in [
            ("https://login.vk.ru/", "login.vk.ru"),
            ("https://vk.ru/", ".vk.ru"),
            ("https://login.vk.com/", "login.vk.com"),
            ("https://vk.com/", ".vk.com"),
        ] {
            if let Ok(list) = self.webview.cookies_for_url(url) {
                for c in list {
                    let dom = c
                        .domain()
                        .filter(|d| !d.is_empty())
                        .unwrap_or(fallback_dom)
                        .to_string();
                    out.push(StoredCookie {
                        name: c.name().to_string(),
                        value: c.value().to_string(),
                        domain: dom,
                    });
                }
            }
        }
        out
    }

    pub fn has_authenticated_cookies(cookies: &[StoredCookie]) -> bool {
        cookies.iter().any(|c| {
            matches!(c.name.as_str(), "remixsid" | "remixnsid" | "remixdsid" | "p")
                && !c.value.is_empty()
                && c.value != "DELETED"
        })
    }
}

pub fn mark_migration_completed(marker_file: &Path) {
    let _ = fs::write(marker_file, b"v2.1.0-migrated");
}

/// Завершает всё 2-уровневое дерево дочерних процессов `msedgewebview2.exe`, порождённых нашим PID,
/// и очищает рабочий набор памяти процесса!
pub fn reap_child_webview2_processes_and_trim() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    let my_pid = std::process::id();
    let mut killed = 0usize;

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize != -1 && !snap.is_null() {
            let mut entries: Vec<(u32, u32, String)> = Vec::new();
            let mut pe: PROCESSENTRY32W = std::mem::zeroed();
            pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    let len = pe
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(pe.szExeFile.len());
                    let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                    entries.push((pe.th32ProcessID, pe.th32ParentProcessID, name));
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);

            let mut level1_pids: HashSet<u32> = HashSet::new();
            for (pid, ppid, name) in &entries {
                if *ppid == my_pid && name.contains("msedgewebview2") {
                    level1_pids.insert(*pid);
                }
            }
            let mut all_target_pids = level1_pids.clone();
            for (pid, ppid, name) in &entries {
                if level1_pids.contains(ppid) && (name.contains("msedgewebview2") || name.contains("crashpad")) {
                    all_target_pids.insert(*pid);
                }
            }

            for pid in all_target_pids {
                let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
                if !h.is_null() {
                    if TerminateProcess(h, 0) != 0 {
                        killed += 1;
                    }
                    CloseHandle(h);
                }
            }
        }
    }

    trim_process_memory();
    if killed > 0 {
        log_info(
            "AUTH_MODAL",
            format!("Reaped {killed} ephemeral msedgewebview2 child process(es) and trimmed RAM"),
        );
    } else {
        log_warn("AUTH_MODAL", "Ephemeral WebView2 closed cleanly (0 lingering children)");
    }
}

/// Возвращает число живых дочерних процессов `msedgewebview2.exe`, принадлежащих нашему `VK Music.exe`.
pub fn count_own_webview2_children() -> usize {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let my_pid = std::process::id();
    let mut count = 0usize;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == -1 || snap.is_null() {
            return 0;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let len = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                if pe.th32ParentProcessID == my_pid && name.contains("msedgewebview2") {
                    count += 1;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    count
}
