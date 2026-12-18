//! One row of the download list, shared between the window and its worker.

use crate::config::{data_dir, write_atomic};
use crate::sites::Site;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The original's progress states (update_pbar: INITIATED / reading /
/// downloading / done / paused), plus a failure state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Queued,
    Reading,
    Downloading,
    Packing,
    Paused,
    Done,
    Failed,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Queued => "Waiting",
            Status::Reading => "Reading…",
            Status::Downloading => "Downloading",
            Status::Packing => "Zipping…",
            Status::Paused => "Paused",
            Status::Done => "Done",
            Status::Failed => "Failed",
        }
    }
    pub fn is_active(self) -> bool {
        matches!(self, Status::Reading | Status::Downloading | Status::Packing)
    }
}

/// What gets saved to tasks.json and exported/imported.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskRecord {
    pub url: String,
    pub site: Option<Site>,
    pub title: String,
    pub status: Status,
    pub total: u32,
    pub done: u32,
    pub bytes: u64,
    pub folder: String,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub added: u64,
    /// Gallery details and tags, saved when the gallery is read (used by the
    /// LANraragi export). Missing for tasks from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<crate::sites::GalleryMeta>,
    // List-only marks (they never change the downloaded files):
    /// Group shown as a header in the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u64>,
    /// Kept at the top of the list (or of its group).
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// Can't be removed or deleted until unlocked.
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    /// Colour label, an index into the menu's colour dots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl TaskRecord {
    /// A new, empty record for `url`.
    pub fn new(url: String, site: Option<Site>) -> TaskRecord {
        TaskRecord {
            title: url.clone(),
            url,
            site,
            status: Status::Queued,
            total: 0,
            done: 0,
            bytes: 0,
            folder: String::new(),
            error: String::new(),
            added: crate::util::unix_now(),
            meta: None,
            group: None,
            pinned: false,
            locked: false,
            color: None,
            comment: String::new(),
        }
    }
}

pub struct TaskState {
    pub rec: TaskRecord,
    /// Encoded thumbnail bytes (webp/jpg/png); the window decodes them.
    pub thumb: Option<Vec<u8>>,
    pub thumb_version: u32,
}

pub struct Task {
    pub uid: u64,
    pub state: Mutex<TaskState>,
    pub cancel: AtomicBool,
    pub pause: AtomicBool,
    pub running: AtomicBool,
    pub bytes_live: AtomicU64,
}

pub type TaskRef = Arc<Task>;

impl Task {
    pub fn new(uid: u64, rec: TaskRecord) -> TaskRef {
        Arc::new(Task {
            uid,
            bytes_live: AtomicU64::new(rec.bytes),
            state: Mutex::new(TaskState { rec, thumb: None, thumb_version: 0 }),
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            running: AtomicBool::new(false),
        })
    }

    pub fn snapshot(&self) -> TaskRecord {
        let mut r = self.state.lock().unwrap().rec.clone();
        r.bytes = self.bytes_live.load(Ordering::Relaxed);
        r
    }

    pub fn status(&self) -> Status {
        self.state.lock().unwrap().rec.status
    }

    pub fn set_status(&self, s: Status) {
        self.state.lock().unwrap().rec.status = s;
    }

    pub fn update(&self, f: impl FnOnce(&mut TaskRecord)) {
        f(&mut self.state.lock().unwrap().rec);
    }
}

pub fn tasks_path() -> std::path::PathBuf {
    data_dir().join("tasks.json")
}

/// Where a gallery's cover is cached (so the list keeps its pictures after a restart).
pub fn thumb_path(url: &str) -> std::path::PathBuf {
    // FNV-1a: stable across builds, unlike std's hasher.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in crate::sites::canonical(url).bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    data_dir().join("thumbs").join(format!("{h:016x}.img"))
}

pub fn save_records(path: &std::path::Path, records: &[TaskRecord]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(records).unwrap_or_else(|_| "[]".into());
    write_atomic(path, text.as_bytes())
}

pub fn load_records(path: &std::path::Path) -> Vec<TaskRecord> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    if let Ok(v) = serde_json::from_str::<Vec<TaskRecord>>(&text) {
        return v;
    }
    // Plain text list of links (one per line) is accepted for import too.
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| TaskRecord::new(l.to_string(), crate::sites::detect(l)))
        .collect()
}
