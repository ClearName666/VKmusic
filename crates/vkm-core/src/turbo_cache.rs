use crate::palette::{extract_vibrant_palette_from_bytes, RgbTriplet};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const IMAGE_AND_STATIC_HOSTS: &[&str] = &[
    ".userapi.com",
    ".vkuserphoto.ru",
    ".vk-cdn.net",
    ".mycdn.me",
    ".vk-portal.net",
    "st1-",
    "st2-",
    "st3-",
    "st4-",
    "st5-",
    "st6-",
    "st7-",
    "st8-",
    "vk.ru",
    "vk.com",
];

const AUDIO_MEDIA_HOSTS: &[&str] = &[".vkuseraudio.net", ".vkuserlive.net", ".userapi.com"];

pub fn is_immutable_static_or_image(url_str: &str, content_type: &str) -> bool {
    let lower = url_str.to_ascii_lowercase();
    let ct = content_type.to_ascii_lowercase();

    if lower.contains("captcha") || lower.contains("challenge") || lower.contains("not_robot") {
        return false;
    }

    if ct.starts_with("image/")
        || ct.contains("font/")
        || ct.contains("javascript")
        || ct.contains("text/css")
    {
        return IMAGE_AND_STATIC_HOSTS.iter().any(|h| lower.contains(h));
    }

    let path_part = lower.split('?').next().unwrap_or(&lower);
    [
        ".jpg", ".jpeg", ".png", ".webp", ".avif", ".gif", ".svg", ".woff2", ".woff", ".ttf",
    ]
    .iter()
    .any(|ext| path_part.ends_with(ext))
}

pub fn is_cacheable_audio_chunk(url_str: &str, content_type: &str) -> bool {
    let lower = url_str.to_ascii_lowercase();
    let ct = content_type.to_ascii_lowercase();

    if lower.contains(".m3u8") {
        return false;
    }

    let path_part = lower.split('?').next().unwrap_or(&lower);
    let audio_ext = [".mp3", ".m4a", ".aac", ".ogg", ".opus", ".ts"]
        .iter()
        .any(|ext| path_part.ends_with(ext));

    if ct.starts_with("audio/") || ct == "video/mp2t" || audio_ext {
        return AUDIO_MEDIA_HOSTS.iter().any(|h| lower.contains(h));
    }
    false
}

pub fn format_bytes_ru(bytes: u64) -> String {
    if bytes < 1024 * 100 {
        return "0.0 МБ".to_string();
    }
    let mb = (bytes as f64) / (1024.0 * 1024.0);
    if mb < 1024.0 {
        format!("{mb:.1} МБ")
    } else {
        format!("{:.2} ГБ", mb / 1024.0)
    }
}

pub fn directory_size_bytes(dir: &Path) -> u64 {
    if !dir.exists() {
        return 0;
    }
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    total = total.saturating_add(directory_size_bytes(&path));
                } else if meta.is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub bytes: u64,
    pub formatted: String,
    #[serde(default)]
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionSnapshotEntry {
    pub updated_at_ms: u128,
    pub data: serde_json::Value,
}

#[derive(Clone)]
pub struct TurboCache {
    portable_data_dir: PathBuf,
    webview_data_dir: PathBuf,
    turbo_dir: PathBuf,
    media_dir: PathBuf,
    palette_file: PathBuf,
    section_snap_file: PathBuf,
    inner: Arc<Mutex<TurboCacheInner>>,
}

struct TurboCacheInner {
    palettes: HashMap<String, RgbTriplet>,
    sections: HashMap<String, SectionSnapshotEntry>,
    ram_images: HashMap<String, (String, Vec<u8>)>,
}

