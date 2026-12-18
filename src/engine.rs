//! The worker that downloads one gallery: read → download pages in parallel →
//! info.txt / zip → done. Runs on its own thread; talks back through the
//! shared [`Task`] and a log channel.

use crate::config::{AfterDownload, FileNaming, Settings};
use crate::net::{Net, NetError};
use crate::sites::{self, Gallery, Source};
use crate::task::{Status, TaskRef};
use crate::util::{ext_of, sanitize_filename};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

pub type Repaint = Arc<dyn Fn() + Send + Sync>;

/// Original wrote "N／A" (full-width slash) for missing artist/group.
pub const NA: &str = "N／A";

/// Folder name from the template, e.g. "[{artist}] {title} ({id})".
pub fn format_dir(template: &str, g: &Gallery, site: &str) -> String {
    let join = |v: &Vec<String>| if v.is_empty() { NA.to_string() } else { v.join(", ") };
    let out = template
        .replace("{title}", &g.title)
        .replace("{artist}", &join(&g.artists))
        .replace("{group}", &join(&g.groups))
        .replace("{id}", &g.id)
        .replace("{type}", &g.kind)
        .replace("{language}", &g.language)
        .replace("{site}", site);
    // Drop "()" or "[]" left empty by missing values.
    let out = out.replace("()", "").replace("[]", "");
    sanitize_filename(&out)
}

pub fn file_name(naming: FileNaming, index: usize, total: usize, original: &str, ext: &str) -> String {
    match naming {
        FileNaming::Number => {
            let width = total.to_string().len().max(3);
            format!("{:0width$}.{ext}", index + 1)
        }
        FileNaming::Original => {
            let stem = match original.rfind('.') {
                Some(i) if i > 0 => &original[..i],
                _ => original,
            };
            format!("{}.{ext}", sanitize_filename(stem))
        }
    }
}

pub fn run_task(task: TaskRef, settings: Settings, log_tx: Sender<String>, repaint: Repaint) {
    let uid = task.uid;
    let log = {
        let tx = log_tx.clone();
        move |m: String| {
            let _ = tx.send(format!("[#{uid}] {m}"));
        }
    };
    task.running.store(true, Ordering::SeqCst);
    let result = download(&task, &settings, &log, &repaint);
    match result {
        Ok(folder) => {
            task.update(|r| {
                r.status = Status::Done;
                r.error.clear();
            });
            log("done".into());
            if settings.after_download == AfterDownload::OpenFolder {
                crate::util::open_folder(&folder);
            }
        }
        Err(NetError::Cancelled) => {
            // The window already set Paused (or removed the row).
            if task.status().is_active() {
                task.set_status(Status::Paused);
            }
            log("stopped".into());
        }
        Err(e) => {
            let msg = e.to_string();
            log(format!("FAILED: {msg}"));
            task.update(|r| {
                r.status = Status::Failed;
                r.error = msg;
            });
        }
    }
    task.bytes_live.load(Ordering::Relaxed);
    task.update(|r| r.bytes = task.bytes_live.load(Ordering::Relaxed));
    task.running.store(false, Ordering::SeqCst);
    repaint();
}

fn other(m: impl Into<String>) -> NetError {
    NetError::Other(m.into())
}

