use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024; // 4 МБ с ротацией в vkm-player.prev.log

pub struct DiagLogger {
    log_path: PathBuf,
    prev_path: PathBuf,
    inner: Mutex<Option<File>>,
}

static GLOBAL_LOGGER: OnceLock<DiagLogger> = OnceLock::new();

impl DiagLogger {
    pub fn new(base_data_dir: &Path) -> Self {
        let logs_dir = base_data_dir.join("logs");
        let _ = fs::create_dir_all(&logs_dir);
        let log_path = logs_dir.join("vkm-player.log");
        let prev_path = logs_dir.join("vkm-player.prev.log");
        let file = Self::open_with_rotation_check(&log_path, &prev_path);
        Self {
            log_path,
            prev_path,
            inner: Mutex::new(file),
        }
    }

    fn open_with_rotation_check(log_path: &Path, prev_path: &Path) -> Option<File> {
        if let Ok(meta) = fs::metadata(log_path) {
            if meta.len() >= MAX_LOG_BYTES {
                let _ = fs::remove_file(prev_path);
                let _ = fs::rename(log_path, prev_path);
            }
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .ok()
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    pub fn write_entry(&self, level: &str, stage: &str, message: &str) {
        let ts = format_utc_timestamp_ms(SystemTime::now());
        let clean_stage = stage
            .chars()
            .filter(|c| !matches!(c, '\r' | '\n'))
            .take(40)
            .collect::<String>();
        let sanitized_msg = redact_sensitive(message)
            .replace('\r', " ")
            .replace('\n', " ⏎ ");
        let line = format!("[{ts}] [{level}] [{clean_stage}] {sanitized_msg}\n");

        if let Ok(mut guard) = self.inner.lock() {
            let needs_rotate = guard
                .as_ref()
                .and_then(|f| f.metadata().ok())
                .map_or(false, |m| m.len() >= MAX_LOG_BYTES);

            if needs_rotate {
                *guard = None;
                let _ = fs::remove_file(&self.prev_path);
                let _ = fs::rename(&self.log_path, &self.prev_path);
                *guard = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.log_path)
                    .ok();
            }

            if guard.is_none() {
                *guard = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.log_path)
                    .ok();
            }

            if let Some(ref mut f) = *guard {
                let _ = f.write_all(line.as_bytes());
                let _ = f.flush();
            }
        }
    }
}

pub fn init_global_logger(base_data_dir: &Path) -> &'static DiagLogger {
    GLOBAL_LOGGER.get_or_init(|| DiagLogger::new(base_data_dir))
}

pub fn global_log_path() -> Option<&'static Path> {
    GLOBAL_LOGGER.get().map(|l| l.log_path())
}

pub fn log_info(stage: &str, msg: impl AsRef<str>) {
    if let Some(l) = GLOBAL_LOGGER.get() {
        l.write_entry("INFO", stage, msg.as_ref());
    }
}

pub fn log_warn(stage: &str, msg: impl AsRef<str>) {
    if let Some(l) = GLOBAL_LOGGER.get() {
        l.write_entry("WARN", stage, msg.as_ref());
    }
}

pub fn log_error(stage: &str, msg: impl AsRef<str>) {
    if let Some(l) = GLOBAL_LOGGER.get() {
        l.write_entry("ERROR", stage, msg.as_ref());
    }
}

/// Открывает папку с логом и выделяет `vkm-player.log` в Проводнике Windows (или открывает в Блокноте).
pub fn reveal_log_file_in_os(log_path: &Path) -> bool {
    if !log_path.exists() {
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = File::create(log_path);
    }
    #[cfg(windows)]
    {
        let select_arg = format!("/select,{}", log_path.display());
        if Command::new("explorer.exe").arg(select_arg).spawn().is_ok() {
            return true;
        }
        if Command::new("notepad.exe").arg(log_path).spawn().is_ok() {
            return true;
        }
    }
    false
}

/// Скрывает чувствительные токены и куки ВК во всех вхождениях строки, чтобы лог можно было безопасно изучать и отправлять.
pub fn redact_sensitive(raw: &str) -> String {
    let mut out = raw.to_string();
    for key in [
        "remixsid=",
        "remixnsid=",
        "remixstlid=",
        "remixdsid=",
        "remixdmgr=",
        "remixat=",
        "httoken=",
        "access_token=",
        "refresh_token=",
        "password=",
        "pass=",
    ] {
        let mut search_from = 0usize;
        while search_from < out.len() {
            let lower = out[search_from..].to_ascii_lowercase();
            let Some(rel_pos) = lower.find(key) else {
                break;
            };
            let val_start = search_from + rel_pos + key.len();
            let val_len = out[val_start..]
                .bytes()
                .take_while(|b| !matches!(b, b'&' | b';' | b' ' | b'"' | b'\'' | b',' | b'}'))
                .count();
            if val_len > 0 {
                out.replace_range(val_start..val_start + val_len, "<REDACTED>");
                search_from = val_start + "<REDACTED>".len();
            } else {
                search_from = val_start;
            }
        }
    }
    // Также маскируем JSON-поля вида "access_token":"..."
    for json_key in ["\"access_token\":\"", "\"logout_hash\":\""] {
        let mut search_from = 0usize;
        while search_from < out.len() {
            let lower = out[search_from..].to_ascii_lowercase();
            let Some(rel_pos) = lower.find(json_key) else {
                break;
            };
            let val_start = search_from + rel_pos + json_key.len();
            let val_len = out[val_start..]
                .bytes()
                .take_while(|&b| b != b'"')
                .count();
            if val_len > 0 {
                out.replace_range(val_start..val_start + val_len, "<REDACTED>");
                search_from = val_start + "<REDACTED>".len();
            } else {
                search_from = val_start;
            }
        }
    }
    out
}

/// Форматирует `SystemTime` в `YYYY-MM-DD HH:MM:SS.mmmZ` (алгоритм Говарда Хиннанта без внешних крейтов).
pub fn format_utc_timestamp_ms(t: SystemTime) -> String {
    let dur = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();

    let days = (total_secs / 86_400) as i64;
    let rem_secs = total_secs % 86_400;
    let hour = rem_secs / 3600;
    let min = (rem_secs % 3600) / 60;
    let sec = rem_secs % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02}.{millis:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_logger_writes_and_redacts_secrets() {
        let dir = std::env::temp_dir().join(format!("vkm-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let logger = DiagLogger::new(&dir);
        logger.write_entry(
            "INFO",
            "BOOT",
            "Startup url=https://vk.ru/audio?access_token=secret123&section=all cookie remixsid=abc999;",
        );
        let content = fs::read_to_string(logger.log_path()).expect("log file must exist");
        assert!(content.contains("[INFO] [BOOT]"));
        assert!(content.contains("access_token=<REDACTED>"));
        assert!(content.contains("remixsid=<REDACTED>"));
        assert!(!content.contains("secret123"));
        assert!(!content.contains("abc999"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_utc_timestamp_formatting() {
        let ts = format_utc_timestamp_ms(UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_123));
        assert_eq!(ts, "2023-11-14 22:13:20.123Z");
    }
}