impl TurboCache {
    pub fn new(portable_data_dir: impl Into<PathBuf>, webview_data_dir: impl Into<PathBuf>) -> Self {
        let portable_data_dir = portable_data_dir.into();
        let webview_data_dir = webview_data_dir.into();
        let turbo_dir = portable_data_dir.join("turbo-cache");
        let media_dir = turbo_dir.join("media");
        let legacy_palette_file = turbo_dir.join("palettes.json");
        if legacy_palette_file.exists() {
            let _ = fs::remove_file(&legacy_palette_file);
        }
        let legacy_palette_v2 = turbo_dir.join("palettes-v2.json");
        if legacy_palette_v2.exists() {
            let _ = fs::remove_file(&legacy_palette_v2);
        }
        let palette_file = turbo_dir.join("palettes-v3.json");
        let section_snap_file = turbo_dir.join("dom-mirror-v3.json");

        let _ = fs::create_dir_all(&media_dir);

        let palettes = fs::read_to_string(&palette_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let sections = fs::read_to_string(&section_snap_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        Self {
            portable_data_dir,
            webview_data_dir,
            turbo_dir,
            media_dir,
            palette_file,
            section_snap_file,
            inner: Arc::new(Mutex::new(TurboCacheInner {
                palettes,
                sections,
                ram_images: HashMap::new(),
            })),
        }
    }

    pub fn turbo_dir(&self) -> &Path {
        &self.turbo_dir
    }

    pub fn get_palette(&self, cover_url: &str) -> Option<RgbTriplet> {
        if cover_url.is_empty() {
            return None;
        }
        self.inner.lock().ok()?.palettes.get(cover_url).copied()
    }

    pub fn set_palette(&self, cover_url: &str, colors: RgbTriplet) {
        if cover_url.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.inner.lock() {
            if guard.palettes.len() > 900 {
                let drop_keys: Vec<String> = guard.palettes.keys().take(200).cloned().collect();
                for k in drop_keys {
                    guard.palettes.remove(&k);
                }
            }
            guard.palettes.insert(cover_url.to_string(), colors);
            let _ = fs::create_dir_all(&self.turbo_dir);
            if let Ok(json) = serde_json::to_string(&guard.palettes) {
                let _ = fs::write(&self.palette_file, json);
            }
        }
    }

    pub fn get_section_snapshot(&self, key: &str) -> Option<serde_json::Value> {
        self.inner
            .lock()
            .ok()?
            .sections
            .get(key)
            .map(|e| e.data.clone())
    }

    pub fn get_all_section_snapshots(&self) -> HashMap<String, serde_json::Value> {
        let Ok(guard) = self.inner.lock() else {
            return HashMap::new();
        };
        guard
            .sections
            .iter()
            .map(|(k, v)| (k.clone(), v.data.clone()))
            .collect()
    }

    pub fn set_section_snapshot(&self, key: &str, data: serde_json::Value) {
        if key.is_empty() {
            return;
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        if let Ok(mut guard) = self.inner.lock() {
            guard.sections.insert(
                key.to_string(),
                SectionSnapshotEntry {
                    updated_at_ms: now_ms,
                    data,
                },
            );
            let _ = fs::create_dir_all(&self.turbo_dir);
            if let Ok(json) = serde_json::to_string(&guard.sections) {
                let _ = fs::write(&self.section_snap_file, json);
            }
        }
    }

    /// Локальный SSD/RAM прокси обложек, баннеров и аватаров ВК:
    /// Первое обращение скачивает картинку, сохраняет на SSD и параллельно вычисляет палитру;
    /// Все последующие обращения отдаются за <0.2 мс напрямую из RAM/SSD без сети!
    pub fn fetch_or_cache_image(&self, url: &str) -> Option<(String, Vec<u8>, Option<RgbTriplet>)> {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return None;
        }
        let hash = sha256_hex(url);
        if let Ok(guard) = self.inner.lock() {
            if let Some((mime, bytes)) = guard.ram_images.get(&hash) {
                let pal = guard.palettes.get(url).copied();
                return Some((mime.clone(), bytes.clone(), pal));
            }
        }

        let bin_path = self.media_dir.join(format!("{hash}.bin"));
        let mime_path = self.media_dir.join(format!("{hash}.mime"));
        if bin_path.exists() {
            if let Ok(bytes) = fs::read(&bin_path) {
                let mime = fs::read_to_string(&mime_path)
                    .unwrap_or_else(|_| guess_mime_from_url(url).to_string());
                let pal = self
                    .get_palette(url)
                    .or_else(|| {
                        let p = extract_vibrant_palette_from_bytes(&bytes)?;
                        self.set_palette(url, p);
                        Some(p)
                    });
                self.remember_ram_image(hash, mime.clone(), bytes.clone());
                return Some((mime, bytes, pal));
            }
        }

        let agent = crate::https_agent().ok()?;
        let resp = agent
            .get(url)
            .set(
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/134.0.0.0 Safari/537.36",
            )
            .set("Accept", "image/jpeg,image/png,image/webp,*/*;q=0.8")
            .set("Referer", "https://vk.ru/")
            .timeout(std::time::Duration::from_secs(10))
            .call()
            .ok()?;

        let mime = resp
            .header("Content-Type")
            .unwrap_or_else(|| guess_mime_from_url(url))
            .split(';')
            .next()
            .unwrap_or("image/jpeg")
            .trim()
            .to_string();

        let mut bytes = Vec::with_capacity(32 * 1024);
        resp.into_reader()
            .take(8 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.is_empty() {
            return None;
        }

        let _ = fs::create_dir_all(&self.media_dir);
        let _ = fs::write(&bin_path, &bytes);
        let _ = fs::write(&mime_path, &mime);

        let pal = extract_vibrant_palette_from_bytes(&bytes);
        if let Some(p) = pal {
            self.set_palette(url, p);
        }
        self.remember_ram_image(hash, mime.clone(), bytes.clone());
        Some((mime, bytes, pal))
    }

    fn remember_ram_image(&self, hash: String, mime: String, bytes: Vec<u8>) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.ram_images.len() > 160 {
                guard.ram_images.clear();
            }
            guard.ram_images.insert(hash, (mime, bytes));
        }
    }

    fn removable_cache_dirs(&self) -> Vec<PathBuf> {
        let eb_default = self.webview_data_dir.join("EBWebView").join("Default");
        let legacy_session = self.portable_data_dir.join("session");
        vec![
            self.turbo_dir.clone(),
            eb_default.join("Cache"),
            eb_default.join("Code Cache"),
            eb_default.join("GPUCache"),
            eb_default.join("DawnCache"),
            eb_default.join("DawnWebGPUCache"),
            legacy_session.join("Cache"),
            legacy_session.join("Code Cache"),
            legacy_session.join("GPUCache"),
            self.portable_data_dir.join("Cache"),
            self.portable_data_dir.join("Code Cache"),
            self.portable_data_dir.join("GPUCache"),
        ]
    }

    pub fn get_cache_stats(&self) -> CacheStats {
        let mut seen = HashSet::new();
        let mut total = 0u64;
        for dir in self.removable_cache_dirs() {
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) {
                total = total.saturating_add(directory_size_bytes(&dir));
            }
        }
        CacheStats {
            bytes: total,
            formatted: format_bytes_ru(total),
            ok: true,
        }
    }

