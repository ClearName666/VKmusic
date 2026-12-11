use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::decode_html_entities;
use crate::logger::{log_info, log_warn};
use crate::session_vault::{load_session_dpapi, save_session_dpapi, StoredCookie, VkSessionData};

pub const VK_WEB_APP_ID: &str = "6287487";
pub const VK_API_VERSION: &str = "5.245";
pub const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SectionKind {
    General,
    MyMusic,
    Explore,
    Updates,
    Podcasts { topic: String },
    Radio,
    Search { query: String },
    Playlist {
        owner_id: i64,
        playlist_id: i64,
        access_key: String,
        title: String,
    },
}

impl SectionKind {
    pub fn cache_key(&self) -> String {
        match self {
            SectionKind::General => "v4:general".to_string(),
            SectionKind::MyMusic => "v4:my_music".to_string(),
            SectionKind::Explore => "v4:explore".to_string(),
            SectionKind::Updates => "v4:updates".to_string(),
            SectionKind::Podcasts { topic } => format!("v4:podcasts:{}", topic.to_lowercase()),
            SectionKind::Radio => "v4:radio".to_string(),
            SectionKind::Search { query } => format!("v4:search:{}", query.trim().to_lowercase()),
            SectionKind::Playlist {
                owner_id,
                playlist_id,
                ..
            } => format!("v4:playlist:{owner_id}_{playlist_id}"),
        }
    }

