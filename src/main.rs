//! Panda Downloader — the window.
//!
//! Layout follows the original's screenshots: menu bar (Tasks / Options / Help,
//! Quick Access buttons, ▾ and the list-size slider on the right), a toolbar with the run switch, the
//! "Please enter a URL" box and a big download button, the task rows (cover,
//! blue title, site badge, thin progress bar, speed, size), and two status
//! lines at the bottom. Preferences is a sidebar + cards window.
//!
//! `--screenshot <file.png>` opens the window without taking focus, draws about
//! 120 frames, saves the picture and exits. `--download <link>` downloads
//! without a window.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod paint;

use eframe::egui;
use egui::{pos2, vec2, Color32, FontFamily, FontId, Rect, RichText, Sense, Stroke};
use hitomi_downloader::config::{self, AfterDownload, FileNaming, ImageFormat, Settings, Theme, APP_NAME, APP_VERSION};
use hitomi_downloader::engine;
use hitomi_downloader::sites::{self, Site};
use hitomi_downloader::task::{self, Status, Task, TaskRecord, TaskRef};
use hitomi_downloader::util::{clock, human_bytes, open_folder};
use paint::Pal;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SCREENSHOT_FRAMES: u64 = 120;
const MAX_LOG: usize = 5000;
const NOT_HERE: &str = "Not available in this version";
/// "Customize Quick Access Toolbar" window size (the original's dialog).
const QUICK_SIZE: egui::Vec2 = egui::Vec2::new(376.0, 600.0);

/// The panda icon for every window, made once.
fn window_icon() -> Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<Arc<egui::IconData>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| Arc::new(app_icon())).clone()
}

/// Show `add` in its own OS window, so it can be moved anywhere on screen
/// instead of being stuck inside the main window. In screenshot mode it is
/// drawn inside the main window instead. Fixed-size windows grow or shrink to
/// fit their contents' height, but never below `min_height`. `raise` brings it
/// to the front. Says whether it is still open and where it is now.
#[allow(clippy::too_many_arguments)]
fn os_window(
    ctx: &egui::Context,
    key: &str,
    title: &str,
    size: egui::Vec2,
    resizable: bool,
    pos: Option<egui::Pos2>,
    raise: bool,
    fill: Color32,
    margin: i8,
    // Tallest the window may be squeezed to; a dialog's buttons have to stay
    // visible even when its title wraps over several lines. 0 = no floor.
    min_height: f32,
    add: impl FnOnce(&mut egui::Ui),
) -> WinOut {
    let mut vb = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size(if resizable { size * 0.6 } else { vec2(size.x, min_height.max(60.0)) })
        .with_resizable(resizable)
        .with_minimize_button(false)
        .with_maximize_button(resizable)
        .with_icon(window_icon());
    if let Some(p) = pos {
        vb = vb.with_position(p);
    }
    let mut add = Some(add);
    let mut open = true;
    let mut now_at = None;
    let id = egui::ViewportId::from_hash_of(key);
    if raise && !ctx.embed_viewports() {
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
    }
    ctx.show_viewport_immediate(id, vb, |ui, class| {
        if matches!(class, egui::ViewportClass::EmbeddedWindow) {
            if let Some(f) = add.take() {
                f(ui);
            }
            return;
        }
        let inner = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(fill).inner_margin(egui::Margin::same(margin)))
            .show(ui, |ui| {
                let r = ui.scope(|ui| {
                    if let Some(f) = add.take() {
                        f(ui);
                    }
                });
                r.response.rect.height()
            })
            .inner;
        let vctx = ui.ctx().clone();
        if !resizable {
            let want = (inner + 2.0 * margin as f32).ceil().max(min_height);
            let cur = vctx.input(|i| i.viewport().inner_rect.map(|r| r.height()));
            if let Some(cur) = cur {
                if (want - cur).abs() > 1.0 {
                    vctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(size.x, want)));
                }
            }
        }
        if vctx.input(|i| i.viewport().close_requested()) {
            open = false;
        }
        now_at = vctx.input(|i| i.viewport().outer_rect.map(|r| r.min));
    });
    WinOut { open, at: now_at }
}

/// What [`os_window`] reports: still open, and its top-left corner on screen.
struct WinOut {
    open: bool,
    at: Option<egui::Pos2>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let screenshot = screenshot_arg(&args);
    if let Some(Err(msg)) = &screenshot {
        eprintln!("{msg}");
        std::process::exit(2);
    }
    let screenshot = screenshot.map(|r| r.unwrap());
    if let Some(code) = headless_download(&args) {
        std::process::exit(code);
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("panda-downloader")
        .with_inner_size([885.0, 900.0])
        .with_min_inner_size([560.0, 360.0])
        .with_icon(Arc::new(app_icon()));
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    // (Software rendering isn't an option: without the graphics card Windows
    // only offers OpenGL 1.1, and the renderer needs 2.0 — tried, it won't open.)
    let options = eframe::NativeOptions { viewport, renderer: eframe::Renderer::Glow, ..Default::default() };
    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(HitomiApp::new(cc, screenshot.clone())))),
    );
    if let Err(e) = result {
        eprintln!("{APP_NAME} could not open its window: {e}");
        std::process::exit(1);
    }
}

fn screenshot_arg(args: &[String]) -> Option<Result<PathBuf, String>> {
    let mut i = 0;
    while i < args.len() {
        if let Some(v) = args[i].strip_prefix("--screenshot=") {
            return Some(if v.is_empty() { Err("--screenshot needs a file name".into()) } else { Ok(PathBuf::from(v)) });
        }
        if args[i] == "--screenshot" {
            return Some(match args.get(i + 1) {
                Some(v) if !v.starts_with("--") => Ok(PathBuf::from(v)),
                _ => Err("--screenshot needs a file name, e.g. --screenshot shots/now.png".into()),
            });
        }
        i += 1;
    }
    None
}

/// `--download <link> [--out <folder>]`: download without a window.
fn headless_download(args: &[String]) -> Option<i32> {
    let pos = args.iter().position(|a| a == "--download")?;
    let Some(link) = args.get(pos + 1) else {
        eprintln!("--download needs a link");
        return Some(2);
    };
    let mut settings = Settings::load();
    if let Some(i) = args.iter().position(|a| a == "--out") {
        if let Some(dir) = args.get(i + 1) {
            settings.download_dir = dir.clone();
        }
    }
    settings.after_download = AfterDownload::Nothing;
    // `--zip`: pack the gallery into a .zip; `--lanraragi`: then export it.
    if args.iter().any(|a| a == "--zip" || a == "--lanraragi") {
        settings.zip_after = true;
    }
    // `--bypass-dpi`: DNS over HTTPS + split TLS hello for this download.
    if args.iter().any(|a| a == "--bypass-dpi") {
        settings.bypass_dpi = true;
        println!("Bypass DPI on");
    }
    let Some(site) = sites::detect(link) else {
        eprintln!("not a supported link: {link}");
        return Some(2);
    };
    let t = Task::new(1, new_record(sites::canonical(link), site));
    let (tx, rx) = channel::<String>();
    let printer = std::thread::spawn(move || {
        for line in rx {
            println!("{line}");
        }
    });
    engine::run_task(t.clone(), settings.clone(), tx, Arc::new(|| {}));
    let _ = printer.join();
    let rec = t.snapshot();
    if let Some(bytes) = t.state.lock().unwrap().thumb.clone() {
        match image::load_from_memory(&bytes) {
            Ok(img) => println!("thumbnail: {} bytes, decodes to {}x{}", bytes.len(), img.width(), img.height()),
            Err(e) => println!("thumbnail: {} bytes, cannot decode: {e}", bytes.len()),
        }
    }
    println!("row title: {}", rec.title);
    println!("{} — {}/{} files, {} in {}", rec.status.label(), rec.done, rec.total, human_bytes(rec.bytes), rec.folder);
    if rec.status == Status::Done && args.iter().any(|a| a == "--lanraragi") {
        let net = hitomi_downloader::net::Net::new(&settings);
        match hitomi_downloader::lanraragi::export_task(&t, &settings, &net, &|m| println!("{m}")) {
            Ok(path) => {
                println!("exported: {}", path.display());
                let json = path.with_extension("json");
                println!("{}", std::fs::read_to_string(&json).unwrap_or_default());
            }
            Err(e) => {
                println!("export failed: {e}");
                return Some(1);
            }
        }
    }
    Some(if rec.status == Status::Done { 0 } else { 1 })
}

fn new_record(url: String, site: Site) -> TaskRecord {
    TaskRecord::new(url, Some(site))
}

fn app_icon() -> egui::IconData {
    let n = 128usize;
    egui::IconData { rgba: hitomi_downloader::icon::rgba(n), width: n as u32, height: n as u32 }
}

/// Use the system's UI font when present (Segoe UI on Windows, Noto/DejaVu on
/// Linux), a bold face for titles, and CJK fonts as fallbacks so Japanese and
/// Korean gallery titles are readable. Nothing is bundled; missing fonts are skipped.
fn setup_fonts(ctx: &egui::Context) {
    fn first(paths: &[&str]) -> Option<(Vec<u8>, String)> {
        paths.iter().find_map(|p| std::fs::read(p).ok().map(|b| (b, p.to_string())))
    }
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let wf = |f: &str| format!("{windir}\\Fonts\\{f}");
    let (regular, bold, cjk): (Vec<String>, Vec<String>, Vec<String>) = if cfg!(windows) {
        (
            vec![wf("segoeui.ttf")],
            vec![wf("seguisb.ttf"), wf("segoeuib.ttf")],
            vec![wf("YuGothR.ttc"), wf("msgothic.ttc"), wf("malgun.ttf"), wf("msyh.ttc")],
        )
    } else {
        (
            vec![
                "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf".into(),
                "/usr/share/fonts/noto/NotoSans-Regular.ttf".into(),
                "/usr/share/fonts/google-noto/NotoSans-Regular.ttf".into(),
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
                "/usr/share/fonts/TTF/DejaVuSans.ttf".into(),
                "/usr/share/fonts/dejavu/DejaVuSans.ttf".into(),
            ],
            vec![
                "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf".into(),
                "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf".into(),
                "/usr/share/fonts/noto/NotoSans-Bold.ttf".into(),
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".into(),
                "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf".into(),
            ],
            vec![
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(),
                "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc".into(),
                "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf".into(),
            ],
        )
    };
    fn refs(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    let mut fonts = egui::FontDefinitions::default();
    let mut prop = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some((b, _)) = first(&refs(&regular)) {
        fonts.font_data.insert("sys-regular".into(), Arc::new(egui::FontData::from_owned(b)));
        prop.insert(0, "sys-regular".into());
    }
    if let Some((b, _)) = first(&refs(&cjk)) {
        fonts.font_data.insert("sys-cjk".into(), Arc::new(egui::FontData::from_owned(b)));
        prop.push("sys-cjk".into());
    }
    let mut bold_chain = prop.clone();
    if let Some((b, _)) = first(&refs(&bold)) {
        fonts.font_data.insert("sys-bold".into(), Arc::new(egui::FontData::from_owned(b)));
        bold_chain.insert(0, "sys-bold".into());
    }
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        if prop.iter().any(|n| n == "sys-cjk") {
            mono.push("sys-cjk".into());
        }
    }
    fonts.families.insert(FontFamily::Proportional, prop);
    fonts.families.insert(FontFamily::Name("bold".into()), bold_chain);
    // Material Symbols icon font (built in, same on Windows and Linux).
    let icons = egui_material_icons::font_insert();
    fonts.font_data.insert(icons.name.clone(), Arc::new(icons.data));
    fonts.families.insert(FontFamily::Name(egui_material_icons::FONT_FAMILY.into()), vec![icons.name]);
    ctx.set_fonts(fonts);
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Material Symbols icons used in menus, cards and the preferences sidebar.
mod ic {
    use egui_material_icons::icons as m;
    macro_rules! icons {
        ($($name:ident = $src:ident),* $(,)?) => { $(pub const $name: &str = m::$src.codepoint;)* };
    }
    icons! {
        SAVE = ICON_SAVE, EXPORT = ICON_LOGOUT, IMPORT = ICON_LOGIN,
        NEW_GROUP = ICON_CREATE_NEW_FOLDER, TRAY = ICON_MINIMIZE, QUIT = ICON_CLOSE,
        SETTINGS = ICON_SETTINGS, CLIPBOARD = ICON_CONTENT_PASTE, DARK = ICON_DARK_MODE, LOG = ICON_SUBJECT,
        FOLDER = ICON_FOLDER, FOLDER_OPEN = ICON_FOLDER_OPEN, ABOUT = ICON_INFO, STATS = ICON_BAR_CHART,
        HELP = ICON_HELP, LINK = ICON_LINK, BROWSER = ICON_OPEN_IN_NEW, PLAY = ICON_PLAY_ARROW,
        PAUSE = ICON_PAUSE, REFRESH = ICON_REFRESH, REMOVE = ICON_CLOSE, DELETE = ICON_DELETE,
        WIFI = ICON_WIFI, PALETTE = ICON_PALETTE, ZIP = ICON_FOLDER_ZIP, ADVANCED = ICON_SETTINGS_SUGGEST,
        LANGUAGE = ICON_TRANSLATE, CODE = ICON_CODE, DONE = ICON_TASK_ALT, GLOBE = ICON_LANGUAGE,
        RETRY = ICON_REPLAY, COMPUTER = ICON_COMPUTER, ZOOM = ICON_ZOOM_IN, IMAGE = ICON_IMAGE,
        BOLT = ICON_BOLT, FILE = ICON_DESCRIPTION, NOTE = ICON_EDIT_NOTE, COOKIE = ICON_COOKIE,
        VISIBILITY = ICON_VISIBILITY, SELECT_ALL = ICON_SELECT_ALL, LRR = ICON_DRIVE_FILE_MOVE,
        BEDTIME = ICON_BEDTIME, SHIELD = ICON_SHIELD, CHEVRON = ICON_CHEVRON_RIGHT,
        HRULE = ICON_HORIZONTAL_RULE, CHECK_ALL = ICON_LIBRARY_ADD_CHECK, QUESTION = ICON_QUESTION_MARK,
        PIN = ICON_PUSH_PIN, LOCK = ICON_LOCK, UNLOCK = ICON_LOCK_OPEN, COMMENT = ICON_COMMENT,
        EXPAND = ICON_EXPAND_MORE, INFO = ICON_INFO, EDIT = ICON_EDIT, DONE_ALL = ICON_DONE_ALL,
        NO_COLOR = ICON_FORMAT_COLOR_RESET, ARTIST = ICON_PERSON, RESTART = ICON_RESTART_ALT,
        CLEAR_DONE = ICON_DELETE_SWEEP, RENAME = ICON_DRIVE_FILE_RENAME_OUTLINE, NO_GROUP = ICON_FOLDER_OFF,
        CHECK = ICON_CHECK, COLLAPSE = ICON_UNFOLD_LESS,
    }
}

/// Colour labels for rows (right-click menu → colour dots): red, orange,
/// yellow, green, cyan, magenta, grey.
const LABEL_COLORS: [Color32; 7] = [
    Color32::from_rgb(229, 72, 77),
    Color32::from_rgb(245, 140, 40),
    Color32::from_rgb(236, 200, 40),
    Color32::from_rgb(70, 180, 90),
    Color32::from_rgb(40, 190, 210),
    Color32::from_rgb(205, 80, 200),
    Color32::from_rgb(140, 140, 150),
];

fn label_color(c: Option<u8>) -> Option<Color32> {
    c.and_then(|i| LABEL_COLORS.get(i as usize).copied())
}

/// "New group" / "Rename group" dialog.
struct GroupDialog {
    /// The group being renamed (None: a new one).
    rename: Option<u64>,
    name: String,
    /// Rows moved into the new group when it is created.
    move_ids: Vec<u64>,
    first: bool,
}

/// "Edit task" dialog.
struct EditTask {
    uid: u64,
    title: String,
    status: Status,
    files: Vec<String>,
}

/// "Task info" window.
struct TaskInfo {
    uid: u64,
    auto: bool,
    text: String,
    at: Instant,
}

/// One line of the list: a group's header, or a task (indented under its group).
enum ListRow {
    Header { id: u64, name: String, count: usize, collapsed: bool },
    Task(TaskRef, bool),
}

fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(egui_material_icons::FONT_FAMILY.into()))
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Bulk {
    Open,
    Resume,
    Pause,
    Redo,
    Remove,
    AskDelete,
    ExportLrr,
    /// Open the archive or first picture with the system's viewer.
    Preview,
    Browser,
    CopyLinks,
    CopyArtists,
    /// Lock / unlock (all locked → unlock, otherwise lock).
    Lock,
    /// Pin / unpin, like Lock.
    Pin,
    Color(Option<u8>),
    MarkDone,
    /// Move into a group (None: out of any group).
    Group(Option<u64>),
    /// Ask for a name, then move into the new group.
    NewGroup,
    EditTask,
    EditComment,
    Info,
    /// Whole list: queue again every task that isn't finished.
    RestartIncomplete,
    /// Whole list: remove the finished tasks (locked ones stay).
    RemoveComplete,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
enum Menu {
    Tasks,
    Options,
    Help,
    /// The right-click menu of the selected row(s).
    Row,
    /// Sort order (status bar).
    Sort,
    /// Which rows to show (the "View" quick-access button).
    View,
    /// "Move to group" submenu of the row menu.
    Groups,
    /// Right-click menu of a group's header row.
    GroupHeader(u64),
}

impl Menu {
    fn label(self) -> &'static str {
        match self {
            Menu::Tasks => "Tasks",
            Menu::Options => "Options",
            Menu::Help => "Help",
            Menu::Row => "Selected tasks",
            Menu::Sort => "Sort",
            Menu::View => "View",
            Menu::Groups => "Move to group",
            Menu::GroupHeader(_) => "Group",
        }
    }
    /// First-open size guess; the real size is measured and remembered.
    fn size_guess(self) -> egui::Vec2 {
        match self {
            Menu::Tasks => vec2(400.0, 430.0),
            Menu::Options => vec2(340.0, 250.0),
            Menu::Help => vec2(210.0, 130.0),
            Menu::Row => vec2(360.0, 760.0),
            Menu::Sort => vec2(210.0, 130.0),
            Menu::View => vec2(230.0, 170.0),
            Menu::Groups => vec2(240.0, 120.0),
            Menu::GroupHeader(_) => vec2(240.0, 130.0),
        }
    }
}

/// A menu that is open right now. Menus are their own borderless OS windows so
/// they can reach past the edges of a small main window.
struct OpenMenu {
    kind: Menu,
    /// Top-left corner, in main-window coordinates.
    at: egui::Pos2,
    frames: u32,
    had_focus: bool,
    /// When a menu window last had focus.
    focus_at: Instant,
    /// Open submenus, each to the right of the one before: which menu, and its
    /// top in the parent menu's own coordinates.
    subs: Vec<(Menu, f32)>,
}

/// What drawing one menu panel reported.
struct MenuPanel {
    /// An item was used.
    close: bool,
    /// Esc, or the window was asked to close.
    esc: bool,
    measured: Option<egui::Vec2>,
    focused: bool,
    hovered: bool,
    /// Where it is (in-window menus only).
    rect: Rect,
}

/// Work that opens a blocking file dialog, done after the menus are drawn.
#[derive(Clone, Copy, PartialEq)]
enum Later {
    ExportTasks,
    ImportTasks,
    LoadCookies,
}

