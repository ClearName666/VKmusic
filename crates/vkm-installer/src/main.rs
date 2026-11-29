#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{Cursor, Read};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use vkm_core::state::{
    create_windows_shortcut, detect_windows_os_profile, APP_VERSION, UNINSTALL_REG_SUBKEY,
};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, MAX_PATH, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateRoundRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, FillRgn, FrameRgn,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static PAYLOAD_ZIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.zip"));
const WM_APP_PROGRESS: u32 = WM_USER + 50;
const WM_APP_AUTO_FINISH: u32 = WM_USER + 51;
const REPO_URL: &str = "https://github.com/ClearName666/VKmusic";

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn pt_in_rect(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn get_existing_or_default_install_dir() -> PathBuf {
    unsafe {
        let mut hkey: HKEY = null_mut();
        let subkey = wide(UNINSTALL_REG_SUBKEY);
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
            let mut buf = [0u16; 520];
            let mut size = (buf.len() * 2) as u32;
            let val_name = wide("InstallLocation");
            if RegQueryValueExW(hkey, val_name.as_ptr(), null_mut(), null_mut(), buf.as_mut_ptr() as _, &mut size) == 0 {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
                if len > 0 {
                    let s = String::from_utf16_lossy(&buf[..len]);
                    if !s.trim().is_empty() {
                        RegCloseKey(hkey);
                        return PathBuf::from(s);
                    }
                }
            }
            RegCloseKey(hkey);
        }
    }

    let local_appdata = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\VKMusic"));
    local_appdata.join("Programs").join("VKMusic")
}

const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;

fn stop_running_vk_music(wait_pid: u32) {
    unsafe {
        if wait_pid > 0 {
            let h = OpenProcess(SYNCHRONIZE_ACCESS, 0, wait_pid);
            if !h.is_null() {
                let _ = WaitForSingleObject(h, 6000);
                windows_sys::Win32::Foundation::CloseHandle(h);
            }
        }
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if !snap.is_null() && snap != -1isize as _ {
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                    let exe_name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                    if exe_name == "vk music.exe" || exe_name == "vk-music.exe" {
                        let h = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE_ACCESS, 0, entry.th32ProcessID);
                        if !h.is_null() {
                            let _ = TerminateProcess(h, 0);
                            let _ = WaitForSingleObject(h, 3000);
                            windows_sys::Win32::Foundation::CloseHandle(h);
                        }
                    }
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            windows_sys::Win32::Foundation::CloseHandle(snap);
        }
    }
    thread::sleep(Duration::from_millis(200));
}