    pub fn sidebar_id(&self) -> &'static str {
        match self {
            SectionKind::General => "general",
            SectionKind::MyMusic => "all",
            SectionKind::Explore => "explore",
            SectionKind::Updates => "updates",
            SectionKind::Podcasts { .. } => "podcasts",
            SectionKind::Radio => "radio",
            SectionKind::Search { .. } => "search",
            SectionKind::Playlist { .. } => "playlist",
        }
    }

    pub fn display_title(&self) -> String {
        match self {
            SectionKind::General => "Главная".to_string(),
            SectionKind::MyMusic => "Моя музыка".to_string(),
            SectionKind::Explore => "Обзор и Чарты".to_string(),
            SectionKind::Updates => "Новинки".to_string(),
            SectionKind::Podcasts { .. } => "Подкасты и Книги".to_string(),
            SectionKind::Radio => "Радиостанции".to_string(),
            SectionKind::Search { query } => format!("Поиск: {query}"),
            SectionKind::Playlist { title, .. } => title.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VkTrack {
    pub id: i64,
    pub owner_id: i64,
    pub access_key: String,
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub cover_url: String,
    pub stream_url: String,
    pub is_hls: bool,
    pub is_liked: bool,
    pub is_explicit: bool,
    pub is_live_radio: bool,
}

impl VkTrack {
    pub fn audio_key(&self) -> String {
        format!("{}_{}", self.owner_id, self.id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VkPlaylist {
    pub id: i64,
    pub owner_id: i64,
    pub access_key: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: String,
    pub count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SectionPageCursor {
    pub section_id: String,
    pub next_from: Option<String>,
    pub next_offset: u32,
    pub total_count: Option<u32>,
    pub can_load_more: bool,
    pub mix_fallback_pages: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VkSectionView {
    pub section_key: String,
    pub title: String,
    pub has_vk_mix_hero: bool,
    pub playlists: Vec<VkPlaylist>,
    pub tracks: Vec<VkTrack>,
    #[serde(default)]
    pub cursor: SectionPageCursor,
}

#[derive(Debug, Clone)]
pub enum VkApiError {
    Unauthorized(String),
    ChallengeRequired { redirect_uri: String },
    Network(String),
    Api { code: i64, msg: String },
}

impl std::fmt::Display for VkApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VkApiError::Unauthorized(m) => write!(f, "Требуется вход в аккаунт ВК ({m})"),
            VkApiError::ChallengeRequired { .. } => {
                write!(f, "ВК запросил проверку безопасности («Вы не робот»)")
            }
            VkApiError::Network(m) => write!(f, "Ошибка сети: {m}"),
            VkApiError::Api { code, msg } => write!(f, "Ошибка VK API #{code}: {msg}"),
        }
    }
}

#[derive(Clone)]
pub struct VkApiClient {
    session_file: PathBuf,
    session: Arc<Mutex<VkSessionData>>,
    section_ids: Arc<Mutex<HashMap<String, String>>>,
}

impl VkApiClient {
    pub fn new(session_file: impl Into<PathBuf>) -> Self {
        let session_file = session_file.into();
        let initial = load_session_dpapi(&session_file).unwrap_or_default();
        Self {
            session_file,
            session: Arc::new(Mutex::new(initial)),
            section_ids: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn has_session(&self) -> bool {
        self.session
            .lock()
            .map(|g| g.has_auth_cookies() || g.access_token.as_deref().map_or(false, |t| !t.is_empty()))
            .unwrap_or(false)
    }

    pub fn user_id(&self) -> Option<i64> {
        self.session.lock().ok().and_then(|g| g.user_id)
    }

    pub fn update_cookies_and_persist(&self, cookies: Vec<StoredCookie>) -> Result<(), String> {
        let mut guard = self.session.lock().map_err(|_| "session lock poisoned".to_string())?;
        guard.merge_cookies(cookies);
        // Сбрасываем старый токен, чтобы получить свежий под новые куки
        guard.access_token = None;
        guard.token_expires_unix = 0;
        save_session_dpapi(&self.session_file, &guard)
    }

    pub fn clear_session(&self) {
        if let Ok(mut guard) = self.session.lock() {
            *guard = VkSessionData::default();
        }
        if let Ok(mut sec) = self.section_ids.lock() {
            sec.clear();
        }
        crate::session_vault::delete_session_dpapi(&self.session_file);
    }

    fn now_unix() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    pub fn ensure_valid_token(&self, force_refresh: bool) -> Result<(String, String), VkApiError> {
        let (existing_tok, login_cookie, vk_cookie, has_cookies) = {
            let guard = self
                .session
                .lock()
                .map_err(|_| VkApiError::Unauthorized("session lock".into()))?;
            let now = Self::now_unix();
            let valid = !force_refresh
                && guard
                    .access_token
                    .as_ref()
                    .map_or(false, |t| !t.is_empty())
                && (guard.token_expires_unix == 0 || guard.token_expires_unix > now + 90);
            let tok = if valid { guard.access_token.clone() } else { None };
            (
                tok,
                guard.cookie_header_for_host("login.vk.ru"),
                guard.cookie_header_for_host("vk.ru"),
                guard.has_auth_cookies(),
            )
        };

        if let Some(tok) = existing_tok {
            return Ok((tok, vk_cookie));
        }

        if !has_cookies || login_cookie.is_empty() {
            return Err(VkApiError::Unauthorized("нет сохранённых кук сессии".into()));
        }

        let agent = crate::https_agent().map_err(VkApiError::Network)?;
        let resp = agent
            .post("https://login.vk.ru/?act=web_token")
            .set("User-Agent", CHROME_UA)
            .set("Origin", "https://vk.ru")
            .set("Referer", "https://vk.ru/")
            .set("Content-Type", "application/x-www-form-urlencoded")
            .set("Cookie", &login_cookie)
            .timeout(Duration::from_secs(10))
            .send_string(&format!("version=1&app_id={VK_WEB_APP_ID}&access_token="))
            .map_err(|e| VkApiError::Network(e.to_string()))?;

        let v: Value = resp
            .into_json()
            .map_err(|e| VkApiError::Network(format!("web_token JSON: {e}")))?;

        if v["type"].as_str() != Some("okay") {
            let err_info = v["error_info"]
                .as_str()
                .or_else(|| v["error"].as_str())
                .unwrap_or("unauthorized");
            log_warn("VK_API", format!("act=web_token rejected: {err_info}"));
            return Err(VkApiError::Unauthorized(err_info.to_string()));
        }

        let token = v["data"]["access_token"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        if token.is_empty() {
            return Err(VkApiError::Unauthorized("пустой access_token".into()));
        }
        let expires = v["data"]["expires"].as_u64().unwrap_or(0);
        let uid = v["data"]["user_id"].as_i64();

        if let Ok(mut guard) = self.session.lock() {
            guard.access_token = Some(token.clone());
            guard.token_expires_unix = expires;
            if uid.is_some() {
                guard.user_id = uid;
            }
            let _ = save_session_dpapi(&self.session_file, &guard);
        }

        log_info(
            "VK_API",
            format!("Refreshed web_token cleanly (uid={:?}, expires={expires})", uid),
        );
        Ok((token, vk_cookie))
    }

    pub fn call_method(&self, method: &str, params: &[(&str, String)]) -> Result<Value, VkApiError> {
        for attempt in 0..2 {
            let (token, vk_cookie) = self.ensure_valid_token(attempt > 0)?;
            let mut form = format!("access_token={}", urlencode(&token));
            for (k, val) in params {
                form.push('&');
                form.push_str(k);
                form.push('=');
                form.push_str(&urlencode(val));
            }

            let agent = crate::https_agent().map_err(VkApiError::Network)?;
            let url = format!("https://api.vk.ru/method/{method}?v={VK_API_VERSION}");
            let mut req = agent
                .post(&url)
                .set("User-Agent", CHROME_UA)
                .set("Origin", "https://vk.ru")
                .set("Referer", "https://vk.ru/")
                .set("Accept-Language", "ru-RU,ru;q=0.9,en;q=0.8")
                .set("Content-Type", "application/x-www-form-urlencoded")
                .timeout(Duration::from_secs(12));
            if !vk_cookie.is_empty() {
                req = req.set("Cookie", &vk_cookie);
            }

            let resp = req
                .send_string(&form)
                .map_err(|e| VkApiError::Network(e.to_string()))?;
            let json: Value = resp
                .into_json()
                .map_err(|e| VkApiError::Network(format!("{method} JSON: {e}")))?;

            if let Some(err) = json.get("error") {
                let code = err["error_code"].as_i64().unwrap_or(-1);
                let msg = err["error_msg"].as_str().unwrap_or("VK error").to_string();
                if code == 5 && attempt == 0 {
                    log_info("VK_API", format!("Token expired on {method}, refreshing silently..."));
                    continue;
                }
                if code == 5 {
                    return Err(VkApiError::Unauthorized(msg));
                }
                if code == 14 || code == 17 {
                    let redirect = err["redirect_uri"]
                        .as_str()
                        .or_else(|| err["captcha_img"].as_str())
                        .unwrap_or("https://vk.ru/audios0")
                        .to_string();
                    return Err(VkApiError::ChallengeRequired {
                        redirect_uri: redirect,
                    });
                }
                return Err(VkApiError::Api { code, msg });
            }

            if let Some(response) = json.get("response") {
                return Ok(response.clone());
            }
            return Err(VkApiError::Network(format!("Пустой ответ от {method}")));
        }
        Err(VkApiError::Unauthorized("Не удалось обновить токен ВК".into()))
    }

    fn ensure_catalog_sections_loaded(&self) -> Result<Option<Value>, VkApiError> {
        let has_secs = self
            .section_ids
            .lock()
            .map(|g| !g.is_empty())
            .unwrap_or(false);
        if has_secs {
            return Ok(None);
        }
        let res = self.call_method("catalog.getAudio", &[("need_blocks", "1".into())])?;
        self.record_section_ids_from_catalog(&res);
        Ok(Some(res))
    }

    fn record_section_ids_from_catalog(&self, res: &Value) {
        let Some(secs) = res["catalog"]["sections"].as_array() else {
            return;
        };
        let Ok(mut map) = self.section_ids.lock() else {
            return;
        };
        for s in secs {
            let Some(id) = s["id"].as_str() else { continue };
            let url = s["url"].as_str().unwrap_or_default().to_ascii_lowercase();
            let title = s["title"].as_str().unwrap_or_default().to_lowercase();
            if url.contains("section=general") || title.contains("главная") {
                map.insert("general".to_string(), id.to_string());
            } else if url.contains("section=all") || title.contains("моя музыка") {
                map.insert("all".to_string(), id.to_string());
            } else if url.contains("section=explore") || title.contains("обзор") {
                map.insert("explore".to_string(), id.to_string());
            } else if url.contains("section=radiostations") || title.contains("радио") {
                map.insert("radio".to_string(), id.to_string());
            } else if url.contains("section=updates") || title.contains("обновлен") || title.contains("новинк") {
                map.insert("updates".to_string(), id.to_string());
            }
        }
    }

    pub fn fetch_section(&self, kind: &SectionKind) -> Result<VkSectionView, VkApiError> {
        let my_uid = self.user_id();
        match kind {
            SectionKind::General => {
                let res = self.call_method("catalog.getAudio", &[("need_blocks", "1".into())])?;
                self.record_section_ids_from_catalog(&res);
                let mut view = parse_catalog_response(
                    &res,
                    &kind.cache_key(),
                    "Главная",
                    true,
                    my_uid,
                );
                if view.cursor.section_id.is_empty() {
                    if let Some(sid) = self
                        .section_ids
                        .lock()
                        .ok()
                        .and_then(|g| g.get("general").cloned())
                    {
                        view.cursor.section_id = sid;
                    }
                }
                view.cursor.can_load_more = true;
                Ok(view)
            }
            SectionKind::MyMusic => {
                let initial_limit: u32 = 120;
                let mut params = vec![
                    ("count", initial_limit.to_string()),
                    ("offset", "0".to_string()),
                ];
                if let Some(uid) = self.user_id() {
                    params.push(("owner_id", uid.to_string()));
                }
                let res = self.call_method("audio.get", &params)?;
                let my_uid = self.user_id();
                let mut tracks = Vec::new();
                let mut raw_len: u32 = 0;
                if let Some(items) = res["items"].as_array() {
                    raw_len = items.len() as u32;
                    for item in items {
                        if let Some(mut t) = parse_vk_track(item, my_uid) {
                            t.is_liked = true;
                            tracks.push(t);
                        }
                    }
                }
                let total_count = res["count"].as_u64().map(|c| c as u32);
                let next_offset = raw_len;
                let can_load_more = raw_len > 0
                    && total_count.map_or(raw_len >= initial_limit, |tot| next_offset < tot);
                let mut playlists = Vec::new();
                if let Some(uid) = my_uid {
                    if let Ok(pl_res) = self.call_method(
                        "audio.getPlaylists",
                        &[("owner_id", uid.to_string()), ("count", "30".to_string())],
                    ) {
                        if let Some(items) = pl_res["items"].as_array() {
                            for p in items {
                                if let Some(pl) = parse_vk_playlist(p) {
                                    playlists.push(pl);
                                }
                            }
                        }
                    }
                }
                Ok(VkSectionView {
                    section_key: kind.cache_key(),
                    title: "Моя музыка".to_string(),
                    has_vk_mix_hero: false,
                    playlists,
                    tracks,
                    cursor: SectionPageCursor {
                        section_id: String::new(),
                        next_from: None,
                        next_offset,
                        total_count,
                        can_load_more,
                        mix_fallback_pages: 0,
                    },
                })
            }
            SectionKind::Explore | SectionKind::Updates | SectionKind::Radio => {
                let _ = self.ensure_catalog_sections_loaded()?;
                let map_key = match kind {
                    SectionKind::Explore => "explore",
                    SectionKind::Updates => "updates",
                    SectionKind::Radio => "radio",
                    _ => "general",
                };
                let sec_id = self
                    .section_ids
                    .lock()
                    .ok()
                    .and_then(|g| g.get(map_key).cloned());
                let Some(sid) = sec_id else {
                    // Запасной путь через catalog.getAudio
                    let res = self.call_method("catalog.getAudio", &[("need_blocks", "1".into())])?;
                    self.record_section_ids_from_catalog(&res);
                    let mut view = parse_catalog_response(
                        &res,
                        &kind.cache_key(),
                        &kind.display_title(),
                        false,
                        my_uid,
                    );
                    if matches!(kind, SectionKind::Explore) {
                        view.cursor.can_load_more = true;
                    }
                    return Ok(view);
                };
                let res = self.call_method(
                    "catalog.getSection",
                    &[("section_id", sid.clone()), ("need_blocks", "1".into())],
                )?;
                if matches!(kind, SectionKind::Radio) {
                    Ok(parse_radio_section_response(&res, &kind.cache_key()))
                } else {
                    let mut view = parse_catalog_response(
                        &res,
                        &kind.cache_key(),
                        &kind.display_title(),
                        false,
                        my_uid,
                    );
                    if view.cursor.section_id.is_empty() {
                        view.cursor.section_id = sid;
                    }
                    if matches!(kind, SectionKind::Explore) {
                        view.cursor.can_load_more = true;
                    } else {
                        view.cursor.can_load_more =
                            view.cursor.next_from.is_some() && !view.cursor.section_id.is_empty();
                    }
                    Ok(view)
                }
            }
            SectionKind::Podcasts { topic } => {
                let q = if topic.trim().is_empty() {
                    "подкаст"
                } else {
                    topic.trim()
                };
                let res = self.call_method(
                    "catalog.getAudioSearch",
                    &[("need_blocks", "1".into()), ("query", q.to_string())],
                )?;
                let mut view = parse_catalog_response(
                    &res,
                    &kind.cache_key(),
                    &kind.display_title(),
                    false,
                    my_uid,
                );
                view.cursor.next_offset = view.tracks.len() as u32;
                view.cursor.can_load_more = (view.cursor.next_from.is_some()
                    && !view.cursor.section_id.is_empty())
                    || !view.tracks.is_empty();
                Ok(view)
            }
            SectionKind::Search { query } => {
                let res = self.call_method(
                    "catalog.getAudioSearch",
                    &[("need_blocks", "1".into()), ("query", query.trim().to_string())],
                )?;
                let mut view = parse_catalog_response(
                    &res,
                    &kind.cache_key(),
                    &kind.display_title(),
                    false,
                    my_uid,
                );
                view.cursor.next_offset = view.tracks.len() as u32;
                view.cursor.can_load_more = (view.cursor.next_from.is_some()
                    && !view.cursor.section_id.is_empty())
                    || !view.tracks.is_empty();
                Ok(view)
            }
            SectionKind::Playlist {
                owner_id,
                playlist_id,
                access_key,
                title,
            } => {
                let initial_limit: u32 = 120;
                let mut params = vec![
                    ("owner_id", owner_id.to_string()),
                    ("album_id", playlist_id.to_string()),
                    ("count", initial_limit.to_string()),
                    ("offset", "0".to_string()),
                ];
                if !access_key.is_empty() {
                    params.push(("access_key", access_key.clone()));
                }
                let res = self.call_method("audio.get", &params)?;
                let mut tracks = Vec::new();
                let mut raw_len: u32 = 0;
                if let Some(items) = res["items"].as_array() {
                    raw_len = items.len() as u32;
                    for item in items {
                        if let Some(t) = parse_vk_track(item, my_uid) {
                            tracks.push(t);
                        }
                    }
                }
                let total_count = res["count"].as_u64().map(|c| c as u32);
                let next_offset = raw_len;
                let can_load_more = raw_len > 0
                    && total_count.map_or(raw_len >= initial_limit, |tot| next_offset < tot);
                Ok(VkSectionView {
                    section_key: kind.cache_key(),
                    title: title.clone(),
                    has_vk_mix_hero: false,
                    playlists: Vec::new(),
                    tracks,
                    cursor: SectionPageCursor {
                        section_id: String::new(),
                        next_from: None,
                        next_offset,
                        total_count,
                        can_load_more,
                        mix_fallback_pages: 0,
                    },
                })
            }
        }
    }

    /// Подгружает следующую страницу треков раздела для бесконечной прокрутки.
    pub fn fetch_section_more(
        &self,
        kind: &SectionKind,
        cursor: &SectionPageCursor,
    ) -> Result<(Vec<VkTrack>, SectionPageCursor), VkApiError> {
        let my_uid = self.user_id();
        match kind {
            SectionKind::MyMusic => {
                let batch_limit: u32 = 100;
                let mut params = vec![
                    ("count", batch_limit.to_string()),
                    ("offset", cursor.next_offset.to_string()),
                ];
                if let Some(uid) = my_uid {
                    params.push(("owner_id", uid.to_string()));
                }
                let res = self.call_method("audio.get", &params)?;
                let mut tracks = Vec::new();
                let mut raw_len: u32 = 0;
                if let Some(items) = res["items"].as_array() {
                    raw_len = items.len() as u32;
                    for item in items {
                        if let Some(mut t) = parse_vk_track(item, my_uid) {
                            t.is_liked = true;
                            tracks.push(t);
                        }
                    }
                }
                let total_count = res["count"]
                    .as_u64()
                    .map(|c| c as u32)
                    .or(cursor.total_count);
                let next_offset = cursor.next_offset.saturating_add(raw_len);
                let can_load_more = raw_len > 0
                    && total_count.map_or(raw_len >= batch_limit, |tot| next_offset < tot);
                Ok((
                    tracks,
                    SectionPageCursor {
                        section_id: String::new(),
                        next_from: None,
                        next_offset,
                        total_count,
                        can_load_more,
                        mix_fallback_pages: 0,
                    },
                ))
            }
            SectionKind::Playlist {
                owner_id,
                playlist_id,
                access_key,
                ..
            } => {
                let batch_limit: u32 = 100;
                let mut params = vec![
                    ("owner_id", owner_id.to_string()),
                    ("album_id", playlist_id.to_string()),
                    ("count", batch_limit.to_string()),
                    ("offset", cursor.next_offset.to_string()),
                ];
                if !access_key.is_empty() {
                    params.push(("access_key", access_key.clone()));
                }
                let res = self.call_method("audio.get", &params)?;
                let mut tracks = Vec::new();
                let mut raw_len: u32 = 0;
                if let Some(items) = res["items"].as_array() {
                    raw_len = items.len() as u32;
                    for item in items {
                        if let Some(t) = parse_vk_track(item, my_uid) {
                            tracks.push(t);
                        }
                    }
                }
                let total_count = res["count"]
                    .as_u64()
                    .map(|c| c as u32)
                    .or(cursor.total_count);
                let next_offset = cursor.next_offset.saturating_add(raw_len);
                let can_load_more = raw_len > 0
                    && total_count.map_or(raw_len >= batch_limit, |tot| next_offset < tot);
                Ok((
                    tracks,
                    SectionPageCursor {
                        section_id: String::new(),
                        next_from: None,
                        next_offset,
                        total_count,
                        can_load_more,
                        mix_fallback_pages: 0,
                    },
                ))
            }
            SectionKind::General
            | SectionKind::Explore
            | SectionKind::Updates
            | SectionKind::Search { .. }
            | SectionKind::Podcasts { .. } => {
                if !cursor.section_id.is_empty() {
                    if let Some(ref start_from) = cursor.next_from {
                        let res = self.call_method(
                            "catalog.getSection",
                            &[
                                ("section_id", cursor.section_id.clone()),
                                ("start_from", start_from.clone()),
                                ("need_blocks", "1".into()),
                            ],
                        )?;
                        let mut next_view = parse_catalog_response(
                            &res,
                            &kind.cache_key(),
                            &kind.display_title(),
                            false,
                            my_uid,
                        );
                        if next_view.cursor.section_id.is_empty() {
                            next_view.cursor.section_id = cursor.section_id.clone();
                        }
                        if next_view.cursor.next_from.as_deref() == Some(start_from.as_str()) {
                            next_view.cursor.next_from = None;
                        }
                        next_view.cursor.next_offset =
                            cursor.next_offset.saturating_add(next_view.tracks.len() as u32);
                        next_view.cursor.mix_fallback_pages = cursor.mix_fallback_pages;

                        if !next_view.tracks.is_empty() || next_view.cursor.next_from.is_some() {
                            next_view.cursor.can_load_more = match kind {
                                SectionKind::General | SectionKind::Explore => {
                                    next_view.cursor.next_from.is_some()
                                        || next_view.cursor.mix_fallback_pages < 8
                                }
                                SectionKind::Search { .. } | SectionKind::Podcasts { .. } => {
                                    next_view.cursor.next_from.is_some()
                                        || next_view.cursor.next_offset < 480
                                }
                                _ => next_view.cursor.next_from.is_some(),
                            };
                            return Ok((next_view.tracks, next_view.cursor));
                        }
                    }
                }

                // Резервный поток рекомендаций для «Главной» и «Обзора», чтобы лента не упиралась в тупик
                if matches!(kind, SectionKind::General | SectionKind::Explore)
                    && cursor.mix_fallback_pages < 8
                {
                    let tracks = self.fetch_vk_mix_batch(24)?;
                    let next_pages = cursor.mix_fallback_pages + 1;
                    let can_load_more = !tracks.is_empty() && next_pages < 8;
                    return Ok((
                        tracks,
                        SectionPageCursor {
                            section_id: cursor.section_id.clone(),
                            next_from: None,
                            next_offset: cursor.next_offset.saturating_add(24),
                            total_count: None,
                            can_load_more,
                            mix_fallback_pages: next_pages,
                        },
                    ));
                }

                // Резервный поиск по смещению для «Поиска» и «Подкастов»
                let search_q = match kind {
                    SectionKind::Search { query } => Some(query.trim().to_string()),
                    SectionKind::Podcasts { topic } => Some(if topic.trim().is_empty() {
                        "подкаст".to_string()
                    } else {
                        topic.trim().to_string()
                    }),
                    _ => None,
                };
                if let Some(q) = search_q {
                    if !q.is_empty() && cursor.next_offset < 480 {
                        let batch_limit: u32 = 60;
                        match self.call_method(
                            "audio.search",
                            &[
                                ("q", q),
                                ("count", batch_limit.to_string()),
                                ("offset", cursor.next_offset.to_string()),
                                ("auto_complete", "1".into()),
                            ],
                        ) {
                            Ok(res) => {
                                let mut tracks = Vec::new();
                                let mut raw_len: u32 = 0;
                                if let Some(items) = res["items"].as_array() {
                                    raw_len = items.len() as u32;
                                    for item in items {
                                        if let Some(t) = parse_vk_track(item, my_uid) {
                                            tracks.push(t);
                                        }
                                    }
                                }
                                let total_count = res["count"]
                                    .as_u64()
                                    .map(|c| (c as u32).min(480))
                                    .or(cursor.total_count);
                                let next_offset = cursor.next_offset.saturating_add(raw_len);
                                let can_load_more = raw_len > 0
                                    && total_count.map_or(raw_len >= batch_limit, |tot| {
                                        next_offset < tot
                                    });
                                return Ok((
                                    tracks,
                                    SectionPageCursor {
                                        section_id: cursor.section_id.clone(),
                                        next_from: None,
                                        next_offset,
                                        total_count,
                                        can_load_more,
                                        mix_fallback_pages: cursor.mix_fallback_pages,
                                    },
                                ));
                            }
                            Err(VkApiError::Api { .. }) => {}
                            Err(e) => return Err(e),
                        }
                    }
                }

                Ok((
                    Vec::new(),
                    SectionPageCursor {
                        can_load_more: false,
                        next_from: None,
                        ..cursor.clone()
                    },
                ))
            }
            SectionKind::Radio => Ok((
                Vec::new(),
                SectionPageCursor {
                    can_load_more: false,
                    ..cursor.clone()
                },
            )),
        }
    }

    /// Загружает свежую порцию персональной умной волны «VK Микс».
    pub fn fetch_vk_mix_batch(&self, count: usize) -> Result<Vec<VkTrack>, VkApiError> {
        let res = self.call_method(
            "audio.getStreamMixAudios",
            &[
                ("mix_id", "common".to_string()),
                ("count", count.clamp(3, 25).to_string()),
            ],
        )?;
        let my_uid = self.user_id();
        let mut tracks = Vec::new();
        let arr_opt = res.as_array().or_else(|| res["items"].as_array());
        if let Some(arr) = arr_opt {
            for item in arr {
                if let Some(t) = parse_vk_track(item, my_uid) {
                    tracks.push(t);
                }
            }
        }
        Ok(tracks)
    }

    /// Обновляет прямой URL трека, если сохранённая в снимке ссылка устарела (`403/404`).
    pub fn refresh_track_url(
        &self,
        owner_id: i64,
        track_id: i64,
        access_key: &str,
    ) -> Result<Option<(String, bool)>, VkApiError> {
        let full_id = if access_key.is_empty() {
            format!("{owner_id}_{track_id}")
        } else {
            format!("{owner_id}_{track_id}_{access_key}")
        };
        let res = self.call_method("audio.getById", &[("audios", full_id)])?;
        let my_uid = self.user_id();
        if let Some(first) = res.as_array().and_then(|a| a.first()) {
            if let Some(t) = parse_vk_track(first, my_uid) {
                if !t.stream_url.is_empty() {
                    return Ok(Some((t.stream_url, t.is_hls)));
                }
            }
        }
        Ok(None)
    }

    /// Добавляет трек в «Мою музыку» (`audio.add`, возвращая `(my_uid, new_audio_id)`)
    /// или удаляет из неё (`audio.delete`, с поддержкой сохранённого собственного ID и поиска в своей аудиотеке).
    pub fn set_track_liked(
        &self,
        track: &VkTrack,
        like: bool,
        mapped_own_audio_id: Option<i64>,
    ) -> Result<Option<(i64, i64)>, VkApiError> {
        if like {
            let mut params = vec![
                ("audio_id", track.id.to_string()),
                ("owner_id", track.owner_id.to_string()),
            ];
            if !track.access_key.is_empty() {
                params.push(("access_key", track.access_key.clone()));
            }
            let res = self.call_method("audio.add", &params)?;
            let new_id = res
                .as_i64()
                .or_else(|| res["audio_id"].as_i64())
                .filter(|&id| id > 1);
            Ok(self.user_id().zip(new_id))
        } else {
            let my_uid = self.user_id();
            let mut candidates: Vec<(i64, i64)> = Vec::with_capacity(4);
            let mut push_unique = |pair: (i64, i64)| {
                if !candidates.contains(&pair) {
                    candidates.push(pair);
                }
            };
            if let Some(own_id) = mapped_own_audio_id {
                push_unique((my_uid.unwrap_or(track.owner_id), own_id));
            }
            if Some(track.owner_id) == my_uid {
                push_unique((track.owner_id, track.id));
            } else {
                if let Some(uid) = my_uid {
                    push_unique((uid, track.id));
                }
                push_unique((track.owner_id, track.id));
            }

            let mut last_api_err: Option<VkApiError> = None;
            for (owner_id, audio_id) in candidates {
                let params = vec![
                    ("audio_id", audio_id.to_string()),
                    ("owner_id", owner_id.to_string()),
                ];
                match self.call_method("audio.delete", &params) {
                    Ok(_) => return Ok(None),
                    Err(
                        e @ (VkApiError::Network(_)
                        | VkApiError::Unauthorized(_)
                        | VkApiError::ChallengeRequired { .. }),
                    ) => return Err(e),
                    Err(e) => {
                        last_api_err = Some(e);
                    }
                }
            }

            // Если чужой трек был добавлен в «Мою музыку» в прошлых сессиях или с телефона —
            // находим собственный `audio_id` в личной аудиотеке (`own=1`) и удаляем его!
            if let Some(uid) = my_uid {
                if track.owner_id != uid {
                    let q = format!("{} {}", track.artist.trim(), track.title.trim());
                    if !q.trim().is_empty() {
                        if let Ok(res) = self.call_method(
                            "audio.search",
                            &[
                                ("q", q),
                                ("own", "1".into()),
                                ("count", "30".into()),
                                ("auto_complete", "0".into()),
                            ],
                        ) {
                            let target_title = track.title.trim().to_lowercase();
                            let target_artist = track.artist.trim().to_lowercase();
                            if let Some(items) = res["items"].as_array() {
                                for item in items {
                                    if let Some(cand) = parse_vk_track(item, my_uid) {
                                        let dur_ok =
                                            cand.duration.abs_diff(track.duration) <= 2;
                                        if cand.owner_id == uid
                                            && dur_ok
                                            && cand.title.trim().to_lowercase() == target_title
                                            && cand.artist.trim().to_lowercase() == target_artist
                                        {
                                            let del_params = vec![
                                                ("audio_id", cand.id.to_string()),
                                                ("owner_id", uid.to_string()),
                                            ];
                                            if self.call_method("audio.delete", &del_params).is_ok()
                                            {
                                                return Ok(None);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if let Some(err) = last_api_err {
                Err(err)
            } else {
                Ok(None)
            }
        }
    }
}

pub fn parse_vk_track(v: &Value, my_uid: Option<i64>) -> Option<VkTrack> {
    let id = v["id"].as_i64()?;
    let owner_id = v["owner_id"].as_i64()?;
    let access_key = v["access_key"].as_str().unwrap_or_default().to_string();

    let base_title = decode_html_entities(v["title"].as_str().unwrap_or("Без названия").trim());
    let subtitle = decode_html_entities(v["subtitle"].as_str().unwrap_or_default().trim());
    let title = if !subtitle.is_empty() && !base_title.to_lowercase().contains(&subtitle.to_lowercase()) {
        format!("{base_title} ({subtitle})")
    } else {
        base_title
    };

    let artist = decode_html_entities(v["artist"].as_str().unwrap_or("Неизвестный исполнитель").trim());
    let duration = v["duration"].as_u64().unwrap_or(0) as u32;

    let cover_url = extract_photo_url(&v["album"]["thumb"])
        .or_else(|| extract_photo_url(&v["thumb"]))
        .unwrap_or_default();

    let raw_url = v["url"].as_str().unwrap_or_default().trim();
    let usable_raw_url = if !raw_url.is_empty() && !raw_url.contains("audio_api_unavailable") {
        Some(raw_url.to_string())
    } else {
        None
    };

    let stream_mp3 = v["audio_streams"]
        .as_array()
        .and_then(|arr| arr.iter().find(|s| s["type"].as_str() == Some("mp3")))
        .and_then(|s| s["url"].as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let stream_hls = v["audio_streams"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|s| matches!(s["type"].as_str(), Some("hls_ts" | "hls_range")))
        })
        .and_then(|s| s["url"].as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let stream_url = usable_raw_url
        .or(stream_mp3)
        .or(stream_hls)
        .unwrap_or_default();

    if stream_url.is_empty() {
        return None;
    }

    let is_hls = stream_url.split('?').next().unwrap_or(&stream_url).ends_with(".m3u8");
    let is_liked = v["like"].as_bool().unwrap_or_else(|| my_uid == Some(owner_id));
    let is_explicit = v["is_explicit"].as_bool().unwrap_or(false);

    Some(VkTrack {
        id,
        owner_id,
        access_key,
        title,
        artist,
        duration,
        cover_url,
        stream_url,
        is_hls,
        is_liked,
        is_explicit,
        is_live_radio: false,
    })
}

pub fn parse_vk_playlist(v: &Value) -> Option<VkPlaylist> {
    let id = v["id"].as_i64()?;
    let owner_id = v["owner_id"].as_i64()?;
    let access_key = v["access_key"].as_str().unwrap_or_default().to_string();
    let title = decode_html_entities(v["title"].as_str()?.trim());
    if title.is_empty() {
        return None;
    }
    let count = v["count"].as_u64().unwrap_or(0) as u32;
    let desc = decode_html_entities(v["description"].as_str().unwrap_or_default().trim());
    let subtitle = if !desc.is_empty() {
        desc.chars().take(48).collect()
    } else if let Some(year) = v["year"].as_u64() {
        format!("{year} • {count} треков")
    } else if count > 0 {
        format!("{count} треков")
    } else {
        "Плейлист".to_string()
    };

    let cover_url = extract_photo_url(&v["photo"])
        .or_else(|| {
            v["thumbs"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(extract_photo_url)
        })
        .unwrap_or_default();

    Some(VkPlaylist {
        id,
        owner_id,
        access_key,
        title,
        subtitle,
        cover_url,
        count,
    })
}

fn find_active_catalog_section(res: &Value) -> Option<&Value> {
    if res["section"].is_object() {
        return Some(&res["section"]);
    }
    if let Some(secs) = res["catalog"]["sections"].as_array() {
        if let Some(def_id) = res["catalog"]["default_section"].as_str() {
            if let Some(found) = secs.iter().find(|s| s["id"].as_str() == Some(def_id)) {
                return Some(found);
            }
        }
        return secs.first();
    }
    None
}

fn parse_catalog_response(
    res: &Value,
    section_key: &str,
    default_title: &str,
    allow_mix_hero: bool,
    my_uid: Option<i64>,
) -> VkSectionView {
    let mut track_map: HashMap<String, VkTrack> = HashMap::new();
    let mut fallback_tracks: Vec<VkTrack> = Vec::new();
    if let Some(arr) = res["audios"].as_array() {
        for a in arr {
            if let Some(t) = parse_vk_track(a, my_uid) {
                track_map.insert(t.audio_key(), t.clone());
                fallback_tracks.push(t);
            }
        }
    }

    let mut playlist_map: HashMap<String, VkPlaylist> = HashMap::new();
    let mut fallback_playlists: Vec<VkPlaylist> = Vec::new();
    for key in ["playlists", "albums"] {
        if let Some(arr) = res[key].as_array() {
            for p in arr {
                if let Some(pl) = parse_vk_playlist(p) {
                    let k = format!("{}_{}", pl.owner_id, pl.id);
                    if !playlist_map.contains_key(&k) {
                        playlist_map.insert(k, pl.clone());
                        fallback_playlists.push(pl);
                    }
                }
            }
        }
    }

    let mut ordered_tracks: Vec<VkTrack> = Vec::new();
    let mut seen_tracks: HashSet<String> = HashSet::new();
    let mut ordered_playlists: Vec<VkPlaylist> = Vec::new();
    let mut seen_playlists: HashSet<String> = HashSet::new();

    let active_sec = find_active_catalog_section(res);
    let section_id = active_sec
        .and_then(|s| s["id"].as_str())
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let next_from = active_sec
        .and_then(|s| s["next_from"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(blocks) = active_sec.and_then(|s| s["blocks"].as_array()) {
        for b in blocks {
            if let Some(aids) = b["audios_ids"].as_array() {
                for aid in aids {
                    if let Some(s) = aid.as_str() {
                        // Формат "ownerId_audioId" или "ownerId_audioId_accessKey"
                        let mut parts = s.split('_');
                        if let (Some(o), Some(i)) = (parts.next(), parts.next()) {
                            let short_key = format!("{o}_{i}");
                            if let Some(t) = track_map.get(&short_key) {
                                if seen_tracks.insert(short_key) {
                                    ordered_tracks.push(t.clone());
                                }
                            }
                        }
                    }
                }
            }
            if let Some(pids) = b["playlists_ids"].as_array() {
                for pid in pids {
                    if let Some(s) = pid.as_str() {
                        let mut parts = s.split('_');
                        if let (Some(o), Some(i)) = (parts.next(), parts.next()) {
                            let short_key = format!("{o}_{i}");
                            if let Some(p) = playlist_map.get(&short_key) {
                                if seen_playlists.insert(short_key) {
                                    ordered_playlists.push(p.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Дополняем оставшимися элементами из ответа, чтобы не терять рекомендации
    for t in fallback_tracks {
        if seen_tracks.insert(t.audio_key()) {
            ordered_tracks.push(t);
        }
    }
    for p in fallback_playlists {
        let k = format!("{}_{}", p.owner_id, p.id);
        if seen_playlists.insert(k) {
            ordered_playlists.push(p);
        }
    }

    let has_mix = allow_mix_hero
        && (res["audio_stream_mixes"]
            .as_array()
            .map_or(true, |a| !a.is_empty()));

    let can_load_more = next_from.is_some() && !section_id.is_empty();
    VkSectionView {
        section_key: section_key.to_string(),
        title: default_title.to_string(),
        has_vk_mix_hero: has_mix,
        playlists: ordered_playlists,
        tracks: ordered_tracks,
        cursor: SectionPageCursor {
            section_id,
            next_from,
            next_offset: 0,
            total_count: None,
            can_load_more,
            mix_fallback_pages: 0,
        },
    }
}

fn parse_radio_section_response(res: &Value, section_key: &str) -> VkSectionView {
    let mut tracks = Vec::new();
    if let Some(arr) = res["radio_stations"].as_array() {
        for r in arr {
            let id = r["id"].as_i64().unwrap_or(0);
            let name = decode_html_entities(
                r["name"]
                    .as_str()
                    .or_else(|| r["title"].as_str())
                    .unwrap_or("Радиостанция")
                    .trim(),
            );
            let stream_url = r["stream_url"]
                .as_str()
                .or_else(|| r["stream"]["url"].as_str())
                .or_else(|| r["url"].as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            if id == 0 || stream_url.is_empty() {
                continue;
            }
            let cover_url = r["logo_url"]
                .as_str()
                .or_else(|| r["logo_png_url"].as_str())
                .unwrap_or_default()
                .to_string();
            let is_hls = stream_url.contains(".m3u8");
            tracks.push(VkTrack {
                id,
                owner_id: -999_000_000,
                access_key: String::new(),
                title: name,
                artist: "Прямой радиоэфир".to_string(),
                duration: 0,
                cover_url,
                stream_url,
                is_hls,
                is_liked: r["is_followed"].as_bool().unwrap_or(false),
                is_explicit: false,
                is_live_radio: true,
            });
        }
    }
    VkSectionView {
        section_key: section_key.to_string(),
        title: "Радиостанции".to_string(),
        has_vk_mix_hero: false,
        playlists: Vec::new(),
        tracks,
        cursor: SectionPageCursor::default(),
    }
}

fn extract_photo_url(obj: &Value) -> Option<String> {
    if !obj.is_object() {
        return None;
    }
    for key in [
        "photo_300",
        "photo_270",
        "photo_600",
        "photo_135",
        "photo_1200",
        "photo_68",
    ] {
        if let Some(s) = obj[key].as_str() {
            let trimmed = s.trim();
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_parse_vk_track_playlist_and_radio() {
        let raw_track = json!({
            "id": 456242368,
            "owner_id": 400059070,
            "access_key": "abc123",
            "title": "&#12501;&#12463;&#12525;&#12454;",
            "subtitle": "Slowed",
            "artist": "LONOWN &amp; riserayss",
            "duration": 156,
            "like": true,
            "is_explicit": true,
            "url": "https://cs9-13v4.vkuseraudio.ru/s/v1/acmp/sample.mp3",
            "album": {
                "thumb": {
                    "photo_300": "https://sun9-55.vkuserphoto.ru/impg/cov300.jpg"
                }
            }
        });
        let t = parse_vk_track(&raw_track, Some(400059070)).expect("track must parse");
        assert_eq!(t.title, "フクロウ (Slowed)");
        assert_eq!(t.artist, "LONOWN & riserayss");
        assert_eq!(t.duration, 156);
        assert!(t.is_liked);
        assert!(t.is_explicit);
        assert!(!t.is_hls);
        assert_eq!(t.cover_url, "https://sun9-55.vkuserphoto.ru/impg/cov300.jpg");

        let raw_radio = json!({
            "radio_stations": [{
                "id": 1,
                "name": "Европа Плюс",
                "logo_url": "https://pp.vkuserphoto.ru/logo.jpg",
                "stream_url": "https://hls-02-europaplus.emgsound.ru/11/playlist.m3u8"
            }]
        });
        let rview = parse_radio_section_response(&raw_radio, "v4:radio");
        assert_eq!(rview.tracks.len(), 1);
        assert!(rview.tracks[0].is_live_radio);
        assert!(rview.tracks[0].is_hls);
    }

    #[test]
    fn test_catalog_pagination_cursor_and_legacy_deserialization() {
        let cat_res = json!({
            "catalog": {
                "default_section": "PUlQVA8GR0R3W0tMF2tY",
                "sections": [{
                    "id": "PUlQVA8GR0R3W0tMF2tY",
                    "title": "Главная",
                    "next_from": "PUlQVA8GR0R3_page2",
                    "blocks": [{
                        "audios_ids": ["100_1"]
                    }]
                }]
            },
            "audios": [{
                "id": 1,
                "owner_id": 100,
                "title": "Neon Horizon",
                "artist": "Aurora Synth",
                "duration": 204,
                "url": "https://example.com/a1.mp3"
            }]
        });
        let view = parse_catalog_response(&cat_res, "v4:general", "Главная", true, None);
        assert_eq!(view.tracks.len(), 1);
        assert_eq!(view.cursor.section_id, "PUlQVA8GR0R3W0tMF2tY");
        assert_eq!(
            view.cursor.next_from.as_deref(),
            Some("PUlQVA8GR0R3_page2")
        );
        assert!(view.cursor.can_load_more);

        let legacy_json = r#"{"section_key":"v4:my_music","title":"Моя музыка","has_vk_mix_hero":false,"playlists":[],"tracks":[]}"#;
        let restored: VkSectionView =
            serde_json::from_str(legacy_json).expect("legacy VkSectionView must deserialize");
        assert!(!restored.cursor.can_load_more);
        assert_eq!(restored.cursor.next_offset, 0);
    }
}