fn download(task: &TaskRef, s: &Settings, log: &(dyn Fn(String) + Sync), repaint: &Repaint) -> Result<PathBuf, NetError> {
    let cancelled = || task.cancel.load(Ordering::Relaxed);
    task.set_status(Status::Reading);
    repaint();
    let url = task.state.lock().unwrap().rec.url.clone();
    let net = Net::new(s);
    log(format!("reading {url}"));
    let gallery = sites::read(&url, s, &net, log).map_err(NetError::Other)?;
    if cancelled() {
        return Err(NetError::Cancelled);
    }
    let site = sites::detect(&url).map(|x| x.label()).unwrap_or("");
    log(format!("Title : {}  ({} files)", gallery.title, gallery.files.len()));
    if gallery.files.is_empty() {
        return Err(other("No imgs"));
    }

    let root = PathBuf::from(&s.download_dir);
    let folder = if gallery.single { root.clone() } else { root.join(format_dir(&s.dir_format, &gallery, site)) };
    std::fs::create_dir_all(&folder).map_err(|e| other(format!("cannot create {}: {e}", folder.display())))?;
    let total = gallery.files.len();
    // The list shows the folder name, e.g. "[Moebius] Vision of Arzach (2484076)",
    // like the original's rows.
    let row_title = if gallery.single {
        gallery.title.clone()
    } else {
        folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| gallery.title.clone())
    };
    let meta = if gallery.single { None } else { Some(gallery.meta()) };
    task.update(|r| {
        r.title = row_title.clone();
        r.meta = meta.clone();
        r.total = total as u32;
        r.done = 0;
        r.folder = folder.to_string_lossy().into_owned();
        r.status = Status::Downloading;
        r.error.clear();
    });
    repaint();

    // Thumbnail for the list (best effort).
    if s.show_thumbnails {
        if let Some(t) = &gallery.thumb_url {
            if let Ok(bytes) = net.get_bytes(t, gallery.thumb_referer.as_deref(), 8 * 1024 * 1024) {
                let cache = crate::task::thumb_path(&url);
                if let Some(dir) = cache.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&cache, &bytes);
                let mut st = task.state.lock().unwrap();
                st.thumb = Some(bytes);
                st.thumb_version += 1;
                repaint();
            }
        }
    }

    let next = AtomicUsize::new(0);
    let done = AtomicU32::new(0);
    let failures: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let workers = (s.threads as usize).clamp(1, 16).min(total);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if cancelled() {
                    return;
                }
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= total {
                    return;
                }
                let item = &gallery.files[i];
                let res = fetch_one(&net, s, &gallery, &folder, i, total, item, task, &cancelled);
                match res {
                    Ok(()) => {
                        let d = done.fetch_add(1, Ordering::SeqCst) + 1;
                        task.update(|r| r.done = d);
                        repaint();
                    }
                    Err(NetError::Cancelled) => return,
                    Err(e) => {
                        log(format!("page {} failed: {e}", i + 1));
                        failures.lock().unwrap().push(format!("page {}: {e}", i + 1));
                    }
                }
            });
        }
    });

    if cancelled() {
        return Err(NetError::Cancelled);
    }
    let failures = failures.into_inner().unwrap();
    if !failures.is_empty() {
        return Err(other(format!("{} of {total} files failed (first: {}). Use Retry to resume.", failures.len(), failures[0])));
    }

    if gallery.single {
        // A "file" that is really a web page means the site isn't supported.
        if let Some(item) = gallery.files.first() {
            let path = folder.join(file_name(FileNaming::Original, 0, 1, &item.original_name, &item.ext));
            if looks_like_html(&path) && !matches!(item.ext.as_str(), "html" | "htm") {
                let _ = std::fs::remove_file(&path);
                return Err(other("This link opens a web page, not a file — this site is not supported."));
            }
        }
        return Ok(folder);
    }

    if s.write_info {
        write_info(&folder, &gallery).map_err(|e| other(format!("info.txt: {e}")))?;
    }
    if s.zip_after {
        task.set_status(Status::Packing);
        repaint();
        let zip_path = folder.with_extension(s.zip_extension.trim_start_matches('.'));
        zip_folder(&folder, &zip_path).map_err(|e| other(format!("zip: {e}")))?;
        let _ = std::fs::remove_dir_all(&folder);
        log(format!("packed into {}", zip_path.display()));
        task.update(|r| r.folder = zip_path.to_string_lossy().into_owned());
        return Ok(root);
    }
    Ok(folder)
}