fn write_bytes_with_retry(out_path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(p) = out_path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("Не удалось создать папку {}: {e}", p.display()))?;
    }

    let old_backup = out_path
        .file_name()
        .map(|f| out_path.with_file_name(format!("{}.old", f.to_string_lossy())));
    let mut renamed_to_old = false;
    let mut last_err = String::new();

    for attempt in 0..30 {
        if attempt >= 4 && !renamed_to_old && out_path.exists() {
            if let Some(ref old_p) = old_backup {
                let _ = fs::remove_file(old_p);
                if fs::rename(out_path, old_p).is_ok() {
                    renamed_to_old = true;
                }
            }
        }

        match fs::write(out_path, data) {
            Ok(()) => {
                if renamed_to_old {
                    if let Some(ref old_p) = old_backup {
                        let _ = fs::remove_file(old_p);
                    }
                }
                return Ok(());
            }
            Err(e) => {
                last_err = format!("Ошибка записи {}: {e}", out_path.display());
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    if renamed_to_old && !out_path.exists() {
        if let Some(ref old_p) = old_backup {
            let _ = fs::rename(old_p, out_path);
        }
    }
    Err(last_err)
}

fn launch_player_after_install(dir: &Path, after_update: bool) {
    let exe = dir.join("VK Music.exe");
    if !exe.exists() {
        return;
    }
    let mut cmd = Command::new(&exe);
    cmd.current_dir(dir);
    if after_update {
        cmd.arg("--after-update");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    let _ = cmd.spawn();
}

pub fn extract_and_register<F>(
    install_dir: &Path,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    skip_system_registration: bool,
    on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u8, &str),
{
    extract_and_register_ext(
        install_dir,
        desktop_shortcut,
        start_menu_shortcut,
        skip_system_registration,
        false,
        on_progress,
    )
}

pub fn extract_and_register_ext<F>(
    install_dir: &Path,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    skip_system_registration: bool,
    is_portable: bool,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u8, &str),
{
    fs::create_dir_all(install_dir).map_err(|e| format!("Не удалось создать папку установки: {e}"))?;

    // Очистка временных .old файлов от предыдущих обновлений и старых файлов Electron v1.x
    if let Ok(entries) = fs::read_dir(install_dir) {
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
    for old_dir in ["resources", "locales"] {
        let p = install_dir.join(old_dir);
        if p.is_dir() {
            let _ = fs::remove_dir_all(p);
        }
    }
    for old_file in [
        "ffmpeg.dll",
        "icudtl.dat",
        "libEGL.dll",
        "libGLESv2.dll",
        "vk_swiftshader.dll",
        "vk_swiftshader_icd.json",
        "d3dcompiler_47.dll",
        "vulkan-1.dll",
        "chrome_100_percent.pak",
        "chrome_200_percent.pak",
        "resources.pak",
        "snapshot_blob.bin",
        "v8_context_snapshot.bin",
        "LICENSES.chromium.html",
        "version",
    ] {
        let p = install_dir.join(old_file);
        if p.is_file() {
            let _ = fs::remove_file(p);
        }
    }

    let reader = Cursor::new(PAYLOAD_ZIP);
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| format!("Ошибка архива установщика: {e}"))?;
    let total = archive.len().max(1);
    let mut total_bytes = 0u64;

    let canon_base = fs::canonicalize(install_dir).unwrap_or_else(|_| install_dir.to_path_buf());

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = canon_base.join(&rel_path);

        if entry.is_dir() {
            let _ = fs::create_dir_all(&out_path);
        } else {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            write_bytes_with_retry(&out_path, &buf)?;
            total_bytes += buf.len() as u64;
        }

        let pct = ((((i + 1) as f64 / total as f64) * 92.0).round() as u8).clamp(4, 94);
        let file_label = rel_path.file_name().and_then(|s| s.to_str()).unwrap_or("файлы");
        on_progress(pct, &format!("Обновление файлов: {file_label}"));
    }

    if !is_portable {
        let installed_json = format!(
            "{{\n  \"version\": \"{APP_VERSION}\",\n  \"engine\": \"rust-native\",\n  \"channel\": \"github-release\"\n}}\n"
        );
        fs::write(install_dir.join("installed.json"), installed_json).map_err(|e| e.to_string())?;
    }

    if !skip_system_registration && !is_portable {
        on_progress(96, "Регистрация программы в Windows...");
        let main_exe = install_dir.join("VK Music.exe");
        let uninst_exe = install_dir.join("Uninstall VK Music.exe");

        unsafe {
            let mut hkey: HKEY = null_mut();
            let subkey = wide(UNINSTALL_REG_SUBKEY);
            if RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) == 0
            {
                let set_sz = |name: &str, val: &str| {
                    let wn = wide(name);
                    let wv = wide(val);
                    let _ = RegSetValueExW(
                        hkey,
                        wn.as_ptr(),
                        0,
                        REG_SZ,
                        wv.as_ptr() as _,
                        (wv.len() * 2) as u32,
                    );
                };
                let set_dword = |name: &str, val: u32| {
                    let wn = wide(name);
                    let _ = RegSetValueExW(hkey, wn.as_ptr(), 0, REG_DWORD, &val as *const _ as _, 4);
                };

                set_sz("DisplayName", "VK Музыка");
                set_sz("DisplayVersion", APP_VERSION);
                set_sz("Publisher", "VK Music Desktop (Rust)");
                set_sz("InstallLocation", &install_dir.to_string_lossy());
                set_sz("DisplayIcon", &main_exe.to_string_lossy());
                set_sz("UninstallString", &format!("\"{}\" --uninstall", uninst_exe.display()));
                set_sz("QuietUninstallString", &format!("\"{}\" --uninstall --silent", uninst_exe.display()));
                set_sz("URLInfoAbout", REPO_URL);
                set_dword("EstimatedSize", ((total_bytes / 1024).max(1024)) as u32);
                set_dword("NoModify", 1);
                set_dword("NoRepair", 1);
                RegCloseKey(hkey);
            }
        }

        if desktop_shortcut {
            if let Some(up) = env::var_os("USERPROFILE").map(PathBuf::from) {
                let lnk = up.join("Desktop").join("VK Музыка.lnk");
                create_windows_shortcut(&lnk, &main_exe, install_dir, "VK Музыка — Десктопный плеер (Rust)");
            }
        }
        if start_menu_shortcut {
            if let Some(ad) = env::var_os("APPDATA").map(PathBuf::from) {
                let lnk = ad
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
                    .join("VK Музыка.lnk");
                create_windows_shortcut(&lnk, &main_exe, install_dir, "VK Музыка — Десктопный плеер (Rust)");
            }
        }
    }

    on_progress(100, "Установка успешно завершена!");
    Ok(())
}

unsafe fn browse_for_folder(hwnd: HWND) -> Option<PathBuf> {
    let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
    let title = wide("Выберите папку для установки VK Музыки");
    let mut bi: BROWSEINFOW = std::mem::zeroed();
    bi.hwndOwner = hwnd;
    bi.lpszTitle = title.as_ptr();
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    let pidl = SHBrowseForFolderW(&bi);
    if pidl.is_null() {
        return None;
    }
    let mut path_buf = [0u16; MAX_PATH as usize];
    let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
    CoTaskMemFree(pidl as _);
    if ok != 0 {
        let len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
        if len > 0 {
            return Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..len])).join("VKMusic"));
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupStep {
    Configure,
    Installing,
    Done,
}