/// Quick Access buttons: icon, label, and whether this version can do it.
fn quick_info(id: &str) -> (&'static str, &'static str, bool) {
    match id {
        "save" => (ic::SAVE, "Save", true),
        "new_group" => (ic::NEW_GROUP, "Create a new group", true),
        "view" => (ic::VISIBILITY, "View", true),
        "dark" => (ic::BEDTIME, "Dark mode", true),
        "cookies" => (ic::COOKIE, "Load cookies...", true),
        "tray" => (ic::HRULE, "Minimize to system tray", true),
        "dpi" => (ic::SHIELD, "Bypass DPI", true),
        _ => (ic::HELP, "?", false),
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Page {
    General,
    Network,
    Appearance,
    Compression,
    Advanced,
    Sites,
}

impl Page {
    const ALL: [Page; 6] = [Page::General, Page::Network, Page::Appearance, Page::Compression, Page::Advanced, Page::Sites];
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Network => "Network",
            Page::Appearance => "Appearance",
            Page::Compression => "Compression",
            Page::Advanced => "Advanced",
            Page::Sites => "Hitomi.la\nExHentai",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Page::General => ic::SETTINGS,
            Page::Network => ic::WIFI,
            Page::Appearance => ic::PALETTE,
            Page::Compression => ic::ZIP,
            Page::Advanced => ic::ADVANCED,
            Page::Sites => "",
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Card {
    Language,
    DownloadFolder,
    FolderFormat,
    WhenFinished,
    Clipboard,
    Proxy,
    BypassDpi,
    Retries,
    UserAgent,
    Theme,
    Accent,
    Size,
    Thumbnails,
    Zip,
    Parallel,
    ImageFormat,
    FileNames,
    InfoFile,
    Cookies,
}

impl Card {
    fn page_cards(p: Page) -> &'static [Card] {
        match p {
            Page::General => &[Card::Language, Card::DownloadFolder, Card::FolderFormat, Card::WhenFinished, Card::Clipboard],
            Page::Network => &[Card::Proxy, Card::BypassDpi, Card::Retries, Card::UserAgent],
            Page::Appearance => &[Card::Theme, Card::Accent, Card::Size, Card::Thumbnails],
            Page::Compression => &[Card::Zip],
            Page::Advanced => &[Card::Parallel],
            Page::Sites => &[Card::ImageFormat, Card::FileNames, Card::InfoFile, Card::Cookies],
        }
    }
    fn title(self) -> (&'static str, &'static str) {
        match self {
            Card::Language => (ic::LANGUAGE, "Language"),
            Card::DownloadFolder => (ic::FOLDER, "Download folder"),
            Card::FolderFormat => (ic::CODE, "Folder format"),
            Card::WhenFinished => (ic::DONE, "When a download finishes"),
            Card::Clipboard => (ic::CLIPBOARD, "Clipboard"),
            Card::Proxy => (ic::GLOBE, "Proxy"),
            Card::BypassDpi => (ic::SHIELD, "Bypass DPI"),
            Card::Retries => (ic::RETRY, "Timeout and retries"),
            Card::UserAgent => (ic::COMPUTER, "User agent"),
            Card::Theme => (ic::DARK, "Theme"),
            Card::Accent => (ic::PALETTE, "Accent colour"),
            Card::Size => (ic::ZOOM, "Size"),
            Card::Thumbnails => (ic::VISIBILITY, "Thumbnails"),
            Card::Zip => (ic::ZIP, "Compress finished galleries"),
            Card::Parallel => (ic::BOLT, "Downloads at the same time"),
            Card::ImageFormat => (ic::IMAGE, "Image format (hitomi.la)"),
            Card::FileNames => (ic::FILE, "File names"),
            Card::InfoFile => (ic::NOTE, "Info file"),
            Card::Cookies => (ic::COOKIE, "E(x)Hentai cookies"),
        }
    }
}

const FOLDER_PRESETS: [(&str, &str); 6] = [
    ("[artist] title (id)", "[{artist}] {title} ({id})"),
    ("[artist] title", "[{artist}] {title}"),
    ("title (id)", "{title} ({id})"),
    ("[id] title", "[{id}] {title}"),
    ("title", "{title}"),
    ("id", "{id}"),
];

#[derive(PartialEq, Clone, Copy)]
enum Filter {
    All,
    Active,
    Done,
    Failed,
}

#[derive(PartialEq, Clone, Copy)]
enum SortBy {
    Added,
    Title,
    Status,
    Size,
}

struct Screenshot {
    path: PathBuf,
    frames: u64,
    requested: bool,
    finished: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
}

struct HitomiApp {
    settings: Settings,
    settings_dirty: bool,
    tasks: Vec<TaskRef>,
    next_uid: u64,
    input: String,
    input_flash: f32,
    /// Selected rows (checkboxes, Ctrl+click, Shift+click); `anchor` is where a Shift range starts.
    selection: BTreeSet<u64>,
    anchor: Option<u64>,
    scroll_to: Option<u64>,
    filter: Filter,
    sort: SortBy,
    search_open: bool,
    search: String,
    paused_all: bool,
    log: Vec<String>,
    log_rx: Receiver<String>,
    log_tx: Sender<String>,
    prefs_open: bool,
    page: Page,
    page_history: Vec<Page>,
    page_pos: usize,
    prefs_search: String,
    show_log: bool,
    log_auto: bool,
    show_help: bool,
    show_about: bool,
    show_stats: bool,
    /// Rows waiting for the "Remove N tasks?" dialog.
    confirm_delete: Option<Vec<u64>>,
    group_dialog: Option<GroupDialog>,
    /// "Edit comment" dialog: the rows, and the text being typed.
    comment_dialog: Option<(Vec<u64>, String, bool)>,
    edit_task: Option<EditTask>,
    task_info: Option<TaskInfo>,
    /// Done at the end of the frame (actions don't have the context at hand).
    open_url: Option<String>,
    copy_req: Option<String>,
    thumbs: HashMap<u64, (u32, Option<egui::TextureHandle>)>,
    clipboard: Option<arboard::Clipboard>,
    last_clip: String,
    last_clip_check: Instant,
    dirty: bool,
    last_save: Instant,
    last_settings_save: Instant,
    speed: f64,
    speed_bytes: u64,
    speed_at: Instant,
    task_speed: HashMap<u64, (u64, f64)>,
    style_applied: Option<(Theme, [u8; 3], f32)>,
    window_title: String,
    screenshot: Option<Screenshot>,
    preview: Option<Menu>,
    logo: Option<egui::TextureHandle>,
    notice: Option<(String, Instant)>,
    open_menu: Option<OpenMenu>,
    /// Measured size of each menu, so it opens at the right size next time.
    menu_sizes: HashMap<Menu, egui::Vec2>,
    /// The last menu closed and when, so clicking its button again closes it
    /// instead of reopening it.
    menu_closed: Option<(Menu, Instant)>,
    /// Set while drawing a menu when the pointer is on an item with a submenu
    /// ("Selected tasks", "Move to group"): which one, and the item's top in
    /// the menu's own coordinates.
    sub_anchor: Option<(Menu, f32)>,
    /// Frames each menu window has been drawn (they stay hidden for the first
    /// two, until drawn at their real size, so they never flash white).
    menu_frames: HashMap<String, u32>,
    /// Asked to bring this separate window to the front (it was already open).
    raise_req: Option<&'static str>,
    /// Menus as separate OS windows (off on Wayland, which can't place them).
    native_menus: bool,
    /// Where each separate window first appeared (screen points).
    win_pos: HashMap<&'static str, Option<egui::Pos2>>,
    /// Where each separate window is now (screen points).
    win_last: HashMap<&'static str, egui::Pos2>,
    hidden_for_minimize: bool,
    show_quick: bool,
    /// Row being dragged in the Quick Access list.
    quick_drag: Option<usize>,
    later: Option<Later>,
}

impl HitomiApp {
    fn new(cc: &eframe::CreationContext<'_>, shot: Option<PathBuf>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let settings = Settings::load();
        let (log_tx, log_rx) = channel();
        let mut app = HitomiApp {
            settings,
            settings_dirty: false,
            tasks: Vec::new(),
            next_uid: 1,
            input: String::new(),
            input_flash: 0.0,
            selection: BTreeSet::new(),
            anchor: None,
            scroll_to: None,
            filter: Filter::All,
            sort: SortBy::Added,
            search_open: false,
            search: String::new(),
            paused_all: false,
            log: Vec::new(),
            log_rx,
            log_tx,
            prefs_open: false,
            page: Page::General,
            page_history: vec![Page::General],
            page_pos: 0,
            prefs_search: String::new(),
            show_log: false,
            log_auto: true,
            show_help: false,
            show_about: false,
            show_stats: false,
            confirm_delete: None,
            group_dialog: None,
            comment_dialog: None,
            edit_task: None,
            task_info: None,
            open_url: None,
            copy_req: None,
            thumbs: HashMap::new(),
            clipboard: None,
            last_clip: String::new(),
            last_clip_check: Instant::now(),
            dirty: false,
            last_save: Instant::now(),
            last_settings_save: Instant::now(),
            speed: 0.0,
            speed_bytes: 0,
            speed_at: Instant::now(),
            task_speed: HashMap::new(),
            style_applied: None,
            window_title: String::new(),
            screenshot: shot.map(|path| Screenshot {
                path,
                frames: 0,
                requested: false,
                finished: Arc::new(AtomicBool::new(false)),
                error: Arc::new(Mutex::new(None)),
            }),
            preview: None,
            logo: None,
            notice: None,
            open_menu: None,
            menu_sizes: HashMap::new(),
            menu_closed: None,
            sub_anchor: None,
            menu_frames: HashMap::new(),
            raise_req: None,
            native_menus: !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()),
            win_pos: HashMap::new(),
            win_last: HashMap::new(),
            hidden_for_minimize: false,
            show_quick: false,
            quick_drag: None,
            later: None,
        };
        // Screenshots only capture the main window, so there every window and
        // menu is drawn inside it.
        // (`--native` keeps them as separate windows: a smoke test for them.)
        let native_test = std::env::args().any(|a| a == "--native");
        if app.screenshot.is_some() && !native_test {
            cc.egui_ctx.set_embed_viewports(true);
            app.native_menus = false;
        }
        // `--show <tasks|options|help|…>` (screenshot mode only).
        if app.screenshot.is_some() {
            let args: Vec<String> = std::env::args().collect();
            if let Some(v) = args.iter().position(|a| a == "--show").and_then(|i| args.get(i + 1)) {
                match v.as_str() {
                    "tasks" => app.preview = Some(Menu::Tasks),
                    "quick" => app.show_quick = true,
                    "submenu" => {
                        app.anchor = Some(u64::MAX); // select every row once the list is loaded
                        app.open_menu_at(Menu::Tasks, pos2(4.0, 44.0));
                        if let Some(om) = app.open_menu.as_mut() {
                            om.subs = vec![(Menu::Row, 46.0)];
                        }
                    }
                    "options" => app.preview = Some(Menu::Options),
                    "help" => app.preview = Some(Menu::Help),
                    "rowmenu" => {
                        app.preview = Some(Menu::Row);
                        app.anchor = Some(u64::MAX); // select every row once the list is loaded
                    }
                    "prefs" => app.prefs_open = true,
                    "about" => app.show_about = true,
                    "select" => app.anchor = Some(u64::MAX), // applied once the list is loaded
                    "paused" => app.paused_all = true,
                    _ => {}
                }
            }
        }
        // Previous list (rows that were mid-download come back paused), with cached covers.
        for mut rec in task::load_records(&task::tasks_path()) {
            if rec.status.is_active() {
                rec.status = Status::Paused;
            }
            let thumb = std::fs::read(task::thumb_path(&rec.url)).ok();
            let uid = app.push_record(rec);
            if let (Some(bytes), Some(t)) = (thumb, app.find(uid)) {
                let mut st = t.state.lock().unwrap();
                st.thumb = Some(bytes);
                st.thumb_version = 1;
            }
        }
        if app.anchor == Some(u64::MAX) {
            app.anchor = None;
            app.selection = app.tasks.iter().map(|t| t.uid).collect();
        }
        // `--show groups|groupmenu|edittask|taskinfo|comment` (screenshot mode only):
        // marks on the rows (never saved) to picture groups, pins, locks and colours.
        let show: Option<String> = if app.screenshot.is_some() {
            let args: Vec<String> = std::env::args().collect();
            args.iter().position(|a| a == "--show").and_then(|i| args.get(i + 1)).cloned()
        } else {
            None
        };
        if let Some(v) = show.as_deref().filter(|v| matches!(*v, "groups" | "groupmenu" | "edittask" | "taskinfo" | "comment")) {
            app.settings.groups = vec![config::Group { id: 1, name: "Moebius".into(), collapsed: false }, config::Group { id: 2, name: "Later".into(), collapsed: true }];
            let ids: Vec<u64> = app.tasks.iter().map(|t| t.uid).collect();
            for (i, t) in app.tasks.iter().enumerate() {
                t.update(|r| {
                    r.group = match i % 3 {
                        0 => Some(1),
                        1 => None,
                        _ => Some(2),
                    };
                    r.pinned = i == 1;
                    r.locked = i == 0;
                    r.color = if i < 2 { Some(i as u8 * 3) } else { None };
                    if i == 0 {
                        r.comment = "Favourite".into();
                    }
                });
            }
            if let Some(&first) = ids.first() {
                match v {
                    "groupmenu" => {
                        app.selection.insert(first);
                        app.open_menu_at(Menu::Row, pos2(300.0, 60.0));
                        if let Some(om) = app.open_menu.as_mut() {
                            om.subs = vec![(Menu::Groups, 560.0)];
                        }
                    }
                    "edittask" => app.bulk(&[first], Bulk::EditTask),
                    "taskinfo" => app.bulk(&[first], Bulk::Info),
                    "comment" => app.bulk(&[first], Bulk::EditComment),
                    _ => {}
                }
            }
        }
        app.add_log(format!(
            "{APP_NAME} {APP_VERSION} started — data folder: {}{}",
            config::data_dir().display(),
            if config::is_portable() { " (portable)" } else { "" }
        ));
        app.apply_style(&cc.egui_ctx);
        app
    }

    fn add_log(&mut self, line: String) {
        self.log.push(format!("{} {line}", clock()));
        if self.log.len() > MAX_LOG {
            let cut = self.log.len() - MAX_LOG;
            self.log.drain(..cut);
        }
    }

    fn notify(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.add_log(m.clone());
        self.notice = Some((m, Instant::now()));
    }

    fn push_record(&mut self, rec: TaskRecord) -> u64 {
        let uid = self.next_uid;
        self.next_uid += 1;
        self.tasks.push(Task::new(uid, rec));
        uid
    }

    fn add_links(&mut self, text: &str) {
        for word in text.split_whitespace() {
            let Some(site) = sites::detect(word) else {
                self.notify(format!("Not a supported link: {word}"));
                continue;
            };
            let canon = sites::canonical(word);
            if self.tasks.iter().any(|t| sites::canonical(&t.state.lock().unwrap().rec.url) == canon) {
                self.notify("That gallery is already in the list");
                continue;
            }
            let uid = self.push_record(new_record(canon.clone(), site));
            self.select_only(uid);
            self.scroll_to = Some(uid);
            self.add_log(format!("[#{uid}] queued {canon}"));
            self.dirty = true;
        }
    }

    /// The supported links in a piece of pasted text (bare gallery numbers count
    /// only when they are the whole paste, so pasting prose doesn't queue numbers).
    fn links_in(text: &str) -> Vec<String> {
        let words: Vec<&str> = text.split_whitespace().collect();
        words
            .iter()
            .map(|w| w.trim_matches(|c: char| matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ',' | ';')))
            .filter(|w| sites::detect(w).is_some() && (w.contains("://") || w.starts_with("www.") || words.len() == 1))
            .map(str::to_string)
            .collect()
    }

    /// Ctrl+V / Cmd+V (and Shift+Insert) put copied links straight into the
    /// queue when no text box is being typed in, or when the URL box is empty.
    /// Super+V: macOS reports it as Cmd+V; on Linux the window system hides the
    /// Super key from programs, so a lone V pressed over the list is treated the
    /// same way (it only acts when the clipboard holds a supported link).
    fn paste_shortcut(&mut self, ctx: &egui::Context) {
        if self.screenshot.is_some() {
            return;
        }
        let url_box = egui::Id::unique("url-box");
        let focus = ctx.memory(|m| m.focused());
        let may_queue = focus.is_none() || (focus == Some(url_box) && self.input.trim().is_empty());
        if !may_queue {
            return;
        }
        let mut pasted: Vec<String> = Vec::new();
        let mut plain_v = false;
        ctx.input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::Paste(text) => {
                    let links = Self::links_in(text);
                    if links.is_empty() {
                        if focus.is_none() {
                            pasted.push(String::new()); // remember that a paste happened
                        }
                        true // nothing to queue: let the URL box take the text
                    } else {
                        pasted.extend(links);
                        false
                    }
                }
                egui::Event::Key { key: egui::Key::V, pressed: true, repeat: false, modifiers, .. }
                    if focus.is_none() && !cfg!(target_os = "macos") && modifiers.is_none() =>
                {
                    plain_v = true;
                    true
                }
                _ => true,
            });
        });
        if plain_v && pasted.is_empty() {
            if self.clipboard.is_none() {
                self.clipboard = arboard::Clipboard::new().ok();
            }
            if let Some(text) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) {
                pasted.extend(Self::links_in(&text));
            }
        }
        if pasted.is_empty() {
            return;
        }
        let links: Vec<String> = pasted.into_iter().filter(|s| !s.is_empty()).collect();
        if links.is_empty() {
            self.notify("The clipboard has no hitomi.la or e-hentai link");
            return;
        }
        let before = self.tasks.len();
        self.add_links(&links.join(" "));
        let added = self.tasks.len() - before;
        if added > 0 {
            self.notify(format!("Added {added} link{} from the clipboard", if added == 1 { "" } else { "s" }));
        }
        if focus == Some(url_box) {
            self.input.clear();
        }
        ctx.request_repaint();
    }

    fn apply_style(&mut self, ctx: &egui::Context) {
        let key =(self.settings.theme, self.settings.accent, self.settings.ui_scale);
        if self.style_applied == Some(key) {
            return;
        }
        self.style_applied = Some(key);
        ctx.set_theme(match self.settings.theme {
            Theme::System => egui::ThemePreference::System,
            Theme::Light => egui::ThemePreference::Light,
            Theme::Dark => egui::ThemePreference::Dark,
        });
        let accent = self.accent();
        for dark in [true, false] {
            let p = paint::pal(dark);
            let theme = if dark { egui::Theme::Dark } else { egui::Theme::Light };
            ctx.style_mut_of(theme, |style| {
                let v = &mut style.visuals;
                v.panel_fill = p.bg;
                v.window_fill = p.bar;
                v.extreme_bg_color = p.field;
                v.faint_bg_color = p.card;
                v.override_text_color = Some(p.text);
                v.selection.bg_fill = accent;
                v.selection.stroke = Stroke::new(1.0, if dark { Color32::from_rgb(30, 30, 40) } else { Color32::WHITE });
                v.hyperlink_color = p.title;
                v.slider_trailing_fill = true;
                v.window_corner_radius = 10.into();
                v.menu_corner_radius = 10.into();
                v.window_stroke = Stroke::new(1.0, p.line);
                v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
                v.widgets.noninteractive.bg_fill = p.bg;
                v.widgets.inactive.weak_bg_fill = p.field;
                v.widgets.inactive.bg_fill = p.field;
                v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.field_stroke);
                v.widgets.hovered.weak_bg_fill = if dark { Color32::from_rgb(60, 56, 80) } else { Color32::from_rgb(230, 222, 250) };
                v.widgets.hovered.bg_fill = v.widgets.hovered.weak_bg_fill;
                v.widgets.active.weak_bg_fill = if dark { Color32::from_rgb(78, 70, 104) } else { Color32::from_rgb(215, 200, 250) };
                v.widgets.open.weak_bg_fill = v.widgets.active.weak_bg_fill;
                for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                    w.corner_radius = 6.into();
                }
                style.spacing.item_spacing = vec2(8.0, 6.0);
                style.spacing.button_padding = vec2(10.0, 5.0);
                style.spacing.menu_margin = egui::Margin::same(8);
                style.spacing.interact_size.y = 26.0;
                use egui::TextStyle as T;
                style.text_styles.insert(T::Body, FontId::proportional(15.0));
                style.text_styles.insert(T::Button, FontId::proportional(15.5));
                style.text_styles.insert(T::Small, FontId::proportional(12.5));
                style.text_styles.insert(T::Heading, bold(19.0));
            });
        }
        ctx.set_zoom_factor(self.settings.ui_scale);
    }

    fn accent(&self) -> Color32 {
        let [r, g, b] = self.settings.accent;
        Color32::from_rgb(r, g, b)
    }

    fn save_tasks(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let records: Vec<TaskRecord> = self.tasks.iter().map(|t| t.snapshot()).collect();
        match task::save_records(&task::tasks_path(), &records) {
            Ok(()) => self.dirty = false,
            Err(e) => self.add_log(format!("could not save the task list: {e}")),
        }
        self.last_save = Instant::now();
    }

    fn save_settings(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        self.settings.clamp();
        if let Err(e) = self.settings.save() {
            self.add_log(format!("could not save settings: {e}"));
        }
        self.settings_dirty = false;
        self.last_settings_save = Instant::now();
    }

    fn schedule(&mut self, ctx: &egui::Context) {
        if self.screenshot.is_some() || self.paused_all {
            return;
        }
        let running = self.tasks.iter().filter(|t| t.running.load(Ordering::SeqCst)).count();
        let mut free = (self.settings.max_tasks as usize).saturating_sub(running);
        for t in &self.tasks {
            if free == 0 {
                break;
            }
            if t.status() == Status::Queued && !t.running.load(Ordering::SeqCst) {
                free -= 1;
                t.cancel.store(false, Ordering::SeqCst);
                t.running.store(true, Ordering::SeqCst);
                t.set_status(Status::Reading);
                let (task, settings, tx) = (t.clone(), self.settings.clone(), self.log_tx.clone());
                let c = ctx.clone();
                let repaint: engine::Repaint = Arc::new(move || c.request_repaint());
                std::thread::Builder::new()
                    .name(format!("task-{}", t.uid))
                    .spawn(move || engine::run_task(task, settings, tx, repaint))
                    .ok();
                self.dirty = true;
            }
        }
    }

    fn pause(&mut self, uid: u64) {
        if let Some(t) = self.find(uid) {
            let s = t.status();
            if s.is_active() || s == Status::Queued {
                t.cancel.store(true, Ordering::SeqCst);
                t.set_status(Status::Paused);
                self.dirty = true;
            }
        }
    }

    fn resume(&mut self, uid: u64) {
        if let Some(t) = self.find(uid) {
            if matches!(t.status(), Status::Paused | Status::Failed) && !t.running.load(Ordering::SeqCst) {
                t.update(|r| {
                    r.status = Status::Queued;
                    r.error.clear();
                });
                self.dirty = true;
            }
        }
    }

    fn set_paused_all(&mut self, paused: bool) {
        self.paused_all = paused;
        let ids: Vec<u64> = self.tasks.iter().map(|t| t.uid).collect();
        for uid in ids {
            if paused {
                self.pause(uid);
            } else if self.find(uid).map(|t| t.status() == Status::Paused).unwrap_or(false) {
                self.resume(uid);
            }
        }
        self.add_log(if paused { "all downloads paused".into() } else { "downloads running".into() });
    }

    fn remove(&mut self, uid: u64, delete_files: bool) {
        let Some(pos) = self.tasks.iter().position(|t| t.uid == uid) else { return };
        let t = self.tasks.remove(pos);
        t.cancel.store(true, Ordering::SeqCst);
        let rec = t.snapshot();
        let _ = std::fs::remove_file(task::thumb_path(&rec.url));
        if delete_files && !rec.folder.is_empty() {
            let path = PathBuf::from(&rec.folder);
            let root = PathBuf::from(&self.settings.download_dir);
            // Only ever delete a gallery folder/zip inside the download folder.
            if path != root && path.starts_with(&root) {
                let path2 = path.clone();
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        if !t.running.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    if path2.is_dir() {
                        let _ = std::fs::remove_dir_all(&path2);
                    } else {
                        let _ = std::fs::remove_file(&path2);
                        // An exported archive's tag file and GUID folder go with it.
                        hitomi_downloader::lanraragi::remove_extras(&path2);
                    }
                });
                self.add_log(format!("[#{uid}] deleted {}", path.display()));
            }
        }
        self.thumbs.remove(&uid);
        self.selection.remove(&uid);
        if self.anchor == Some(uid) {
            self.anchor = None;
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------------ selection

    fn select_only(&mut self, uid: u64) {
        self.selection.clear();
        self.selection.insert(uid);
        self.anchor = Some(uid);
    }

    fn select_all(&mut self) {
        self.selection = self.visible_tasks().iter().map(|t| t.uid).collect();
    }

    /// Selected rows in list order.
    fn selected_ids(&self) -> Vec<u64> {
        self.tasks.iter().map(|t| t.uid).filter(|u| self.selection.contains(u)).collect()
    }

    /// A click on a row: plain click selects only it, Ctrl/Cmd toggles it,
    /// Shift selects the range from the last clicked row (in the order shown).
    fn click_row(&mut self, uid: u64, mods: egui::Modifiers, order: &[u64]) {
        if mods.shift {
            if let Some(range) = self.anchor.and_then(|a| range_between(order, a, uid)) {
                if !mods.command {
                    self.selection.clear();
                }
                self.selection.extend(range);
                return;
            }
        }
        if mods.command {
            self.toggle_row(uid);
        } else {
            self.select_only(uid);
        }
    }

    fn toggle_row(&mut self, uid: u64) {
        if !self.selection.remove(&uid) {
            self.selection.insert(uid);
        }
        self.anchor = Some(uid);
    }

    /// Run one action on several rows at once (row buttons, right-click menu,
    /// Tasks menu and shortcuts all come through here).
    fn bulk(&mut self, ids: &[u64], what: Bulk) {
        match what {
            Bulk::Open => {
                for &uid in ids.iter().take(5) {
                    if let Some(t) = self.find(uid) {
                        let f = PathBuf::from(t.snapshot().folder);
                        if !f.as_os_str().is_empty() {
                            open_folder(if f.is_file() { f.parent().unwrap_or(&f) } else { &f });
                        }
                    }
                }
            }
            Bulk::Resume => {
                // Starting one row again also lifts the global pause.
                if self.paused_all && !ids.is_empty() {
                    self.paused_all = false;
                }
                for &uid in ids {
                    self.resume(uid);
                }
            }
            Bulk::Pause => {
                for &uid in ids {
                    self.pause(uid);
                }
            }
            Bulk::Redo => {
                if self.paused_all && !ids.is_empty() {
                    self.paused_all = false;
                }
                for &uid in ids {
                    if let Some(t) = self.find(uid) {
                        if t.status() == Status::Done && !t.running.load(Ordering::SeqCst) {
                            t.set_status(Status::Queued);
                            self.dirty = true;
                        }
                    }
                }
            }
            Bulk::Remove => {
                let ids = self.unlocked(ids);
                for &uid in &ids {
                    self.remove(uid, false);
                }
                if ids.len() > 1 {
                    self.notify(format!("Removed {} tasks from the list", ids.len()));
                }
            }
            Bulk::AskDelete => {
                let ids = self.unlocked(ids);
                if !ids.is_empty() {
                    self.confirm_delete = Some(ids);
                }
            }
            Bulk::ExportLrr => self.export_lanraragi(ids),
            Bulk::Preview => {
                if let Some(f) = ids.first().and_then(|&u| self.find(u)).and_then(|t| preview_path(&t.snapshot().folder)) {
                    open_folder(&f);
                } else {
                    self.notify("Nothing downloaded yet to preview");
                }
            }
            Bulk::Browser => {
                for &uid in ids.iter().take(5) {
                    if let Some(t) = self.find(uid) {
                        let url = t.snapshot().url;
                        if url.starts_with("http") {
                            self.open_url = Some(url);
                        }
                    }
                }
            }
            Bulk::CopyLinks => {
                let text = ids.iter().filter_map(|&u| self.find(u)).map(|t| t.snapshot().url).collect::<Vec<_>>().join("\n");
                if !text.is_empty() {
                    self.copy_req = Some(text);
                }
            }
            Bulk::CopyArtists => {
                let mut names: Vec<String> = Vec::new();
                for &uid in ids {
                    if let Some(meta) = self.find(uid).and_then(|t| t.snapshot().meta) {
                        for a in meta.tags.get("artist").into_iter().flatten() {
                            if !names.contains(a) {
                                names.push(a.clone());
                            }
                        }
                    }
                }
                if names.is_empty() {
                    self.notify("No artist names known for the selected task(s)");
                } else {
                    self.notify(format!("Copied: {}", names.join(", ")));
                    self.copy_req = Some(names.join(", "));
                }
            }
            Bulk::Lock | Bulk::Pin => {
                let tasks: Vec<TaskRef> = ids.iter().filter_map(|&u| self.find(u)).collect();
                let get = |r: &TaskRecord| if what == Bulk::Lock { r.locked } else { r.pinned };
                let on = !tasks.iter().all(|t| get(&t.snapshot()));
                for t in &tasks {
                    t.update(|r| if what == Bulk::Lock { r.locked = on } else { r.pinned = on });
                }
                self.dirty = true;
            }
            Bulk::Color(c) => {
                for &uid in ids {
                    if let Some(t) = self.find(uid) {
                        t.update(|r| r.color = c);
                    }
                }
                self.dirty = true;
            }
            Bulk::MarkDone => {
                for &uid in ids {
                    if let Some(t) = self.find(uid) {
                        if !t.running.load(Ordering::SeqCst) && t.status() != Status::Done {
                            t.update(|r| {
                                r.status = Status::Done;
                                r.error.clear();
                            });
                            self.dirty = true;
                        }
                    }
                }
            }
            Bulk::Group(g) => {
                for &uid in ids {
                    if let Some(t) = self.find(uid) {
                        t.update(|r| r.group = g);
                    }
                }
                if let Some(g) = g {
                    // Show where they went.
                    if let Some(gr) = self.settings.groups.iter_mut().find(|x| x.id == g) {
                        if gr.collapsed {
                            gr.collapsed = false;
                            self.settings_dirty = true;
                        }
                    }
                }
                self.dirty = true;
            }
            Bulk::NewGroup => {
                let n = self.settings.groups.len() + 1;
                self.group_dialog = Some(GroupDialog { rename: None, name: format!("Group {n}"), move_ids: ids.to_vec(), first: true });
                self.raise("group");
            }
            Bulk::EditTask => {
                if let Some(t) = ids.first().and_then(|&u| self.find(u)) {
                    let r = t.snapshot();
                    self.edit_task = Some(EditTask { uid: t.uid, title: r.title.clone(), status: r.status, files: list_files(&r.folder) });
                    self.raise("edit-task");
                }
            }
            Bulk::EditComment => {
                let text = ids.first().and_then(|&u| self.find(u)).map(|t| t.snapshot().comment).unwrap_or_default();
                if !ids.is_empty() {
                    self.comment_dialog = Some((ids.to_vec(), text, true));
                    self.raise("comment");
                }
            }
            Bulk::Info => {
                if let Some(t) = ids.first().and_then(|&u| self.find(u)) {
                    self.task_info = Some(TaskInfo { uid: t.uid, auto: true, text: task_info_text(&t), at: Instant::now() });
                    self.raise("task-info");
                }
            }
            Bulk::RestartIncomplete => {
                let ids: Vec<u64> = self.tasks.iter().filter(|t| matches!(t.status(), Status::Paused | Status::Failed)).map(|t| t.uid).collect();
                if self.paused_all && !ids.is_empty() {
                    self.paused_all = false;
                }
                for &uid in &ids {
                    self.resume(uid);
                }
                self.notify(format!("Restarted {} task(s)", ids.len()));
            }
            Bulk::RemoveComplete => {
                let ids: Vec<u64> = self
                    .tasks
                    .iter()
                    .filter(|t| t.status() == Status::Done && !t.running.load(Ordering::SeqCst) && !t.snapshot().locked)
                    .map(|t| t.uid)
                    .collect();
                for &uid in &ids {
                    self.remove(uid, false);
                }
                self.notify(format!("Removed {} finished task(s) from the list", ids.len()));
            }
        }
    }

    /// The rows that aren't locked (with a notice when some are).
    fn unlocked(&mut self, ids: &[u64]) -> Vec<u64> {
        let out: Vec<u64> = ids.iter().copied().filter(|&u| self.find(u).map(|t| !t.snapshot().locked).unwrap_or(false)).collect();
        let skipped = ids.len() - out.len();
        if skipped > 0 {
            self.notify(format!("{skipped} locked task(s) left alone (unlock with Ctrl+Q)"));
        }
        out
    }

    /// The list as shown: pinned loose tasks, then each group's header with
    /// its tasks (pinned first), then the other loose tasks.
    fn display_rows(&self, visible: &[TaskRef]) -> Vec<ListRow> {
        let filtering = !self.search.trim().is_empty() || self.filter != Filter::All;
        let known: BTreeSet<u64> = self.settings.groups.iter().map(|g| g.id).collect();
        let info: Vec<(TaskRef, Option<u64>, bool)> = visible
            .iter()
            .map(|t| {
                let r = &t.state.lock().unwrap().rec;
                (t.clone(), r.group.filter(|g| known.contains(g)), r.pinned)
            })
            .collect();
        let mut out = Vec::new();
        for (t, g, pin) in &info {
            if g.is_none() && *pin {
                out.push(ListRow::Task(t.clone(), false));
            }
        }
        for gr in &self.settings.groups {
            let mut members: Vec<&(TaskRef, Option<u64>, bool)> = info.iter().filter(|(_, g, _)| *g == Some(gr.id)).collect();
            if members.is_empty() && filtering {
                continue;
            }
            members.sort_by_key(|(_, _, pin)| !*pin);
            out.push(ListRow::Header { id: gr.id, name: gr.name.clone(), count: members.len(), collapsed: gr.collapsed });
            if !gr.collapsed {
                out.extend(members.into_iter().map(|(t, _, _)| ListRow::Task(t.clone(), true)));
            }
        }
        for (t, g, pin) in &info {
            if g.is_none() && !*pin {
                out.push(ListRow::Task(t.clone(), false));
            }
        }
        out
    }

    /// Export the given rows for LANraragi on a background thread (older tasks
    /// may need their tags read from the site first).
    fn export_lanraragi(&mut self, ids: &[u64]) {
        let tasks: Vec<TaskRef> = ids.iter().filter_map(|&u| self.find(u)).collect();
        if tasks.is_empty() {
            return;
        }
        if !self.settings.zip_after {
            self.notify("LANraragi export needs “Compress finished galleries” on (Preferences → Compression)");
            return;
        }
        let (settings, tx) = (self.settings.clone(), self.log_tx.clone());
        let dir = hitomi_downloader::lanraragi::folder(&settings);
        self.notify(format!("Exporting {} task(s) for LANraragi…", tasks.len()));
        std::thread::spawn(move || {
            let net = hitomi_downloader::net::Net::new(&settings);
            let (mut ok, mut skipped) = (0, 0);
            for t in &tasks {
                let uid = t.uid;
                let log = |m: String| {
                    let _ = tx.send(format!("[#{uid}] {m}"));
                };
                match hitomi_downloader::lanraragi::export_task(t, &settings, &net, &log) {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        skipped += 1;
                        log(format!("LANraragi export skipped: {e}"));
                    }
                }
            }
            let _ = tx.send(format!(
                "LANraragi: exported {ok}{} → {}",
                if skipped > 0 { format!(", skipped {skipped} (see Log)") } else { String::new() },
                dir.display()
            ));
        });
    }

    fn find(&self, uid: u64) -> Option<TaskRef> {
        self.tasks.iter().find(|t| t.uid == uid).cloned()
    }

    fn thumb_for(&mut self, ctx: &egui::Context, t: &TaskRef) -> Option<egui::TextureHandle> {
        let (version, bytes) = {
            let st = t.state.lock().unwrap();
            (st.thumb_version, st.thumb.clone())
        };
        if let Some((v, tex)) = self.thumbs.get(&t.uid) {
            if *v == version {
                return tex.clone();
            }
        }
        let tex = bytes.and_then(|b| image::load_from_memory(&b).ok()).map(|img| {
            let img = img.thumbnail(360, 360).to_rgba8();
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            ctx.load_texture(format!("thumb-{}", t.uid), ci, egui::TextureOptions::LINEAR)
        });
        self.thumbs.insert(t.uid, (version, tex.clone()));
        tex
    }

    fn poll_clipboard(&mut self) {
        if !self.settings.watch_clipboard || self.screenshot.is_some() {
            return;
        }
        if self.last_clip_check.elapsed() < Duration::from_millis(800) {
            return;
        }
        self.last_clip_check = Instant::now();
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        let Some(cb) = self.clipboard.as_mut() else { return };
        let Ok(text) = cb.get_text() else { return };
        if text == self.last_clip {
            return;
        }
        self.last_clip = text.clone();
        let links: Vec<&str> = text
            .split_whitespace()
            .filter(|w| matches!(sites::detect(w), Some(Site::Hitomi | Site::EHentai)) && w.contains("://"))
            .collect();
        if !links.is_empty() {
            self.input = links.join(" ");
            self.input_flash = 1.0;
            self.add_log(format!("clipboard: link detected ({})", links.len()));
        }
    }

    /// Quick Access "Load cookies...": read a browser cookies.txt export and keep
    /// the E(x)Hentai cookies (Preferences → Hitomi.la / ExHentai → cookies).
    fn load_cookies(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter("cookies.txt", &["txt"]).set_title("Load cookies").pick_file() else { return };
        match std::fs::read_to_string(&p) {
            Ok(text) => {
                let found = config::eh_cookies_from_netscape(&text);
                if found.is_empty() {
                    self.notify("No e-hentai.org / exhentai.org cookies in that file");
                } else {
                    let n = found.split("; ").count();
                    self.settings.eh_cookies = found;
                    self.settings_dirty = true;
                    self.notify(format!("Loaded {n} E(x)Hentai cookie(s)"));
                }
            }
            Err(e) => self.notify(format!("Cannot read {}: {e}", p.display())),
        }
    }

    /// Run one Quick Access button. `at` is where a menu it opens should appear.
    fn quick_action(&mut self, ctx: &egui::Context, id: &str, at: egui::Pos2) {
        match id {
            "save" => {
                self.save_tasks();
                self.notify("Task list saved");
            }
            "view" => self.toggle_menu(Menu::View, at),
            "dark" => {
                self.settings.theme = if self.settings.theme == Theme::Light { Theme::Dark } else { Theme::Light };
                self.settings_dirty = true;
            }
            "cookies" => self.later = Some(Later::LoadCookies),
            "tray" => ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(true)),
            "new_group" => {
                let ids = self.selected_ids();
                self.bulk(&ids, Bulk::NewGroup);
            }
            "dpi" => self.set_bypass_dpi(!self.settings.bypass_dpi),
            _ => {}
        }
    }

    fn set_bypass_dpi(&mut self, on: bool) {
        self.settings.bypass_dpi = on;
        self.settings_dirty = true;
        let extra = if on && !self.settings.proxy.trim().is_empty() { " (not used while a proxy is set)" } else { "" };
        self.notify(format!("Bypass DPI {}{extra}", if on { "on" } else { "off" }));
    }

    /// Is a Quick Access toggle on (drawn highlighted)?
    fn quick_active(&self, id: &str) -> bool {
        match id {
            "dpi" => self.settings.bypass_dpi,
            "dark" => self.settings.theme != Theme::Light,
            "view" => self.open_menu.as_ref().map(|m| m.kind == Menu::View).unwrap_or(false),
            _ => false,
        }
    }

    fn import_tasks(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("Task list", &["json", "txt"]).pick_file() {
            let recs = task::load_records(&p);
            let mut added = 0;
            for mut r in recs {
                let canon = sites::canonical(&r.url);
                if self.tasks.iter().any(|t| sites::canonical(&t.state.lock().unwrap().rec.url) == canon) {
                    continue;
                }
                if r.status.is_active() {
                    r.status = Status::Paused;
                }
                self.push_record(r);
                added += 1;
            }
            self.notify(format!("Imported {added} tasks"));
            self.dirty = true;
        }
    }

    fn export_tasks(&mut self) {
        // The selected rows, or the whole list when nothing is selected.
        let recs: Vec<TaskRecord> = self
            .tasks
            .iter()
            .filter(|t| self.selection.is_empty() || self.selection.contains(&t.uid))
            .map(|t| t.snapshot())
            .collect();
        if let Some(p) = rfd::FileDialog::new().set_file_name("hitomi_tasks.json").save_file() {
            match task::save_records(&p, &recs) {
                Ok(()) => self.notify(format!("Exported {} task(s)", recs.len())),
                Err(e) => self.notify(format!("Export failed: {e}")),
            }
        }
    }

    // ------------------------------------------------------------------ menu bar

    fn menu_contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: Menu) {
        match m {
            Menu::Tasks => {
                ui.set_min_width(390.0);
                if menu_item(ui, ic::SAVE, "Save", Some("Ctrl+S"), true) {
                    self.save_tasks();
                    self.notify("Task list saved");
                    ui.close();
                }
                ui.separator();
                let ids = self.selected_ids();
                if !ids.is_empty() {
                    // Bulk actions on the selected rows: their right-click menu
                    // opens to the right while the pointer is on this item.
                    let sub_open = self.open_menu.as_ref().map(|o| o.subs.first().map(|s| s.0 == Menu::Row).unwrap_or(false)).unwrap_or(false);
                    let job = icon_label(ui, ic::SELECT_ALL, &format!("Selected tasks ({})", ids.len()));
                    let b = egui::Button::new(egui::WidgetText::from(job))
                        .frame_when_inactive(false)
                        .selected(sub_open)
                        .min_size(vec2(ui.available_width(), 34.0))
                        .shortcut_text(RichText::new(ic::CHEVRON).font(icon_font(20.0)));
                    let r = ui.add(b);
                    if r.hovered() || r.clicked() {
                        self.sub_anchor = Some((Menu::Row, r.rect.top() - ui.min_rect().top()));
                    }
                } else if menu_item(ui, ic::SELECT_ALL, "Select all", Some("Ctrl+A"), !self.tasks.is_empty()) {
                    self.select_all();
                    ui.close();
                }
                ui.separator();
                if menu_item(ui, ic::EXPORT, "Export selected tasks...", None, !self.tasks.is_empty()) {
                    ui.close();
                    self.later = Some(Later::ExportTasks);
                }
                if menu_item(ui, ic::IMPORT, "Import tasks...", None, true) {
                    ui.close();
                    self.later = Some(Later::ImportTasks);
                }
                ui.separator();
                if menu_item(ui, ic::NEW_GROUP, "Create a new group", Some("Ctrl+G"), true) {
                    let ids = self.selected_ids();
                    self.bulk(&ids, Bulk::NewGroup);
                    ui.close();
                }
                if menu_item(ui, ic::TRAY, "Minimize to system tray", Some("Ctrl+H"), true) {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(true));
                    ui.close();
                }
                ui.separator();
                if menu_item(ui, ic::QUIT, "Quit", Some("Alt+F4"), true) {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                    ui.close();
                }
            }
            Menu::Sort => {
                ui.set_min_width(200.0);
                for (s, l) in [(SortBy::Added, "Order added"), (SortBy::Title, "Title"), (SortBy::Status, "Status"), (SortBy::Size, "Size")] {
                    if ui.radio(self.sort == s, l).clicked() {
                        self.sort = s;
                        ui.close();
                    }
                }
            }
            Menu::View => {
                ui.set_min_width(220.0);
                for (f, label) in [(Filter::All, "Show all"), (Filter::Active, "Downloading"), (Filter::Done, "Finished"), (Filter::Failed, "Failed")] {
                    if ui.radio(self.filter == f, label).clicked() {
                        self.filter = f;
                    }
                }
                ui.separator();
                let mut th = self.settings.show_thumbnails;
                if ui.checkbox(&mut th, "Show covers").changed() {
                    self.settings.show_thumbnails = th;
                    self.settings_dirty = true;
                }
            }
            Menu::Options => {
                ui.set_min_width(330.0);
                if menu_item(ui, ic::SETTINGS, "Preferences...", Some("Ctrl+P"), true) {
                    self.prefs_open = true;
                    self.raise("prefs");
                    ui.close();
                }
                ui.separator();
                let mut w = self.settings.watch_clipboard;
                if ui.checkbox(&mut w, "Watch clipboard for links").changed() {
                    self.settings.watch_clipboard = w;
                    self.settings_dirty = true;
                }
                let mut dark = self.settings.theme != Theme::Light;
                if ui.checkbox(&mut dark, "Dark mode").changed() {
                    self.settings.theme = if dark { Theme::Dark } else { Theme::Light };
                    self.settings_dirty = true;
                }
                ui.separator();
                if menu_item(ui, ic::LOG, "Log", None, true) {
                    self.show_log = true;
                    self.raise("log");
                    ui.close();
                }
                if menu_item(ui, ic::FOLDER_OPEN, "Open download folder", None, true) {
                    let d = PathBuf::from(&self.settings.download_dir);
                    let _ = std::fs::create_dir_all(&d);
                    open_folder(&d);
                    ui.close();
                }
            }
            Menu::Help => {
                ui.set_min_width(200.0);
                if menu_item(ui, ic::ABOUT, "About...", None, true) {
                    self.show_about = true;
                    self.raise("about");
                    ui.close();
                }
                if menu_item(ui, ic::STATS, "Statistics", None, true) {
                    self.show_stats = true;
                    self.raise("stats");
                    ui.close();
                }
                if menu_item(ui, ic::HELP, "How to use", Some("F1"), true) {
                    self.show_help = true;
                    self.raise("help");
                    ui.close();
                }
            }
            Menu::Row => {
                let ids = self.selected_ids();
                let mut actions = Vec::new();
                self.selection_menu(ui, &ids, &mut actions);
                for (ids, what) in actions {
                    self.bulk(&ids, what);
                }
            }
            Menu::Groups => self.groups_menu(ui),
            Menu::GroupHeader(id) => self.group_header_menu(ui, id),
        }
    }

    /// Screenshot mode only (`--show tasks|options|help|rowmenu`): draw a menu
    /// as if it were open, so its picture can be compared with the original's.
    fn preview_menu(&mut self, ctx: &egui::Context) {
        let Some(m) = self.preview else { return };
        let x = match m {
            Menu::Tasks => 4.0,
            Menu::Options => 66.0,
            Menu::Help => 146.0,
            _ => 300.0,
        };
        egui::Area::new(egui::Id::unique("menu-preview")).fixed_pos(pos2(x, 44.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_max_width(480.0);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| self.menu_contents(ui, ctx, m));
            });
        });
    }

    // ------------------------------------------------------------------ menus as windows

    /// Open `kind` at `at` (main-window coordinates), or close it when it's
    /// already open (or was closed by this very click).
    fn toggle_menu(&mut self, kind: Menu, at: egui::Pos2) {
        if self.open_menu.as_ref().map(|o| o.kind == kind).unwrap_or(false) {
            self.close_menu();
            return;
        }
        if let Some((k, t)) = self.menu_closed {
            if k == kind && t.elapsed() < Duration::from_millis(350) {
                self.menu_closed = None;
                return;
            }
        }
        self.open_menu_at(kind, at);
    }

    fn open_menu_at(&mut self, kind: Menu, at: egui::Pos2) {
        self.open_menu = Some(OpenMenu { kind, at, frames: 0, had_focus: false, focus_at: Instant::now(), subs: Vec::new() });
    }

    fn close_menu(&mut self) {
        if let Some(om) = self.open_menu.take() {
            self.menu_closed = Some((om.kind, Instant::now()));
        }
        self.menu_frames.clear();
    }

    /// Can this submenu be shown right now?
    fn sub_ok(&self, m: Menu) -> bool {
        match m {
            Menu::Row | Menu::Groups => !self.selection.is_empty(),
            _ => true,
        }
    }

    /// Draw the open menu: its own borderless, always-on-top OS window, so it
    /// isn't cut off by the main window's edges (inside the main window on
    /// Wayland and in screenshots). Closes when an item is used, on Esc, or
    /// when the menu loses focus (a click anywhere else).
    fn draw_menu(&mut self, ctx: &egui::Context) {
        let Some(om) = self.open_menu.as_mut() else { return };
        om.frames += 1;
        let (kind, frames, mut had_focus, mut focus_at) = (om.kind, om.frames, om.had_focus, om.focus_at);
        let mut subs = om.subs.clone();
        let mut at = om.at;
        let size = self.menu_size(kind);
        if kind == Menu::Sort {
            at.y -= size.y + 4.0; // the sort button is at the bottom: open upwards
        }
        let origin = if self.native_menus { ctx.input(|i| i.viewport().inner_rect).map(|r| r.min).unwrap_or(egui::Pos2::ZERO) } else { egui::Pos2::ZERO };
        let pos = self.clamp_menu(ctx, origin + at.to_vec2(), size);

        self.sub_anchor = None;
        let main = self.menu_panel(ctx, 0, kind, pos, size, true);
        let mut anchor = self.sub_anchor.take();
        self.remember_size(ctx, kind, main.measured, size);
        let mut close = main.close || main.esc;
        let mut focused = main.focused;
        let mut rects = vec![main.rect];

        // Submenus ("Selected tasks", "Move to group"), each to the right of
        // the menu it belongs to: open while the pointer is on their item,
        // closed when it moves to another item of that menu.
        let (mut ppos, mut psize, mut prect, mut phovered) = (pos, size, main.rect, main.hovered);
        let mut level = 0;
        loop {
            if let Some(a) = anchor {
                subs.truncate(level);
                subs.push(a);
            } else if phovered {
                subs.truncate(level);
            }
            let Some(&(sk, y)) = subs.get(level) else { break };
            if !self.sub_ok(sk) {
                subs.truncate(level);
                break;
            }
            let ssize = self.menu_size(sk);
            let spos = if self.native_menus { self.clamp_menu(ctx, ppos + vec2(psize.x - 2.0, y), ssize) } else { pos2(prect.right() - 2.0, prect.top() + y) };
            self.sub_anchor = None;
            let s = self.menu_panel(ctx, level + 1, sk, spos, ssize, false);
            anchor = self.sub_anchor.take();
            self.remember_size(ctx, sk, s.measured, ssize);
            close |= s.close || s.esc;
            focused |= s.focused;
            rects.push(s.rect);
            (ppos, psize, prect, phovered) = (spos, ssize, s.rect, s.hovered);
            level += 1;
        }

        if self.native_menus {
            // Closes when no menu window has had focus for a moment (a click
            // anywhere else); the pause lets focus move between menu and submenu.
            if focused {
                had_focus = true;
                focus_at = Instant::now();
            } else if had_focus {
                if focus_at.elapsed() > Duration::from_millis(200) {
                    close = true;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(220));
                }
            }
            // Never got focus (some window managers): a click in the main window closes it.
            if !had_focus && frames > 2 && ctx.input(|i| i.pointer.any_pressed()) {
                close = true;
            }
        } else {
            let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().map(|p| !rects.iter().any(|r| r.contains(p))).unwrap_or(false));
            if frames > 1 && outside {
                close = true;
            }
        }
        if let Some(om) = self.open_menu.as_mut() {
            om.had_focus = had_focus;
            om.focus_at = focus_at;
            om.subs = subs.clone();
        }
        // Forget menus not drawn this frame, so they start hidden again when reopened.
        let mut keep: Vec<String> = vec![format!("panda-menu-0-{kind:?}")];
        keep.extend(subs.iter().enumerate().map(|(i, (k, _))| format!("panda-menu-{}-{k:?}", i + 1)));
        self.menu_frames.retain(|k, _| keep.contains(k));
        if close {
            self.close_menu();
        }
    }

    fn menu_size(&self, kind: Menu) -> egui::Vec2 {
        self.menu_sizes.get(&kind).copied().unwrap_or_else(|| kind.size_guess())
    }

    /// Remember a menu's measured size so its window fits it from now on.
    fn remember_size(&mut self, ctx: &egui::Context, kind: Menu, measured: Option<egui::Vec2>, size: egui::Vec2) {
        if let Some(m) = measured {
            let margin = ctx.global_style().spacing.menu_margin.sum() + vec2(2.0, 2.0);
            let want = vec2((m.x + margin.x).ceil(), (m.y + margin.y).ceil());
            if (want - size).length() > 1.0 {
                self.menu_sizes.insert(kind, want);
            }
        }
    }

    /// Keep a menu window on screen (only when the main window is on the main
    /// monitor, the one whose size is known).
    fn clamp_menu(&self, ctx: &egui::Context, mut pos: egui::Pos2, size: egui::Vec2) -> egui::Pos2 {
        if !self.native_menus {
            return pos;
        }
        let (mon, outer) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().outer_rect));
        if let (Some(mon), Some(outer)) = (mon, outer) {
            if outer.min.x > -16.0 && outer.min.y > -16.0 && outer.max.x < mon.x + 16.0 && outer.max.y < mon.y + 16.0 {
                pos.x = pos.x.min(mon.x - size.x).max(0.0);
                pos.y = pos.y.min(mon.y - size.y - 40.0).max(0.0);
            }
        }
        pos
    }

    /// One menu: its own borderless, always-on-top OS window at `pos` (screen
    /// points), or an overlay inside the main window when menus can't be
    /// separate windows (`pos` is then in main-window points).
    fn menu_panel(&mut self, ctx: &egui::Context, level: usize, kind: Menu, pos: egui::Pos2, size: egui::Vec2, take_focus: bool) -> MenuPanel {
        // Every menu has its own window (never one window reused and resized
        // for another menu, which showed a white strip before it repainted).
        let key = format!("panda-menu-{level}-{kind:?}");
        let mut out = MenuPanel { close: false, esc: false, measured: None, focused: false, hovered: false, rect: Rect::from_min_size(pos, size) };
        if !self.native_menus {
            let area = egui::Area::new(egui::Id::unique(&key)).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
                egui::Frame::menu(ui.style())
                    .show(ui, |ui| {
                        ui.set_max_width(kind.size_guess().x);
                        self.menu_body(ui, ctx, kind)
                    })
                    .inner
            });
            (out.close, out.measured) = (area.inner.0, Some(area.inner.1));
            out.rect = area.response.rect;
            out.hovered = ctx.input(|i| i.pointer.hover_pos()).map(|p| area.response.rect.contains(p)).unwrap_or(false);
            out.esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            return out;
        }
        // A new window is created hidden and drawn twice (once to measure its
        // items, once at the measured size) before it is shown, so it never
        // flashes white or shows an unpainted strip.
        let n = {
            let n = self.menu_frames.entry(key.clone()).or_insert(0);
            *n = n.saturating_add(1);
            *n
        };
        let visible = n >= 3;
        if !visible {
            ctx.request_repaint();
        }
        let vb = egui::ViewportBuilder::default()
            .with_title(kind.label())
            .with_decorations(false)
            .with_resizable(false)
            .with_position(pos)
            .with_inner_size(size)
            .with_visible(visible)
            .with_active(take_focus)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_taskbar(false);
        let vid = egui::ViewportId::from_hash_of(&key);
        if take_focus && n == 3 {
            ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::Focus);
        }
        IN_MENU_WINDOW.store(true, Ordering::Relaxed);
        ctx.show_viewport_immediate(vid, vb, |ui, _class| {
            let vctx = ui.ctx().clone();
            let frame = egui::Frame::menu(ui.style()).corner_radius(0).shadow(egui::Shadow::NONE);
            egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                let (c, m) = self.menu_body(ui, &vctx, kind);
                out.close |= c;
                out.measured = Some(m);
            });
            vctx.input(|i| {
                out.focused = i.viewport().focused == Some(true);
                out.hovered = i.pointer.hover_pos().is_some();
                out.esc = i.key_pressed(egui::Key::Escape) || i.viewport().close_requested();
            });
        });
        IN_MENU_WINDOW.store(false, Ordering::Relaxed);
        out
    }

    /// A menu's items; returns (an item asked to close the menu, content size).
    fn menu_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, kind: Menu) -> (bool, egui::Vec2) {
        let r = ui.scope_builder(egui::UiBuilder::new().closable(), |ui| {
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| self.menu_contents(ui, ctx, kind));
            ui.should_close()
        });
        (r.inner, r.response.rect.size())
    }

    /// After drawing a separate window: remember where it is (so it comes back
    /// there after the app is minimized), forget it once closed.
    fn window_done(&mut self, key: &'static str, out: WinOut) -> bool {
        if self.raise_req == Some(key) {
            self.raise_req = None;
        }
        if !out.open {
            self.win_pos.remove(key);
            self.win_last.remove(key);
        } else if let Some(at) = out.at {
            // Not fed back to the open window (that would fight a drag);
            // used when it is made again after a minimize.
            self.win_last.insert(key, at);
        }
        out.open
    }

    /// The main window was minimized: the separate windows go away with it
    /// and come back, where they were, when it is restored.
    fn hide_windows_for_minimize(&mut self) {
        for (k, at) in self.win_last.drain() {
            self.win_pos.insert(k, Some(at));
        }
        if self.open_menu.is_some() {
            self.close_menu();
        }
    }

    /// Bring an already-open separate window to the front.
    fn raise(&mut self, key: &'static str) {
        self.raise_req = Some(key);
    }

    /// Any separate window open?
    fn any_window_open(&self) -> bool {
        self.prefs_open
            || self.show_log
            || self.show_help
            || self.show_about
            || self.show_stats
            || self.show_quick
            || self.confirm_delete.is_some()
            || self.group_dialog.is_some()
            || self.comment_dialog.is_some()
            || self.edit_task.is_some()
            || self.task_info.is_some()
            || self.open_menu.is_some()
    }

    /// Where a separate window appears: centred on the main window when it is
    /// first opened, then left where the user puts it.
    fn win_at(&mut self, ctx: &egui::Context, key: &'static str, size: egui::Vec2) -> Option<egui::Pos2> {
        if ctx.embed_viewports() {
            return None;
        }
        *self.win_pos.entry(key).or_insert_with(|| ctx.input(|i| i.viewport().outer_rect).map(|r| r.center() - size * 0.5))
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: Pal) {
        let accent = self.accent();
        ui.horizontal(|ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.spacing_mut().button_padding = vec2(12.0, 6.0);
                let bar_open = self.open_menu.as_ref().map(|o| matches!(o.kind, Menu::Tasks | Menu::Options | Menu::Help)).unwrap_or(false);
                for m in [Menu::Tasks, Menu::Options, Menu::Help] {
                    let open = self.open_menu.as_ref().map(|o| o.kind == m).unwrap_or(false);
                    let resp = ui.add(egui::Button::new(RichText::new(m.label()).size(16.0)).frame_when_inactive(false).selected(open));
                    let at = resp.rect.left_bottom() + vec2(0.0, 2.0);
                    if resp.clicked() {
                        self.toggle_menu(m, at);
                    } else if bar_open && !open && resp.hovered() {
                        self.open_menu_at(m, at);
                    }
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Room for the slider's knob, so it lines up with the download
                // button's right edge instead of touching the window's edge.
                ui.add_space(18.0);
                ui.spacing_mut().slider_width = 76.0;
                let r = ui
                    .add(egui::Slider::new(&mut self.settings.list_scale, 0.6..=1.5).show_value(false))
                    .on_hover_text("Row size");
                if r.changed() {
                    self.settings_dirty = true;
                }
                ui.add_space(4.0);
                let resp = paint::icon_button(ui, 22.0, "Customize Quick Access Toolbar", |pa, r, c| paint::caret_down(pa, r, c));
                if resp.clicked() {
                    self.show_quick = !self.show_quick;
                    if self.show_quick && !ctx.embed_viewports() {
                        // Below and to the left of the ▾, like the original.
                        let origin = ctx.input(|i| i.viewport().inner_rect).map(|r| r.min).unwrap_or(egui::Pos2::ZERO);
                        let local = pos2((resp.rect.right() - QUICK_SIZE.x - 160.0).max(8.0), resp.rect.bottom() + 6.0);
                        self.win_pos.insert("quick", Some(origin + local.to_vec2()));
                    }
                }
                // The chosen Quick Access buttons, in their order (drawn right to left).
                let chosen: Vec<String> = self.settings.quick_access.iter().filter(|q| q.on).map(|q| q.id.clone()).collect();
                if !chosen.is_empty() {
                    ui.add_space(2.0);
                }
                for id in chosen.iter().rev() {
                    let (icon, label, supported) = quick_info(id);
                    let active = self.quick_active(id);
                    let b = egui::Button::new(RichText::new(icon).font(icon_font(20.0)).color(if active { accent } else { p.text }))
                        .frame_when_inactive(false)
                        .min_size(vec2(30.0, 28.0));
                    let r = ui.add_enabled(supported, b);
                    let r = if supported { r.on_hover_text(label) } else { r.on_disabled_hover_text(format!("{label} — {NOT_HERE}")) };
                    if r.clicked() {
                        let at = r.rect.left_bottom() + vec2(0.0, 2.0);
                        self.quick_action(ctx, id, at);
                    }
                }
            });
        });
    }

    /// "Customize Quick Access Toolbar": tick the buttons to show left of the ▾,
    /// drag rows to reorder them. Changes apply right away; OK closes.
    fn quick_window(&mut self, ctx: &egui::Context, p: Pal) {
        if !self.show_quick {
            return;
        }
        let accent = self.accent();
        let pos = self.win_at(ctx, "quick", QUICK_SIZE);
        let mut done = false;
        let raise = self.raise_req == Some("quick");
        let out = os_window(ctx, "quick", "Customize Quick Access Toolbar", QUICK_SIZE, false, pos, raise, p.bar, 14, 0.0, |ui| {
            ui.label(RichText::new("Use Drag & Drop to change:").size(16.0));
            ui.add_space(4.0);
            let row_h = 39.0;
            let n = self.settings.quick_access.len();
            egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line)).corner_radius(4.0).inner_margin(egui::Margin::symmetric(4, 4)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let w = ui.available_width();
                let top = ui.cursor().min.y;
                let mut list_rect = Rect::NOTHING;
                for i in 0..n {
                    let item = self.settings.quick_access[i].clone();
                    let (icon, label, supported) = quick_info(&item.id);
                    let (r, resp) = ui.allocate_exact_size(vec2(w, row_h), if supported { Sense::click_and_drag() } else { Sense::drag() });
                    list_rect = list_rect.union(r);
                    let dragging = self.quick_drag == Some(i);
                    if dragging || (resp.hovered() && self.quick_drag.is_none()) {
                        ui.painter().rect_filled(r, 4.0, p.selected.gamma_multiply(if dragging { 1.0 } else { 0.6 }));
                    }
                    let pa = ui.painter();
                    let cb = Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(18.0, 18.0));
                    let fg = if supported { p.text } else { p.weak.gamma_multiply(0.7) };
                    if item.on {
                        pa.rect_filled(cb, 3.0, accent);
                        let c = Color32::from_rgb(30, 30, 40);
                        let pts = [pos2(cb.left() + 4.0, cb.center().y), pos2(cb.left() + 7.5, cb.bottom() - 4.5), pos2(cb.right() - 4.0, cb.top() + 4.5)];
                        pa.line_segment([pts[0], pts[1]], Stroke::new(2.2, c));
                        pa.line_segment([pts[1], pts[2]], Stroke::new(2.2, c));
                    } else {
                        pa.rect_stroke(cb, 3.0, Stroke::new(1.5, fg), egui::StrokeKind::Inside);
                    }
                    pa.text(pos2(r.left() + 54.0, r.center().y), egui::Align2::CENTER_CENTER, icon, icon_font(24.0), fg);
                    pa.text(pos2(r.left() + 78.0, r.center().y), egui::Align2::LEFT_CENTER, label, FontId::proportional(17.0), fg);
                    let resp = if supported { resp } else { resp.on_hover_text(NOT_HERE) };
                    if supported && resp.clicked() {
                        self.settings.quick_access[i].on = !item.on;
                        self.settings_dirty = true;
                    }
                    if resp.drag_started() {
                        self.quick_drag = Some(i);
                    }
                }
                ui.add_space(row_h * 2.5);
                // Drag & drop: a line shows where the row lands.
                if let Some(from) = self.quick_drag {
                    let (ptr, released, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.any_released(), i.pointer.any_down()));
                    if let Some(ptr) = ptr {
                        let to = (((ptr.y - top) / row_h).round().max(0.0) as usize).min(n);
                        let y = top + to as f32 * row_h;
                        ui.painter().hline(list_rect.left()..=list_rect.right(), y, Stroke::new(2.0, accent));
                        if released {
                            let item = self.settings.quick_access.remove(from);
                            let to = if to > from { to - 1 } else { to };
                            self.settings.quick_access.insert(to.min(n - 1), item);
                            self.settings_dirty = true;
                            self.quick_drag = None;
                        }
                    }
                    if !down && !released {
                        self.quick_drag = None;
                    }
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let supported = |q: &config::QuickItem| quick_info(&q.id).2;
                let all_on = self.settings.quick_access.iter().filter(|q| supported(q)).all(|q| q.on);
                let b = egui::Button::new(RichText::new(ic::CHECK_ALL).font(icon_font(20.0))).min_size(vec2(40.0, 36.0));
                if ui.add(b).on_hover_text(if all_on { "Untick all" } else { "Tick all" }).clicked() {
                    for q in &mut self.settings.quick_access {
                        q.on = !all_on && quick_info(&q.id).2;
                    }
                    self.settings_dirty = true;
                }
                let ok = egui::Button::new(RichText::new("OK").size(17.0).color(Color32::from_rgb(30, 30, 40)))
                    .fill(accent)
                    .min_size(vec2(ui.available_width(), 36.0));
                if ui.add(ok).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
            });
        });
        let open = self.window_done("quick", out);
        if !open || done {
            self.show_quick = false;
            self.quick_drag = None;
            self.win_pos.remove("quick");
        }
    }

    // ------------------------------------------------------------------ toolbar

    fn toolbar(&mut self, ui: &mut egui::Ui, p: Pal) {
        let accent = self.accent();
        ui.add_space(6.0);
        // One row, laid out by hand so the switch, the URL box and the
        // download button share the same height and centre line, with the
        // same padding on both sides of the window.
        let (h, pad, gap) = (48.0, 12.0, 10.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let cy = row.center().y;
        {
            // Run switch, on by default: lavender with the play knob on the right
            // while downloading; grey with the pause knob on the left when paused.
            let rect = Rect::from_min_size(pos2(row.left() + pad, row.top()), vec2(80.0, h));
            let resp = ui.interact(rect, egui::Id::unique("run-switch-hit"), Sense::click());
            let running = !self.paused_all;
            let t = ui.ctx().animate_bool_with_time(egui::Id::unique("run-switch"), running, 0.12);
            let pill = if running { accent } else { Color32::from_rgb(78, 81, 94) };
            ui.painter().rect_filled(rect, h / 2.0, pill);
            let r = h / 2.0 - 5.0;
            let kx = egui::lerp((rect.left() + 5.0 + r)..=(rect.right() - 5.0 - r), t);
            let knob = Rect::from_center_size(pos2(kx, cy), vec2(r * 2.0, r * 2.0));
            ui.painter().circle_filled(knob.center(), r, Color32::WHITE);
            let ic = Color32::from_rgb(36, 38, 46);
            if running {
                paint::play(ui.painter(), knob.shrink(r * 0.32), ic);
            } else {
                paint::pause(ui.painter(), knob.shrink(r * 0.38), ic);
            }
            if resp.on_hover_text(if running { "Downloading — click to pause all" } else { "Paused — click to resume" }).clicked() {
                self.set_paused_all(running);
            }

            // Big download button, at the right.
            let btn = Rect::from_min_size(pos2(row.right() - pad - 146.0, row.top()), vec2(146.0, h));
            let bresp = ui.interact(btn, egui::Id::unique("download-button"), Sense::click());

            // URL box between them.
            let field = Rect::from_min_max(pos2(rect.right() + gap, row.top()), pos2(btn.left() - gap, row.bottom()));
            let stroke = if self.input_flash > 0.0 { Color32::from_rgb(255, 200, 80) } else { p.field_stroke };
            ui.painter().rect(field, 8.0, p.field, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
            let icon = Rect::from_center_size(pos2(field.left() + 24.0, cy), vec2(26.0, 26.0));
            paint::link(ui.painter(), icon, p.weak);
            let sep = Rect::from_center_size(pos2(field.left() + 48.0, cy), vec2(1.0, h - 16.0));
            ui.painter().rect_filled(sep, 0.0, p.field_stroke);
            let text_rect = Rect::from_min_max(pos2(sep.right() + 10.0, row.top()), pos2(field.right() - 10.0, row.bottom()));
            let edit = egui::TextEdit::singleline(&mut self.input)
                .id(egui::Id::unique("url-box"))
                .hint_text(RichText::new("Please enter a URL").color(p.weak))
                .frame(egui::Frame::NONE)
                .font(FontId::proportional(17.0))
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(text_rect.width());
            let resp = ui.put(text_rect, edit);
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            let fill = if bresp.hovered() { accent.linear_multiply(0.9) } else { accent };
            ui.painter().rect_filled(btn, 8.0, fill);
            paint::download_tray(ui.painter(), Rect::from_center_size(btn.center(), vec2(32.0, 32.0)), Color32::WHITE);
            if bresp.on_hover_text("Download").clicked() || enter {
                let text = std::mem::take(&mut self.input);
                self.add_links(&text);
                self.input_flash = 0.0;
            }
        }
        if self.input_flash > 0.0 {
            self.input_flash = (self.input_flash - 0.01).max(0.0);
            ui.ctx().request_repaint();
        }
        ui.add_space(6.0);
    }

    // ------------------------------------------------------------------ rows

    fn visible_tasks(&self) -> Vec<TaskRef> {
        let q = self.search.trim().to_lowercase();
        let mut v: Vec<TaskRef> = self
            .tasks
            .iter()
            .filter(|t| {
                let s = t.status();
                let keep = match self.filter {
                    Filter::All => true,
                    Filter::Active => s.is_active() || s == Status::Queued || s == Status::Paused,
                    Filter::Done => s == Status::Done,
                    Filter::Failed => s == Status::Failed,
                };
                if !keep {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let r = t.state.lock().unwrap();
                r.rec.title.to_lowercase().contains(&q) || r.rec.url.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        match self.sort {
            SortBy::Added => {}
            SortBy::Title => v.sort_by_key(|t| t.snapshot().title.to_lowercase()),
            SortBy::Status => v.sort_by_key(|t| t.status() as u8),
            SortBy::Size => v.sort_by_key(|t| std::cmp::Reverse(t.bytes_live.load(Ordering::Relaxed))),
        }
        v
    }

    fn task_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: Pal) {
        let visible = self.visible_tasks();
        let accent = self.accent();
        if visible.is_empty() {
            if self.tasks.is_empty() {
                ui.add_space(ui.available_height() * 0.35);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Paste a gallery link above and press the download button").color(p.weak));
                    ui.label(RichText::new("hitomi.la · e-hentai.org · exhentai.org · direct file links").small().color(p.weak));
                });
            }
            return;
        }
        let scale = self.settings.list_scale;
        let thumb_h = (80.0 * scale).round();
        let thumb_w = (120.0 * scale).round();
        let row_h = thumb_h + 8.0;
        let rows = self.display_rows(&visible);
        let order: Vec<u64> = rows.iter().filter_map(|r| if let ListRow::Task(t, _) = r { Some(t.uid) } else { None }).collect();
        let multi = !self.selection.is_empty();
        let mut actions: Vec<(Vec<u64>, Bulk)> = Vec::new();
        let mut clicks: Vec<(u64, egui::Modifiers)> = Vec::new();
        let mut toggles: Vec<u64> = Vec::new();
        let mut row_menu: Option<(u64, egui::Pos2)> = None;
        let mut group_toggles: Vec<u64> = Vec::new();
        let mut group_menu: Option<(u64, egui::Pos2)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in &rows {
                let (t, indent) = match row {
                    ListRow::Task(t, indent) => (t, *indent),
                    ListRow::Header { id, name, count, collapsed } => {
                        // A group's header: arrow, folder, name, number of tasks.
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let pa = ui.painter();
                        let hovered = ui.rect_contains_pointer(rect);
                        pa.rect_filled(rect, 0.0, if hovered { p.selected.gamma_multiply(0.6) } else { p.bar });
                        pa.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.line));
                        let mut x = rect.left() + 18.0;
                        pa.text(pos2(x, rect.center().y), egui::Align2::CENTER_CENTER, if *collapsed { ic::CHEVRON } else { ic::EXPAND }, icon_font(22.0), p.text);
                        x += 18.0;
                        pa.text(pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, ic::FOLDER, icon_font(20.0), accent);
                        x += 28.0;
                        let w = paint::text_trunc(pa, pos2(x, rect.center().y), name, bold(16.0), p.text, rect.width() - 160.0);
                        pa.text(pos2(x + w + 10.0, rect.center().y), egui::Align2::LEFT_CENTER, format!("({count})"), FontId::proportional(15.0), p.weak);
                        let resp = resp.on_hover_text("Click to fold or unfold, right-click for more");
                        if resp.clicked() {
                            group_toggles.push(*id);
                        }
                        if resp.secondary_clicked() {
                            let at = ui.input(|i| i.pointer.interact_pos()).unwrap_or(rect.center());
                            group_menu = Some((*id, at));
                        }
                        continue;
                    }
                };
                let rec = t.snapshot();
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                if self.scroll_to == Some(t.uid) {
                    resp.scroll_to_me(Some(egui::Align::Center));
                    self.scroll_to = None;
                }
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let selected = self.selection.contains(&t.uid);
                let hovered = ui.rect_contains_pointer(rect);
                let pa = ui.painter().clone();
                let label = label_color(rec.color);
                if let Some(c) = label {
                    pa.rect_filled(rect, 0.0, c.gamma_multiply(0.10));
                }
                if selected {
                    pa.rect_filled(rect, 0.0, p.selected);
                } else if hovered {
                    pa.rect_filled(rect, 0.0, p.selected.gamma_multiply(0.45));
                }
                pa.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.line));
                // Colour label: a stripe down the left edge.
                if let Some(c) = label {
                    pa.rect_filled(Rect::from_min_size(rect.left_top(), vec2(5.0, rect.height())), 0.0, c);
                }

                // Checkbox: on the cover's corner, shown on hover, when ticked, or
                // whenever something is selected (so picking more rows is easy).
                // Tasks in a group are indented under its header.
                let left = rect.left() + if indent { 24.0 } else { 0.0 } + if label.is_some() { 5.0 } else { 0.0 };
                let mut x = left + 2.0;
                let cb_origin = if self.settings.show_thumbnails {
                    pos2(x + 6.0, rect.top() + 10.0)
                } else {
                    x += 30.0;
                    pos2(left + 6.0, rect.center().y - 11.0)
                };
                let cb = Rect::from_min_size(cb_origin, vec2(22.0, 22.0));

                // Cover: blurred-looking backdrop (dimmed cover fill) plus the whole picture on top.
                if self.settings.show_thumbnails {
                    let tr = Rect::from_min_size(pos2(x, rect.top() + 4.0), vec2(thumb_w, thumb_h));
                    pa.rect_filled(tr, 4.0, p.field);
                    if let Some(tex) = self.thumb_for(ctx, t) {
                        let sz = tex.resolution_vec2();
                        let cover = (thumb_w / sz.x).max(thumb_h / sz.y);
                        let (uw, vh) = (thumb_w / (sz.x * cover), thumb_h / (sz.y * cover));
                        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(uw, vh));
                        pa.add(egui::Shape::image(tex.id(), tr, uv, Color32::from_gray(95)));
                        let fit = (thumb_w / sz.x).min(thumb_h / sz.y);
                        let r = Rect::from_center_size(tr.center(), sz * fit);
                        pa.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    } else {
                        paint::download_tray(&pa, Rect::from_center_size(tr.center(), vec2(26.0, 26.0)), p.weak);
                    }
                    x = tr.right() + 8.0;
                }
                let right = rect.right() - 8.0;
                let y1 = rect.top() + 4.0 + thumb_h * 0.28;

                // Row buttons (top right): pause / resume / download again, and remove.
                let running = t.running.load(Ordering::SeqCst);
                let (state_icon, state_tip, state_act) = match rec.status {
                    Status::Paused => (ic::PLAY, "Resume", Bulk::Resume),
                    Status::Failed => (ic::RETRY, "Retry", Bulk::Resume),
                    Status::Done => (ic::REFRESH, "Download again (fill in missing pages)", Bulk::Redo),
                    _ => (ic::PAUSE, "Pause", Bulk::Pause),
                };
                let del_r = Rect::from_center_size(pos2(right - 14.0, y1), vec2(30.0, 30.0));
                let state_r = Rect::from_center_size(pos2(right - 50.0, y1), vec2(30.0, 30.0));
                let state_ok = !(running && matches!(rec.status, Status::Paused | Status::Failed | Status::Done));
                if row_button(ui, state_r, egui::Id::unique(("row-state", t.uid)), state_icon, state_tip, state_ok, p) {
                    actions.push((vec![t.uid], state_act));
                }
                let del_tip = if rec.locked { "Locked (unlock with Ctrl+Q)" } else { "Remove…" };
                if row_button(ui, del_r, egui::Id::unique(("row-del", t.uid)), ic::DELETE, del_tip, !rec.locked, p) {
                    actions.push((vec![t.uid], Bulk::AskDelete));
                }

                // Line 1: pin and lock marks, then the title (blue, semi-bold).
                let mut tx = x;
                for (on, icon) in [(rec.pinned, ic::PIN), (rec.locked, ic::LOCK)] {
                    if on {
                        pa.text(pos2(tx, y1), egui::Align2::LEFT_CENTER, icon, icon_font(18.0), p.weak);
                        tx += 22.0;
                    }
                }
                paint::text_trunc(&pa, pos2(tx, y1), &rec.title, bold(16.5), p.title, state_r.left() - 10.0 - tx);

                // Line 2: badge, comment, thin bar, "done / total" … speed, size.
                let y2 = rect.top() + 4.0 + thumb_h * 0.78;
                let badge = Rect::from_center_size(pos2(x + 13.0, y2), vec2(26.0, 26.0));
                paint::site_badge(&pa, badge, rec.site);
                let mut after_badge = badge.right() + 12.0;
                if !rec.comment.is_empty() {
                    pa.text(pos2(after_badge, y2), egui::Align2::LEFT_CENTER, ic::COMMENT, icon_font(17.0), p.weak);
                    let first_line = rec.comment.lines().next().unwrap_or("");
                    let w = paint::text_trunc(&pa, pos2(after_badge + 20.0, y2), first_line, FontId::proportional(15.0), p.weak, 180.0 * scale.max(0.8));
                    after_badge += 20.0 + w + 12.0;
                }
                let bar_w = 150.0 * scale.max(0.8);
                let bar = Rect::from_min_size(pos2(after_badge, y2 - 2.5), vec2(bar_w, 5.0));
                let frac = if rec.status == Status::Done { 1.0 } else if rec.total > 0 { rec.done as f32 / rec.total as f32 } else { 0.0 };
                let fill = match rec.status {
                    Status::Failed => paint::RED,
                    Status::Paused => Color32::from_rgb(140, 140, 150),
                    _ => accent,
                };
                paint::thin_bar(&pa, bar, frac, fill, p.track);
                let count = if rec.total > 0 { format!("{} / {}", rec.done, rec.total) } else { "- / -".into() };
                let cw = paint::text_trunc(&pa, pos2(bar.right() + 8.0, y2), &count, FontId::proportional(16.0), p.text, 120.0);

                // Right side, laid out from the right edge.
                let size_txt = human_bytes(rec.bytes);
                let size_g = pa.layout_no_wrap(size_txt.clone(), FontId::proportional(16.0), p.text);
                let size_x = right - size_g.size().x;
                pa.galley(pos2(size_x, y2 - size_g.size().y / 2.0), size_g, p.text);
                let ar = Rect::from_center_size(pos2(size_x - 16.0, y2), vec2(22.0, 22.0));
                paint::archive(&pa, ar, Color32::from_rgb(120, 123, 133), p.bg);
                let (status_txt, status_col) = match rec.status {
                    Status::Downloading => {
                        let sp = self.task_speed.get(&t.uid).map(|s| s.1).unwrap_or(0.0);
                        (format!("{}/s", human_bytes(sp as u64)), p.weak)
                    }
                    Status::Failed => (format!("Failed: {}", rec.error), paint::RED),
                    Status::Done => (String::new(), p.weak),
                    s => (s.label().to_string(), p.weak),
                };
                if !status_txt.is_empty() {
                    let room = (ar.left() - 12.0) - (bar.right() + 8.0 + cw + 16.0);
                    let g = {
                        use egui::text::{LayoutJob, TextFormat, TextWrapping};
                        let mut job = LayoutJob::single_section(
                            status_txt.clone(),
                            TextFormat { font_id: FontId::proportional(15.5), color: status_col, ..Default::default() },
                        );
                        job.wrap = TextWrapping { max_width: room.max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                        pa.layout_job(job)
                    };
                    let gx = ar.left() - 12.0 - g.size().x;
                    pa.galley(pos2(gx, y2 - g.size().y / 2.0), g, status_col);
                }

                // Checkbox (drawn last so it sits on top of the cover).
                if hovered || selected || multi {
                    let r = ui.interact(cb, egui::Id::unique(("row-check", t.uid)), Sense::click());
                    let fill = if selected { accent } else { Color32::from_black_alpha(150) };
                    pa.rect_filled(cb, 5.0, fill);
                    pa.rect_stroke(cb, 5.0, Stroke::new(1.5, if selected { accent } else { Color32::WHITE }), egui::StrokeKind::Inside);
                    if selected {
                        let c = Color32::from_rgb(30, 30, 40);
                        let pts = [pos2(cb.left() + 5.0, cb.center().y), pos2(cb.left() + 9.5, cb.bottom() - 6.0), pos2(cb.right() - 5.0, cb.top() + 6.0)];
                        pa.line_segment([pts[0], pts[1]], Stroke::new(2.5, c));
                        pa.line_segment([pts[1], pts[2]], Stroke::new(2.5, c));
                    }
                    if r.on_hover_text("Select (Shift+click picks a range, Ctrl+click adds one)").clicked() {
                        toggles.push(t.uid);
                    }
                }

                let resp = resp.on_hover_text(format!("{}\n{}", rec.title, rec.url));
                if resp.clicked() {
                    clicks.push((t.uid, ui.input(|i| i.modifiers)));
                }
                if resp.double_clicked() && !rec.folder.is_empty() {
                    actions.push((vec![t.uid], Bulk::Open));
                }
                if resp.secondary_clicked() {
                    let at = ui.input(|i| i.pointer.interact_pos()).unwrap_or(resp.rect.center());
                    row_menu = Some((t.uid, at));
                }
            }
        });
        if let Some((uid, at)) = row_menu {
            // Right-clicking a selected row acts on the whole selection;
            // right-clicking any other row selects just that one.
            if !self.selection.contains(&uid) {
                self.select_only(uid);
            }
            self.open_menu_at(Menu::Row, at);
        }
        if let Some((id, at)) = group_menu {
            self.open_menu_at(Menu::GroupHeader(id), at);
        }
        for id in group_toggles {
            self.toggle_group(id);
        }
        for uid in toggles {
            self.toggle_row(uid);
        }
        for (uid, mods) in clicks {
            self.click_row(uid, mods, &order);
        }
        for (ids, what) in actions {
            self.bulk(&ids, what);
        }
    }

    /// The actions for one or more rows: the right-click menu, and the
    /// "Selected tasks" part of the Tasks menu.
    fn selection_menu(&mut self, ui: &mut egui::Ui, ids: &[u64], actions: &mut Vec<(Vec<u64>, Bulk)>) {
        ui.set_min_width(300.0);
        let recs: Vec<(TaskRecord, bool)> = ids
            .iter()
            .filter_map(|&u| self.find(u))
            .map(|t| (t.snapshot(), t.running.load(Ordering::SeqCst)))
            .collect();
        let n = recs.len();
        let any = |f: &dyn Fn(&TaskRecord, bool) -> bool| recs.iter().any(|(r, running)| f(r, *running));
        let many = |s: &str| if n > 1 { format!("{s} ({n})") } else { s.to_string() };
        let all = |f: &dyn Fn(&TaskRecord) -> bool| n > 0 && recs.iter().all(|(r, _)| f(r));
        let mut act = |ui: &mut egui::Ui, what: Bulk| {
            actions.push((ids.to_vec(), what));
            ui.close();
        };

        // Top row: preview, open folder, remove or delete, remove from list,
        // and the site's badge.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let has_files = any(&|r, _| !r.folder.is_empty());
            let unlocked = any(&|r, _| !r.locked);
            for (icon, tip, what, ok) in [
                (ic::VISIBILITY, "Preview", Bulk::Preview, n == 1 && has_files),
                (ic::FOLDER_OPEN, "Open folder", Bulk::Open, has_files),
                (ic::DELETE, "Remove or delete files…", Bulk::AskDelete, unlocked),
                (ic::REMOVE, "Remove from list", Bulk::Remove, unlocked),
            ] {
                let b = egui::Button::new(RichText::new(icon).font(icon_font(22.0))).frame_when_inactive(false).min_size(vec2(40.0, 34.0));
                let r = ui.add_enabled(ok, b);
                let r = if IN_MENU_WINDOW.load(Ordering::Relaxed) { r } else { r.on_hover_text(tip) };
                if r.clicked() {
                    act(ui, what);
                }
            }
            let sites: BTreeSet<String> = recs.iter().map(|(r, _)| format!("{:?}", r.site)).collect();
            if sites.len() == 1 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    paint::site_badge(ui.painter(), r, recs[0].0.site);
                });
            }
        });
        if n > 1 {
            ui.label(RichText::new(format!("{n} tasks selected")).small().weak());
        }
        ui.separator();
        if menu_item(ui, ic::VISIBILITY, "Preview", Some("V"), n == 1 && any(&|r, _| !r.folder.is_empty())) {
            act(ui, Bulk::Preview);
        }
        if menu_item(ui, ic::BROWSER, "Show in browser", Some("Shift+Enter"), any(&|r, _| r.url.starts_with("http"))) {
            act(ui, Bulk::Browser);
        }
        ui.separator();
        if menu_item(ui, ic::LINK, if n > 1 { "Copy links" } else { "Copy link" }, Some("Ctrl+C"), n > 0) {
            act(ui, Bulk::CopyLinks);
        }
        let has_artist = any(&|r, _| r.meta.as_ref().map(|m| m.tags.get("artist").map(|v| !v.is_empty()).unwrap_or(false)).unwrap_or(false));
        if menu_item(ui, ic::ARTIST, "Copy artist names", None, has_artist) {
            act(ui, Bulk::CopyArtists);
        }
        ui.separator();
        if menu_item(ui, ic::PLAY, &many("Resume / Retry"), None, any(&|r, run| matches!(r.status, Status::Paused | Status::Failed) && !run)) {
            act(ui, Bulk::Resume);
        }
        if menu_item(ui, ic::PAUSE, &many("Pause"), None, any(&|r, _| r.status.is_active() || r.status == Status::Queued)) {
            act(ui, Bulk::Pause);
        }
        if menu_item(ui, ic::RESTART, &many("Restart"), None, any(&|r, run| r.status == Status::Done && !run)) {
            act(ui, Bulk::Redo);
        }
        ui.separator();
        let (incomplete, complete) = {
            let mut a = (0, 0);
            for t in &self.tasks {
                match t.status() {
                    Status::Paused | Status::Failed => a.0 += 1,
                    Status::Done if !t.snapshot().locked => a.1 += 1,
                    _ => {}
                }
            }
            a
        };
        if menu_item(ui, ic::REFRESH, "Restart all incomplete tasks", None, incomplete > 0) {
            act(ui, Bulk::RestartIncomplete);
        }
        if menu_item(ui, ic::CLEAR_DONE, "Remove all complete tasks", None, complete > 0) {
            act(ui, Bulk::RemoveComplete);
        }
        ui.separator();
        if menu_item(ui, ic::DONE_ALL, &many("Mark as completed"), None, any(&|r, run| r.status != Status::Done && !run)) {
            act(ui, Bulk::MarkDone);
        }
        ui.separator();
        let locked = all(&|r| r.locked);
        if menu_item(ui, if locked { ic::UNLOCK } else { ic::LOCK }, if locked { "Unlock" } else { "Lock" }, Some("Ctrl+Q"), n > 0) {
            act(ui, Bulk::Lock);
        }
        let pinned = all(&|r| r.pinned);
        if menu_item(ui, ic::PIN, if pinned { "Unpin" } else { "Pin" }, Some("Ctrl+P"), n > 0) {
            act(ui, Bulk::Pin);
        }
        // Colour labels: one click sets the colour of every selected row.
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            let current: BTreeSet<Option<u8>> = recs.iter().map(|(r, _)| r.color).collect();
            for (i, c) in LABEL_COLORS.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(26.0, 30.0), Sense::click());
                let on = current.len() == 1 && current.contains(&Some(i as u8));
                let rad = if resp.hovered() { 10.5 } else { 9.0 };
                ui.painter().circle_filled(r.center(), rad, *c);
                if on {
                    ui.painter().circle_stroke(r.center(), 12.0, Stroke::new(2.0, ui.visuals().text_color()));
                }
                if resp.clicked() {
                    act(ui, Bulk::Color(Some(i as u8)));
                }
            }
            let b = egui::Button::new(RichText::new(ic::NO_COLOR).font(icon_font(20.0))).frame_when_inactive(false).min_size(vec2(30.0, 30.0));
            if ui.add_enabled(any(&|r, _| r.color.is_some()), b).clicked() {
                act(ui, Bulk::Color(None));
            }
        });
        ui.separator();
        if menu_item(ui, ic::EDIT, "Edit task...", Some("F2"), n == 1) {
            act(ui, Bulk::EditTask);
        }
        if menu_item(ui, ic::COMMENT, "Edit comment...", None, n > 0) {
            act(ui, Bulk::EditComment);
        }
        // "Move to group ›" opens its submenu to the right.
        {
            let groups_open = self.open_menu.as_ref().map(|o| o.subs.iter().any(|s| s.0 == Menu::Groups)).unwrap_or(false);
            let job = icon_label(ui, ic::LRR, "Move to group");
            let b = egui::Button::new(egui::WidgetText::from(job))
                .frame_when_inactive(false)
                .selected(groups_open)
                .min_size(vec2(ui.available_width(), 34.0))
                .shortcut_text(RichText::new(ic::CHEVRON).font(icon_font(20.0)));
            let r = ui.add_enabled(n > 0, b);
            if r.hovered() || r.clicked() {
                self.sub_anchor = Some((Menu::Groups, r.rect.top() - ui.min_rect().top()));
            }
        }
        if menu_item(ui, ic::INFO, "Info...", None, n == 1) {
            act(ui, Bulk::Info);
        }
        ui.separator();
        // LANraragi: only finished galleries packed into .zip/.cbz.
        let exportable = recs
            .iter()
            .filter(|(r, run)| r.status == Status::Done && !run && hitomi_downloader::lanraragi::is_archive(std::path::Path::new(&r.folder)))
            .count();
        let why = if !self.settings.zip_after {
            "Turn on “Compress finished galleries” in Preferences → Compression first"
        } else {
            "Only finished galleries packed into a .zip/.cbz can be exported (download again with compression on)"
        };
        let lrr_label = if n > 1 { format!("Export for LANraragi ({exportable} of {n})") } else { "Export for LANraragi".to_string() };
        let can_export = self.settings.zip_after && exportable > 0;
        if menu_item_tip(ui, ic::ZIP, &lrr_label, None, can_export, why).clicked() {
            act(ui, Bulk::ExportLrr);
        }
        // The explanation sits under the item (tooltips would be squeezed
        // inside the menu's own small window).
        let note = if can_export { "GUID name + tags .json, moved to Lanraragi/<GUID>/" } else { why };
        ui.horizontal(|ui| {
            ui.add_space(42.0);
            ui.add(egui::Label::new(RichText::new(note).small().weak()).wrap());
        });
        // Removing is in the icon row at the top (and the Delete key).
    }

    /// "Move to group" submenu: the groups, "No group", "New group…".
    fn groups_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(230.0);
        let ids = self.selected_ids();
        let current: BTreeSet<Option<u64>> = ids.iter().filter_map(|&u| self.find(u)).map(|t| t.snapshot().group).collect();
        let mut pick: Option<Bulk> = None;
        if self.settings.groups.is_empty() {
            ui.add_enabled(false, egui::Button::new(RichText::new("Empty (´•ω•`)").size(16.0)).frame_when_inactive(false).min_size(vec2(ui.available_width(), 34.0)));
        }
        for g in &self.settings.groups {
            let here = current.len() == 1 && current.contains(&Some(g.id));
            if menu_item(ui, if here { ic::CHECK } else { ic::FOLDER }, &g.name, None, !ids.is_empty()) {
                pick = Some(Bulk::Group(Some(g.id)));
            }
        }
        ui.separator();
        if menu_item(ui, ic::NO_GROUP, "No group", None, current.iter().any(|g| g.is_some())) {
            pick = Some(Bulk::Group(None));
        }
        if menu_item(ui, ic::NEW_GROUP, "New group...", None, !ids.is_empty()) {
            pick = Some(Bulk::NewGroup);
        }
        if let Some(what) = pick {
            ui.close();
            self.bulk(&ids, what);
        }
    }

    /// Right-click menu of a group's header row.
    fn group_header_menu(&mut self, ui: &mut egui::Ui, id: u64) {
        ui.set_min_width(240.0);
        let Some(g) = self.settings.groups.iter().find(|g| g.id == id).cloned() else {
            ui.close();
            return;
        };
        let members: Vec<u64> = self.tasks.iter().filter(|t| t.snapshot().group == Some(id)).map(|t| t.uid).collect();
        if menu_item(ui, ic::RENAME, "Rename...", None, true) {
            self.group_dialog = Some(GroupDialog { rename: Some(id), name: g.name.clone(), move_ids: Vec::new(), first: true });
            self.raise("group");
            ui.close();
        }
        if menu_item(ui, if g.collapsed { ic::EXPAND } else { ic::COLLAPSE }, if g.collapsed { "Expand" } else { "Collapse" }, None, true) {
            self.toggle_group(id);
            ui.close();
        }
        if menu_item(ui, ic::SELECT_ALL, &format!("Select its tasks ({})", members.len()), None, !members.is_empty()) {
            self.selection = members.iter().copied().collect();
            ui.close();
        }
        let sel = self.selected_ids();
        if menu_item(ui, ic::LRR, &format!("Move selected tasks here ({})", sel.len()), None, sel.iter().any(|u| !members.contains(u))) {
            self.bulk(&sel, Bulk::Group(Some(id)));
            ui.close();
        }
        ui.separator();
        if menu_item(ui, ic::DELETE, "Delete group (tasks stay)", None, true) {
            for &u in &members {
                if let Some(t) = self.find(u) {
                    t.update(|r| r.group = None);
                }
            }
            self.settings.groups.retain(|x| x.id != id);
            self.settings_dirty = true;
            self.dirty = true;
            self.notify(format!("Deleted group “{}”", g.name));
            ui.close();
        }
    }

    fn toggle_group(&mut self, id: u64) {
        if let Some(g) = self.settings.groups.iter_mut().find(|g| g.id == id) {
            g.collapsed = !g.collapsed;
            self.settings_dirty = true;
        }
    }

    /// The group, comment, edit-task and task-info windows.
    fn task_dialogs(&mut self, ctx: &egui::Context, p: Pal) {
        let accent = self.accent();
        let ok_button = |ui: &mut egui::Ui, label: &str| {
            ui.add(egui::Button::new(RichText::new(label).color(Color32::from_rgb(30, 30, 40))).fill(accent).min_size(vec2(90.0, 32.0))).clicked()
        };

        // New group / rename group.
        if let Some(mut d) = self.group_dialog.take() {
            let size = vec2(380.0, 150.0);
            let pos = self.win_at(ctx, "group", size);
            let raise = self.raise_req == Some("group");
            let title = if d.rename.is_some() { "Rename group" } else { "Create a new group" };
            let mut result: Option<bool> = None;
            let out = os_window(ctx, "group", title, size, false, pos, raise, p.bar, 16, 0.0, |ui| {
                ui.label("Name:");
                let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
                if d.first {
                    r.request_focus();
                    d.first = false;
                }
                if !d.move_ids.is_empty() {
                    ui.label(RichText::new(format!("The {} selected task(s) move into it. Groups only change how the list looks.", d.move_ids.len())).small().color(p.weak));
                } else {
                    ui.label(RichText::new("Groups only change how the list looks, not the downloaded files.").small().color(p.weak));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ok_button(ui, "OK") || enter {
                        result = Some(true);
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        result = Some(false);
                    }
                });
            });
            if !self.window_done("group", out) {
                result = Some(false);
            }
            match result {
                Some(true) => {
                    let name = d.name.trim().to_string();
                    let name = if name.is_empty() { format!("Group {}", self.settings.groups.len() + 1) } else { name };
                    if let Some(id) = d.rename {
                        if let Some(g) = self.settings.groups.iter_mut().find(|g| g.id == id) {
                            g.name = name;
                        }
                    } else {
                        let id = self.settings.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
                        self.settings.groups.push(config::Group { id, name, collapsed: false });
                        let ids = d.move_ids.clone();
                        self.bulk(&ids, Bulk::Group(Some(id)));
                    }
                    self.settings_dirty = true;
                    self.win_pos.remove("group");
                }
                Some(false) => {
                    self.win_pos.remove("group");
                }
                None => self.group_dialog = Some(d),
            }
        }

        // Edit comment.
        if let Some((ids, mut text, mut first)) = self.comment_dialog.take() {
            let size = vec2(420.0, 250.0);
            let pos = self.win_at(ctx, "comment", size);
            let raise = self.raise_req == Some("comment");
            let mut result: Option<bool> = None;
            let out = os_window(ctx, "comment", "Edit comment", size, false, pos, raise, p.bar, 16, 0.0, |ui| {
                ui.label("Comment:");
                let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(5).desired_width(f32::INFINITY));
                if first {
                    r.request_focus();
                    first = false;
                }
                if ids.len() > 1 {
                    ui.label(RichText::new(format!("Applies to {} tasks", ids.len())).small().color(p.weak));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ok_button(ui, "OK") {
                        result = Some(true);
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        result = Some(false);
                    }
                });
            });
            if !self.window_done("comment", out) {
                result = Some(false);
            }
            match result {
                Some(ok) => {
                    if ok {
                        let c = text.trim().to_string();
                        for &u in &ids {
                            if let Some(t) = self.find(u) {
                                t.update(|r| r.comment = c.clone());
                            }
                        }
                        self.dirty = true;
                    }
                    self.win_pos.remove("comment");
                }
                None => self.comment_dialog = Some((ids, text, first)),
            }
        }

        // Edit task.
        if let Some(mut d) = self.edit_task.take() {
            let Some(t) = self.find(d.uid) else { return };
            let rec = t.snapshot();
            let tex = self.thumb_for(ctx, &t);
            let size = vec2(860.0, 560.0);
            let pos = self.win_at(ctx, "edit-task", size);
            let raise = self.raise_req == Some("edit-task");
            let running = t.running.load(Ordering::SeqCst);
            let mut result: Option<bool> = None;
            let mut open_dir = false;
            let out = os_window(ctx, "edit-task", "Edit task", size, true, pos, raise, p.bar, 14, 0.0, |ui| {
                let bottom = 48.0;
                let h = (ui.available_height() - bottom).max(200.0);
                ui.horizontal_top(|ui| {
                    // Left: cover (with a lock when locked) and the fields.
                    ui.allocate_ui(vec2(ui.available_width() * 0.6, h), |ui| {
                        ui.vertical(|ui| {
                            let (cr, _) = ui.allocate_exact_size(vec2(150.0, 150.0), Sense::hover());
                            ui.painter().rect_filled(cr, 4.0, p.field);
                            if let Some(tex) = &tex {
                                let sz = tex.resolution_vec2();
                                let fit = (cr.width() / sz.x).min(cr.height() / sz.y);
                                ui.painter().image(tex.id(), Rect::from_center_size(cr.center(), sz * fit), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            if rec.locked {
                                let lr = Rect::from_min_size(cr.left_top() + vec2(4.0, 4.0), vec2(28.0, 28.0));
                                ui.painter().rect_filled(lr, 4.0, Color32::from_black_alpha(160));
                                ui.painter().text(lr.center(), egui::Align2::CENTER_CENTER, ic::LOCK, icon_font(20.0), Color32::WHITE);
                            }
                            ui.add_space(8.0);
                            let artists = rec.meta.as_ref().and_then(|m| m.tags.get("artist")).map(|v| v.join(", ")).unwrap_or_default();
                            let kind = rec.meta.as_ref().map(|m| m.category.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "gallery".into());
                            egui::Grid::new("edit-task-grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                                let w = ui.available_width().max(200.0);
                                ui.label("Title");
                                ui.add(egui::TextEdit::singleline(&mut d.title).desired_width(w));
                                ui.end_row();
                                let ro = |ui: &mut egui::Ui, k: &str, v: &str| {
                                    ui.label(k);
                                    let mut s = v.to_string();
                                    ui.add_enabled(false, egui::TextEdit::singleline(&mut s).desired_width(w));
                                    ui.end_row();
                                };
                                ro(ui, "Input", &rec.url);
                                ro(ui, "URL", &rec.url);
                                ro(ui, "Site", &rec.site.map(|s| format!("{s:?}")).unwrap_or_default());
                                ro(ui, "Artist", &artists);
                                ui.label("Folder");
                                ui.horizontal(|ui| {
                                    let mut s = rec.folder.clone();
                                    ui.add_enabled(false, egui::TextEdit::singleline(&mut s).desired_width(w - 40.0));
                                    if ui.add_enabled(!rec.folder.is_empty(), egui::Button::new(RichText::new(ic::FOLDER_OPEN).font(icon_font(18.0)))).clicked() {
                                        open_dir = true;
                                    }
                                });
                                ui.end_row();
                                ro(ui, "ZipFile", if lanraragi_is_archive(&rec.folder) { "yes" } else { "no" });
                                ro(ui, "Type", &kind);
                                ui.label("Status");
                                ui.add_enabled_ui(!running, |ui| {
                                    egui::ComboBox::from_id_salt("edit-task-status").selected_text(d.status.label()).show_ui(ui, |ui| {
                                        for s in [Status::Queued, Status::Paused, Status::Done, Status::Failed] {
                                            ui.selectable_value(&mut d.status, s, s.label());
                                        }
                                    });
                                });
                                ui.end_row();
                                ro(ui, "Date", &if rec.added > 0 { format!("{} UTC", hitomi_downloader::util::date_utc(rec.added)) } else { String::new() });
                            });
                        });
                    });
                    // Right: the downloaded files, numbered.
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("Files ({})", d.files.len())).color(p.weak));
                        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line)).corner_radius(4.0).inner_margin(6).show(ui, |ui| {
                            ui.set_min_size(vec2(ui.available_width(), h - 40.0));
                            let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            egui::ScrollArea::vertical().max_height(h - 40.0).auto_shrink([false, false]).show_rows(ui, row_h, d.files.len(), |ui, range| {
                                for i in range {
                                    ui.label(RichText::new(format!("{:>4}  {}", i + 1, d.files[i])).monospace());
                                }
                            });
                        });
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ok_button(ui, "OK") {
                        result = Some(true);
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        result = Some(false);
                    }
                });
            });
            if open_dir {
                if let Some(f) = preview_path(&rec.folder).map(|_| PathBuf::from(&rec.folder)) {
                    open_folder(if f.is_file() { f.parent().unwrap_or(&f) } else { &f });
                }
            }
            if !self.window_done("edit-task", out) {
                result = Some(false);
            }
            match result {
                Some(ok) => {
                    if ok {
                        let title = d.title.trim().to_string();
                        let status = d.status;
                        let changed_status = status != rec.status && !running;
                        t.update(|r| {
                            if !title.is_empty() {
                                r.title = title;
                            }
                            if changed_status {
                                r.status = status;
                                r.error.clear();
                            }
                        });
                        self.dirty = true;
                    }
                    self.win_pos.remove("edit-task");
                }
                None => self.edit_task = Some(d),
            }
        }

        // Task info.
        if let Some(mut info) = self.task_info.take() {
            let Some(t) = self.find(info.uid) else { return };
            if info.auto && info.at.elapsed() > Duration::from_secs(1) {
                info.text = task_info_text(&t);
                info.at = Instant::now();
            }
            if info.auto {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
            let size = vec2(640.0, 520.0);
            let pos = self.win_at(ctx, "task-info", size);
            let raise = self.raise_req == Some("task-info");
            let out = os_window(ctx, "task-info", "Task info", size, true, pos, raise, p.bar, 12, 0.0, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut info.auto, "Auto Refresh & Scroll");
                    if ui.button("Refresh").clicked() {
                        info.text = task_info_text(&t);
                        info.at = Instant::now();
                    }
                });
                ui.add_space(4.0);
                egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line)).corner_radius(4.0).inner_margin(8).show(ui, |ui| {
                    egui::ScrollArea::both().auto_shrink([false, false]).stick_to_bottom(info.auto).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&info.text).monospace()).wrap_mode(egui::TextWrapMode::Extend));
                    });
                });
            });
            if self.window_done("task-info", out) {
                self.task_info = Some(info);
            } else {
                self.win_pos.remove("task-info");
            }
        }
    }

    // ------------------------------------------------------------------ status lines

    fn status_lines(&mut self, ui: &mut egui::Ui, p: Pal) {
        let accent = self.accent();
        // Line 1: sort, search, overall progress, "finished / total".
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let sresp = paint::icon_button(ui, 22.0, "Sort", |pa, r, c| paint::sort(pa, r, c));
            if sresp.clicked() {
                self.toggle_menu(Menu::Sort, sresp.rect.left_top());
            }
            ui.add_space(4.0);
            if paint::icon_button(ui, 24.0, "Search the list", |pa, r, c| paint::search(pa, r, c)).clicked() {
                self.search_open = !self.search_open;
                if !self.search_open {
                    self.search.clear();
                }
            }
            let total = self.tasks.len();
            let done = self.tasks.iter().filter(|t| t.status() == Status::Done).count();
            let label = format!("{done} / {total}");
            let lw = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), FontId::proportional(16.0), p.text).size().x);
            if self.search_open {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search titles and links")
                        .desired_width(220.0),
                );
                if !r.has_focus() && self.search.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.search_open = false;
                }
            }
            let bar_w = (ui.available_width() - lw - 20.0).max(40.0);
            let (rect, _) = ui.allocate_exact_size(vec2(bar_w, 22.0), Sense::hover());
            let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
            paint::thin_bar(ui.painter(), Rect::from_center_size(rect.center(), vec2(bar_w, 6.0)), frac, accent, p.track);
            ui.label(RichText::new(label).size(16.0));
        });
        ui.add_space(4.0);
        // Line 2: total speed … folder, heart, log.
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
            paint::down_arrow(ui.painter(), r, p.text);
            ui.label(RichText::new(format!("{}/s", human_bytes(self.speed as u64))).size(16.0));
            if self.selection.len() > 1 {
                ui.add_space(10.0);
                ui.label(RichText::new(format!("{} selected", self.selection.len())).color(p.weak));
                if ui.small_button("Clear").on_hover_text("Clear the selection (Esc)").clicked() {
                    self.selection.clear();
                }
            }
            if let Some((msg, at)) = &self.notice {
                if at.elapsed() < Duration::from_secs(5) {
                    ui.add_space(10.0);
                    ui.label(RichText::new(msg.clone()).color(accent));
                } else {
                    self.notice = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.x = 14.0;
                if paint::icon_button(ui, 24.0, "Log", |pa, r, c| paint::list(pa, r, c)).clicked() {
                    self.show_log = true;
                    self.raise("log");
                }
                if paint::icon_button(ui, 24.0, "About", |pa, r, c| {
                    pa.text(r.center(), egui::Align2::CENTER_CENTER, ic::QUESTION, icon_font(r.height()), c);
                })
                .clicked()
                {
                    self.show_about = true;
                    self.raise("about");
                }
                if paint::icon_button(ui, 24.0, "Open download folder", |pa, r, c| paint::folder(pa, r, c)).clicked() {
                    let d = PathBuf::from(&self.settings.download_dir);
                    let _ = std::fs::create_dir_all(&d);
                    open_folder(&d);
                }
            });
        });
        ui.add_space(4.0);
    }

    // ------------------------------------------------------------------ preferences

    fn go_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        self.page_history.truncate(self.page_pos + 1);
        self.page_history.push(page);
        self.page_pos = self.page_history.len() - 1;
        self.page = page;
        self.prefs_search.clear();
    }

    fn preferences(&mut self, ctx: &egui::Context, p: Pal) {
        if !self.prefs_open {
            return;
        }
        let accent = self.accent();
        let before = self.settings.clone();
        let size = vec2(900.0, 640.0);
        let pos = self.win_at(ctx, "prefs", size);
        let raise = self.raise_req == Some("prefs");
        let out = os_window(ctx, "prefs", "Preferences", size, true, pos, raise, p.bar, 0, 0.0, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    // Sidebar.
                    ui.vertical(|ui| {
                        ui.set_width(220.0);
                        ui.add_space(6.0);
                        for (i, page) in Page::ALL.iter().enumerate() {
                            if i == Page::ALL.len() - 1 {
                                let (r, _) = ui.allocate_exact_size(vec2(220.0, 9.0), Sense::hover());
                                ui.painter().line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], Stroke::new(1.0, p.line));
                            }
                            let h = if *page == Page::Sites { 62.0 } else { 58.0 };
                            let (r, resp) = ui.allocate_exact_size(vec2(220.0, h), Sense::click());
                            let sel = self.page == *page && self.prefs_search.is_empty();
                            let inner = r.shrink2(vec2(4.0, 3.0));
                            if sel {
                                ui.painter().rect_filled(inner, 8.0, p.selected);
                                ui.painter().rect_filled(Rect::from_min_size(pos2(inner.left() + 2.0, inner.center().y - 12.0), vec2(4.0, 24.0)), 2.0, accent);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(inner, 8.0, p.selected.gamma_multiply(0.5));
                            }
                            let ic = Rect::from_center_size(pos2(inner.left() + 34.0, inner.center().y), vec2(30.0, 30.0));
                            if *page == Page::Sites {
                                paint::site_badge(ui.painter(), ic.shrink(1.0), Some(Site::Hitomi));
                            } else {
                                ui.painter().text(ic.center(), egui::Align2::CENTER_CENTER, page.icon(), icon_font(27.0), p.text);
                            }
                            ui.painter().text(
                                pos2(inner.left() + 66.0, inner.center().y),
                                egui::Align2::LEFT_CENTER,
                                page.label(),
                                if sel { bold(18.0) } else { FontId::proportional(18.0) },
                                p.text,
                            );
                            if resp.clicked() {
                                self.go_page(*page);
                            }
                        }
                    });
                    // Page.
                    ui.vertical(|ui| {
                        let w = ui.available_width();
                        let head = egui::Frame::new().fill(accent).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                            ui.set_width(w - 28.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 14.0;
                                let wc = Color32::WHITE;
                                let back = self.page_pos > 0;
                                let fwd = self.page_pos + 1 < self.page_history.len();
                                if paint::icon_button(ui, 24.0, "Back", |pa, r, c| paint::chevron(pa, r, if back { wc } else { c.gamma_multiply(0.5) }, true)).clicked() && back {
                                    self.page_pos -= 1;
                                    self.page = self.page_history[self.page_pos];
                                }
                                if paint::icon_button(ui, 24.0, "Forward", |pa, r, c| paint::chevron(pa, r, if fwd { wc } else { c.gamma_multiply(0.5) }, false)).clicked() && fwd {
                                    self.page_pos += 1;
                                    self.page = self.page_history[self.page_pos];
                                }
                                let title = if self.prefs_search.is_empty() { self.page.label().replace('\n', " / ") } else { "Search".into() };
                                ui.label(RichText::new(title).font(bold(19.0)).color(wc));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    egui::Frame::new().fill(accent.gamma_multiply(0.55)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                                            paint::search(ui.painter(), r, Color32::from_white_alpha(200));
                                            ui.add(egui::TextEdit::singleline(&mut self.prefs_search).frame(egui::Frame::NONE).desired_width(250.0).text_color(Color32::WHITE));
                                        });
                                    });
                                });
                            });
                        });
                        let _ = head;
                        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                            egui::Frame::new().inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                                ui.set_width(w - 28.0);
                                let cards: Vec<Card> = if self.prefs_search.trim().is_empty() {
                                    Card::page_cards(self.page).to_vec()
                                } else {
                                    let q = self.prefs_search.to_lowercase();
                                    Page::ALL
                                        .iter()
                                        .flat_map(|pg| Card::page_cards(*pg).iter().copied())
                                        .filter(|c| c.title().1.to_lowercase().contains(&q))
                                        .collect()
                                };
                                if cards.is_empty() {
                                    ui.label(RichText::new("Nothing matches the search").color(p.weak));
                                }
                                for c in cards {
                                    self.card(ui, c, p);
                                    ui.add_space(10.0);
                                }
                            });
                        });
                    });
                });
            });
        let open = self.window_done("prefs", out);
        if before != self.settings {
            self.settings_dirty = true;
        }
        if !open {
            self.prefs_open = false;
            self.win_pos.remove("prefs");
            if self.settings_dirty {
                self.save_settings();
            }
        }
    }

    fn card(&mut self, ui: &mut egui::Ui, c: Card, p: Pal) {
        let accent = self.accent();
        let (icon, title) = c.title();
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.line))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon).font(icon_font(22.0)).color(p.text));
                    ui.label(RichText::new(title).font(bold(18.0)));
                });
                ui.add_space(6.0);
                let s = &mut self.settings;
                match c {
                    Card::Language => {
                        egui::ComboBox::from_id_salt("lang").width(ui.available_width() - 4.0).selected_text(s.language.clone()).show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.language, "English".into(), "English");
                        });
                    }
                    Card::DownloadFolder => {
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("dlsite").width(250.0).selected_text("All sites").show_ui(ui, |ui| {
                                let _ = ui.selectable_label(true, "All sites");
                            });
                            let w = ui.available_width() - 44.0;
                            ui.add(egui::TextEdit::singleline(&mut s.download_dir).desired_width(w));
                            if paint::icon_button(ui, 26.0, "Choose folder", |pa, r, c| paint::folder(pa, r, c)).clicked() {
                                if let Some(d) = rfd::FileDialog::new().set_directory(&s.download_dir).pick_folder() {
                                    s.download_dir = d.to_string_lossy().into_owned();
                                }
                            }
                        });
                    }
                    Card::FolderFormat => {
                        let current = FOLDER_PRESETS.iter().find(|(_, t)| *t == s.dir_format).map(|(l, _)| l.to_string());
                        let shown = current.clone().unwrap_or_else(|| format!("Custom: {}", s.dir_format));
                        egui::ComboBox::from_id_salt("dirfmt").width(ui.available_width() - 4.0).selected_text(shown).show_ui(ui, |ui| {
                            for (l, t) in FOLDER_PRESETS {
                                ui.selectable_value(&mut s.dir_format, t.to_string(), l);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Pattern").color(p.weak));
                            ui.add(egui::TextEdit::singleline(&mut s.dir_format).desired_width(ui.available_width()));
                        });
                        ui.label(RichText::new("Tokens: {artist} {title} {id} {group} {type} {language} {site}").small().color(p.weak));
                    }
                    Card::WhenFinished => {
                        let mut open_it = s.after_download == AfterDownload::OpenFolder;
                        if paint::toggle_row(ui, &mut open_it, "Open the gallery's folder", accent).changed() {
                            s.after_download = if open_it { AfterDownload::OpenFolder } else { AfterDownload::Nothing };
                        }
                    }
                    Card::Clipboard => {
                        paint::toggle_row(ui, &mut s.watch_clipboard, "Put copied hitomi / e-hentai links into the URL box", accent);
                    }
                    Card::Proxy => {
                        ui.add(egui::TextEdit::singleline(&mut s.proxy).hint_text("http://127.0.0.1:8080 or socks5://…").desired_width(ui.available_width()));
                    }
                    Card::BypassDpi => {
                        ui.checkbox(&mut s.bypass_dpi, "Get past internet filters that block these sites");
                        ui.label(
                            RichText::new("Splits the secure-connection greeting into two pieces and looks addresses up over encrypted DNS (Cloudflare / Google), so the site's name can't be spotted and blocked. Not used while a proxy is set.")
                                .small()
                                .color(p.weak),
                        );
                    }
                    Card::Retries => {
                        ui.horizontal(|ui| {
                            ui.label("Timeout");
                            ui.add(egui::Slider::new(&mut s.timeout_secs, 5..=300).suffix(" s"));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Retries per file");
                            ui.add(egui::Slider::new(&mut s.retries, 0..=10));
                        });
                    }
                    Card::UserAgent => {
                        ui.add(egui::TextEdit::singleline(&mut s.user_agent).desired_width(ui.available_width()));
                    }
                    Card::Theme => {
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut s.theme, Theme::Dark, "Dark");
                            ui.radio_value(&mut s.theme, Theme::Light, "Light");
                            ui.radio_value(&mut s.theme, Theme::System, "Follow system");
                        });
                    }
                    Card::Accent => {
                        ui.horizontal(|ui| {
                            for col in [[0xc4, 0xa0, 0xfa], [0x8a, 0xb4, 0xf8], [0xf4, 0x8f, 0xb1], [0x80, 0xcb, 0xc4], [0xff, 0xb7, 0x4d], [0xa5, 0xd6, 0xa7]] {
                                let cc = Color32::from_rgb(col[0], col[1], col[2]);
                                let (rect, r) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                                ui.painter().circle_filled(rect.center(), 11.0, cc);
                                if s.accent == col {
                                    ui.painter().circle_stroke(rect.center(), 12.5, Stroke::new(2.0, p.text));
                                }
                                if r.clicked() {
                                    s.accent = col;
                                }
                            }
                            ui.color_edit_button_srgb(&mut s.accent);
                        });
                    }
                    Card::Size => {
                        ui.horizontal(|ui| {
                            ui.label("Window text");
                            ui.add(egui::Slider::new(&mut s.ui_scale, 0.7..=2.0).step_by(0.05));
                        });
                        ui.horizontal(|ui| {
                            ui.label("List rows");
                            ui.add(egui::Slider::new(&mut s.list_scale, 0.6..=1.5).step_by(0.05));
                        });
                    }
                    Card::Thumbnails => {
                        paint::toggle_row(ui, &mut s.show_thumbnails, "Show gallery covers in the list", accent);
                    }
                    Card::Zip => {
                        paint::toggle_row(ui, &mut s.zip_after, "Pack each finished gallery into one file", accent);
                        ui.horizontal(|ui| {
                            ui.label("File ending");
                            ui.add(egui::TextEdit::singleline(&mut s.zip_extension).desired_width(60.0));
                            ui.label(RichText::new("zip or cbz").small().color(p.weak));
                        });
                        ui.label(
                            RichText::new(
                                "Packed galleries can be exported for LANraragi (right-click → Export for LANraragi): each archive gets a GUID name and a matching .json with its tags, together in a GUID-named folder inside the “Lanraragi” folder in the download folder.",
                            )
                            .small()
                            .color(p.weak),
                        );
                    }
                    Card::Parallel => {
                        ui.horizontal(|ui| {
                            ui.label("Galleries at once");
                            ui.add(egui::Slider::new(&mut s.max_tasks, 1..=8));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Files at once per gallery");
                            ui.add(egui::Slider::new(&mut s.threads, 1..=16));
                        });
                    }
                    Card::ImageFormat => {
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut s.image_format, ImageFormat::Webp, "WebP");
                            ui.radio_value(&mut s.image_format, ImageFormat::Avif, "AVIF (smaller)");
                        });
                    }
                    Card::FileNames => {
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut s.file_naming, FileNaming::Number, "Numbers (001, 002…)");
                            ui.radio_value(&mut s.file_naming, FileNaming::Original, "Original names");
                        });
                    }
                    Card::InfoFile => {
                        paint::toggle_row(ui, &mut s.write_info, "Write info.txt (title, artists, tags…)", accent);
                    }
                    Card::Cookies => {
                        ui.add(egui::TextEdit::singleline(&mut s.eh_cookies).hint_text("ipb_member_id=…; ipb_pass_hash=…; igneous=…").desired_width(ui.available_width()));
                        ui.label(RichText::new("Only needed for exhentai.org. Copy them from your browser while logged in.").small().color(p.weak));
                    }
                }
            });
    }

    // ------------------------------------------------------------------ small windows

    fn log_window(&mut self, ctx: &egui::Context) {
        if !self.show_log {
            return;
        }
        let size = vec2(640.0, 360.0);
        let pos = self.win_at(ctx, "log", size);
        let bar = paint::pal(ctx.global_style().visuals.dark_mode).bar;
        let raise = self.raise_req == Some("log");
        let out = os_window(ctx, "log", "Log", size, true, pos, raise, bar, 8, 0.0, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.log_auto, "Auto Refresh & Scroll");
                if ui.button("Clear").clicked() {
                    self.log.clear();
                }
                if ui.button("Copy all").clicked() {
                    ui.ctx().copy_text(self.log.join("\n"));
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(self.log_auto).show(ui, |ui| {
                for line in &self.log {
                    ui.label(RichText::new(line).monospace().size(12.5));
                }
            });
        });
        let open = self.window_done("log", out);
        self.show_log = open;
        if !open {
            self.win_pos.remove("log");
        }
    }

    fn info_windows(&mut self, ctx: &egui::Context, p: Pal) {
        if self.show_help {
            let size = vec2(560.0, 600.0);
            let pos = self.win_at(ctx, "help", size);
            let raise = self.raise_req == Some("help");
            let out = os_window(ctx, "help", "How to use", size, true, pos, raise, p.bar, 14, 0.0, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Downloading");
                ui.label("1. Copy a gallery link from hitomi.la or e-hentai.org (or type a hitomi gallery number).");
                ui.label("2. Paste it into “Please enter a URL” and press the download button or Enter. Several links separated by spaces work too.");
                ui.label("   Quicker: press Ctrl+V (Cmd+V on a Mac) anywhere in the window and the copied links go straight into the list.");
                ui.label("3. Each gallery gets its own folder in the download folder. Double-click a row to open it.");
                ui.add_space(6.0);
                ui.heading("The list");
                ui.label("Each row has its own pause / resume button and a remove button. Right-click a row for more: copy the link, open the folder, download again, delete the files.");
                ui.label("Select several rows with the checkbox on the cover, Ctrl+click or Shift+click (Ctrl+A selects all, Esc clears). Right-click a selected row, or use Tasks → Selected tasks, to act on all of them at once; Delete removes them.");
                ui.label("The switch left of the URL box is on (play, right) while downloading; turn it off (pause, left) to pause everything.");
                ui.add_space(6.0);
                ui.heading("LANraragi");
                ui.label("With “Compress finished galleries” on (Preferences → Compression), right-click finished rows → Export for LANraragi. Each archive is renamed to a unique GUID, gets a matching GUID.json with its tags (EZE plugin format), and both move into their own GUID-named folder inside the “Lanraragi” folder in the download folder. Copy those folders into LANraragi's content folder and run the EZE plugin.");
                ui.label("Paused and failed downloads continue where they stopped: pages already saved are skipped.");
                ui.add_space(6.0);
                ui.heading("Preferences");
                ui.label("Options → Preferences: download folder, folder format, network, appearance, compression and per-site options. exhentai.org needs your login cookies.");
                });
            });
            let open = self.window_done("help", out);
            self.show_help = open;
            if !open {
                self.win_pos.remove("help");
            }
        }
        if self.show_about {
            let size = vec2(500.0, 300.0);
            let pos = self.win_at(ctx, "about", size);
            let logo = &mut self.logo;
            let raise = self.raise_req == Some("about");
            let out = os_window(ctx, "about", "About", size, false, pos, raise, p.bar, 16, 0.0, |ui| {
                ui.vertical_centered(|ui| {
                    let logo = logo.get_or_insert_with(|| {
                        let px = hitomi_downloader::icon::rgba(256);
                        let ci = egui::ColorImage::from_rgba_unmultiplied([256, 256], &px);
                        ctx.load_texture("app-logo", ci, egui::TextureOptions::LINEAR)
                    });
                    ui.add(egui::Image::new((logo.id(), vec2(96.0, 96.0))));
                    ui.label(RichText::new(APP_NAME).font(bold(21.0)));
                    ui.label(RichText::new(format!("Version {APP_VERSION}")).color(p.weak));
                    ui.add_space(4.0);
                    ui.label(RichText::new("A simple doujinshi and manga downloader").size(16.0));
                    ui.label(RichText::new("hitomi.la · e-hentai.org · exhentai.org").small().color(p.weak));
                    ui.label(RichText::new(format!("Settings and list: {}", config::data_dir().display())).small().color(p.weak));
                });
            });
            let open = self.window_done("about", out);
            self.show_about = open;
            if !open {
                self.win_pos.remove("about");
            }
        }
        if self.show_stats {
            let recs: Vec<TaskRecord> = self.tasks.iter().map(|t| t.snapshot()).collect();
            let size = vec2(340.0, 300.0);
            let pos = self.win_at(ctx, "stats", size);
            let raise = self.raise_req == Some("stats");
            let out = os_window(ctx, "stats", "Statistics", size, false, pos, raise, p.bar, 16, 0.0, |ui| {
                let count = |f: &dyn Fn(&TaskRecord) -> bool| recs.iter().filter(|r| f(r)).count();
                egui::Grid::new("stats").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                    let rows = [
                        ("Tasks", recs.len().to_string()),
                        ("Finished", count(&|r| r.status == Status::Done).to_string()),
                        ("Failed", count(&|r| r.status == Status::Failed).to_string()),
                        ("Waiting or paused", count(&|r| matches!(r.status, Status::Queued | Status::Paused)).to_string()),
                        ("Files downloaded", recs.iter().map(|r| r.done as u64).sum::<u64>().to_string()),
                        ("Data downloaded", human_bytes(recs.iter().map(|r| r.bytes).sum())),
                        ("hitomi.la", count(&|r| r.site == Some(Site::Hitomi)).to_string()),
                        ("E(x)Hentai", count(&|r| r.site == Some(Site::EHentai)).to_string()),
                        ("Direct files", count(&|r| r.site == Some(Site::Direct)).to_string()),
                    ];
                    for (k, v) in rows {
                        ui.label(RichText::new(k).color(p.weak));
                        ui.label(RichText::new(v).strong());
                        ui.end_row();
                    }
                });
            });
            let open = self.window_done("stats", out);
            self.show_stats = open;
            if !open {
                self.win_pos.remove("stats");
            }
        }
        if let Some(ids) = self.confirm_delete.clone() {
            let recs: Vec<TaskRecord> = ids.iter().filter_map(|&u| self.find(u)).map(|t| t.snapshot()).collect();
            let has_files = recs.iter().any(|r| !r.folder.is_empty() && r.site != Some(Site::Direct));
            let what = if recs.len() == 1 { format!("“{}”", recs[0].title) } else { format!("these {} tasks", recs.len()) };
            let mut choice: Option<Option<bool>> = None; // Some(Some(delete_files)) or Some(None) = cancel
            let size = vec2(500.0, 190.0);
            let pos = self.win_at(ctx, "remove", size);
            let title = if recs.len() == 1 { "Remove task" } else { "Remove tasks" };
            let raise = self.raise_req == Some("remove");
            // 190 is the shortest the pop-up may be: the title and the hint wrap,
            // and the three buttons must stay fully visible.
            let out = os_window(ctx, "remove", title, size, false, pos, raise, p.bar, 16, 190.0, |ui| {
                    ui.label(format!("Remove {what} from the list?"));
                    ui.label(RichText::new("You can also delete the downloaded files (only folders inside the download folder are touched).").small().color(p.weak));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Remove from list").clicked() {
                            choice = Some(Some(false));
                        }
                        if ui.add_enabled(has_files, egui::Button::new(RichText::new("Remove and delete files").color(paint::RED))).clicked() {
                            choice = Some(Some(true));
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            choice = Some(None);
                        }
                    });
                });
            if !self.window_done("remove", out) {
                choice = Some(None);
            }
            if let Some(c) = choice {
                self.confirm_delete = None;
                self.win_pos.remove("remove");
                if let Some(delete_files) = c {
                    for uid in &ids {
                        self.remove(*uid, delete_files);
                    }
                    if ids.len() > 1 {
                        self.notify(format!("Removed {} tasks{}", ids.len(), if delete_files { " and their files" } else { "" }));
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ per frame

    fn tick(&mut self, ctx: &egui::Context) {
        while let Ok(line) = self.log_rx.try_recv() {
            // The export's summary line also shows in the status bar.
            if line.starts_with("LANraragi: exported") {
                self.notice = Some((line.clone(), Instant::now()));
            }
            self.add_log(line);
            self.dirty = true;
        }
        let dt = self.speed_at.elapsed().as_secs_f64();
        if dt >= 1.0 {
            let total: u64 = self.tasks.iter().map(|t| t.bytes_live.load(Ordering::Relaxed)).sum();
            let delta = total.saturating_sub(self.speed_bytes) as f64;
            self.speed = self.speed * 0.4 + 0.6 * delta / dt;
            self.speed_bytes = total;
            for t in &self.tasks {
                let now = t.bytes_live.load(Ordering::Relaxed);
                let e = self.task_speed.entry(t.uid).or_insert((now, 0.0));
                let d = now.saturating_sub(e.0) as f64 / dt;
                *e = (now, e.1 * 0.4 + 0.6 * d);
            }
            self.speed_at = Instant::now();
        }
        self.poll_clipboard();
        self.schedule(ctx);
        // The original marks unsaved changes with "*" and saves with Ctrl+S;
        // this one also saves by itself every 30 seconds.
        if self.dirty && self.last_save.elapsed() > Duration::from_secs(30) {
            self.save_tasks();
        }
        if self.settings_dirty && self.last_settings_save.elapsed() > Duration::from_secs(2) {
            self.save_settings();
        }
        let title = if self.dirty && self.screenshot.is_none() { format!("{APP_NAME} *") } else { APP_NAME.to_string() };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
        let busy = self.tasks.iter().any(|t| t.running.load(Ordering::SeqCst));
        if busy || self.settings.watch_clipboard || self.dirty {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let sc = |m, k| KeyboardShortcut::new(m, k);
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::S))) {
            self.save_tasks();
            self.notify("Task list saved");
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::F))) {
            self.search_open = true;
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        let dialog = self.confirm_delete.is_some() || self.group_dialog.is_some() || self.comment_dialog.is_some() || self.edit_task.is_some();
        let list_keys = !typing && !dialog && !self.selection.is_empty();
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::P))) {
            // With rows selected: pin them (like the original); otherwise Preferences.
            if list_keys {
                let ids = self.selected_ids();
                self.bulk(&ids, Bulk::Pin);
            } else {
                self.prefs_open = true;
                self.raise("prefs");
            }
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::G))) {
            let ids = self.selected_ids();
            self.bulk(&ids, Bulk::NewGroup);
        }
        if list_keys {
            let ids = self.selected_ids();
            if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Q))) {
                self.bulk(&ids, Bulk::Lock);
            }
            if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::NONE, Key::F2))) {
                self.bulk(&ids, Bulk::EditTask);
            }
            if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::SHIFT, Key::Enter))) {
                self.bulk(&ids, Bulk::Browser);
            }
            if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::NONE, Key::V))) {
                self.bulk(&ids, Bulk::Preview);
            }
            // Ctrl+C arrives as a "copy" event rather than a key press.
            if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
                self.bulk(&ids, Bulk::CopyLinks);
            }
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::H))) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::NONE, Key::F1))) {
            self.show_help = true;
            self.raise("help");
        }
        // List shortcuts, only while no text box is being typed in.
        if !typing && !dialog {
            if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::A))) {
                self.select_all();
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) && !self.selection.is_empty() {
                self.selection.clear();
            }
            if ctx.input(|i| i.key_pressed(Key::Delete)) {
                let ids = self.selected_ids();
                self.bulk(&ids, Bulk::AskDelete);
            }
        }
    }

    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some(shot) = self.screenshot.as_mut() else { return };
        shot.frames += 1;
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
        if shot.finished.load(Ordering::SeqCst) {
            if let Some(e) = shot.error.lock().unwrap().take() {
                eprintln!("screenshot failed: {e}");
            } else if shot.frames < SCREENSHOT_FRAMES + 1_000_000 {
                println!("saved screenshot to {}", shot.path.display());
                shot.frames = SCREENSHOT_FRAMES + 1_000_000;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if shot.frames >= SCREENSHOT_FRAMES && !shot.requested {
            shot.requested = true;
            let (path, done, err) = (shot.path.clone(), shot.finished.clone(), shot.error.clone());
            ctx.request_screenshot(move |img| {
                let res = (|| -> Result<(), String> {
                    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                    }
                    let mut rgba = img.as_raw().to_vec();
                    for px in rgba.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    image::save_buffer(&path, &rgba, img.width() as u32, img.height() as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
                })();
                if let Err(e) = res {
                    *err.lock().unwrap() = Some(e);
                }
                done.store(true, Ordering::SeqCst);
            });
        }
        if shot.frames > SCREENSHOT_FRAMES + 600 && shot.frames < SCREENSHOT_FRAMES + 1_000_000 {
            eprintln!("screenshot never arrived");
            std::process::exit(3);
        }
    }
}

