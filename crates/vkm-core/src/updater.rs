use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub const GITHUB_OWNER: &str = "ClearName666";
pub const GITHUB_REPO: &str = "VKmusic";
pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/ClearName666/VKmusic/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/ClearName666/VKmusic/releases/latest";

pub fn clean_version_tag(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['v', 'V'])
        .trim()
        .to_string()
}

pub fn normalize_version(raw: &str) -> String {
    clean_version_tag(raw)
        .split('-')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn prerelease_suffix(raw: &str) -> &str {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']).trim();
    match cleaned.split_once('-') {
        Some((_, suffix)) => suffix.trim(),
        None => "",
    }
}

pub fn has_prerelease_tag(raw: &str) -> bool {
    !prerelease_suffix(raw).is_empty()
}

pub fn compare_semver(a: &str, b: &str) -> i32 {
    let parse_parts = |s: &str| -> Vec<u64> {
        normalize_version(s)
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let pa = parse_parts(a);
    let pb = parse_parts(b);
    let len = pa.len().max(pb.len()).max(3);
    for i in 0..len {
        let va = pa.get(i).copied().unwrap_or(0);
        let vb = pb.get(i).copied().unwrap_or(0);
        if va > vb {
            return 1;
        }
        if va < vb {
            return -1;
        }
    }
    match (has_prerelease_tag(a), has_prerelease_tag(b)) {
        (false, true) => 1,
        (true, false) => -1,
        (true, true) => match prerelease_suffix(a).cmp(prerelease_suffix(b)) {
            std::cmp::Ordering::Greater => 1,
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
        },
        (false, false) => 0,
    }
}

pub fn is_remote_release_newer(raw_remote_tag: &str, current_version: &str) -> Option<String> {
    let full_remote = clean_version_tag(raw_remote_tag);
    if full_remote.is_empty() || normalize_version(&full_remote).is_empty() {
        return None;
    }
    if compare_semver(&full_remote, current_version) > 0 {
        Some(full_remote)
    } else {
        None
    }
}

pub fn summarize_release_notes(body: &str) -> String {
    if body.trim().is_empty() {
        return "Улучшена производительность, стабильность и функциональность плеера.".to_string();
    }
    let lines: Vec<String> = body
        .lines()
        .map(str::trim)
        .filter(|raw| {
            !raw.is_empty()
                && !raw.starts_with('#')
                && !raw.starts_with("![")
                && !raw.starts_with("[!")
                && !raw.starts_with('<')
        })
        .map(|trimmed| {
            let clean = trimmed.replace("**", "").replace('`', "");
            if let Some(rest) = clean
                .strip_prefix("- ")
                .or_else(|| clean.strip_prefix("* "))
            {
                format!("• {}", rest.trim())
            } else {
                clean.trim().to_string()
            }
        })
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();

    let joined = lines.join(" ");
    if joined.is_empty() {
        return "Доступна свежая сборка VK Музыки.".to_string();
    }
    if joined.chars().count() > 180 {
        let short: String = joined.chars().take(177).collect();
        format!("{short}...")
    } else {
        joined
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub title: String,
    pub notes: String,
    pub html_url: String,
    pub download_url: Option<String>,
    pub asset_name: String,
    pub asset_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatePayload {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Deserialize)]
struct GithubReleaseDto {
    tag_name: Option<String>,
    name: Option<String>,
    body: Option<String>,
    html_url: Option<String>,
    assets: Option<Vec<GithubAssetDto>>,
}

#[derive(Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

pub fn check_github_latest_release(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let agent = crate::https_agent()?;
    let resp = agent
        .get(LATEST_RELEASE_API)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", &format!("VK-Music-Rust/{current_version}"))
        .set("Cache-Control", "no-cache")
        .timeout(Duration::from_secs(12))
        .call();

    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(e) => return Err(format!("Не удалось связаться с GitHub: {e}")),
    };

    let rel: GithubReleaseDto = resp
        .into_json()
        .map_err(|e| format!("Ошибка ответа GitHub API: {e}"))?;

    let raw_tag = rel
        .tag_name
        .as_deref()
        .or(rel.name.as_deref())
        .unwrap_or_default();
    let Some(latest_version) = is_remote_release_newer(raw_tag, current_version) else {
        return Ok(None);
    };

    let assets = rel.assets.unwrap_or_default();
    let setup_asset = assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.contains("setup") && low.ends_with(".exe")
        })
        .or_else(|| assets.iter().find(|a| a.name.to_ascii_lowercase().ends_with(".exe")));

    Ok(Some(UpdateInfo {
        current_version: current_version.to_string(),
        latest_version: latest_version.clone(),
        title: rel.name.unwrap_or_else(|| format!("VK Музыка v{latest_version}")),
        notes: summarize_release_notes(rel.body.as_deref().unwrap_or_default()),
        html_url: rel.html_url.unwrap_or_else(|| RELEASES_PAGE_URL.to_string()),
        download_url: setup_asset.map(|a| a.browser_download_url.clone()),
        asset_name: setup_asset
            .map(|a| a.name.clone())
            .unwrap_or_else(|| format!("VK-Music-Setup-{latest_version}.exe")),
        asset_size: setup_asset.and_then(|a| a.size).unwrap_or(0),
    }))
}

