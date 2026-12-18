//! Windows only: put the panda icon and the program's name into the .exe, so
//! Explorer, the taskbar and shortcuts show them. Uses MinGW's `windres`, found
//! next to the configured linker (see .cargo/config.toml) or on PATH. If it is
//! missing the build still succeeds, just without the embedded icon.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/panda.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "gnu" {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = manifest.join("assets").join("panda.ico");
    if !ico.exists() {
        println!("cargo:warning=assets/panda.ico missing; the .exe gets no icon");
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let nums: Vec<u32> = version.split('.').map(|p| p.parse().unwrap_or(0)).chain(std::iter::repeat(0)).take(4).collect();
    let commas = format!("{},{},{},{}", nums[0], nums[1], nums[2], nums[3]);
    let rc = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "Panda Downloader"
      VALUE "ProductName", "Panda Downloader"
      VALUE "OriginalFilename", "PandaDownloader.exe"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "/"),
    );
    let rc_path = out.join("app.rc");
    let obj = out.join("app-res.o");
    std::fs::write(&rc_path, rc).expect("write app.rc");

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(w) = std::env::var("WINDRES") {
        candidates.push(PathBuf::from(w));
    }
    if let Ok(linker) = std::env::var("RUSTC_LINKER") {
        if let Some(dir) = PathBuf::from(linker).parent() {
            candidates.push(dir.join("windres.exe"));
        }
    }
    candidates.push(PathBuf::from("windres"));
    candidates.push(PathBuf::from("x86_64-w64-mingw32-windres"));

    for w in candidates {
        let status = Command::new(&w).arg("-i").arg(&rc_path).arg("-O").arg("coff").arg("-o").arg(&obj).status();
        if matches!(status, Ok(s) if s.success()) {
            println!("cargo:rustc-link-arg-bin=panda-downloader={}", obj.display());
            return;
        }
    }
    println!("cargo:warning=windres not found; the .exe gets no icon (set WINDRES to its path)");
}