/// What "Preview" opens: the archive itself, or the first picture in the folder.
fn preview_path(folder: &str) -> Option<PathBuf> {
    if folder.is_empty() {
        return None;
    }
    let f = PathBuf::from(folder);
    if f.is_file() {
        return Some(f);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&f).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    let is_pic = |p: &PathBuf| {
        let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        matches!(e.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "bmp")
    };
    files.iter().find(|p| is_pic(p)).or(files.first()).cloned()
}

/// File names of a task's download (folder contents, or the entries of its
/// zip/cbz), sorted.
fn list_files(folder: &str) -> Vec<String> {
    if folder.is_empty() {
        return Vec::new();
    }
    let f = PathBuf::from(folder);
    let mut names: Vec<String> = if f.is_file() {
        std::fs::File::open(&f)
            .ok()
            .and_then(|file| zip::ZipArchive::new(file).ok())
            .map(|z| z.file_names().filter(|n| !n.ends_with('/')).map(str::to_string).collect())
            .unwrap_or_default()
    } else {
        std::fs::read_dir(&f)
            .map(|rd| rd.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default()
    };
    names.sort();
    names
}

/// The "Task info" window's text: every saved field of the task, one per line.
fn task_info_text(t: &TaskRef) -> String {
    let r = t.snapshot();
    let mut s = String::new();
    let mut line = |k: &str, v: String| s.push_str(&format!("{k:<10} {v}\n"));
    line("version", APP_VERSION.to_string());
    line("input", r.url.clone());
    line("type", r.meta.as_ref().map(|m| m.category.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "gallery".into()));
    line("url", r.url.clone());
    line("site", r.site.map(|s| format!("{s:?}")).unwrap_or_else(|| "-".into()));
    line("title", r.title.clone());
    line("dir", r.folder.clone());
    line("zip", lanraragi_is_archive(&r.folder).to_string());
    let artists = r.meta.as_ref().and_then(|m| m.tags.get("artist")).map(|v| v.join(", ")).unwrap_or_default();
    line("artist", artists);
    line("valid", r.total.to_string());
    line("done", r.done.to_string());
    line("size", human_bytes(t.bytes_live.load(Ordering::Relaxed)));
    line("status", r.status.label().to_string());
    line("running", t.running.load(Ordering::SeqCst).to_string());
    line("time", if r.added > 0 { format!("{} UTC (added)", hitomi_downloader::util::date_utc(r.added)) } else { "-".into() });
    if let Some(m) = &r.meta {
        let tags: Vec<String> = m.tags.iter().flat_map(|(ns, v)| v.iter().map(move |t| format!("{ns}:{t}"))).collect();
        line("tags", tags.join(", "));
    }
    line("lock", r.locked.to_string());
    line("pinned", r.pinned.to_string());
    line("color", r.color.map(|c| c.to_string()).unwrap_or_else(|| "None".into()));
    line("group", r.group.map(|g| g.to_string()).unwrap_or_else(|| "None".into()));
    line("comment", r.comment.clone());
    line("error", r.error.clone());
    s
}

fn lanraragi_is_archive(folder: &str) -> bool {
    !folder.is_empty() && hitomi_downloader::lanraragi::is_archive(std::path::Path::new(folder))
}

/// The rows from `a` to `b` (either direction) in the order shown, both included.
fn range_between(order: &[u64], a: u64, b: u64) -> Option<Vec<u64>> {
    let i = order.iter().position(|&u| u == a)?;
    let j = order.iter().position(|&u| u == b)?;
    Some(order[i.min(j)..=i.max(j)].to_vec())
}

/// Icon (Material Symbols) followed by a label, for menu rows.
fn icon_label(ui: &egui::Ui, icon: &str, label: &str) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let color = ui.visuals().text_color();
    let mut job = LayoutJob::default();
    job.append(icon, 0.0, TextFormat { font_id: icon_font(21.0), color, valign: egui::Align::Center, ..Default::default() });
    job.append(label, 14.0, TextFormat { font_id: FontId::proportional(16.0), color, valign: egui::Align::Center, ..Default::default() });
    job
}

