use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use zip::write::SimpleFileOptions;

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

    let rc_path = out_dir.join("setup_utf8.rc");
    let res_lib = out_dir.join("libsetup_res.a");
    fs::write(&rc_path, rc_text.as_bytes()).expect("write UTF-8 .rc");

    let status = Command::new("windres")
        .args(["--codepage=65001", rc_path.to_str().unwrap(), "-O", "coff", "-o", res_lib.to_str().unwrap()])
        .status()
        .expect("run windres");
    assert!(status.success(), "windres failed");
    println!("cargo:rustc-link-arg={}", res_lib.display());
}

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-env-changed=VKM_PAYLOAD_ZIP");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let icon_path = manifest_dir.join("..").join("..").join("assets").join("icon.ico");
    if icon_path.exists() {
        compile_utf16_rc(&icon_path, &out_dir, "Установщик VK Музыки", "VK-Music-Setup.exe");
    }

    let dest_zip = out_dir.join("payload.zip");
    if let Ok(src_zip) = env::var("VKM_PAYLOAD_ZIP") {
        let src_path = PathBuf::from(src_zip);
        if src_path.exists() {
            println!("cargo:rerun-if-changed={}", src_path.display());
            fs::copy(&src_path, &dest_zip).expect("copy VKM_PAYLOAD_ZIP");
            return;
        }
    }

    let file = File::create(&dest_zip).expect("create fallback payload.zip");
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("README.txt", opts).unwrap();
    zip.write_all(b"VK Music Rust Installer Fallback Payload").unwrap();
    zip.finish().unwrap();
}
