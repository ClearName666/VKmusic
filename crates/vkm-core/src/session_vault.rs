use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VkSessionData {
    pub cookies: Vec<StoredCookie>,
    pub access_token: Option<String>,
    pub token_expires_unix: u64,
    pub user_id: Option<i64>,
}

impl VkSessionData {
    pub fn has_auth_cookies(&self) -> bool {
        self.cookies.iter().any(|c| {
            matches!(c.name.as_str(), "remixsid" | "remixnsid" | "remixdsid" | "p")
                && !c.value.is_empty()
                && c.value != "DELETED"
        })
    }

    pub fn merge_cookies(&mut self, incoming: Vec<StoredCookie>) {
        let mut by_key: HashMap<(String, String), StoredCookie> = HashMap::new();
        for c in self.cookies.drain(..) {
            let dom = normalize_cookie_domain(&c.domain);
            if !c.name.is_empty() && !c.value.is_empty() && c.value != "DELETED" {
                by_key.insert((dom.clone(), c.name.clone()), StoredCookie { domain: dom, ..c });
            }
        }
        for c in incoming {
            let dom = normalize_cookie_domain(&c.domain);
            if c.name.is_empty() {
                continue;
            }
            if c.value.is_empty() || c.value == "DELETED" {
                by_key.remove(&(dom, c.name));
            } else {
                by_key.insert((dom.clone(), c.name.clone()), StoredCookie { domain: dom, ..c });
            }
        }
        let mut out: Vec<StoredCookie> = by_key.into_values().collect();
        out.sort_by(|a, b| a.domain.cmp(&b.domain).then_with(|| a.name.cmp(&b.name)));
        self.cookies = out;
    }

    /// Формирует заголовок `Cookie` для целевого хоста (`login.vk.ru`, `vk.ru`, `api.vk.ru`),
    /// корректно объединяя родительские куки (`.vk.ru`) и точные куки поддомена (`p@login.vk.ru`).
    pub fn cookie_header_for_host(&self, host: &str) -> String {
        let target = host.trim().trim_start_matches('.').to_ascii_lowercase();
        let mut map: HashMap<String, (bool, String)> = HashMap::new();

        for c in &self.cookies {
            let dom = normalize_cookie_domain(&c.domain);
            let exact = target == dom;
            let suffix = target.ends_with(&format!(".{dom}"));
            if exact || suffix {
                match map.get(&c.name) {
                    Some((already_exact, _)) if *already_exact && !exact => {}
                    _ => {
                        map.insert(c.name.clone(), (exact, c.value.clone()));
                    }
                }
            }
        }

        let mut pairs: Vec<String> = map
            .into_iter()
            .map(|(k, (_, v))| format!("{k}={v}"))
            .collect();
        pairs.sort();
        pairs.join("; ")
    }
}

pub fn normalize_cookie_domain(raw: &str) -> String {
    raw.trim().trim_start_matches('.').to_ascii_lowercase()
}

pub fn dpapi_encrypt(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    if plaintext.is_empty() {
        return Ok(Vec::new());
    }
    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: plaintext.len() as u32,
            pbData: plaintext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let ok = CryptProtectData(
            &in_blob,
            null(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 || out_blob.pbData.is_null() {
            return Err("CryptProtectData failed".to_string());
        }
        let encrypted = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        let _ = LocalFree(out_blob.pbData as _);
        Ok(encrypted)
    }
}

pub fn dpapi_decrypt(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if ciphertext.is_empty() {
        return Err("Empty ciphertext".to_string());
    }
    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: ciphertext.len() as u32,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let ok = CryptUnprotectData(
            &in_blob,
            null_mut(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 || out_blob.pbData.is_null() {
            return Err("CryptUnprotectData failed".to_string());
        }
        let decrypted = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        // Очищаем буфер Windows перед освобождением памяти
        std::ptr::write_bytes(out_blob.pbData, 0, out_blob.cbData as usize);
        let _ = LocalFree(out_blob.pbData as _);
        Ok(decrypted)
    }
}

pub fn save_session_dpapi(path: &Path, session: &VkSessionData) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut json_bytes = serde_json::to_vec(session).map_err(|e| e.to_string())?;
    let encrypted = dpapi_encrypt(&json_bytes);
    json_bytes.fill(0);
    let encrypted = encrypted?;
    let tmp = path.with_extension("dpapi.tmp");
    fs::write(&tmp, &encrypted).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(path);
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_session_dpapi(path: &Path) -> Option<VkSessionData> {
    let raw = fs::read(path).ok()?;
    let mut decrypted = dpapi_decrypt(&raw).ok()?;
    let parsed = serde_json::from_slice::<VkSessionData>(&decrypted).ok();
    decrypted.fill(0);
    parsed
}

pub fn delete_session_dpapi(path: &Path) {
    if path.exists() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dpapi_session_vault_roundtrip_and_cookie_matching() {
        let tmp = std::env::temp_dir().join(format!("vkm-dpapi-test-{}.dpapi", std::process::id()));
        let _ = fs::remove_file(&tmp);

        let mut sess = VkSessionData {
            cookies: Vec::new(),
            access_token: Some("tok_test_123".to_string()),
            token_expires_unix: 1_900_000_000,
            user_id: Some(42),
        };
        sess.merge_cookies(vec![
            StoredCookie {
                name: "remixsid".to_string(),
                value: "sid_val".to_string(),
                domain: ".vk.ru".to_string(),
            },
            StoredCookie {
                name: "p".to_string(),
                value: "sso_val".to_string(),
                domain: "login.vk.ru".to_string(),
            },
        ]);
        assert!(sess.has_auth_cookies());

        save_session_dpapi(&tmp, &sess).expect("DPAPI save must succeed");
        let raw_disk = fs::read(&tmp).unwrap();
        assert!(
            !String::from_utf8_lossy(&raw_disk).contains("sid_val"),
            "DPAPI file on disk must be encrypted, never plaintext!"
        );

        let loaded = load_session_dpapi(&tmp).expect("DPAPI load must succeed");
        assert_eq!(loaded.user_id, Some(42));
        assert_eq!(loaded.access_token.as_deref(), Some("tok_test_123"));

        let login_hdr = loaded.cookie_header_for_host("login.vk.ru");
        assert!(login_hdr.contains("p=sso_val"));
        assert!(login_hdr.contains("remixsid=sid_val"));

        let vk_hdr = loaded.cookie_header_for_host("vk.ru");
        assert!(!vk_hdr.contains("p=sso_val"));
        assert!(vk_hdr.contains("remixsid=sid_val"));

        delete_session_dpapi(&tmp);
        assert!(!tmp.exists());
    }
}
