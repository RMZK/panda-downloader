//! "Export for LANraragi": give a finished, packed gallery (.zip / .cbz) a
//! random GUID name, write a matching `<GUID>.json` with its tags in the EZE
//! plugin's format, and move both into `Lanraragi/<GUID>/` inside the
//! download folder, ready to be dropped into LANraragi's content folder.
//!
//! ```json
//! { "gallery_info": {
//!     "title": "…",
//!     "category": "doujinshi",
//!     "tags": { "female": ["glasses"], "artist": ["moebius"], "language": ["english"] },
//!     "source": { "site": "e-hentai", "gid": 2484076, "token": "da5d3e680c" } } }
//! ```

use crate::config::Settings;
use crate::net::Net;
use crate::sites::{self, GalleryMeta};
use crate::task::{Status, TaskRef};
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "Lanraragi";

/// The `Lanraragi` folder inside the download folder.
pub fn folder(s: &Settings) -> PathBuf {
    PathBuf::from(&s.download_dir).join(FOLDER)
}

/// A random (version 4) GUID, e.g. "0a4b9b38-10a6-4d7b-bbef-559a787b1016".
pub fn new_guid() -> String {
    let mut b = [0u8; 16];
    if getrandom::getrandom(&mut b).is_err() {
        // Extremely unlikely; fall back to time + address entropy.
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let x = t ^ ((&b as *const _ as usize as u128) << 64);
        b = x.to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Archive extensions LANraragi reads that this app can produce.
pub fn is_archive(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .map(|e| matches!(e.to_string_lossy().to_ascii_lowercase().as_str(), "zip" | "cbz"))
            .unwrap_or(false)
}

/// The EZE plugin's JSON for one gallery.
pub fn eze_json(meta: &GalleryMeta) -> serde_json::Value {
    let mut tags = serde_json::Map::new();
    for (ns, list) in &meta.tags {
        if !list.is_empty() {
            tags.insert(ns.clone(), serde_json::Value::from(list.clone()));
        }
    }
    let mut source = serde_json::Map::new();
    source.insert("site".into(), serde_json::Value::from(meta.site.clone()));
    source.insert(
        "gid".into(),
        match meta.gid.parse::<u64>() {
            Ok(n) => serde_json::Value::from(n),
            Err(_) => serde_json::Value::from(meta.gid.clone()),
        },
    );
    if !meta.token.is_empty() {
        source.insert("token".into(), serde_json::Value::from(meta.token.clone()));
    }
    // Same order as the EZE samples: title, tags, source (category is extra,
    // and EZE turns it into a "category:" tag).
    let mut info = serde_json::Map::new();
    info.insert("title".into(), serde_json::Value::from(meta.title.clone()));
    info.insert("tags".into(), serde_json::Value::Object(tags));
    info.insert("source".into(), serde_json::Value::Object(source));
    if !meta.category.is_empty() {
        info.insert("category".into(), serde_json::Value::from(meta.category.clone()));
    }
    serde_json::json!({ "gallery_info": serde_json::Value::Object(info) })
}

/// Why a task can't be exported right now, or None when it can.
pub fn blocker(s: &Settings, task: &TaskRef) -> Option<String> {
    if !s.zip_after {
        return Some("turn on “Compress finished galleries” (Preferences → Compression) first".into());
    }
    let rec = task.snapshot();
    if rec.status != Status::Done || task.running.load(std::sync::atomic::Ordering::SeqCst) {
        return Some("not finished yet".into());
    }
    if !is_archive(Path::new(&rec.folder)) {
        return Some("not packed into a .zip/.cbz (download it again with compression on)".into());
    }
    None
}

/// Rename `from` to `to`, copying across drives when a plain rename can't.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// Export one task. Returns the archive's new path.
pub fn export_task(task: &TaskRef, s: &Settings, net: &Net, log: &dyn Fn(String)) -> Result<PathBuf, String> {
    if let Some(why) = blocker(s, task) {
        return Err(why);
    }
    let rec = task.snapshot();
    let archive = PathBuf::from(&rec.folder);
    let meta = match rec.meta.clone() {
        Some(m) => m,
        None => {
            log("reading tags from the gallery page (downloaded before tags were kept)".into());
            let m = sites::read_meta(&rec.url, s, net)?;
            task.update(|r| r.meta = Some(m.clone()));
            m
        }
    };
    let dir = folder(s);
    // Exporting again keeps the GUID it already has.
    let (guid, flat) = match exported_guid(&archive, &dir) {
        Some((g, flat)) => (g, flat),
        None => (new_guid(), false),
    };
    let sub = dir.join(&guid);
    std::fs::create_dir_all(&sub).map_err(|e| format!("cannot create {}: {e}", sub.display()))?;
    let ext = archive.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_else(|| "zip".into());
    let dest = sub.join(format!("{guid}.{ext}"));
    if dest != archive {
        if dest.exists() {
            return Err(format!("{} already exists", dest.display()));
        }
        move_file(&archive, &dest).map_err(|e| format!("cannot move the archive: {e}"))?;
        task.update(|r| r.folder = dest.to_string_lossy().into_owned());
    }
    if flat {
        // Exported by an older version straight into the Lanraragi folder.
        let _ = std::fs::remove_file(dir.join(format!("{guid}.json")));
    }
    let json = serde_json::to_string_pretty(&eze_json(&meta)).unwrap_or_default();
    let json_path = sub.join(format!("{guid}.json"));
    crate::config::write_atomic(&json_path, json.as_bytes()).map_err(|e| format!("cannot write {}: {e}", json_path.display()))?;
    let count: usize = meta.tags.values().map(Vec::len).sum();
    log(format!("LANraragi: {} → {guid}/{guid}.{ext} + {guid}.json ({count} tags)", rec.title));
    Ok(dest)
}

/// The GUID of an archive that was already exported: `Lanraragi/<GUID>/<GUID>.zip`
/// (or the older flat `Lanraragi/<GUID>.zip`, reported with `true`).
pub fn exported_guid(archive: &Path, dir: &Path) -> Option<(String, bool)> {
    let stem = archive.file_stem()?.to_string_lossy().into_owned();
    if !is_guid(&stem) {
        return None;
    }
    let parent = archive.parent()?;
    if parent == dir {
        return Some((stem, true));
    }
    let named = parent.file_name().map(|n| n.to_string_lossy() == stem).unwrap_or(false);
    (named && parent.parent() == Some(dir)).then_some((stem, false))
}

/// Files that belong with an exported archive and should go when it is
/// deleted: its `.json`, and its GUID folder once that is empty.
pub fn remove_extras(archive: &Path) {
    let Some(stem) = archive.file_stem().map(|s| s.to_string_lossy().into_owned()) else { return };
    if !is_guid(&stem) {
        return;
    }
    let Some(parent) = archive.parent() else { return };
    let _ = std::fs::remove_file(parent.join(format!("{stem}.json")));
    if parent.file_name().map(|n| n.to_string_lossy() == stem).unwrap_or(false) {
        let _ = std::fs::remove_dir(parent); // only succeeds when empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_shape() {
        let g = new_guid();
        assert!(is_guid(&g), "{g}");
        assert_eq!(&g[14..15], "4");
        assert!(matches!(&g[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(g, new_guid());
        assert!(is_guid("0a4b9b38-10a6-4d7b-bbef-559a787b1016"));
        assert!(!is_guid("[Moebius] Vision of Arzach (2484076)"));
    }

    #[test]
    fn guid_folder_layout() {
        let dir = Path::new("dl").join(FOLDER);
        let g = "0a4b9b38-10a6-4d7b-bbef-559a787b1016";
        let nested = dir.join(g).join(format!("{g}.zip"));
        assert_eq!(exported_guid(&nested, &dir), Some((g.to_string(), false)));
        let flat = dir.join(format!("{g}.cbz"));
        assert_eq!(exported_guid(&flat, &dir), Some((g.to_string(), true)));
        assert_eq!(exported_guid(&Path::new("dl").join("x.zip"), &dir), None);
        let elsewhere = Path::new("dl").join(g).join(format!("{g}.zip"));
        assert_eq!(exported_guid(&elsewhere, &dir), None);
    }

    #[test]
    fn eze_shape() {
        let g = sites::Gallery {
            id: "2484076".into(),
            title: "Vision of Arzach".into(),
            artists: vec!["Moebius".into()],
            kind: "manga".into(),
            language: "english".into(),
            tags: vec!["artist:moebius".into(), "other:full color".into(), "female:glasses".into(), "language:english".into()],
            url: "https://e-hentai.org/g/2484076/da5d3e680c/".into(),
            ..Default::default()
        };
        let v = eze_json(&g.meta());
        let info = &v["gallery_info"];
        assert_eq!(info["title"], "Vision of Arzach");
        assert_eq!(info["tags"]["artist"], serde_json::json!(["moebius"]));
        assert_eq!(info["tags"]["misc"], serde_json::json!(["full color"]));
        assert_eq!(info["tags"]["female"], serde_json::json!(["glasses"]));
        assert_eq!(info["tags"]["language"], serde_json::json!(["english"]));
        assert_eq!(info["source"]["site"], "e-hentai");
        assert_eq!(info["source"]["gid"], 2484076);
        assert_eq!(info["source"]["token"], "da5d3e680c");
        assert_eq!(info["category"], "manga");
    }
}
