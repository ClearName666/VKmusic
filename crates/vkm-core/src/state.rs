use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const UNINSTALL_REG_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VKMusicDesktop";
pub const APP_USER_MODEL_ID: &str = "VKMusic.DesktopPlayer";
pub const AUMID_REG_SUBKEY: &str = r"Software\Classes\AppUserModelId\VKMusic.DesktopPlayer";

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
    pub session_vault_file: PathBuf,
    pub migration_marker_file: PathBuf,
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

        let _ = fs::create_dir_all(&portable_data_dir);
        let webview_data_dir = portable_data_dir.join("webview2-profile");
        let session_vault_file = portable_data_dir.join("vk-session.dpapi");
        let migration_marker_file = portable_data_dir.join(".migrated-v21");
        let state_file = portable_data_dir.join("app-state.json");
        let icon_ico_path = app_root_dir.join("assets").join("icon.ico");
        let tray_png_path = app_root_dir.join("assets").join("tray.png");

        Self {
            app_root_dir,
            is_installed_build,
            portable_data_dir,
            webview_data_dir,
            session_vault_file,
            migration_marker_file,
            state_file,
            icon_ico_path,
            tray_png_path,
        }
    }

    /// Проверяет, нужно ли выполнить однократную бесшовную миграцию кук из прежнего `webview2-profile`.
    /// Никогда не срабатывает в `--self-test`, на чистых установках или после создания `vk-session.dpapi`.
    pub fn should_migrate_legacy_webview_cookies(&self, is_self_test: bool) -> bool {
        if is_self_test || self.session_vault_file.exists() || self.migration_marker_file.exists() {
            return false;
        }
        let cookies_db = self
            .webview_data_dir
            .join("EBWebView")
            .join("Default")
            .join("Network")
            .join("Cookies");
        cookies_db.metadata().map(|m| m.len() > 0).unwrap_or(false)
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
    #[serde(default)]
    pub owner_id: i64,
    #[serde(default)]
    pub track_id: i64,
    #[serde(default)]
    pub access_key: String,
    #[serde(default)]
    pub stream_url: String,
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
    #[serde(default)]
    pub liked_id_map: HashMap<String, (i64, i64)>,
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
            liked_id_map: HashMap::new(),
        }
    }
}