#[allow(clippy::too_many_arguments)]
fn fetch_one(
    net: &Net,
    s: &Settings,
    g: &Gallery,
    folder: &Path,
    i: usize,
    total: usize,
    item: &sites::FileItem,
    task: &TaskRef,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), NetError> {
    let naming = if g.single { FileNaming::Original } else { s.file_naming };
    // Already downloaded (resume after pause/retry)?
    let planned = folder.join(file_name(naming, i, total, &item.original_name, &item.ext));
    if planned.metadata().map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(());
    }
    let (mut urls, mut referer, mut original, mut ext) =
        (Vec::new(), item.referer.clone(), item.original_name.clone(), item.ext.clone());
    match &item.source {
        Source::Url(u) => urls.push(u.clone()),
        Source::EhPage(page) => {
            let (img, name) = sites::eh_resolve_page(net, page)?;
            if let Some(n) = name {
                original = n;
            }
            ext = ext_of(&original).or_else(|| ext_of(&img)).unwrap_or_else(|| "jpg".into());
            referer = Some(page.clone());
            urls.push(img);
        }
    }
    urls.extend(item.alt.iter().cloned());
    let mut last_err = other("no address");
    for (k, url) in urls.iter().enumerate() {
        // Fallback addresses (e.g. avif ↔ webp) carry their own extension.
        let this_ext = if k == 0 { ext.clone() } else { ext_of(url).unwrap_or_else(|| ext.clone()) };
        let dest = folder.join(file_name(naming, i, total, &original, &this_ext));
        if dest.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            return Ok(());
        }
        let progress = |n: u64| {
            task.bytes_live.fetch_add(n, Ordering::Relaxed);
        };
        match net.download_to(url, referer.as_deref(), &dest, cancelled, &progress) {
            Ok(_) => return Ok(()),
            Err(NetError::Cancelled) => return Err(NetError::Cancelled),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn looks_like_html(path: &Path) -> bool {
    use std::io::Read;
    let mut buf = [0u8; 256];
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let n = f.read(&mut buf).unwrap_or(0);
    let head = String::from_utf8_lossy(&buf[..n]).trim_start().to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

/// info.txt, UTF-8 (original: post_processing when txtCheck is on).
pub fn write_info(folder: &Path, g: &Gallery) -> std::io::Result<()> {
    let join = |v: &Vec<String>| if v.is_empty() { NA.to_string() } else { v.join(", ") };
    let text = format!(
        "Title : {}\nArtists : {}\nGroups : {}\nType : {}\nLanguage : {}\nTags : {}\nPages : {}\nURL : {}\n",
        g.title,
        join(&g.artists),
        join(&g.groups),
        if g.kind.is_empty() { NA } else { &g.kind },
        if g.language.is_empty() { NA } else { &g.language },
        g.tags.join(", "),
        g.files.len(),
        g.url
    );
    std::fs::write(folder.join("info.txt"), text.as_bytes())
}

fn zip_folder(folder: &Path, zip_path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let file = std::fs::File::create(zip_path)?;
    let mut zip = zip::ZipWriter::new(file);
    // Images are already compressed: store them, deflate only text.
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let method = if name.ends_with(".txt") { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        let opts = zip::write::SimpleFileOptions::default().compression_method(method);
        zip.start_file(name, opts).map_err(std::io::Error::other)?;
        zip.write_all(&std::fs::read(&p)?)?;
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_and_names() {
        let g = Gallery { id: "42".into(), title: "A: B".into(), ..Default::default() };
        assert_eq!(format_dir("[{artist}] {title} ({id})", &g, "hitomi.la"), "[N／A] A_ B (42)");
        assert_eq!(file_name(FileNaming::Number, 0, 12, "1.jpg", "webp"), "001.webp");
        assert_eq!(file_name(FileNaming::Number, 9, 1200, "1.jpg", "webp"), "0010.webp");
        assert_eq!(file_name(FileNaming::Original, 0, 1, "cover.jpg", "webp"), "cover.webp");
    }
}
