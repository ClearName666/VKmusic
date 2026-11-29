use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

const AUTH_EXACT_HOSTS: &[&str] = &[
    "id.vk.ru",
    "id.vk.com",
    "login.vk.ru",
    "login.vk.com",
    "oauth.vk.ru",
    "oauth.vk.com",
    "qr.vk.ru",
    "qr.vk.com",
    "connect.vk.ru",
    "connect.vk.com",
    "passkey.vk.ru",
    "passkey.vk.com",
    "auth.vk.ru",
    "auth.vk.com",
    "sso.vk.ru",
    "sso.vk.com",
];

pub const VK_SOCIAL_HOSTS: &[&str] = &[
    "vk.ru",
    "www.vk.ru",
    "m.vk.ru",
    "vk.com",
    "www.vk.com",
    "m.vk.com",
];

pub const ALLOWED_MUSIC_PREFIXES: &[&str] = &[
    "/audio",
    "/music",
    "/artist/",
    "/artist?",
    "/podcast",
    "/al_audio.php",
];

const ALWAYS_ALLOWED_AUTH_PREFIXES: &[&str] = &[
    "/login",
    "/al_login.php",
    "/restore",
    "/join",
    "/auth",
    "/authn",
    "/deact",
    "/challenge",
];

const BLOCKED_SOCIAL_PREFIXES: &[&str] = &[
    "/feed",
    "/al_feed.php",
    "/im",
    "/convo",
    "/mail",
    "/friends",
    "/groups",
    "/clips",
    "/video",
    "/games",
    "/app",
    "/services",
    "/market",
    "/ads",
    "/away.php",
    "/blog",
    "/dev",
    "/bugs",
    "/fave",
    "/bookmarks",
    "/settings",
    "/edit",
    "/wall",
    "/photo",
    "/albums",
    "/votes",
    "/payments",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NavAction {
    Allow,
    Block,
    RedirectLogin,
    RedirectMusic,
    ChallengePopup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavDecision {
    pub action: NavAction,
    pub mode: Option<String>,
    pub target: Option<String>,
}

pub fn is_auth_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    AUTH_EXACT_HOSTS.contains(&h.as_str())
        || h.ends_with(".id.vk.ru")
        || h.ends_with(".id.vk.com")
        || h.ends_with(".login.vk.ru")
        || h.ends_with(".login.vk.com")
        || h.ends_with(".mail.ru")
        || h.ends_with(".ok.ru")
        || h.ends_with(".gosuslugi.ru")
}

pub fn is_challenge_path(pathname: &str) -> bool {
    let p = pathname.to_ascii_lowercase();
    p.starts_with("/challenge")
        || p.starts_with("/captcha")
        || p.contains("not_robot")
        || p.contains("captcha")
        || p.contains("security_check")
}

pub fn is_challenge_url(raw_url: &str) -> bool {
    if raw_url.is_empty() {
        return false;
    }
    let Ok(u) = Url::parse(raw_url) else {
        return false;
    };
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    let path = u.path().to_ascii_lowercase();
    let query = u.query().unwrap_or_default().to_ascii_lowercase();

    is_challenge_path(&path)
        || host.contains("captcha")
        || query.contains("not_robot")
        || query.contains("captcha")
        || query.contains("act=security")
}

#[derive(Debug, Clone)]
pub struct NavigationGuard {
    known_user_id: Option<String>,
    last_root_redirect_ms: u128,
}

impl NavigationGuard {
    pub fn new(initial_user_id: Option<&str>) -> Self {
        let mut guard = Self {
            known_user_id: None,
            last_root_redirect_ms: 0,
        };
        if let Some(uid) = initial_user_id {
            guard.set_known_user_id(uid);
        }
        guard
    }

    pub fn known_user_id(&self) -> Option<&str> {
        self.known_user_id.as_deref()
    }

    pub fn set_known_user_id(&mut self, uid: &str) -> bool {
        let trimmed = uid.trim();
        if !trimmed.is_empty() && trimmed != "0" && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            self.known_user_id = Some(trimmed.to_string());
            true
        } else {
            false
        }
    }

    pub fn clear_known_user_id(&mut self) {
        self.known_user_id = None;
    }

    pub fn get_startup_url(&self, is_authenticated: bool) -> String {
        if !is_authenticated {
            "https://vk.ru/login".to_string()
        } else {
            self.get_music_home_url()
        }
    }

    pub fn get_music_home_url(&self) -> String {
        if let Some(uid) = &self.known_user_id {
            format!("https://vk.ru/audios{uid}?section=general")
        } else {
            "https://vk.ru/audio".to_string()
        }
    }

    pub fn get_section_url(&self, section: &str) -> String {
        let clean = section.trim();
        let sec = if clean.is_empty() { "general" } else { clean };
        if let Some(uid) = &self.known_user_id {
            format!("https://vk.ru/audios{uid}?section={sec}")
        } else {
            format!("https://vk.ru/audio?section={sec}")
        }
    }

    pub fn extract_user_id_from_url(&mut self, raw_url: &str) -> Option<String> {
        let u = Url::parse(raw_url).ok()?;
        let path = u.path();
        let rest = path.strip_prefix("/audios")?;
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && digits != "0" {
            self.known_user_id = Some(digits.clone());
            Some(digits)
        } else {
            None
        }
    }

    pub fn evaluate_url(&mut self, raw_url: &str, is_authenticated: bool, in_music_session: bool) -> NavDecision {
        if raw_url.is_empty() || raw_url == "about:blank" {
            return NavDecision {
                action: NavAction::Allow,
                mode: Some(if is_authenticated { "music" } else { "auth" }.to_string()),
                target: None,
            };
        }

        let Ok(parsed) = Url::parse(raw_url) else {
            return NavDecision {
                action: NavAction::Block,
                mode: None,
                target: None,
            };
        };

        let scheme = parsed.scheme();
        if scheme != "https" && scheme != "http" {
            return NavDecision {
                action: NavAction::Block,
                mode: None,
                target: None,
            };
        }

        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        let pathname = parsed.path();
        let lower_path = pathname.to_ascii_lowercase();
        let full_path_and_q = match parsed.query() {
            Some(q) => format!("{lower_path}?{}", q.to_ascii_lowercase()),
            None => lower_path.clone(),
        };

        // Антибот-проверка «Вы не робот» (/challenge.html, not_robot_captcha):
        // В музыкальной сессии — открываем строго во встроенном модальном окне приложения без выхода из аккаунта!
        if is_challenge_url(raw_url) {
            if in_music_session {
                return NavDecision {
                    action: NavAction::ChallengePopup,
                    mode: None,
                    target: Some(raw_url.to_string()),
                };
            }
            return NavDecision {
                action: NavAction::Allow,
                mode: Some("challenge".to_string()),
                target: None,
            };
        }

        if is_auth_host(&host) {
            if in_music_session && self.known_user_id.is_some() {
                return NavDecision {
                    action: NavAction::ChallengePopup,
                    mode: None,
                    target: Some(raw_url.to_string()),
                };
            }
            return NavDecision {
                action: NavAction::Allow,
                mode: Some("auth".to_string()),
                target: None,
            };
        }

        if !VK_SOCIAL_HOSTS.contains(&host.as_str()) {
            if host.ends_with(".vk.ru")
                || host.ends_with(".vk.com")
                || host.ends_with(".userapi.com")
                || host.ends_with(".vk-portal.net")
            {
                return NavDecision {
                    action: NavAction::Allow,
                    mode: Some(if is_authenticated { "music" } else { "auth" }.to_string()),
                    target: None,
                };
            }
            return NavDecision {
                action: NavAction::Block,
                mode: None,
                target: None,
            };
        }

        self.extract_user_id_from_url(raw_url);

        if ALWAYS_ALLOWED_AUTH_PREFIXES.iter().any(|p| {
            lower_path == *p
                || lower_path.starts_with(&format!("{p}/"))
                || full_path_and_q.starts_with(&format!("{p}?"))
        }) {
            if in_music_session && self.known_user_id.is_some() {
                return NavDecision {
                    action: NavAction::ChallengePopup,
                    mode: None,
                    target: Some(raw_url.to_string()),
                };
            }
            return NavDecision {
                action: NavAction::Allow,
                mode: Some("auth".to_string()),
                target: None,
            };
        }

        let is_music_prefix = ALLOWED_MUSIC_PREFIXES
            .iter()
            .any(|p| full_path_and_q.starts_with(p));

        if !is_authenticated && is_music_prefix {
            return NavDecision {
                action: NavAction::RedirectLogin,
                mode: None,
                target: Some("https://vk.ru/login".to_string()),
            };
        }

        if is_music_prefix {
            return NavDecision {
                action: NavAction::Allow,
                mode: Some("music".to_string()),
                target: None,
            };
        }

        if lower_path == "/" || lower_path == "/index.php" {
            if !is_authenticated {
                return NavDecision {
                    action: NavAction::Allow,
                    mode: Some("auth".to_string()),
                    target: None,
                };
            }
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            if now_ms.saturating_sub(self.last_root_redirect_ms) < 4000 {
                return NavDecision {
                    action: NavAction::Allow,
                    mode: Some("auth".to_string()),
                    target: None,
                };
            }
            self.last_root_redirect_ms = now_ms;
            return NavDecision {
                action: NavAction::RedirectMusic,
                mode: None,
                target: Some(self.get_music_home_url()),
            };
        }

        if BLOCKED_SOCIAL_PREFIXES
            .iter()
            .any(|p| lower_path == *p || lower_path.starts_with(p))
        {
            if !is_authenticated {
                return NavDecision {
                    action: NavAction::RedirectLogin,
                    mode: None,
                    target: Some("https://vk.ru/login".to_string()),
                };
            }
            return NavDecision {
                action: NavAction::RedirectMusic,
                mode: None,
                target: Some(self.get_music_home_url()),
            };
        }

        if is_authenticated {
            return NavDecision {
                action: NavAction::RedirectMusic,
                mode: None,
                target: Some(self.get_music_home_url()),
            };
        }

        NavDecision {
            action: NavAction::Allow,
            mode: Some("auth".to_string()),
            target: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chained_challenges_and_login_flow() {
        let mut guard = NavigationGuard::new(Some("123456789"));
        let ch1 = guard.evaluate_url("https://vk.ru/challenge.html?step=1", true, true);
        let ch2 = guard.evaluate_url("https://id.vk.ru/not_robot_captcha?step=2", true, true);
        let ch_login = guard.evaluate_url("https://vk.ru/challenge.html?redirect=/login", false, false);

        assert_eq!(ch1.action, NavAction::ChallengePopup);
        assert_eq!(ch2.action, NavAction::ChallengePopup);
        assert_eq!(ch_login.action, NavAction::Allow);
        assert!(is_challenge_path("/not_robot_captcha"));
    }

    #[test]
    fn test_blocks_social_feed_and_extracts_uid() {
        let mut guard = NavigationGuard::new(None);
        let guest_audio = guard.evaluate_url("https://vk.ru/audio", false, false);
        assert_eq!(guest_audio.action, NavAction::RedirectLogin);

        let allow_music = guard.evaluate_url("https://vk.ru/audios987654?section=my", true, true);
        assert_eq!(allow_music.action, NavAction::Allow);
        assert_eq!(guard.known_user_id(), Some("987654"));

        let feed_blocked = guard.evaluate_url("https://vk.ru/feed", true, true);
        assert_eq!(feed_blocked.action, NavAction::RedirectMusic);
        assert_eq!(
            feed_blocked.target.as_deref(),
            Some("https://vk.ru/audios987654?section=general")
        );
    }
}