pub fn download_and_verify_installer<F>(
    info: &UpdateInfo,
    user_data_dir: &Path,
    mut on_progress: F,
) -> Result<std::path::PathBuf, String>
where
    F: FnMut(u8),
{
    let url = info
        .download_url
        .as_deref()
        .ok_or_else(|| "Ссылка на установщик не найдена в релизе.".to_string())?;

    let updates_dir = user_data_dir.join("updates");
    fs::create_dir_all(&updates_dir).map_err(|e| e.to_string())?;

    let safe_name: String = info
        .asset_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();

    let target_exe = updates_dir.join(&safe_name);
    let part_file = updates_dir.join(format!("{safe_name}.part"));
    let _ = fs::remove_file(&part_file);

    on_progress(1);

    let agent = crate::https_agent()?;
    let resp = agent
        .get(url)
        .set("User-Agent", &format!("VK-Music-Rust/{}", info.current_version))
        .call()
        .map_err(|e| format!("Ошибка скачивания обновления: {e}"))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|h| h.parse::<u64>().ok())
        .unwrap_or(info.asset_size);

    let mut reader = resp.into_reader();
    let mut out = File::create(&part_file).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 64 * 1024];
    let mut received = 0u64;
    let mut last_emit = Instant::now();

    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        received += n as u64;
        if total_bytes > 0 && last_emit.elapsed() >= Duration::from_millis(90) {
            last_emit = Instant::now();
            let pct = (((received as f64 / total_bytes as f64) * 100.0).round() as u8).clamp(1, 99);
            on_progress(pct);
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);

    let expected_size = if info.asset_size > 0 {
        info.asset_size
    } else {
        total_bytes
    };
    if expected_size > 0 && received != expected_size {
        let _ = fs::remove_file(&part_file);
        return Err(format!(
            "Загрузка обновления прервалась ({received} из {expected_size} байт). Повторите попытку."
        ));
    }

    if let Err(e) = verify_pe_executable(&part_file) {
        let _ = fs::remove_file(&part_file);
        return Err(e);
    }
    let _ = fs::remove_file(&target_exe);
    fs::rename(&part_file, &target_exe).map_err(|e| e.to_string())?;
    on_progress(100);
    Ok(target_exe)
}

pub fn verify_pe_executable(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() < 512 * 1024 {
        return Err("Скачанный файл обновления поврежден (слишком малый размер).".to_string());
    }
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0u8; 4096];
    let n = f.read(&mut header).map_err(|e| e.to_string())?;
    if n < 64 || header[0..2] != [0x4D, 0x5A] {
        return Err("Скачанный файл не является корректным установщиком Windows (.exe).".to_string());
    }
    let pe_offset = u32::from_le_bytes([header[60], header[61], header[62], header[63]]) as usize;
    if pe_offset + 4 <= n && &header[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return Err("Заголовок PE исполняемого файла обновления поврежден.".to_string());
    }
    Ok(())
}

pub fn spawn_auto_update(
    installer_exe: &Path,
    install_dir: Option<&Path>,
    is_portable: bool,
) -> Result<(), String> {
    let mut cmd = Command::new(installer_exe);
    cmd.arg("--auto-update")
        .arg("--relaunch")
        .arg(format!("--wait-pid={}", std::process::id()));
    if is_portable {
        cmd.arg("--portable");
    }
    if let Some(dir) = install_dir {
        cmd.arg("--install-dir").arg(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().map_err(|e| format!("Не удалось запустить установщик обновления: {e}"))?;
    Ok(())
}

pub fn spawn_silent_update(installer_exe: &Path, install_dir: Option<&Path>) -> Result<(), String> {
    spawn_auto_update(installer_exe, install_dir, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison_and_normalize() {
        assert_eq!(compare_semver("1.1.0", "1.0.0"), 1);
        assert_eq!(compare_semver("2.0.0", "1.1.0"), 1);
        assert_eq!(compare_semver("v1.0.0", "1.0.0"), 0);
        assert_eq!(compare_semver("v2.0.5-beta", "2.0.4"), 1);
        assert_eq!(compare_semver("2.0.5", "2.0.5-beta"), 1);
        assert_eq!(compare_semver("2.0.5-beta", "v2.0.5-beta"), 0);
        assert_eq!(normalize_version("v2.0.3-beta"), "2.0.3");
        // Регрессионная проверка: одинаковая beta-версия на GitHub НЕ должна предлагать обновление повторно!
        assert_eq!(is_remote_release_newer("v2.1.2-beta", "2.1.2-beta"), None);
        assert_eq!(is_remote_release_newer("v2.1.1-beta", "2.1.2-beta"), None);
        assert_eq!(
            is_remote_release_newer("v2.1.2-beta", "2.1.1-beta"),
            Some("2.1.2-beta".to_string())
        );
        assert_eq!(
            is_remote_release_newer("v2.1.2", "2.1.2-beta"),
            Some("2.1.2".to_string())
        );
    }
}