/// A round icon button drawn at a fixed spot in a task row.
fn row_button(ui: &mut egui::Ui, r: Rect, id: egui::Id, icon: &str, tip: &str, enabled: bool, p: Pal) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(r, id, sense).on_hover_text(tip);
    let pa = ui.painter();
    if enabled && resp.hovered() {
        pa.circle_filled(r.center(), r.width() / 2.0, p.field_stroke);
    }
    let c = if enabled { p.text } else { p.weak.gamma_multiply(0.5) };
    pa.text(r.center(), egui::Align2::CENTER_CENTER, icon, icon_font(21.0), c);
    enabled && resp.clicked()
}

/// A menu row: icon column, label, right-aligned shortcut; greyed out with a
/// tooltip when the feature isn't in this version.
fn menu_item(ui: &mut egui::Ui, icon: &str, label: &str, shortcut: Option<&str>, enabled: bool) -> bool {
    menu_item_tip(ui, icon, label, shortcut, enabled, NOT_HERE).clicked()
}

/// Like [`menu_item`], with its own explanation when greyed out.
fn menu_item_tip(ui: &mut egui::Ui, icon: &str, label: &str, shortcut: Option<&str>, enabled: bool, why_disabled: &str) -> egui::Response {
    let job = icon_label(ui, icon, label);
    let mut b = egui::Button::new(egui::WidgetText::from(job)).frame_when_inactive(false).min_size(vec2(ui.available_width(), 34.0));
    if let Some(s) = shortcut {
        b = b.shortcut_text(RichText::new(s).size(15.0));
    }
    let r = ui.add_enabled(enabled, b);
    // No tooltips inside menu windows: they'd be squeezed into the menu's own
    // small window and drawn over its items.
    if enabled || IN_MENU_WINDOW.load(Ordering::Relaxed) {
        r
    } else {
        r.on_disabled_hover_text(why_disabled)
    }
}

