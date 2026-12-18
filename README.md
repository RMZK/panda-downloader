<p align="center">
  <img src="assets/panda.svg" alt="Panda Downloader logo" width="160">
</p>

# Panda Downloader (Rust rebuild of Hitomi Downloader)

A lean, self-contained remake of the Hitomi-Downloader GUI: one program, no
Python, no scripts, no background services. Rust + egui (OpenGL).

## Installing

* **Windows (portable):** `dist/windows/PandaDownloader.exe` — copy it anywhere.
  Settings (`hitomi_data/`) and downloads (`hitomi_downloaded/`) are kept next to it
  when that folder is writable (otherwise `%APPDATA%\HitomiDownloader`).
* **Linux:** `dist/linux/Panda_Downloader-x86_64.AppImage` —
  `chmod +x` it and run. Needs glibc 2.28+, OpenGL (Mesa) and FUSE
  (or run it with `--appimage-extract-and-run`). Settings go to
  `~/.config/hitomi-downloader`, downloads to `~/Downloads/hitomi_downloaded`.
  (The data folders keep their earlier names so nothing is lost after the rename.)

## Usage

Supported links: hitomi.la galleries (or a bare gallery number),
e-hentai.org / exhentai.org galleries (exhentai needs your cookies in
Settings), and direct file links.

### Export for LANraragi

Right-click one or more finished rows (needs "Compress finished galleries" on):
each .zip/.cbz is renamed to a random GUID
(`0a4b9b38-10a6-4d7b-bbef-559a787b1016.zip`), a `<GUID>.json` with the
gallery's title, namespaced tags and source is written next to it in the EZE
plugin's format (`{"gallery_info": {"title", "tags": {"female": […], …},
"source": {"site", "gid", "token"}, "category"}}`), and both go into their own
folder `<download folder>/Lanraragi/<GUID>/`. Exporting again keeps the GUID
(archives exported flat by older versions are moved into their folder).
Tags are saved with each task when it downloads; tasks from older versions get
them from the gallery page at export.
From the command line: `--download <link> --out <folder> --lanraragi`.

## Building

| what | command |
|---|---|
| dev build | `cargo build` |
| tests | `cargo test --lib` |
| portable Windows exe | `packaging\build-windows.cmd` |
| Linux binary from Windows | `packaging\cross-build-linux.cmd` (zig + cargo-zigbuild) |
| AppImage (any OS) | `cargo run --release --features packaging --bin pack-appimage -- --binary <linux binary> --runtime <runtime-x86_64> --out dist/linux/Panda_Downloader-x86_64.AppImage` |
| everything on Linux | `sh packaging/build-appimage.sh` |

Windows builds use Rust's GNU toolchain with WinLibs MinGW-w64; the compiler
paths are in `.cargo/config.toml`.

The logo is `assets/panda.svg`; `cargo run --release --features packaging --bin make-icons`
turns it into `assets/panda-256.png` (window icon, About, AppImage) and
`assets/panda.ico` (built into the Windows .exe by `build.rs`).

## Command line

Command-line extras: `--download <link> [--out <folder>]` downloads without a
window; `--screenshot <file.png>` draws the window and saves a picture
(add `--show tasks|options|help|rowmenu|submenu|quick|prefs|about|groups|groupmenu|edittask|taskinfo|comment` to picture a menu or
window; in that mode they are drawn inside the main window, unless `--native`
is added as a smoke test of the separate windows).

## Credits

Menu, card and sidebar icons are Google's Material Symbols (Rounded,
filled; Apache License 2.0), built in through the `egui_material_icons` crate
(MIT). No logos or icons from the original program are included.

How the site rules work (and where each value comes from): `MECHANICS.md` §7
and `mechanics.json`.