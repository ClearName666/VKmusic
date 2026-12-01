use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_webview2_loader_dll(cargo_home: &Path) -> Option<PathBuf> {
    let reg_src = cargo_home.join("registry").join("src");
    let entries = fs::read_dir(reg_src).ok()?;
    for index_dir in entries.flatten() {
        if let Ok(crates) = fs::read_dir(index_dir.path()) {
            for krate in crates.flatten() {
                let name = krate.file_name().to_string_lossy().to_string();
                if name.starts_with("webview2-com-sys-") {
                    let dll = krate.path().join("x64").join("WebView2Loader.dll");
                    if dll.exists() {
                        return Some(dll);
                    }
                }
            }
        }
    }
    None
}

fn compile_utf16_rc(icon_path: &Path, out_dir: &Path, file_desc: &str, orig_name: &str) {
    let ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "2.0.5-beta".to_string());
    let base_ver = ver.split('-').next().unwrap_or(&ver);
    let parts: Vec<u32> = base_ver.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let (maj, min, pat) = (
        *parts.first().unwrap_or(&2),
        *parts.get(1).unwrap_or(&0),
        *parts.get(2).unwrap_or(&5),
    );
    let ico_escaped = icon_path.to_string_lossy().replace('\\', "\\\\");
    let rc_text = format!(
        "#pragma code_page(65001)\r\n\
         1 ICON \"{ico_escaped}\"\r\n\
         1 VERSIONINFO\r\n\
         FILEVERSION {maj},{min},{pat},0\r\n\
         PRODUCTVERSION {maj},{min},{pat},0\r\n\
         BEGIN\r\n\
           BLOCK \"StringFileInfo\"\r\n\
           BEGIN\r\n\
             BLOCK \"041904b0\"\r\n\
             BEGIN\r\n\
               VALUE \"CompanyName\", \"VK Music Desktop\\0\"\r\n\
               VALUE \"FileDescription\", \"{file_desc}\\0\"\r\n\
               VALUE \"FileVersion\", \"{maj}.{min}.{pat}.0\\0\"\r\n\
               VALUE \"InternalName\", \"{orig_name}\\0\"\r\n\
               VALUE \"OriginalFilename\", \"{orig_name}\\0\"\r\n\
               VALUE \"ProductName\", \"VK Музыка\\0\"\r\n\
               VALUE \"ProductVersion\", \"{ver}\\0\"\r\n\
             END\r\n\
           END\r\n\
           BLOCK \"VarFileInfo\"\r\n\
           BEGIN\r\n\
             VALUE \"Translation\", 0x0419, 1200\r\n\
           END\r\n\
         END\r\n"
    );

    let rc_path = out_dir.join("app_utf8.rc");
    let res_lib = out_dir.join("libapp_res.a");
    fs::write(&rc_path, rc_text.as_bytes()).expect("write UTF-8 .rc");

    let status = Command::new("windres")
        .args([
            "--codepage=65001",
            rc_path.to_str().unwrap(),
            "-O",
            "coff",
            "-o",
            res_lib.to_str().unwrap(),
        ])
        .status()
        .expect("run windres on UTF-8 .rc");
    assert!(status.success(), "windres failed");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-arg={}", res_lib.display());
}

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=ui/vk-clean.css");
    println!("cargo:rerun-if-changed=ui/shell.css");
    println!("cargo:rerun-if-changed=ui/vk-media-hook.js");
    println!("cargo:rerun-if-changed=ui/vk-preload.js");
    println!("cargo:rerun-if-changed=ui/tray.html");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let icon_path = manifest_dir.join("..").join("..").join("assets").join("icon.ico");
    if icon_path.exists() {
        compile_utf16_rc(&icon_path, &out_dir, "VK Музыка", "VK Music.exe");
    }

    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".cargo")));

    if let Some(ch) = cargo_home {
        if let Some(dll_src) = find_webview2_loader_dll(&ch) {
            if let Some(profile_dir) = out_dir.ancestors().nth(3) {
                let _ = fs::copy(&dll_src, profile_dir.join("WebView2Loader.dll"));
            }
        }
    }
}
