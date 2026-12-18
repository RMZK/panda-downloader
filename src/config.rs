//! Settings and where they live.
//!
//! Portable layout (the Windows default): when the folder next to the program
//! is writable, settings, the task list and the default download folder all
//! live beside the executable, so the whole app can be carried on a USB stick.
//! An AppImage's own folder is read-only, so on Linux the files go to the usual
//! XDG folders (~/.config/hitomi-downloader, ~/Downloads/Hitomi Downloader).
//! A file named `portable.txt` next to the program forces the portable layout.

use crate::util::{exe_dir, home_dir};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Panda Downloader";
// The data folders below keep their earlier names on purpose, so settings, the
// task list and downloads from before the rename are still found.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    /// `w1/w2…` hosts, `.webp` (what hitomi.la's own reader shows).
    Webp,
    /// `a1/a2…` hosts, `.avif` (smaller files, no list thumbnail here).
    Avif,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileNaming {
    /// 001.webp, 002.webp … (original: hitomiFilenameTypeNumber)
    Number,
    /// The name the gallery lists (1.jpg → 1.webp)
    Original,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AfterDownload {
    Nothing,
    OpenFolder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // General
    pub download_dir: String,
    /// Folder name template. Tokens: {title} {artist} {group} {id} {type} {language} {site}
    pub dir_format: String,
    pub file_naming: FileNaming,
    pub image_format: ImageFormat,
    /// Files downloaded at the same time inside one gallery (original: n_core).
    pub threads: u32,
    /// Galleries downloaded at the same time.
    pub max_tasks: u32,
    /// Write info.txt next to the pages (original: txtCheck).
    pub write_info: bool,
    /// Pack the finished folder into a .zip (original settings page "압축" / Zip).
    pub zip_after: bool,
    pub zip_extension: String,
    pub after_download: AfterDownload,
    // Clipboard
    pub watch_clipboard: bool,
    // Network
    pub user_agent: String,
    pub proxy: String,
    pub timeout_secs: u32,
    pub retries: u32,
    /// Cookie header sent to e-hentai/exhentai (ipb_member_id=…; ipb_pass_hash=…).
    pub eh_cookies: String,
    // Appearance
    pub theme: Theme,
    pub accent: [u8; 3],
    pub ui_scale: f32,
    pub show_thumbnails: bool,
    /// Row/thumbnail size, set by the slider at the right of the menu bar.
    pub list_scale: f32,
    pub language: String,
    /// Buttons shown left of the ▾ in the menu bar, in order, with their on/off
    /// state ("Customize Quick Access Toolbar").
    pub quick_access: Vec<QuickItem>,
    /// "Bypass DPI": look names up over HTTPS (DNS-over-HTTPS) and split the
    /// TLS hello so filters that read the site name can't match it.
    pub bypass_dpi: bool,
    /// List groups (only change how the list looks, never the files).
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuickItem {
    pub id: String,
    pub on: bool,
}

/// Every Quick Access button, in the original's default order.
/// ("Select one randomly", "Always on top" and "Built-in web browser" were
/// left out on request; saved settings that still list them are cleaned up.)
pub const QUICK_IDS: [&str; 7] = ["save", "new_group", "view", "dark", "cookies", "tray", "dpi"];

fn default_quick() -> Vec<QuickItem> {
    QUICK_IDS.iter().map(|id| QuickItem { id: id.to_string(), on: false }).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            download_dir: default_download_dir().to_string_lossy().into_owned(),
            dir_format: "[{artist}] {title} ({id})".into(),
            file_naming: FileNaming::Number,
            image_format: ImageFormat::Webp,
            threads: 4,
            max_tasks: 2,
            write_info: false,
            zip_after: false,
            zip_extension: "zip".into(),
            after_download: AfterDownload::Nothing,
            watch_clipboard: false,
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36".into(),
            proxy: String::new(),
            timeout_secs: 30,
            retries: 3,
            eh_cookies: String::new(),
            // Original screenshots: dark slate window, lavender accent.
            theme: Theme::Dark,
            accent: [0xc4, 0xa0, 0xfa],
            ui_scale: 1.0,
            show_thumbnails: true,
            list_scale: 1.0,
            language: "English".into(),
            quick_access: default_quick(),
            bypass_dpi: false,
            groups: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        let path = data_dir().join("settings.json");
        let mut s: Settings = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        s.clamp();
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = data_dir();
        std::fs::create_dir_all(&dir)?;
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        write_atomic(&dir.join("settings.json"), text.as_bytes())
    }

    pub fn clamp(&mut self) {
        self.threads = self.threads.clamp(1, 16);
        self.max_tasks = self.max_tasks.clamp(1, 8);
        self.timeout_secs = self.timeout_secs.clamp(5, 300);
        self.retries = self.retries.clamp(0, 10);
        self.ui_scale = self.ui_scale.clamp(0.7, 2.0);
        self.list_scale = self.list_scale.clamp(0.6, 1.5);
        // Keep known Quick Access buttons once each; add any that are missing.
        let mut seen = std::collections::HashSet::new();
        self.quick_access.retain(|q| QUICK_IDS.contains(&q.id.as_str()) && seen.insert(q.id.clone()));
        for id in QUICK_IDS {
            if !seen.contains(id) {
                self.quick_access.push(QuickItem { id: id.to_string(), on: false });
            }
        }
        if self.dir_format.trim().is_empty() {
            self.dir_format = Settings::default().dir_format;
        }
        if self.zip_extension.trim().is_empty() {
            self.zip_extension = "zip".into();
        }
        if self.download_dir.trim().is_empty() {
            self.download_dir = default_download_dir().to_string_lossy().into_owned();
        }
    }
}

/// True when settings live next to the executable.
pub fn is_portable() -> bool {
    static PORTABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PORTABLE.get_or_init(|| {
        let dir = exe_dir();
        if dir.join("portable.txt").exists() {
            return true;
        }
        if std::env::var_os("APPIMAGE").is_some() {
            return false;
        }
        if cfg!(windows) {
            // Portable when the program's folder accepts writes.
            let probe = dir.join(".hd_write_probe");
            let ok = std::fs::write(&probe, b"ok").is_ok();
            let _ = std::fs::remove_file(&probe);
            return ok;
        }
        false
    })
}

/// Where settings.json and tasks.json are kept.
pub fn data_dir() -> PathBuf {
    if is_portable() {
        return exe_dir().join("hitomi_data");
    }
    if cfg!(windows) {
        if let Some(app) = std::env::var_os("APPDATA") {
            return PathBuf::from(app).join("HitomiDownloader");
        }
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(x).join("hitomi-downloader");
    }
    home_dir().join(".config").join("hitomi-downloader")
}

/// The original's download folder is "hitomi_downloaded" (Preferences → General).
pub fn default_download_dir() -> PathBuf {
    if is_portable() {
        return exe_dir().join("hitomi_downloaded");
    }
    home_dir().join("Downloads").join("hitomi_downloaded")
}

/// Write to a temp file then rename, so a crash never leaves half a settings file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// The e-hentai.org / exhentai.org cookies in a browser "cookies.txt" export
/// (Netscape format: domain, flag, path, secure, expiry, name, value — tab
/// separated), as a Cookie header value "name=value; name=value".
pub fn eh_cookies_from_netscape(text: &str) -> String {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 7 {
            continue;
        }
        let domain = f[0].trim().trim_start_matches('.').to_ascii_lowercase();
        let ok = ["e-hentai.org", "exhentai.org"].iter().any(|d| domain == *d || domain.ends_with(&format!(".{d}")));
        let (name, value) = (f[5].trim(), f[6].trim());
        if ok && !name.is_empty() && !out.iter().any(|(n, _)| n == name) {
            out.push((name.to_string(), value.to_string()));
        }
    }
    out.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netscape_cookies() {
        let txt = "# Netscape HTTP Cookie File\n.e-hentai.org\tTRUE\t/\tFALSE\t0\tipb_member_id\t42\n#HttpOnly_.exhentai.org\tTRUE\t/\tTRUE\t0\tigneous\tabc\n.example.com\tTRUE\t/\tFALSE\t0\tx\ty\nbad line\n";
        assert_eq!(eh_cookies_from_netscape(txt), "ipb_member_id=42; igneous=abc");
        assert_eq!(eh_cookies_from_netscape(""), "");
    }

    #[test]
    fn quick_access_repaired() {
        let mut s = Settings { quick_access: vec![QuickItem { id: "dark".into(), on: true }, QuickItem { id: "nope".into(), on: true }, QuickItem { id: "random".into(), on: true }, QuickItem { id: "dark".into(), on: false }], ..Default::default() };
        s.clamp();
        assert_eq!(s.quick_access.len(), QUICK_IDS.len());
        assert_eq!(s.quick_access[0], QuickItem { id: "dark".into(), on: true });
    }
}