/// True while a menu is drawn in its own OS window.
static IN_MENU_WINDOW: AtomicBool = AtomicBool::new(false);

impl eframe::App for HitomiApp {
    /// Runs even while the window is minimized: make sure one full pass runs
    /// right after minimizing so the separate windows are taken down with it.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if minimized && !self.hidden_for_minimize && self.any_window_open() {
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_style(&ctx);
        self.tick(&ctx);
        self.shortcuts(&ctx);
        self.paste_shortcut(&ctx);
        let p =paint::pal(ctx.global_style().visuals.dark_mode);

        egui::Panel::top("menu")
            .frame(egui::Frame::new().fill(p.bar).inner_margin(egui::Margin::symmetric(4, 4)))
            .show_separator_line(false)
            .show(ui, |ui| self.menu_bar(ui, &ctx, p));
        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::ZERO))
            .show_separator_line(false)
            .show(ui, |ui| self.toolbar(ui, p));
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(p.bar).inner_margin(egui::Margin::symmetric(4, 2)))
            .show_separator_line(false)
            .show(ui, |ui| self.status_lines(ui, p));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| self.task_list(ui, &ctx, p));

        // Minimized: the separate windows and menus go away with the main
        // window, and come back (where they were) when it is restored.
        let minimized = self.screenshot.is_none() && ctx.input(|i| i.viewport().minimized == Some(true));
        if minimized {
            if !self.hidden_for_minimize {
                self.hide_windows_for_minimize();
                self.hidden_for_minimize = true;
            }
        } else {
            self.hidden_for_minimize = false;
            self.preferences(&ctx, p);
            self.log_window(&ctx);
            self.info_windows(&ctx, p);
            self.task_dialogs(&ctx, p);
            self.quick_window(&ctx, p);
            self.draw_menu(&ctx);
        }
        self.preview_menu(&ctx);
        if let Some(text) = self.copy_req.take() {
            ctx.copy_text(text);
        }
        if let Some(url) = self.open_url.take() {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if let Some(job) = self.later.take() {
            match job {
                Later::ExportTasks => self.export_tasks(),
                Later::ImportTasks => self.import_tasks(),
                Later::LoadCookies => self.load_cookies(),
            }
        }
        self.screenshot_step(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for t in &self.tasks {
            if t.status().is_active() {
                t.cancel.store(true, Ordering::SeqCst);
            }
        }
        if self.screenshot.is_none() {
            if self.settings_dirty {
                let _ = self.settings.save();
            }
            let records: Vec<TaskRecord> = self
                .tasks
                .iter()
                .map(|t| {
                    let mut r = t.snapshot();
                    if r.status.is_active() {
                        r.status = Status::Paused;
                    }
                    r
                })
                .collect();
            let _ = task::save_records(&task::tasks_path(), &records);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{range_between, HitomiApp};

    #[test]
    fn shift_click_range() {
        let order = [7, 3, 9, 4, 1];
        assert_eq!(range_between(&order, 3, 4), Some(vec![3, 9, 4]));
        assert_eq!(range_between(&order, 1, 9), Some(vec![9, 4, 1]));
        assert_eq!(range_between(&order, 7, 7), Some(vec![7]));
        assert_eq!(range_between(&order, 7, 42), None);
    }

    #[test]
    fn pasted_links() {
        let one = HitomiApp::links_in("https://e-hentai.org/g/2484076/da5d3e680c/");
        assert_eq!(one, vec!["https://e-hentai.org/g/2484076/da5d3e680c/".to_string()]);
        let mixed = HitomiApp::links_in("look: \"https://e-hentai.org/g/2484076/da5d3e680c/\" and page 12 of 60");
        assert_eq!(mixed.len(), 1);
        assert!(HitomiApp::links_in("hello world 12 34").is_empty());
        assert!(HitomiApp::links_in("").is_empty());
    }
}