    /// Очищает весь кэш обложек, треков, баннеров и WebView2 БЕЗ удаления Cookies и сессии ВК!
    pub fn clear_all_caches(&self) -> CacheStats {
        if let Ok(mut guard) = self.inner.lock() {
            guard.palettes.clear();
            guard.sections.clear();
            guard.ram_images.clear();
        }
        for dir in self.removable_cache_dirs() {
            if dir.exists() {
                let _ = fs::remove_dir_all(&dir);
            }
        }
        let _ = fs::create_dir_all(&self.media_dir);
        let mut stats = self.get_cache_stats();
        stats.ok = true;
        stats
    }
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

fn guess_mime_from_url(url: &str) -> &'static str {
    let lower = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "image/jpeg"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_bytes_ru_and_cache_predicates() {
        assert_eq!(format_bytes_ru(0), "0.0 МБ");
        assert_eq!(format_bytes_ru(15 * 1024 * 1024), "15.0 МБ");
        assert!(is_immutable_static_or_image(
            "https://sun9-41.userapi.com/impf/cover.jpg",
            "image/jpeg"
        ));
        assert!(!is_immutable_static_or_image(
            "https://vk.ru/captcha.php?sid=123",
            "image/png"
        ));
        assert!(is_cacheable_audio_chunk(
            "https://cs9-12v4.vkuseraudio.net/s/v1/ac/seg-1.ts",
            "video/mp2t"
        ));
        assert!(!is_cacheable_audio_chunk(
            "https://cs9-12v4.vkuseraudio.net/s/v1/ac/index.m3u8",
            "application/vnd.apple.mpegurl"
        ));
    }

    #[test]
    fn test_turbo_cache_stats_and_one_click_clear_preserves_cookies() {
        let tmp = std::env::temp_dir().join(format!("vkm-tc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let wv_dir = tmp.join("webview");
        let cookies_dir = wv_dir.join("EBWebView").join("Default").join("Network");
        fs::create_dir_all(&cookies_dir).unwrap();
        let cookies_file = cookies_dir.join("Cookies");
        fs::write(&cookies_file, b"secret-vk-session-cookie").unwrap();

        let tc = TurboCache::new(&tmp, &wv_dir);
        tc.set_palette("https://example.com/c.jpg", [[10, 20, 30], [40, 50, 60], [70, 80, 90]]);
        fs::write(tc.turbo_dir().join("audio_chunk.bin"), vec![7u8; 600 * 1024]).unwrap();

        let before = tc.get_cache_stats();
        assert!(before.bytes >= 600 * 1024);
        assert_eq!(before.formatted, "0.6 МБ");

        let after = tc.clear_all_caches();
        assert_eq!(after.bytes, 0);
        assert_eq!(after.formatted, "0.0 МБ");
        assert!(cookies_file.exists(), "Cookies must NEVER be deleted on cache clear!");
        let _ = fs::remove_dir_all(&tmp);
    }
}
