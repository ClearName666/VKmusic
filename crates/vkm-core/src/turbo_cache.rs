use crate::palette::{extract_vibrant_palette_from_bytes, RgbTriplet};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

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

const AUDIO_MEDIA_HOSTS: &[&str] = &[
    ".vkuseraudio.net",
    ".vkuseraudio.ru",
    ".vkuserlive.net",
    ".vkuser.net",
    ".userapi.com",
];

const MAX_RAM_IMAGE_BYTES: usize = 384 * 1024;
const MAX_RAM_IMAGE_ENTRIES: usize = 12;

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

fn remove_dir_contents_resilient(dir: &Path) {
    if !dir.exists() {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    remove_dir_contents_resilient(&path);
                    let _ = fs::remove_dir(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub bytes: u64,
    pub formatted: String,
    #[serde(default)]
    pub ok: bool,
}

#[derive(Clone)]
pub struct TurboCache {
    portable_data_dir: PathBuf,
    webview_data_dir: PathBuf,
    turbo_dir: PathBuf,
    media_dir: PathBuf,
    audio_dir: PathBuf,
    sections_dir: PathBuf,
    palette_file: PathBuf,
    inner: Arc<Mutex<TurboCacheInner>>,
}

struct TurboCacheInner {
    palettes: HashMap<String, RgbTriplet>,
    ram_images: HashMap<String, (String, Vec<u8>)>,
    ram_image_bytes: usize,
}

impl TurboCache {
    pub fn new(portable_data_dir: impl Into<PathBuf>, webview_data_dir: impl Into<PathBuf>) -> Self {
        let portable_data_dir = portable_data_dir.into();
        let webview_data_dir = webview_data_dir.into();
        let turbo_dir = portable_data_dir.join("turbo-cache");
        let media_dir = turbo_dir.join("media");
        let audio_dir = turbo_dir.join("audio");
        let sections_dir = turbo_dir.join("sections");

        // Удаляем устаревшие WebView/DOM-файлы прошлых версий, чтобы они не занимали место и ОЗУ
        for legacy_name in [
            "palettes.json",
            "palettes-v2.json",
            "section-snapshots.json",
            "dom-mirror-v3.json",
            "vkui-styles-v3.css",
        ] {
            let p = turbo_dir.join(legacy_name);
            if p.exists() {
                let _ = fs::remove_file(&p);
            }
        }
        let palette_file = turbo_dir.join("palettes-v3.json");

        let _ = fs::create_dir_all(&media_dir);
        let _ = fs::create_dir_all(&audio_dir);
        let _ = fs::create_dir_all(&sections_dir);

        let palettes: HashMap<String, RgbTriplet> = fs::read_to_string(&palette_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        Self {
            portable_data_dir,
            webview_data_dir,
            turbo_dir,
            media_dir,
            audio_dir,
            sections_dir,
            palette_file,
            inner: Arc::new(Mutex::new(TurboCacheInner {
                palettes,
                ram_images: HashMap::new(),
                ram_image_bytes: 0,
            })),
        }
    }

    pub fn turbo_dir(&self) -> &Path {
        &self.turbo_dir
    }

    pub fn audio_dir(&self) -> &Path {
        &self.audio_dir
    }

    pub fn cached_audio_path(&self, audio_key: &str) -> PathBuf {
        let safe: String = audio_key
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') { c } else { '_' })
            .collect();
        self.audio_dir.join(format!("{safe}.mp3"))
    }

    /// Ограничивает размер SSD-кэша аудиофайлов (`max_bytes`), удаляя самые старые треки (кроме защищённых активных ключей).
    pub fn enforce_audio_lru_budget(&self, max_bytes: u64, protected_keys: &[String]) {
        let Ok(entries) = fs::read_dir(&self.audio_dir) else {
            return;
        };
        let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total = 0u64;

        let protected_names: HashSet<String> = protected_keys
            .iter()
            .map(|k| format!("{k}.mp3").to_ascii_lowercase())
            .collect();

        for entry in entries.flatten() {
            let path = entry.path();
            let fname = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if fname.ends_with(".part") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total = total.saturating_add(meta.len());
                    if !protected_names.contains(&fname) {
                        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        files.push((path, meta.len(), mtime));
                    }
                }
            }
        }

        if total <= max_bytes {
            return;
        }
        files.sort_by_key(|(_, _, t)| *t);
        for (path, len, _) in files {
            if total <= max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }

    /// Освобождает оперативный буфер сырых картинок (например, при сворачивании в трей).
    pub fn trim_ram(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.ram_images.clear();
            guard.ram_images.shrink_to_fit();
            guard.ram_image_bytes = 0;
        }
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
            if guard.palettes.len() > 600 {
                let drop_keys: Vec<String> = guard.palettes.keys().take(150).cloned().collect();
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

    fn section_file_path(&self, key: &str) -> PathBuf {
        let hash = sha256_hex(key);
        self.sections_dir.join(format!("{}.json", &hash[..24]))
    }

    /// Читает сохранённый снимок раздела напрямую с SSD без удержания JSON в оперативной памяти.
    pub fn load_typed_section<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        if key.is_empty() {
            return None;
        }
        let path = self.section_file_path(key);
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Сохраняет снимок раздела на SSD для мгновенного старта за 0 мс при следующем входе.
    pub fn save_typed_section<T: Serialize>(&self, key: &str, value: &T) {
        if key.is_empty() {
            return;
        }
        let _ = fs::create_dir_all(&self.sections_dir);
        let path = self.section_file_path(key);
        if let Ok(json) = serde_json::to_string(value) {
            let _ = fs::write(path, json);
        }
    }

    /// Локальный SSD прокси обложек, баннеров и аватаров ВК с минимальным следом в ОЗУ (`<= 384 КБ`).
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
                let pal = self.get_palette(url).or_else(|| {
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

        let mut bytes = Vec::with_capacity(24 * 1024);
        resp.into_reader()
            .take(4 * 1024 * 1024)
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
        if bytes.len() > 96 * 1024 {
            return;
        }
        if let Ok(mut guard) = self.inner.lock() {
            if guard.ram_images.len() >= MAX_RAM_IMAGE_ENTRIES
                || guard.ram_image_bytes + bytes.len() > MAX_RAM_IMAGE_BYTES
            {
                guard.ram_images.clear();
                guard.ram_image_bytes = 0;
            }
            guard.ram_image_bytes += bytes.len();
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

    /// Очищает весь кэш обложек, треков, секций и старых папок БЕЗ удаления Cookies и DPAPI-сессии ВК!
    pub fn clear_all_caches(&self) -> CacheStats {
        if let Ok(mut guard) = self.inner.lock() {
            guard.palettes.clear();
            guard.ram_images.clear();
            guard.ram_images.shrink_to_fit();
            guard.ram_image_bytes = 0;
        }
        for dir in self.removable_cache_dirs() {
            if dir.exists() {
                remove_dir_contents_resilient(&dir);
                let _ = fs::remove_dir(&dir);
            }
        }
        let _ = fs::create_dir_all(&self.media_dir);
        let _ = fs::create_dir_all(&self.audio_dir);
        let _ = fs::create_dir_all(&self.sections_dir);
        let mut stats = self.get_cache_stats();
        stats.ok = true;
        stats
    }
}

pub fn parse_allowed_vk_stylesheet_url(raw: &str) -> Option<url::Url> {
    let u = url::Url::parse(raw.trim()).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    const ALLOWED_SUFFIXES: &[&str] = &[
        "vk.ru",
        "vk.com",
        "vkuser.net",
        "userapi.com",
        "vkuserphoto.ru",
        "vk-cdn.net",
        "mycdn.me",
        "vk-portal.net",
    ];
    let ok = ALLOWED_SUFFIXES
        .iter()
        .any(|suf| host == *suf || host.ends_with(&format!(".{suf}")));
    if ok {
        Some(u)
    } else {
        None
    }
}

pub fn sanitize_and_absolutize_css_sheet(css: &str, base_url: &url::Url) -> String {
    let mut body = String::with_capacity(css.len());
    for line in css.lines() {
        let trimmed = line.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("@charset ") || lower.starts_with("@import ") {
            continue;
        }
        body.push_str(line);
        body.push('\n');
    }

    let mut out = String::with_capacity(body.len() + 256);
    let mut rest = body.as_str();
    while let Some(pos) = rest.find("url(") {
        out.push_str(&rest[..pos + 4]);
        rest = &rest[pos + 4..];
        let Some(end_pos) = rest.find(')') else {
            out.push_str(rest);
            rest = "";
            break;
        };
        let raw_inner = rest[..end_pos].trim();
        let quote = if (raw_inner.starts_with('"') && raw_inner.ends_with('"'))
            || (raw_inner.starts_with('\'') && raw_inner.ends_with('\''))
        {
            Some(raw_inner.chars().next().unwrap())
        } else {
            None
        };
        let unquoted = if quote.is_some() && raw_inner.len() >= 2 {
            &raw_inner[1..raw_inner.len() - 1]
        } else {
            raw_inner
        }
        .trim();

        let low = unquoted.to_ascii_lowercase();
        let rewritten = if unquoted.is_empty()
            || low.starts_with("data:")
            || low.starts_with("http://")
            || low.starts_with("https://")
            || low.starts_with('#')
            || low.starts_with("blob:")
        {
            unquoted.to_string()
        } else if let Ok(joined) = base_url.join(unquoted) {
            joined.to_string()
        } else {
            unquoted.to_string()
        };

        if let Some(q) = quote {
            out.push(q);
            out.push_str(&rewritten);
            out.push(q);
        } else {
            out.push('"');
            out.push_str(&rewritten);
            out.push('"');
        }
        out.push(')');
        rest = &rest[end_pos + 1..];
    }
    out.push_str(rest);
    out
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
            "https://cs9-12v4.vkuseraudio.ru/s/v1/ac/seg-1.mp3",
            "audio/mpeg"
        ));
        assert!(!is_cacheable_audio_chunk(
            "https://cs9-12v4.vkuseraudio.net/s/v1/ac/index.m3u8",
            "application/vnd.apple.mpegurl"
        ));
    }

    #[test]
    fn test_turbo_cache_stats_and_one_click_clear_preserves_session() {
        let tmp = std::env::temp_dir().join(format!("vkm-tc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let wv_dir = tmp.join("webview");
        let cookies_dir = wv_dir.join("EBWebView").join("Default").join("Network");
        fs::create_dir_all(&cookies_dir).unwrap();
        let cookies_file = cookies_dir.join("Cookies");
        fs::write(&cookies_file, b"secret-vk-session-cookie").unwrap();
        let dpapi_file = tmp.join("vk-session.dpapi");
        fs::write(&dpapi_file, b"dpapi-encrypted-vault").unwrap();

        let tc = TurboCache::new(&tmp, &wv_dir);
        tc.set_palette("https://example.com/c.jpg", [[10, 20, 30], [40, 50, 60], [70, 80, 90]]);
        tc.save_typed_section("general", &vec!["track1", "track2"]);
        fs::write(tc.cached_audio_path("100_1"), vec![7u8; 600 * 1024]).unwrap();

        let loaded: Option<Vec<String>> = tc.load_typed_section("general");
        assert_eq!(loaded.unwrap().len(), 2);

        let before = tc.get_cache_stats();
        assert!(before.bytes >= 600 * 1024);

        let after = tc.clear_all_caches();
        assert_eq!(after.bytes, 0);
        assert_eq!(after.formatted, "0.0 МБ");
        assert!(cookies_file.exists(), "Cookies must NEVER be deleted on cache clear!");
        assert!(dpapi_file.exists(), "DPAPI vault must NEVER be deleted on cache clear!");
        assert!(tc.audio_dir().exists(), "Audio cache dir must be recreated cleanly!");
        let _ = fs::remove_dir_all(&tmp);
    }
}
