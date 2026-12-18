//! Build `Panda_Downloader-x86_64.AppImage` from a Linux binary, on any OS.
//!
//! An AppImage is the AppImage "type 2 runtime" (a small static Linux program)
//! followed by a SquashFS image of the app folder. This tool writes that image
//! itself (pure Rust, gzip compression, which the runtime supports), so the
//! AppImage can be made on Windows right after the cross-build.
//!
//! ```text
//! cargo run --release --features packaging --bin pack-appimage -- \
//!     --binary target/x86_64-unknown-linux-gnu/release/panda-downloader \
//!     --runtime runtime-x86_64 \
//!     --out dist/Panda_Downloader-x86_64.AppImage
//! ```
//! runtime-x86_64: https://github.com/AppImage/type2-runtime/releases (continuous)

use backhand::compression::Compressor;
use backhand::{FilesystemCompressor, FilesystemReader, FilesystemWriter, InnerNode, NodeHeader};
use std::io::Cursor;
use std::path::PathBuf;

const APP_ID: &str = "panda-downloader";

const DESKTOP: &str = "[Desktop Entry]
Type=Application
Name=Panda Downloader
GenericName=Gallery Downloader
Comment=Download galleries from hitomi.la, e-hentai and direct links
Exec=panda-downloader
Icon=panda-downloader
Terminal=false
Categories=Network;FileTransfer;
StartupWMClass=panda-downloader
";

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("pack-appimage: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let binary = PathBuf::from(arg(&args, "--binary").ok_or("--binary <linux program> is required")?);
    let runtime = PathBuf::from(arg(&args, "--runtime").ok_or("--runtime <runtime-x86_64> is required")?);
    let out = PathBuf::from(arg(&args, "--out").unwrap_or_else(|| "dist/Panda_Downloader-x86_64.AppImage".into()));

    let bin = std::fs::read(&binary).map_err(|e| format!("{}: {e}", binary.display()))?;
    let rt = std::fs::read(&runtime).map_err(|e| format!("{}: {e}", runtime.display()))?;
    for (name, data) in [("binary", &bin), ("runtime", &rt)] {
        if data.len() < 64 || &data[..4] != b"\x7fELF" || data[4] != 2 || data[18] != 0x3e {
            return Err(format!("the {name} is not a 64-bit x86 Linux ELF file"));
        }
    }

    // 256×256 panda icon, the same picture as the window icon.
    let n = 256u32;
    let mut png = Vec::new();
    image::write_buffer_with_format(
        &mut Cursor::new(&mut png),
        &hitomi_downloader::icon::rgba(n as usize),
        n,
        n,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|e| e.to_string())?;

    let time = 1_765_929_600; // fixed timestamp keeps the image reproducible
    let dir = NodeHeader::new(0o755, 0, 0, time);
    let exe = NodeHeader::new(0o755, 0, 0, time);
    let file = NodeHeader::new(0o644, 0, 0, time);
    let link = NodeHeader::new(0o777, 0, 0, time);

    let mut fs = FilesystemWriter::default();
    fs.set_time(time);
    fs.set_root_mode(0o755);
    fs.set_only_root_id();
    fs.set_compressor(FilesystemCompressor::new(Compressor::Gzip, None).map_err(|e| e.to_string())?);
    let e = |e: backhand::BackhandError| e.to_string();
    fs.push_dir_all("usr/bin", dir).map_err(e)?;
    fs.push_dir_all("usr/share/applications", dir).map_err(e)?;
    fs.push_dir_all("usr/share/icons/hicolor/256x256/apps", dir).map_err(e)?;
    fs.push_file(Cursor::new(bin.clone()), format!("usr/bin/{APP_ID}"), exe).map_err(e)?;
    fs.push_symlink(format!("usr/bin/{APP_ID}"), "AppRun", link).map_err(e)?;
    fs.push_file(Cursor::new(DESKTOP.as_bytes().to_vec()), format!("{APP_ID}.desktop"), file).map_err(e)?;
    fs.push_file(Cursor::new(DESKTOP.as_bytes().to_vec()), format!("usr/share/applications/{APP_ID}.desktop"), file).map_err(e)?;
    fs.push_file(Cursor::new(png.clone()), format!("{APP_ID}.png"), file).map_err(e)?;
    fs.push_file(Cursor::new(png.clone()), format!("usr/share/icons/hicolor/256x256/apps/{APP_ID}.png"), file).map_err(e)?;
    fs.push_symlink(format!("{APP_ID}.png"), ".DirIcon", link).map_err(e)?;

    let mut squash = Cursor::new(Vec::new());
    fs.write(&mut squash).map_err(e)?;
    let squash = squash.into_inner();

    // Read it back to make sure the image is valid and complete.
    let reader = FilesystemReader::from_reader(Cursor::new(squash.clone())).map_err(e)?;
    let mut seen = Vec::new();
    for node in reader.files() {
        let kind = match &node.inner {
            InnerNode::File(_) => "file".to_string(),
            InnerNode::Symlink(s) => format!("link -> {}", s.link.display()),
            InnerNode::Dir(_) => "dir".to_string(),
            _ => "other".to_string(),
        };
        // Paths inside SquashFS always use "/", whatever the host OS prints.
        let path = node.fullpath.to_string_lossy().replace('\\', "/");
        seen.push(format!("  {:o} {path} ({kind})", node.header.permissions));
    }
    for want in ["/AppRun", &format!("/usr/bin/{APP_ID}"), &format!("/{APP_ID}.desktop"), &format!("/{APP_ID}.png")] {
        if !seen.iter().any(|l| l.contains(&format!(" {want} "))) {
            return Err(format!("{want} missing from the image"));
        }
    }

    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut appimage = rt;
    appimage.extend_from_slice(&squash);
    std::fs::write(&out, &appimage).map_err(|e| format!("{}: {e}", out.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755));
    }
    println!("contents:\n{}", seen.join("\n"));
    println!("wrote {} ({} bytes: runtime {} + squashfs {})", out.display(), appimage.len(), appimage.len() - squash.len(), squash.len());
    Ok(())
}
