//! Small helpers shared by the engine and the window.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Characters Windows refuses in file names, plus control characters.
/// Applied on every platform so a folder made on Linux copies to Windows.
pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        let bad = matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control();
        out.push(if bad { '_' } else { c });
    }
    // Windows also rejects trailing dots and spaces.
    let trimmed = out.trim().trim_end_matches(['.', ' ']).to_string();
    let mut s = if trimmed.is_empty() { "untitled".to_string() } else { trimmed };
    // Keep paths reasonably short (folder names are capped like the original's MAX_PATH care).
    if s.chars().count() > 150 {
        s = s.chars().take(150).collect::<String>().trim_end().to_string();
    }
    s
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "YYYY-MM-DD HH:MM" (UTC) for a Unix time.
pub fn date_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let s = secs % 86_400;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", s / 3600, (s / 60) % 60)
}

#[test]
fn dates() {
    assert_eq!(date_utc(0), "1970-01-01 00:00");
    assert_eq!(date_utc(1_700_000_000), "2023-11-14 22:13");
    assert_eq!(date_utc(951_782_400), "2000-02-29 00:00");
}

/// "HH:MM:SS" in UTC-free local-agnostic form (seconds of the day), used for log lines.
pub fn clock() -> String {
    let s = unix_now() % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// Folder holding the running executable (for the portable layout).
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Extension of a URL path or file name, lowercased, without the dot.
pub fn ext_of(name: &str) -> Option<String> {
    let base = name.split(['?', '#']).next().unwrap_or(name);
    let last = base.rsplit('/').next().unwrap_or(base);
    let dot = last.rfind('.')?;
    let e = &last[dot + 1..];
    if e.is_empty() || e.len() > 5 || !e.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(e.to_ascii_lowercase())
}

/// Open a folder in the system file manager.
pub fn open_folder(path: &std::path::Path) {
    #[cfg(windows)]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

/// Decode the few HTML entities that show up in gallery titles.
pub fn html_unescape(s: &str) -> String {
    let mut out = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    // Numeric entities like &#12345;
    while let Some(start) = out.find("&#") {
        let rest = &out[start + 2..];
        let Some(end) = rest.find(';') else { break };
        let num = &rest[..end];
        let code = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            num.parse::<u32>().ok()
        };
        match code.and_then(char::from_u32) {
            Some(c) => out.replace_range(start..start + 2 + end + 1, &c.to_string()),
            None => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_filename("a/b:c?. "), "a_b_c_");
        assert_eq!(sanitize_filename("   "), "untitled");
    }

    #[test]
    fn ext() {
        assert_eq!(ext_of("https://x.y/a/b.WEBP?x=1").as_deref(), Some("webp"));
        assert_eq!(ext_of("https://x.y/a/b"), None);
    }

    #[test]
    fn unescape() {
        assert_eq!(html_unescape("A &amp; B &#65;"), "A & B A");
    }
}