impl AppState {
    pub fn record_liked_id_pair(&mut self, orig_key: String, uid: i64, own_id: i64) {
        if self.liked_id_map.len() >= 1024 && !self.liked_id_map.contains_key(&orig_key) {
            if let Some(first_k) = self.liked_id_map.keys().next().cloned() {
                self.liked_id_map.remove(&first_k);
            }
        }
        self.liked_id_map.insert(orig_key, (uid, own_id));
    }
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

/// Создает ярлык `.lnk` с прописанным `System.AppUserModel.ID` (`VKMusic.DesktopPlayer`) для корректного имени приложения в Windows 10/11 SMTC.
pub fn create_windows_shortcut(shortcut_path: &Path, target_exe: &Path, work_dir: &Path, description: &str) -> bool {
    if let Some(parent) = shortcut_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    if create_shortcut_com_with_aumid(shortcut_path, target_exe, work_dir, description, APP_USER_MODEL_ID) {
        return true;
    }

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

#[cfg(windows)]
fn create_shortcut_com_with_aumid(
    shortcut_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    description: &str,
    aumid: &str,
) -> bool {
    use core::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    #[repr(C)]
    struct PropertyKey {
        fmtid: Guid,
        pid: u32,
    }

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        r1: u16,
        r2: u16,
        r3: u16,
        val: *const u16,
        pad: usize,
    }

    #[repr(C)]
    struct IShellLinkW {
        vtbl: *const IShellLinkWVtbl,
    }

    #[repr(C)]
    struct IShellLinkWVtbl {
        query_interface: unsafe extern "system" fn(*mut IShellLinkW, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut IShellLinkW) -> u32,
        release: unsafe extern "system" fn(*mut IShellLinkW) -> u32,
        get_path: usize,
        get_id_list: usize,
        set_id_list: usize,
        get_description: usize,
        set_description: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
        get_working_directory: usize,
        set_working_directory: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
        get_arguments: usize,
        set_arguments: usize,
        get_hotkey: usize,
        set_hotkey: usize,
        get_show_cmd: usize,
        set_show_cmd: usize,
        get_icon_location: usize,
        set_icon_location: unsafe extern "system" fn(*mut IShellLinkW, *const u16, i32) -> i32,
        set_relative_path: usize,
        resolve: usize,
        set_path: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> i32,
    }

    #[repr(C)]
    struct IPropertyStore {
        vtbl: *const IPropertyStoreVtbl,
    }

    #[repr(C)]
    struct IPropertyStoreVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut IPropertyStore) -> u32,
        get_count: usize,
        get_at: usize,
        get_value: usize,
        set_value: unsafe extern "system" fn(*mut IPropertyStore, *const PropertyKey, *const PropVariant) -> i32,
        commit: unsafe extern "system" fn(*mut IPropertyStore) -> i32,
    }

    #[repr(C)]
    struct IPersistFile {
        vtbl: *const IPersistFileVtbl,
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut IPersistFile) -> u32,
        get_class_id: usize,
        is_dirty: usize,
        load: usize,
        save: unsafe extern "system" fn(*mut IPersistFile, *const u16, i32) -> i32,
        save_completed: usize,
        get_cur_file: usize,
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *const c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    const CLSID_SHELL_LINK: Guid = Guid {
        d1: 0x0002_1401,
        d2: 0x0000,
        d3: 0x0000,
        d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_ISHELL_LINK_W: Guid = Guid {
        d1: 0x0002_14F9,
        d2: 0x0000,
        d3: 0x0000,
        d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IPROPERTY_STORE: Guid = Guid {
        d1: 0x886D_8EEB,
        d2: 0x8CF2,
        d3: 0x4446,
        d4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };
    const IID_IPERSIST_FILE: Guid = Guid {
        d1: 0x0000_010B,
        d2: 0x0000,
        d3: 0x0000,
        d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const PKEY_APP_USER_MODEL_ID: PropertyKey = PropertyKey {
        fmtid: Guid {
            d1: 0x9F4C_2855,
            d2: 0x9F79,
            d3: 0x4B39,
            d4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
        },
        pid: 5,
    };

    let to_wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let lnk_w = to_wide(shortcut_path.as_os_str());
    let exe_w = to_wide(target_exe.as_os_str());
    let work_w = to_wide(work_dir.as_os_str());
    let desc_w = to_wide(std::ffi::OsStr::new(description));
    let aumid_w = to_wide(std::ffi::OsStr::new(aumid));

    unsafe {
        let hr_init = CoInitializeEx(core::ptr::null(), 2); // COINIT_APARTMENTTHREADED
        let should_uninit = hr_init == 0 || hr_init == 1;

        let mut sl_ptr: *mut c_void = null_mut();
        let hr_create = CoCreateInstance(
            &CLSID_SHELL_LINK,
            null_mut(),
            1, // CLSCTX_INPROC_SERVER
            &IID_ISHELL_LINK_W,
            &mut sl_ptr,
        );
        if hr_create < 0 || sl_ptr.is_null() {
            if should_uninit {
                CoUninitialize();
            }
            return false;
        }

        let sl = sl_ptr as *mut IShellLinkW;
        let _ = ((*(*sl).vtbl).set_path)(sl, exe_w.as_ptr());
        let _ = ((*(*sl).vtbl).set_working_directory)(sl, work_w.as_ptr());
        let _ = ((*(*sl).vtbl).set_icon_location)(sl, exe_w.as_ptr(), 0);
        let _ = ((*(*sl).vtbl).set_description)(sl, desc_w.as_ptr());

        let mut ps_ptr: *mut c_void = null_mut();
        if ((*(*sl).vtbl).query_interface)(sl, &IID_IPROPERTY_STORE, &mut ps_ptr) >= 0 && !ps_ptr.is_null() {
            let ps = ps_ptr as *mut IPropertyStore;
            let pv = PropVariant {
                vt: 31, // VT_LPWSTR
                r1: 0,
                r2: 0,
                r3: 0,
                val: aumid_w.as_ptr(),
                pad: 0,
            };
            let _ = ((*(*ps).vtbl).set_value)(ps, &PKEY_APP_USER_MODEL_ID, &pv);
            let _ = ((*(*ps).vtbl).commit)(ps);
            let _ = ((*(*ps).vtbl).release)(ps);
        }

        let mut saved = false;
        let mut pf_ptr: *mut c_void = null_mut();
        if ((*(*sl).vtbl).query_interface)(sl, &IID_IPERSIST_FILE, &mut pf_ptr) >= 0 && !pf_ptr.is_null() {
            let pf = pf_ptr as *mut IPersistFile;
            saved = ((*(*pf).vtbl).save)(pf, lnk_w.as_ptr(), 1) >= 0;
            let _ = ((*(*pf).vtbl).release)(pf);
        }

        let _ = ((*(*sl).vtbl).release)(sl);
        if should_uninit {
            CoUninitialize();
        }
        saved && shortcut_path.exists()
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;

    #[test]
    fn test_com_shortcut_creates_lnk_with_aumid() {
        let tmp = std::env::temp_dir().join(format!("vkm-lnk-test-{}.lnk", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let exe = std::env::current_exe().unwrap();
        let work = exe.parent().unwrap_or_else(|| Path::new("."));
        let ok = create_windows_shortcut(&tmp, &exe, work, "VK Музыка Тест");
        assert!(ok, "create_windows_shortcut should succeed via COM");
        let meta = fs::metadata(&tmp).expect("shortcut file must exist");
        assert!(meta.len() > 64, "shortcut .lnk must be non-empty");
        let _ = fs::remove_file(&tmp);
    }
}