struct SetupUiState {
    install_dir: PathBuf,
    step: SetupStep,
    chk_desktop: bool,
    chk_start_menu: bool,
    chk_launch: bool,
    progress: u8,
    status_text: String,
    hover_btn: i32,
    auto_update: bool,
}

static SETUP_STATE: OnceLock<Arc<Mutex<SetupUiState>>> = OnceLock::new();

unsafe fn draw_round_box(hdc: windows_sys::Win32::Graphics::Gdi::HDC, r: RECT, radius: i32, fill: COLORREF, border: Option<COLORREF>) {
    let rgn = CreateRoundRectRgn(r.left, r.top, r.right, r.bottom, radius, radius);
    let br = CreateSolidBrush(fill);
    FillRgn(hdc, rgn, br);
    DeleteObject(br as _);
    if let Some(bcol) = border {
        let bbr = CreateSolidBrush(bcol);
        FrameRgn(hdc, rgn, bbr, 1, 1);
        DeleteObject(bbr as _);
    }
    DeleteObject(rgn as _);
}

unsafe fn draw_checkbox_row(
    hdc: windows_sys::Win32::Graphics::Gdi::HDC,
    f_bold: windows_sys::Win32::Graphics::Gdi::HFONT,
    y: i32,
    w: i32,
    checked: bool,
    label: &str,
) {
    let card = RECT { left: 28, top: y, right: w - 28, bottom: y + 40 };
    draw_round_box(hdc, card, 10, rgb(15, 15, 24), Some(rgb(36, 36, 50)));
    let box_rc = RECT { left: 40, top: y + 10, right: 60, bottom: y + 30 };
    draw_round_box(
        hdc,
        box_rc,
        6,
        if checked { rgb(143, 43, 255) } else { rgb(28, 28, 40) },
        Some(rgb(88, 88, 112)),
    );
    SelectObject(hdc, f_bold as _);
    if checked {
        SetTextColor(hdc, rgb(255, 255, 255));
        let mut v = wide("✓");
        let mut brc = box_rc;
        DrawTextW(hdc, v.as_mut_ptr(), -1, &mut brc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
    SetTextColor(hdc, rgb(240, 240, 248));
    let mut txt = wide(label);
    let mut trc = RECT { left: 72, top: y, right: w - 36, bottom: y + 40 };
    DrawTextW(hdc, txt.as_mut_ptr(), -1, &mut trc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
}

unsafe fn draw_setup_ui(hwnd: HWND, st: &SetupUiState) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc_win = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = rc.right;
    let h = rc.bottom;

    let hdc = CreateCompatibleDC(hdc_win);
    let bmp = CreateCompatibleBitmap(hdc_win, w, h);
    let old_bmp = SelectObject(hdc, bmp as _);

    let bg = CreateSolidBrush(rgb(9, 9, 15));
    FillRect(hdc, &rc, bg);
    DeleteObject(bg as _);

    let br_rgn = CreateRoundRectRgn(0, 0, w, h, 18, 18);
    let br_col = CreateSolidBrush(rgb(44, 44, 60));
    FrameRgn(hdc, br_rgn, br_col, 1, 1);
    DeleteObject(br_col as _);
    DeleteObject(br_rgn as _);

    SetBkMode(hdc, TRANSPARENT as i32);

    let f_title = CreateFontW(-22, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let f_sub = CreateFontW(-13, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let f_bold = CreateFontW(-13, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let f_cta = CreateFontW(-15, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());

    // Иконка бренда
    let badge = RECT { left: 28, top: 24, right: 70, bottom: 66 };
    draw_round_box(hdc, badge, 13, rgb(138, 43, 255), None);
    let bar_br = CreateSolidBrush(rgb(255, 255, 255));
    for (i, bh) in [10, 20, 24, 17, 10].iter().enumerate() {
        let bx = 37 + (i as i32) * 5;
        let by = 45 - bh / 2;
        FillRect(hdc, &RECT { left: bx, top: by, right: bx + 3, bottom: by + bh }, bar_br);
    }
    DeleteObject(bar_br as _);

    // Кнопка закрытия
    let close_rc = RECT { left: w - 42, top: 14, right: w - 14, bottom: 42 };
    if st.hover_btn == 99 {
        draw_round_box(hdc, close_rc, 8, rgb(225, 29, 72), None);
    }
    SelectObject(hdc, f_bold as _);
    SetTextColor(hdc, if st.hover_btn == 99 { rgb(255, 255, 255) } else { rgb(145, 145, 162) });
    let mut x_str = wide("✕");
    let mut crc = close_rc;
    DrawTextW(hdc, x_str.as_mut_ptr(), -1, &mut crc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    // Заголовок
    SelectObject(hdc, f_title as _);
    SetTextColor(hdc, rgb(255, 255, 255));
    let mut t_rc = RECT { left: 84, top: 22, right: w - 50, bottom: 48 };
    let mut t_s = wide("VK Музыка");
    DrawTextW(hdc, t_s.as_mut_ptr(), -1, &mut t_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    SelectObject(hdc, f_sub as _);
    SetTextColor(hdc, rgb(160, 160, 180));
    let mut s_rc = RECT { left: 84, top: 48, right: w - 40, bottom: 68 };
    let mut s_s = wide(&format!("Версия v{APP_VERSION} • Rust Native x64 для Windows 10/11"));
    DrawTextW(hdc, s_s.as_mut_ptr(), -1, &mut s_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    match st.step {
        SetupStep::Configure => {
            // Поле выбора папки
            SetTextColor(hdc, rgb(145, 145, 165));
            let mut lbl = wide("Папка установки (не требует прав администратора):");
            let mut lrc = RECT { left: 28, top: 86, right: w - 28, bottom: 106 };
            DrawTextW(hdc, lbl.as_mut_ptr(), -1, &mut lrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            let path_box = RECT { left: 28, top: 110, right: w - 126, bottom: 148 };
            draw_round_box(hdc, path_box, 10, rgb(16, 16, 26), Some(rgb(44, 44, 62)));
            SetTextColor(hdc, rgb(232, 232, 242));
            let mut p_txt = wide(&st.install_dir.to_string_lossy());
            let mut p_rc = RECT { left: 40, top: 110, right: w - 134, bottom: 148 };
            DrawTextW(hdc, p_txt.as_mut_ptr(), -1, &mut p_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

            let browse_rc = RECT { left: w - 116, top: 110, right: w - 28, bottom: 148 };
            draw_round_box(
                hdc,
                browse_rc,
                10,
                if st.hover_btn == 1 { rgb(40, 40, 56) } else { rgb(26, 26, 38) },
                Some(rgb(58, 58, 78)),
            );
            SelectObject(hdc, f_bold as _);
            SetTextColor(hdc, rgb(240, 240, 250));
            let mut b_txt = wide("Обзор...");
            let mut b_rc = browse_rc;
            DrawTextW(hdc, b_txt.as_mut_ptr(), -1, &mut b_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            draw_checkbox_row(hdc, f_bold, 164, w, st.chk_desktop, "Создать ярлык на Рабочем столе");
            draw_checkbox_row(hdc, f_bold, 212, w, st.chk_start_menu, "Добавить в меню «Пуск» и Поиск Windows");
            draw_checkbox_row(hdc, f_bold, 260, w, st.chk_launch, "Запустить VK Музыку сразу после установки");

            let cta_rc = RECT { left: 28, top: h - 72, right: w - 28, bottom: h - 24 };
            draw_round_box(
                hdc,
                cta_rc,
                12,
                if st.hover_btn == 2 { rgb(156, 62, 255) } else { rgb(138, 43, 255) },
                None,
            );
            SelectObject(hdc, f_cta as _);
            SetTextColor(hdc, rgb(255, 255, 255));
            let mut cta_s = wide("Установить VK Музыку");
            let mut crc2 = cta_rc;
            DrawTextW(hdc, cta_s.as_mut_ptr(), -1, &mut crc2, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        SetupStep::Installing | SetupStep::Done => {
            SelectObject(hdc, f_bold as _);
            SetTextColor(hdc, rgb(242, 242, 250));
            let mut st_rc = RECT { left: 28, top: 160, right: w - 28, bottom: 190 };
            let mut st_w = wide(&st.status_text);
            DrawTextW(hdc, st_w.as_mut_ptr(), -1, &mut st_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            let rail = RECT { left: 28, top: 202, right: w - 28, bottom: 214 };
            draw_round_box(hdc, rail, 6, rgb(28, 28, 42), None);
            let fw = (((rail.right - rail.left) as f32) * (f32::from(st.progress) / 100.0)).round() as i32;
            if fw > 6 {
                let fill = RECT { left: 28, top: 202, right: 28 + fw, bottom: 214 };
                draw_round_box(hdc, fill, 6, rgb(143, 43, 255), None);
            }

            if st.step == SetupStep::Done {
                let done_rc = RECT { left: 28, top: h - 72, right: w - 28, bottom: h - 24 };
                draw_round_box(hdc, done_rc, 12, rgb(138, 43, 255), None);
                SelectObject(hdc, f_cta as _);
                SetTextColor(hdc, rgb(255, 255, 255));
                let mut fin_s = wide(if st.chk_launch { "Готово — Запустить плеер" } else { "Завершить" });
                let mut drc = done_rc;
                DrawTextW(hdc, fin_s.as_mut_ptr(), -1, &mut drc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
    }

    DeleteObject(f_title as _);
    DeleteObject(f_sub as _);
    DeleteObject(f_bold as _);
    DeleteObject(f_cta as _);

    BitBlt(hdc_win, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
    SelectObject(hdc, old_bmp);
    DeleteObject(bmp as _);
    DeleteDC(hdc);
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn setup_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let state_arc = SETUP_STATE.get();
    match msg {
        WM_PAINT => {
            if let Some(st) = state_arc {
                if let Ok(g) = st.lock() {
                    draw_setup_ui(hwnd, &g);
                    return 0;
                }
            }
        }
        WM_CLOSE => {
            if let Some(st) = state_arc {
                if let Ok(g) = st.lock() {
                    if g.step == SetupStep::Installing {
                        return 0;
                    }
                }
            }
            DestroyWindow(hwnd);
            return 0;
        }
        WM_MOUSEMOVE => {
            if let Some(st) = state_arc {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let w = rc.right;
                let h = rc.bottom;
                let mut hov = 0;
                if pt_in_rect(&RECT { left: w - 42, top: 14, right: w - 14, bottom: 42 }, x, y) {
                    hov = 99;
                } else if pt_in_rect(&RECT { left: w - 116, top: 110, right: w - 28, bottom: 148 }, x, y) {
                    hov = 1;
                } else if pt_in_rect(&RECT { left: 28, top: h - 72, right: w - 28, bottom: h - 24 }, x, y) {
                    hov = 2;
                }
                if let Ok(mut g) = st.lock() {
                    if g.hover_btn != hov {
                        g.hover_btn = hov;
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
        }
        WM_LBUTTONDOWN => {
            if let Some(st) = state_arc {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let w = rc.right;
                let h = rc.bottom;

                if pt_in_rect(&RECT { left: w - 42, top: 14, right: w - 14, bottom: 42 }, x, y) {
                    let busy = st.lock().map_or(false, |g| g.step == SetupStep::Installing);
                    if !busy {
                        DestroyWindow(hwnd);
                    }
                    return 0;
                }
                if y < 70 {
                    ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                    return 0;
                }

                let mut browse_now = false;
                let mut start_install = None;
                let mut launch_and_quit = None;

                if let Ok(mut g) = st.lock() {
                    match g.step {
                        SetupStep::Configure => {
                            if pt_in_rect(&RECT { left: w - 116, top: 110, right: w - 28, bottom: 148 }, x, y) {
                                browse_now = true;
                            } else if pt_in_rect(&RECT { left: 28, top: 164, right: w - 28, bottom: 204 }, x, y) {
                                g.chk_desktop = !g.chk_desktop;
                                InvalidateRect(hwnd, null(), 0);
                            } else if pt_in_rect(&RECT { left: 28, top: 212, right: w - 28, bottom: 252 }, x, y) {
                                g.chk_start_menu = !g.chk_start_menu;
                                InvalidateRect(hwnd, null(), 0);
                            } else if pt_in_rect(&RECT { left: 28, top: 260, right: w - 28, bottom: 300 }, x, y) {
                                g.chk_launch = !g.chk_launch;
                                InvalidateRect(hwnd, null(), 0);
                            } else if pt_in_rect(&RECT { left: 28, top: h - 72, right: w - 28, bottom: h - 24 }, x, y) {
                                g.step = SetupStep::Installing;
                                g.progress = 3;
                                g.status_text = "Подготовка файлов...".to_string();
                                start_install = Some((g.install_dir.clone(), g.chk_desktop, g.chk_start_menu));
                                InvalidateRect(hwnd, null(), 0);
                            }
                        }
                        SetupStep::Done => {
                            if pt_in_rect(&RECT { left: 28, top: h - 72, right: w - 28, bottom: h - 24 }, x, y) {
                                launch_and_quit = Some((g.install_dir.clone(), g.chk_launch, g.auto_update));
                            }
                        }
                        SetupStep::Installing => {}
                    }
                }

                if browse_now {
                    if let Some(chosen) = browse_for_folder(hwnd) {
                        if let Ok(mut g) = st.lock() {
                            g.install_dir = chosen;
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                }

                if let Some((dir, desk, start)) = start_install {
                    let hwnd_val = hwnd as isize;
                    let st_worker = Arc::clone(st);
                    thread::spawn(move || {
                        stop_running_vk_music(0);
                        let res = extract_and_register(&dir, desk, start, false, |pct, txt| {
                            if let Ok(mut g) = st_worker.lock() {
                                g.progress = pct;
                                g.status_text = txt.to_string();
                                if pct >= 100 {
                                    g.step = SetupStep::Done;
                                }
                            }
                            PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0);
                        });
                        if let Err(err) = res {
                            if let Ok(mut g) = st_worker.lock() {
                                g.step = SetupStep::Done;
                                g.status_text = err;
                            }
                            PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0);
                        }
                    });
                }

                if let Some((dir, should_launch, is_auto)) = launch_and_quit {
                    if should_launch {
                        launch_player_after_install(&dir, is_auto);
                    }
                    DestroyWindow(hwnd);
                }
                return 0;
            }
        }
        WM_APP_PROGRESS => {
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_APP_AUTO_FINISH => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let mut silent_headless = false;
    let mut auto_update_gui = false;
    let mut is_portable = false;
    let mut relaunch = false;
    let mut wait_pid = 0u32;
    let mut custom_dir: Option<PathBuf> = None;
    let mut self_test_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a.eq_ignore_ascii_case("/S") || a.eq_ignore_ascii_case("--silent-update") {
            silent_headless = true;
        } else if a.eq_ignore_ascii_case("--auto-update") {
            auto_update_gui = true;
        } else if a.eq_ignore_ascii_case("--portable") {
            is_portable = true;
        } else if a.eq_ignore_ascii_case("--relaunch") {
            relaunch = true;
        } else if let Some(pid_s) = a.strip_prefix("--wait-pid=") {
            wait_pid = pid_s.parse().unwrap_or(0);
        } else if let Some(dir_s) = a.strip_prefix("--install-dir=") {
            custom_dir = Some(PathBuf::from(dir_s.trim_matches('"')));
        } else if a.eq_ignore_ascii_case("--install-dir") && i + 1 < args.len() {
            custom_dir = Some(PathBuf::from(args[i + 1].trim_matches('"')));
            i += 1;
        } else if a == "--self-test-install" && i + 1 < args.len() {
            self_test_dir = Some(PathBuf::from(&args[i + 1]));
            i += 1;
        }
        i += 1;
    }

    if let Some(test_dir) = self_test_dir {
        if extract_and_register(&test_dir, false, false, true, |_, _| {}).is_err() {
            std::process::exit(1);
        }
        if !test_dir.join("installed.json").exists() {
            std::process::exit(1);
        }
        return;
    }

    let target_dir = custom_dir.unwrap_or_else(get_existing_or_default_install_dir);

    if silent_headless {
        stop_running_vk_music(wait_pid);
        if extract_and_register_ext(&target_dir, false, false, false, is_portable, |_, _| {}).is_err() {
            std::process::exit(1);
        }
        if relaunch {
            launch_player_after_install(&target_dir, true);
        }
        return;
    }

    let state = Arc::new(Mutex::new(SetupUiState {
        install_dir: target_dir.clone(),
        step: if auto_update_gui { SetupStep::Installing } else { SetupStep::Configure },
        chk_desktop: true,
        chk_start_menu: true,
        chk_launch: true,
        progress: if auto_update_gui { 5 } else { 0 },
        status_text: if auto_update_gui {
            format!("Установка обновления v{APP_VERSION} и перезапуск...")
        } else {
            String::new()
        },
        hover_btn: 0,
        auto_update: auto_update_gui,
    }));
    let _ = SETUP_STATE.set(Arc::clone(&state));

    unsafe {
        let hinst = GetModuleHandleW(null());
        let cls_name = wide("VKMusicRustSetupWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(setup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadIconW(hinst, 1 as *const u16),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls_name.as_ptr(),
            hIconSm: LoadIconW(hinst, 1 as *const u16),
        };
        RegisterClassExW(&wc);

        let w = 560;
        let h = if auto_update_gui { 268 } else { 416 };
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let win_title = if auto_update_gui {
            "VK Музыка — Обновление"
        } else {
            "VK Музыка — Установка"
        };
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            cls_name.as_ptr(),
            wide(win_title).as_ptr(),
            WS_POPUP | WS_VISIBLE | WS_SYSMENU | WS_MINIMIZEBOX,
            (sx - w) / 2,
            (sy - h) / 2,
            w,
            h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );

        let os = detect_windows_os_profile();
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const _ as _, 4);
        if os.is_win11 {
            let round: i32 = 2;
            let _ = DwmSetWindowAttribute(hwnd, 33, &round as *const _ as _, 4);
        }

        ShowWindow(hwnd, SW_SHOW);

        if auto_update_gui {
            let hwnd_val = hwnd as isize;
            let st_worker = Arc::clone(&state);
            thread::spawn(move || {
                stop_running_vk_music(wait_pid);
                let res = extract_and_register_ext(&target_dir, false, false, false, is_portable, |pct, _txt| {
                    if let Ok(mut g) = st_worker.lock() {
                        g.progress = pct;
                        g.status_text = format!("Установка обновления v{APP_VERSION} ({pct}%)...");
                    }
                    PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0);
                });
                match res {
                    Ok(()) => {
                        if let Ok(mut g) = st_worker.lock() {
                            g.progress = 100;
                            g.status_text = "Перезапуск VK Музыки...".to_string();
                        }
                        PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0);
                        thread::sleep(Duration::from_millis(180));
                        if relaunch {
                            launch_player_after_install(&target_dir, true);
                        }
                        PostMessageW(hwnd_val as HWND, WM_APP_AUTO_FINISH, 0, 0);
                    }
                    Err(err) => {
                        if let Ok(mut g) = st_worker.lock() {
                            g.step = SetupStep::Done;
                            g.chk_launch = false;
                            g.status_text = err;
                        }
                        PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0);
                    }
                }
            });
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_installer_extracts_payload_and_writes_installed_marker() {
        let tmp = env::temp_dir().join(format!("vkm-inst-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("resources")).unwrap();
        fs::write(tmp.join("ffmpeg.dll"), b"legacy").unwrap();
        extract_and_register(&tmp, false, false, true, |_, _| {}).unwrap();
        assert!(tmp.join("installed.json").exists());
        assert!(!tmp.join("resources").exists());
        assert!(!tmp.join("ffmpeg.dll").exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_portable_update_skips_installed_marker_and_cleans_old() {
        let tmp = env::temp_dir().join(format!("vkm-inst-port-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("VK Music.exe.old"), b"stale").unwrap();
        extract_and_register_ext(&tmp, false, false, true, true, |_, _| {}).unwrap();
        assert!(!tmp.join("installed.json").exists(), "Portable update must NOT create installed.json!");
        assert!(!tmp.join("VK Music.exe.old").exists(), "Stale .old files must be cleaned!");
        assert!(tmp.join("VK Music.exe").exists());
        let _ = fs::remove_dir_all(&tmp);
    }
}
