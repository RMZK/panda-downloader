<p align="center">
  <img src="assets/panda.svg" alt="Panda Downloader logo" width="160">
</p>

# Panda Downloader (Rust rebuild of Hitomi Downloader)

A lean, self-contained remake of the Hitomi-Downloader GUI: one program, no
Python, no scripts, no background services. Rust + egui (OpenGL).
The logo is `assets/panda.svg`; `cargo run --release --features packaging --bin make-icons`
turns it into `assets/panda-256.png` (window icon, About, AppImage) and
`assets/panda.ico` (built into the Windows .exe by `build.rs`).

* **Windows (portable):** `dist/windows/PandaDownloader.exe` — copy it anywhere.
  Settings (`hitomi_data/`) and downloads (`hitomi_downloaded/`) are kept next to it
  when that folder is writable (otherwise `%APPDATA%\HitomiDownloader`).
* **Linux:** `dist/linux/Panda_Downloader-x86_64.AppImage` —
  `chmod +x` it and run. Needs glibc 2.28+, OpenGL (Mesa) and FUSE
  (or run it with `--appimage-extract-and-run`). Settings go to
  `~/.config/hitomi-downloader`, downloads to `~/Downloads/hitomi_downloaded`.
  (The data folders keep their earlier names so nothing is lost after the rename.)

Supported links: hitomi.la galleries (or a bare gallery number),
e-hentai.org / exhentai.org galleries (exhentai needs your cookies in
Settings), and direct file links.

**Export for LANraragi** (right-click one or more finished rows; needs
"Compress finished galleries" on): each .zip/.cbz is renamed to a random GUID
(`0a4b9b38-10a6-4d7b-bbef-559a787b1016.zip`), a `<GUID>.json` with the
gallery's title, namespaced tags and source is written next to it in the EZE
plugin's format (`{"gallery_info": {"title", "tags": {"female": […], …},
"source": {"site", "gid", "token"}, "category"}}`), and both go into their own
folder `<download folder>/Lanraragi/<GUID>/`. Exporting again keeps the GUID
(archives exported flat by older versions are moved into their folder).
Tags are saved with each task when it downloads; tasks from older versions get
them from the gallery page at export.
From the command line: `--download <link> --out <folder> --lanraragi`.

**Windows and menus**: Preferences, Log, About, How to use, Statistics, the
remove dialog and the menus are separate OS windows, so they can go past the
edges of a small main window. (On Linux under Wayland, which doesn't let apps
place windows, menus stay inside the main window.) Each menu and submenu has
its own window, kept hidden until it has been drawn at its final size, so menus
don't flash white or show an unpainted strip. (Turning off hardware rendering
isn't possible: the drawing library needs OpenGL 2.0 and Windows' software
OpenGL is 1.1, so the app wouldn't open.)

**Quick Access toolbar**: the ▾ left of the row-size slider opens "Customize
Quick Access Toolbar". Tick buttons to show them next to the ▾ and drag rows to
reorder: Save, Create a new group, View (filter / covers), Dark mode, Load
cookies… (reads a browser `cookies.txt` and keeps the e-hentai/exhentai
cookies), Minimize, Bypass DPI (on/off). Select one randomly, Always on top and
the built-in web browser were removed on request.

**Bypass DPI** (Quick Access button, or Preferences → Network): for networks
that block these sites by looking at connections. The secure-connection
greeting is sent as two TLS records cut through the site's name, and addresses
are looked up over DNS-over-HTTPS (1.1.1.1, then 8.8.8.8; normal lookup if both
fail). Not used while a proxy is set. Command line: `--bypass-dpi`.

**Groups, pin, lock, colours, comments** only change how the list looks, never
the downloaded files. Tasks → Create a new group (Ctrl+G) makes a group (the
selected rows move into it); right-click rows → Move to group › puts them in one,
"No group" takes them out. A group shows as a header row: click to fold or
unfold, right-click to rename, select its tasks or delete it (its tasks stay).
Pinned rows (Ctrl+P while rows are selected) stay at the top of the list or of
their group; locked rows (Ctrl+Q) can't be removed or deleted; colour dots put a
stripe on the row; the comment shows next to the site badge.

**Row right-click menu**: icon row (preview, open folder, remove or delete,
remove from list, site badge), Preview (V), Show in browser (Shift+Enter), Copy
link (Ctrl+C), Copy artist names, Resume / Pause / Restart, Restart all
incomplete tasks, Remove all complete tasks, Mark as completed, Lock, Pin,
colour dots, Edit task… (F2: title and status; the rest read-only, with the
numbered file list), Edit comment…, Move to group ›, Info… (every saved field,
with Auto Refresh and Refresh), Export for LANraragi. Move folder and Change
image format are left out on request.

The Tasks menu's "Selected tasks (n) ›" opens the selection's actions in a
submenu to its right; moving the pointer to another Tasks item closes it.
Minimizing the main window takes the separate windows down with it; they come
back where they were when it is restored. Opening a window that is already
open brings it to the front.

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

Command-line extras: `--download <link> [--out <folder>]` downloads without a
window; `--screenshot <file.png>` draws the window and saves a picture
(add `--show tasks|options|help|rowmenu|submenu|quick|prefs|about|groups|groupmenu|edittask|taskinfo|comment` to picture a menu or
window; in that mode they are drawn inside the main window, unless `--native`
is added as a smoke test of the separate windows).

Credits: menu, card and sidebar icons are Google's Material Symbols (Rounded,
filled; Apache License 2.0), built in through the `egui_material_icons` crate
(MIT). No logos or icons from the original program are included.

How the site rules work (and where each value comes from): `MECHANICS.md` §7
and `mechanics.json`.
