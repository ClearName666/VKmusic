#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use vkm_core::state::{detect_windows_os_profile, AUMID_REG_SUBKEY, UNINSTALL_REG_SUBKEY};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, FillRgn, FrameRgn, BitBlt,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;
const WM_APP_PROGRESS: u32 = WM_USER + 42;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn pt_in_rect(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn stop_running_vk_music() {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == -1isize as _ {
            return;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let exe_name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if (exe_name == "vk music.exe" || exe_name == "vk-music.exe") && entry.th32ProcessID != std::process::id() {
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
    thread::sleep(Duration::from_millis(200));
}

pub fn run_uninstall_engine<F>(
    target_dir: &Path,
    clear_cache: bool,
    remove_account: bool,
    skip_global_side_effects: bool,
    mut on_progress: F,
) where
    F: FnMut(u8, &str),
{
    on_progress(15, "Завершение фоновых процессов VK Музыки...");
    if !skip_global_side_effects {
        stop_running_vk_music();
    }

    on_progress(38, "Удаление ярлыков Рабочего стола и меню «Пуск»...");
    if !skip_global_side_effects {
        if let Some(user_profile) = env::var_os("USERPROFILE").map(PathBuf::from) {
            let _ = fs::remove_file(user_profile.join("Desktop").join("VK Музыка.lnk"));
        }
        if let Some(appdata) = env::var_os("APPDATA").map(PathBuf::from) {
            let _ = fs::remove_file(
                appdata
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
                    .join("VK Музыка.lnk"),
            );
        }

        on_progress(58, "Очистка системного реестра Windows...");
        unsafe {
            let subkey = wide(UNINSTALL_REG_SUBKEY);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, subkey.as_ptr());
            let aumid_key = wide(AUMID_REG_SUBKEY);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, aumid_key.as_ptr());
        }

        if let Some(appdata) = env::var_os("APPDATA").map(PathBuf::from) {
            let data_root = appdata.join("VKMusicDesktop");
            if remove_account {
                on_progress(75, "Удаление данных профиля, кук и кэша...");
                let _ = fs::remove_dir_all(&data_root);
            } else if clear_cache && data_root.exists() {
                on_progress(75, "Очистка кэша треков и обложек (сессия сохранена)...");
                let eb_def = data_root.join("webview2-profile").join("EBWebView").join("Default");
                for sub in [
                    data_root.join("turbo-cache"),
                    data_root.join("updates"),
                    eb_def.join("Cache"),
                    eb_def.join("Code Cache"),
                    eb_def.join("GPUCache"),
                    eb_def.join("DawnCache"),
                    data_root.join("session").join("Cache"),
                    data_root.join("session").join("Code Cache"),
                ] {
                    let _ = fs::remove_dir_all(sub);
                }
            }
        }
    }

    on_progress(90, "Удаление файлов программы...");
    for _ in 0..10 {
        if !target_dir.exists() || fs::remove_dir_all(target_dir).is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }

    on_progress(100, "Удаление VK Музыки успешно завершено!");
}

fn self_delete_if_temp() {
    if let Ok(me) = env::current_exe() {
        let tmp = env::temp_dir();
        if me.to_string_lossy().to_ascii_lowercase().starts_with(&tmp.to_string_lossy().to_ascii_lowercase()) {
            let cmd_str = format!("ping 127.0.0.1 -n 2 > nul & del /F /Q \"{}\"", me.display());
            let _ = Command::new("cmd.exe")
                .args(["/C", &cmd_str])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiStep {
    Confirm,
    Removing,
    Done,
}

struct UninstallUiState {
    target_dir: PathBuf,
    step: UiStep,
    chk_cache: bool,
    chk_account: bool,
    progress: u8,
    status_text: String,
    hover_btn: i32,
}

static mut GLOBAL_STATE: *const Mutex<UninstallUiState> = null();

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

unsafe fn draw_ui(hwnd: HWND, st: &UninstallUiState) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc_win = BeginPaint(hwnd, &mut ps);

    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;

    let hdc = CreateCompatibleDC(hdc_win);
    let bmp = CreateCompatibleBitmap(hdc_win, w, h);
    let old_bmp = SelectObject(hdc, bmp as _);

    // Фон карточки #09090F
    let bg_br = CreateSolidBrush(rgb(9, 9, 15));
    FillRect(hdc, &rc, bg_br);
    DeleteObject(bg_br as _);

    // Тонкая рамка окна
    let border_rgn = CreateRoundRectRgn(0, 0, w, h, 16, 16);
    let border_br = CreateSolidBrush(rgb(42, 42, 56));
    FrameRgn(hdc, border_rgn, border_br, 1, 1);
    DeleteObject(border_br as _);
    DeleteObject(border_rgn as _);

    SetBkMode(hdc, TRANSPARENT as i32);

    let f_title = CreateFontW(-20, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let f_sub = CreateFontW(-13, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let f_bold = CreateFontW(-13, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());

    // Иконка бренда (фиолетово-розовый бейдж с эквалайзером)
    let badge = RECT { left: 26, top: 24, right: 64, bottom: 62 };
    draw_round_box(hdc, badge, 12, rgb(140, 45, 245), None);
    let bar_br = CreateSolidBrush(rgb(255, 255, 255));
    for (i, bh) in [10, 18, 22, 16, 10].iter().enumerate() {
        let bx = 33 + (i as i32) * 5;
        let by = 43 - bh / 2;
        let br_rc = RECT { left: bx, top: by, right: bx + 3, bottom: by + bh };
        FillRect(hdc, &br_rc, bar_br);
    }
    DeleteObject(bar_br as _);

    // Кнопка закрытия ✕
    let close_rc = RECT { left: w - 42, top: 14, right: w - 14, bottom: 42 };
    if st.hover_btn == 99 {
        draw_round_box(hdc, close_rc, 8, rgb(225, 29, 72), None);
    }
    SelectObject(hdc, f_bold as _);
    SetTextColor(hdc, if st.hover_btn == 99 { rgb(255, 255, 255) } else { rgb(145, 145, 160) });
    let mut x_txt = wide("✕");
    let mut crc = close_rc;
    DrawTextW(hdc, x_txt.as_mut_ptr(), -1, &mut crc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    // Заголовок
    SelectObject(hdc, f_title as _);
    SetTextColor(hdc, rgb(255, 255, 255));
    let mut t_rc = RECT { left: 76, top: 22, right: w - 50, bottom: 48 };
    let mut t_str = wide("Удаление VK Музыки");
    DrawTextW(hdc, t_str.as_mut_ptr(), -1, &mut t_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    SelectObject(hdc, f_sub as _);
    SetTextColor(hdc, rgb(150, 150, 168));
    let mut s_rc = RECT { left: 76, top: 46, right: w - 40, bottom: 68 };
    let mut s_str = wide("Нативный лаунчер удаления (Rust Engine v2.0)");
    DrawTextW(hdc, s_str.as_mut_ptr(), -1, &mut s_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    match st.step {
        UiStep::Confirm => {
            let mut info_rc = RECT { left: 26, top: 84, right: w - 26, bottom: 122 };
            SetTextColor(hdc, rgb(210, 210, 224));
            let mut info_s = wide("Вы действительно хотите удалить плеер VK Музыка с компьютера?");
            DrawTextW(hdc, info_s.as_mut_ptr(), -1, &mut info_rc, DT_LEFT | DT_WORDBREAK);

            // Чекбокс 1: Очистить кэш
            let cb1_card = RECT { left: 26, top: 130, right: w - 26, bottom: 178 };
            draw_round_box(hdc, cb1_card, 12, rgb(16, 16, 25), Some(rgb(38, 38, 52)));
            let cb1_box = RECT { left: 40, top: 144, right: 60, bottom: 164 };
            draw_round_box(
                hdc,
                cb1_box,
                6,
                if st.chk_cache { rgb(143, 43, 255) } else { rgb(28, 28, 40) },
                Some(rgb(90, 90, 115)),
            );
            if st.chk_cache {
                SelectObject(hdc, f_bold as _);
                SetTextColor(hdc, rgb(255, 255, 255));
                let mut v = wide("✓");
                let mut brc = cb1_box;
                DrawTextW(hdc, v.as_mut_ptr(), -1, &mut brc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(hdc, f_bold as _);
            SetTextColor(hdc, rgb(242, 242, 248));
            let mut l1 = wide("Очистить Турбо-кэш треков, обложек и баннеров");
            let mut l1_rc = RECT { left: 72, top: 130, right: w - 34, bottom: 178 };
            DrawTextW(hdc, l1.as_mut_ptr(), -1, &mut l1_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            // Чекбокс 2: Удалить сессию аккаунта
            let cb2_card = RECT { left: 26, top: 188, right: w - 26, bottom: 236 };
            draw_round_box(hdc, cb2_card, 12, rgb(16, 16, 25), Some(rgb(38, 38, 52)));
            let cb2_box = RECT { left: 40, top: 202, right: 60, bottom: 222 };
            draw_round_box(
                hdc,
                cb2_box,
                6,
                if st.chk_account { rgb(225, 29, 72) } else { rgb(28, 28, 40) },
                Some(rgb(90, 90, 115)),
            );
            if st.chk_account {
                SelectObject(hdc, f_bold as _);
                SetTextColor(hdc, rgb(255, 255, 255));
                let mut v = wide("✓");
                let mut brc = cb2_box;
                DrawTextW(hdc, v.as_mut_ptr(), -1, &mut brc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(hdc, f_bold as _);
            SetTextColor(hdc, rgb(242, 242, 248));
            let mut l2 = wide("Удалить сохранённый вход в аккаунт ВК и настройки");
            let mut l2_rc = RECT { left: 72, top: 188, right: w - 34, bottom: 236 };
            DrawTextW(hdc, l2.as_mut_ptr(), -1, &mut l2_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            // Кнопки Отмена и Удалить
            let cancel_rc = RECT { left: 26, top: h - 66, right: 170, bottom: h - 24 };
            draw_round_box(
                hdc,
                cancel_rc,
                11,
                if st.hover_btn == 1 { rgb(34, 34, 48) } else { rgb(22, 22, 32) },
                Some(rgb(55, 55, 72)),
            );
            SetTextColor(hdc, rgb(225, 225, 235));
            let mut c_txt = wide("Отмена");
            let mut c_rc = cancel_rc;
            DrawTextW(hdc, c_txt.as_mut_ptr(), -1, &mut c_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let del_rc = RECT { left: 184, top: h - 66, right: w - 26, bottom: h - 24 };
            draw_round_box(
                hdc,
                del_rc,
                11,
                if st.hover_btn == 2 { rgb(244, 63, 94) } else { rgb(225, 29, 72) },
                None,
            );
            SetTextColor(hdc, rgb(255, 255, 255));
            let mut d_txt = wide("Удалить VK Музыку");
            let mut d_rc = del_rc;
            DrawTextW(hdc, d_txt.as_mut_ptr(), -1, &mut d_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        UiStep::Removing | UiStep::Done => {
            SelectObject(hdc, f_bold as _);
            SetTextColor(hdc, rgb(240, 240, 248));
            let mut st_rc = RECT { left: 26, top: 132, right: w - 26, bottom: 162 };
            let mut st_w = wide(&st.status_text);
            DrawTextW(hdc, st_w.as_mut_ptr(), -1, &mut st_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            let rail = RECT { left: 26, top: 174, right: w - 26, bottom: 186 };
            draw_round_box(hdc, rail, 6, rgb(28, 28, 40), None);
            let fill_w = (((rail.right - rail.left) as f32) * (f32::from(st.progress) / 100.0)).round() as i32;
            if fill_w > 6 {
                let fill = RECT { left: 26, top: 174, right: 26 + fill_w, bottom: 186 };
                draw_round_box(hdc, fill, 6, rgb(143, 43, 255), None);
            }

            if st.step == UiStep::Done {
                let done_rc = RECT { left: w / 2 - 90, top: h - 66, right: w / 2 + 90, bottom: h - 24 };
                draw_round_box(hdc, done_rc, 11, rgb(143, 43, 255), None);
                SetTextColor(hdc, rgb(255, 255, 255));
                let mut ok_txt = wide("Завершить");
                let mut ok_r = done_rc;
                DrawTextW(hdc, ok_txt.as_mut_ptr(), -1, &mut ok_r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
    }

    let pen = CreatePen(PS_SOLID, 1, rgb(9, 9, 15));
    DeleteObject(pen as _);
    DeleteObject(f_title as _);
    DeleteObject(f_sub as _);
    DeleteObject(f_bold as _);

    BitBlt(hdc_win, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
    SelectObject(hdc, old_bmp);
    DeleteObject(bmp as _);
    DeleteDC(hdc);
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let state_ptr = GLOBAL_STATE;
    match msg {
        WM_PAINT => {
            if !state_ptr.is_null() {
                if let Ok(guard) = (*state_ptr).lock() {
                    draw_ui(hwnd, &guard);
                    return 0;
                }
            }
        }
        WM_MOUSEMOVE => {
            if !state_ptr.is_null() {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let w = rc.right;
                let h = rc.bottom;
                let mut next_hover = 0;
                if pt_in_rect(&RECT { left: w - 42, top: 14, right: w - 14, bottom: 42 }, x, y) {
                    next_hover = 99;
                } else if pt_in_rect(&RECT { left: 26, top: h - 66, right: 170, bottom: h - 24 }, x, y) {
                    next_hover = 1;
                } else if pt_in_rect(&RECT { left: 184, top: h - 66, right: w - 26, bottom: h - 24 }, x, y) {
                    next_hover = 2;
                }
                if let Ok(mut g) = (*state_ptr).lock() {
                    if g.hover_btn != next_hover {
                        g.hover_btn = next_hover;
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
        }
        WM_LBUTTONDOWN => {
            if !state_ptr.is_null() {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let w = rc.right;
                let h = rc.bottom;

                if pt_in_rect(&RECT { left: w - 42, top: 14, right: w - 14, bottom: 42 }, x, y) {
                    PostQuitMessage(0);
                    return 0;
                }
                if y < 68 {
                    ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                    return 0;
                }

                let mut start_uninstall = None;
                if let Ok(mut g) = (*state_ptr).lock() {
                    match g.step {
                        UiStep::Confirm => {
                            if pt_in_rect(&RECT { left: 26, top: 130, right: w - 26, bottom: 178 }, x, y) {
                                g.chk_cache = !g.chk_cache;
                                InvalidateRect(hwnd, null(), 0);
                            } else if pt_in_rect(&RECT { left: 26, top: 188, right: w - 26, bottom: 236 }, x, y) {
                                g.chk_account = !g.chk_account;
                                InvalidateRect(hwnd, null(), 0);
                            } else if pt_in_rect(&RECT { left: 26, top: h - 66, right: 170, bottom: h - 24 }, x, y) {
                                PostQuitMessage(0);
                            } else if pt_in_rect(&RECT { left: 184, top: h - 66, right: w - 26, bottom: h - 24 }, x, y) {
                                g.step = UiStep::Removing;
                                g.progress = 5;
                                g.status_text = "Подготовка к удалению...".to_string();
                                start_uninstall = Some((g.target_dir.clone(), g.chk_cache, g.chk_account));
                                InvalidateRect(hwnd, null(), 0);
                            }
                        }
                        UiStep::Done => {
                            if pt_in_rect(&RECT { left: w / 2 - 90, top: h - 66, right: w / 2 + 90, bottom: h - 24 }, x, y) {
                                PostQuitMessage(0);
                            }
                        }
                        UiStep::Removing => {}
                    }
                }

                if let Some((dir, cc, ra)) = start_uninstall {
                    let hwnd_val = hwnd as isize;
                    let state_addr = state_ptr as usize;
                    thread::spawn(move || {
                        run_uninstall_engine(&dir, cc, ra, false, |pct, msg| {
                            let st_ref = unsafe { &*(state_addr as *const Mutex<UninstallUiState>) };
                            if let Ok(mut g) = st_ref.lock() {
                                g.progress = pct;
                                g.status_text = msg.to_string();
                                if pct >= 100 {
                                    g.step = UiStep::Done;
                                }
                            }
                            PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0);
                        });
                    });
                }
                return 0;
            }
        }
        WM_APP_PROGRESS => {
            InvalidateRect(hwnd, null(), 0);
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
    let mut silent = false;
    let mut from_temp = false;
    let mut self_test_dir: Option<PathBuf> = None;
    let mut target_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a.eq_ignore_ascii_case("--silent") || a.eq_ignore_ascii_case("/S") {
            silent = true;
        } else if a.eq_ignore_ascii_case("--from-temp") {
            from_temp = true;
        } else if let Some(d) = a.strip_prefix("--dir=") {
            target_dir = PathBuf::from(d.trim_matches('"'));
        } else if a == "--self-test-uninstall" && i + 1 < args.len() {
            self_test_dir = Some(PathBuf::from(&args[i + 1]));
            i += 1;
        }
        i += 1;
    }

    if let Some(test_dir) = self_test_dir {
        run_uninstall_engine(&test_dir, true, false, true, |_, _| {});
        if test_dir.exists() {
            std::process::exit(1);
        }
        return;
    }

    // Копируем лаунчер в %TEMP%, чтобы гарантированно освободить папку установки при удалении
    let temp_root = env::temp_dir();
    if !from_temp
        && !target_dir
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with(&temp_root.to_string_lossy().to_ascii_lowercase())
    {
        if let Ok(self_exe) = env::current_exe() {
            let temp_exe = temp_root.join(format!("VKMusic-Uninstall-{}.exe", std::process::id()));
            if fs::copy(&self_exe, &temp_exe).is_ok() {
                let mut cmd = Command::new(&temp_exe);
                cmd.arg("--from-temp")
                    .arg(format!("--dir={}", target_dir.display()));
                if silent {
                    cmd.arg("--silent");
                }
                if cmd.spawn().is_ok() {
                    return;
                }
            }
        }
    }

    if silent {
        run_uninstall_engine(&target_dir, true, false, false, |_, _| {});
        self_delete_if_temp();
        return;
    }

    let state = Arc::new(Mutex::new(UninstallUiState {
        target_dir,
        step: UiStep::Confirm,
        chk_cache: true,
        chk_account: false,
        progress: 0,
        status_text: String::new(),
        hover_btn: 0,
    }));

    unsafe {
        GLOBAL_STATE = Arc::as_ptr(&state);
        let hinst = GetModuleHandleW(null());
        let cls_name = wide("VKMusicRustUninstallWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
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

        let w = 520;
        let h = 340;
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            cls_name.as_ptr(),
            wide("Удаление VK Музыки").as_ptr(),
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
            let round: i32 = 2; // DWMWCP_ROUND
            let _ = DwmSetWindowAttribute(hwnd, 33, &round as *const _ as _, 4);
        }

        ShowWindow(hwnd, SW_SHOW);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        GLOBAL_STATE = null();
    }

    self_delete_if_temp();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uninstall_removes_target_directory_cleanly() {
        let tmp = env::temp_dir().join(format!("vkm-uninst-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("VK Music.exe"), b"dummy").unwrap();
        run_uninstall_engine(&tmp, true, false, true, |_, _| {});
        assert!(!tmp.exists());
    }
}
