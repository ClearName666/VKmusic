pub mod logger;
pub mod nav_guard;
pub mod palette;
pub mod session_vault;
pub mod state;
pub mod turbo_cache;
pub mod updater;
pub mod vk_api;

use std::sync::{Arc, OnceLock};

static HTTPS_AGENT: OnceLock<Option<ureq::Agent>> = OnceLock::new();

/// Общий пул HTTPS-соединений на базе системного Windows Schannel (`native-tls`).
pub fn https_agent() -> Result<&'static ureq::Agent, String> {
    HTTPS_AGENT
        .get_or_init(|| {
            let tls = native_tls::TlsConnector::new().ok()?;
            Some(
                ureq::AgentBuilder::new()
                    .tls_connector(Arc::new(tls))
                    .timeout_connect(std::time::Duration::from_secs(8))
                    .build(),
            )
        })
        .as_ref()
        .ok_or_else(|| "Не удалось инициализировать системный TLS-клиент Windows".to_string())
}

/// Квадратичная психоакустическая кривая громкости ВК: `gain = ui^2` (при 43% ползунка gain = 0.1849).
#[inline]
pub fn ui_to_gain(ui_vol: f64) -> f64 {
    let u = ui_vol.clamp(0.0, 1.0);
    u * u
}

/// Обратное преобразование линейного коэффициента усиления в положение ползунка UI `0.0..=1.0`.
#[inline]
pub fn gain_to_ui(gain: f64) -> f64 {
    let g = gain.clamp(0.0, 1.0);
    g.sqrt()
}

/// Надежное двухпроходное декодирование HTML-сущностей (включая CJK/иероглифы `&#12501;`, `&#x30D5;` и двойной `&amp;#...;`).
pub fn decode_html_entities(input: &str) -> String {
    if input.is_empty() || !input.contains('&') {
        return input.to_string();
    }
    let mut current = input.to_string();
    for _ in 0..2 {
        if !current.contains('&') {
            break;
        }
        let next = decode_entities_single_pass(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn decode_entities_single_pass(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &s[i..];
            if let Some(end_rel) = rest.bytes().take(16).position(|b| b == b';') {
                let token = &rest[1..end_rel];
                if let Some(decoded) = resolve_entity_token(token) {
                    out.push_str(&decoded);
                    i += end_rel + 1;
                    continue;
                }
            } else if rest.starts_with("&#") {
                // Поддержка обрезанных числовых сущностей без ';' (например `&#12501 `)
                let digits_part = &rest[2..];
                let hex_mode = digits_part.starts_with('x') || digits_part.starts_with('X');
                let num_slice = if hex_mode { &digits_part[1..] } else { digits_part };
                let len = num_slice
                    .bytes()
                    .take(8)
                    .take_while(|b| if hex_mode { b.is_ascii_hexdigit() } else { b.is_ascii_digit() })
                    .count();
                if len > 0 {
                    let raw_num = &num_slice[..len];
                    let parsed = if hex_mode {
                        u32::from_str_radix(raw_num, 16).ok()
                    } else {
                        raw_num.parse::<u32>().ok()
                    };
                    if let Some(cp) = parsed.and_then(char::from_u32) {
                        if cp != '\0' {
                            out.push(cp);
                            i += 2 + usize::from(hex_mode) + len;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn resolve_entity_token(token: &str) -> Option<String> {
    if let Some(rest) = token.strip_prefix('#') {
        let cp = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            rest.parse::<u32>().ok()?
        };
        if cp == 0 {
            return None;
        }
        return char::from_u32(cp).map(|c| c.to_string());
    }

    match token.to_ascii_lowercase().as_str() {
        "amp" => Some("&".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" | "#39" | "#039" => Some("'".to_string()),
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "nbsp" => Some(" ".to_string()),
        "ndash" => Some("–".to_string()),
        "mdash" => Some("—".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quadratic_volume_curve() {
        let g = ui_to_gain(0.43);
        assert!((g - 0.1849).abs() < 1e-6);
        assert!((gain_to_ui(g) - 0.43).abs() < 1e-6);
        assert_eq!(ui_to_gain(-0.5), 0.0);
        assert_eq!(ui_to_gain(1.5), 1.0);
    }

    #[test]
    fn test_cjk_and_double_encoded_entities() {
        assert_eq!(decode_html_entities("&#12501;&#12463;&#12525;&#12454;"), "フクロウ");
        assert_eq!(decode_html_entities("&amp;#12501; &amp; Friends"), "フ & Friends");
        assert_eq!(decode_html_entities("&#12501 Track &ndash; Mix"), "フ Track – Mix");
        assert_eq!(decode_html_entities("&#x30D5;&#x30AF;"), "フク");
    }
}
