use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const UNINSTALL_REG_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VKMusicDesktop";

#[derive(Debug, Clone, Copy)]
pub struct WindowsOsProfile {
    pub build_number: u32,
    pub is_win11: bool,
    pub is_win10: bool,
}

#[repr(C)]
struct RtlOsVersionInfoExW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
    w_service_pack_major: u16,
    w_service_pack_minor: u16,
    w_suite_mask: u16,
    w_product_type: u8,
    w_reserved: u8,
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(lp_version_information: *mut RtlOsVersionInfoExW) -> i32;
}

/// Определяет реальный номер сборки Windows (Win10 < 22000 vs Win11 >= 22000) напрямую через `ntdll!RtlGetVersion`.
pub fn detect_windows_os_profile() -> WindowsOsProfile {
    unsafe {
        let mut info: RtlOsVersionInfoExW = std::mem::zeroed();
        info.dw_os_version_info_size = std::mem::size_of::<RtlOsVersionInfoExW>() as u32;
        if RtlGetVersion(&mut info) == 0 && info.dw_build_number > 0 {
            let b = info.dw_build_number;
            return WindowsOsProfile {
                build_number: b,
                is_win11: b >= 22000,
                is_win10: b < 22000,
            };
        }
    }
    WindowsOsProfile {
        build_number: 19045,
        is_win11: false,
        is_win10: true,
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub app_root_dir: PathBuf,
    pub is_installed_build: bool,
    pub portable_data_dir: PathBuf,
    pub webview_data_dir: PathBuf,
    pub state_file: PathBuf,
    pub icon_ico_path: PathBuf,
    pub tray_png_path: PathBuf,
}

impl AppPaths {
    pub fn resolve(custom_data_dir: Option<PathBuf>) -> Self {
        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
        let exe_dir = exe_path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();

        // Если запускается из target/release или target/debug во время разработки — находим корень репозитория
        let app_root_dir = if exe_dir.join("assets").exists() || exe_dir.join("installed.json").exists() {
            exe_dir.clone()
        } else if let Some(repo_root) = exe_dir.parent().and_then(|p| p.parent()) {
            if repo_root.join("assets").exists() {
                repo_root.to_path_buf()
            } else {
                exe_dir.clone()
            }
        } else {
            exe_dir.clone()
        };

        let is_installed_build = app_root_dir.join("installed.json").exists();
        let portable_data_dir = if let Some(custom) = custom_data_dir {
            custom
        } else if is_installed_build {
            let appdata = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| app_root_dir.clone());
            appdata.join("VKMusicDesktop")
        } else {
            app_root_dir.join("user-data")
        };

        let webview_data_dir = portable_data_dir.join("webview2-profile");
        let _ = fs::create_dir_all(&webview_data_dir);

        let state_file = portable_data_dir.join("app-state.json");
        let icon_ico_path = app_root_dir.join("assets").join("icon.ico");
        let tray_png_path = app_root_dir.join("assets").join("tray.png");

        Self {
            app_root_dir,
            is_installed_build,
            portable_data_dir,
            webview_data_dir,
            state_file,
            icon_ico_path,
            tray_png_path,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
}

impl Default for WindowBounds {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1280,
            height: 820,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FxSettings {
    pub waves: bool,
    pub aura: bool,
    pub vibrancy: u8,
}

impl Default for FxSettings {
    fn default() -> Self {
        Self {
            waves: true,
            aura: true,
            vibrancy: 72,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastTrackSnapshot {
    pub audio_id: String,
    pub title: String,
    pub artist: String,
    pub cover: String,
    pub duration: f64,
    pub is_liked: bool,
    pub palette: Option<[[u8; 3]; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    pub user_id: Option<String>,
    #[serde(default)]
    pub webview_authenticated: bool,
    #[serde(default)]
    pub bounds: WindowBounds,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_rate")]
    pub playback_rate: f64,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: bool,
    #[serde(default)]
    pub fx: FxSettings,
    #[serde(default)]
    pub last_track: Option<LastTrackSnapshot>,
}

fn default_volume() -> f64 {
    0.8
}
fn default_rate() -> f64 {
    1.0
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            user_id: None,
            webview_authenticated: false,
            bounds: WindowBounds::default(),
            volume: 0.8,
            muted: false,
            playback_rate: 1.0,
            shuffle: false,
            repeat: false,
            fx: FxSettings::default(),
            last_track: None,
        }
    }
}

impl AppState {
    pub fn load(state_file: &Path) -> Self {
        fs::read_to_string(state_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, state_file: &Path) {
        if let Some(parent) = state_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(state_file, json);
        }
    }
}

/// Создает ярлык `.lnk` на Рабочем столе или в меню Пуск без сторонних зависимостей.
pub fn create_windows_shortcut(shortcut_path: &Path, target_exe: &Path, work_dir: &Path, description: &str) -> bool {
    let ps_script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{}'); \
         $s.TargetPath = '{}'; \
         $s.WorkingDirectory = '{}'; \
         $s.IconLocation = '{},0'; \
         $s.Description = '{}'; \
         $s.Save()",
        shortcut_path.display().to_string().replace('\'', "''"),
        target_exe.display().to_string().replace('\'', "''"),
        work_dir.display().to_string().replace('\'', "''"),
        target_exe.display().to_string().replace('\'', "''"),
        description.replace('\'', "''"),
    );

    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
