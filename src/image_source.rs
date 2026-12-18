// The first real `ImageSource`: the seam the adapter has always needed and never
// had. MECHANICS §3 records that the original Python app does not really parse
// the site — it pretends to be a browser, runs hitomi.la's own `common.js` in a
// JS engine and asks the engine for the image list. A native Rust binary has no
// JS engine, and this box has no way out to the network (`web_site_open` reports
// `engine_missing`; `native_shell_run` is refused at consent). So the honest
// offline implementation is a *parser over recorded payloads*.
//
// `RecordedGalleryBlock` satisfies the trait two ways, in this order:
//
//   1. a payload handed in directly (`payload`), which is how a test or a saved
//      capture feeds it;
//   2. a directory of recorded pages (`dir`), holding `galleryblock/<id>.html`
//      files — the shape `GALLERY_BLOCK_DIR` and `GALLERY_BLOCK_EXT` in
//      `src/lib.rs` name, so the two halves of the port agree on a file layout.
//
// The parser is deliberately forgiving and std-only (the workspace has an empty
// `[dependencies]` on purpose: offline, no registry). It scans for JSON objects
// and reads the three fields an image needs. It does not care about the
// `<!--` / `-->` comment wrapper a gallery block is usually served inside, and it
// does not care about key order, extra keys, or whitespace.
//
// Observed vs inferred, stated plainly: the *file names and URL shapes* come from
// the extracted site config (`app/analysis/site-config.md`). The *field names*
// `url`, `h` and `n` are an inference from the same recorded material plus the
// shape the ported code expects (`ImageRef { hash, filename, file_no }`); the
// parser also accepts `filename`, `hash` and `file_no` so either spelling works.
// Nothing here has been checked against a live gallery, because nothing here can
// reach one.

use crate::core::adapter::{AdapterError, ImageSource};
use crate::core::ImageRef;
use std::path::PathBuf;

/// An `ImageSource` that reads recorded gallery-block pages instead of the network.
#[derive(Debug, Clone, Default)]
pub struct RecordedGalleryBlock {
    /// Directory of recorded `galleryblock/<id>.html` pages, if any.
    pub dir: Option<PathBuf>,
    /// A payload handed in directly, which wins over `dir` when non-empty.
    pub payload: Option<String>,
    /// Every `(canonical_url, referer)` pair this source was asked about, in order.
    /// The adapter's own tests use the same trick, so a caller can assert on it.
    pub calls: Vec<(String, String)>,
}

impl RecordedGalleryBlock {
    /// Empty: no payload, no directory, no calls recorded yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed it one payload directly (tests, saved captures).
    pub fn with_payload(payload: &str) -> Self {
        Self {
            dir: None,
            payload: Some(payload.to_string()),
            calls: Vec::new(),
        }
    }

    /// Read `<dir>/<id>.html`, where `<id>` is the gallery id taken from the URL.
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            payload: None,
            calls: Vec::new(),
        }
    }

    /// The gallery id at the end of a canonical URL: last path segment, without
    /// any `?query`, `#fragment` or trailing `.html`.
    pub fn gallery_id(url: &str) -> Option<&str> {
        let last = url.rsplit('/').next()?.trim_end_matches('/');
        let last = last.split(['?', '#']).next().unwrap_or(last);
        // Only a real `<id>.html` counts. Anything else — a bare word, an empty
        // string, a lone ".html" — is "no id", not "whatever the last bit was".
        match last.strip_suffix(".html") {
            Some(id) if !id.is_empty() => Some(id),
            Some(_) => None,
            None => None,
        }
    }

    /// Where the text for this URL comes from, or `NoData` when there is nothing
    /// recorded for it. Never panics: a missing file and an unreadable file are
    /// both "no data", which is what the original logs before moving on.
    fn text_for(&self, canonical_url: &str) -> Result<String, AdapterError> {
        if let Some(p) = &self.payload {
            if !p.is_empty() {
                return Ok(p.clone());
            }
        }
        let dir = match &self.dir {
            Some(d) => d,
            None => return Err(AdapterError::NoData),
        };
        let id = Self::gallery_id(canonical_url).ok_or(AdapterError::NoData)?;
        let path = dir.join(format!("{id}.html"));
        std::fs::read_to_string(&path).map_err(|_| AdapterError::NoData)
    }

    /// Every image entry in a gallery-block payload, in the order they appear.
    /// Entries with a missing field or a hash the ported code would reject are
    /// skipped rather than reported: the original simply shows fewer images.
    pub fn parse(text: &str) -> Vec<ImageRef> {
        let bytes = text.as_bytes();
        let mut out: Vec<ImageRef> = Vec::new();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] != b'{' {
                i += 1;
                continue;
            }
            let (pairs, next) = read_object(bytes, i);
            i = if next > i { next } else { i + 1 };

            let mut hash: Option<String> = None;
            let mut filename: Option<String> = None;
            let mut file_no: Option<u32> = None;
            for (key, value) in &pairs {
                match key.as_str() {
                    "h" | "hash" => hash = Some(value.clone()),
                    "url" | "filename" => filename = Some(value.clone()),
                    "n" | "file_no" => file_no = value.parse::<u32>().ok(),
                    _ => {}
                }
            }
            if let (Some(hash), Some(filename)) = (hash, filename) {
                let entry = ImageRef {
                    hash,
                    filename,
                    file_no: file_no.unwrap_or(0),
                };
                if entry.checked().is_ok() {
                    out.push(entry);
                }
            }
        }
        out
    }
}

impl ImageSource for RecordedGalleryBlock {
    fn fetch_image_list(
        &mut self,
        canonical_url: &str,
        referer: &str,
    ) -> Result<Vec<ImageRef>, AdapterError> {
        self.calls
            .push((canonical_url.to_string(), referer.to_string()));
        let text = self.text_for(canonical_url)?;
        let images = Self::parse(&text);
        if images.is_empty() {
            Err(AdapterError::NoData)
        } else {
            Ok(images)
        }
    }
}

/// Skip whitespace. Returns the index of the first non-whitespace byte.
fn skip_whitespace(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

/// Read one JSON string starting at the `"` at `i`. Returns the text and the
/// index just past the closing quote. Handles `\"`, `\\`, `\/`, the short
/// escapes and `\uXXXX`. Returns `None` on an unterminated or invalid string.
fn read_string(bytes: &[u8], mut i: usize) -> Option<(String, usize)> {
    if *bytes.get(i)? != b'"' {
        return None;
    }
    i += 1;
    let mut out = String::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((out, i + 1)),
            b'\\' => {
                let escape = *bytes.get(i + 1)?;
                match escape {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let mut code: u32 = 0;
                        for step in 1..=4 {
                            let digit = *bytes.get(i + step)?;
                            let value = match digit {
                                b'0'..=b'9' => (digit - b'0') as u32,
                                b'a'..=b'f' => (digit - b'a' + 10) as u32,
                                b'A'..=b'F' => (digit - b'A' + 10) as u32,
                                _ => return None,
                            };
                            code = code * 16 + value;
                        }
                        out.push(char::from_u32(code)?);
                        i += 4;
                    }
                    _ => return None,
                }
                i += 2;
            }
            _ => {
                // Copy one UTF-8 character (a byte plus any continuations).
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] & 0xC0 == 0x80 {
                    i += 1;
                }
                out.push_str(std::str::from_utf8(&bytes[start..i]).ok()?);
            }
        }
    }
    None
}

/// Read one JSON object starting at the `{` at `start`. Returns its key/value
/// pairs (values as text) and the index just past the closing `}`. Nested
/// objects and arrays are walked past, not flattened, so a stray structure in
/// the payload cannot confuse the three fields we care about.
fn read_object(bytes: &[u8], start: usize) -> (Vec<(String, String)>, usize) {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut i = start + 1;
    loop {
        i = skip_whitespace(bytes, i);
        let Some(&c) = bytes.get(i) else { break };
        match c {
            b'}' => {
                i += 1;
                break;
            }
            b'"' => {
                let Some((key, after_key)) = read_string(bytes, i) else {
                    break;
                };
                let colon = skip_whitespace(bytes, after_key);
                if bytes.get(colon).copied() != Some(b':') {
                    i = after_key;
                    continue;
                }
                let value_start = skip_whitespace(bytes, colon + 1);
                match bytes.get(value_start).copied() {
                    Some(b'"') => match read_string(bytes, value_start) {
                        Some((value, after_value)) => {
                            pairs.push((key, value));
                            i = after_value;
                        }
                        None => break,
                    },
                    Some(b'{') => {
                        let (_, after_nested) = read_object(bytes, value_start);
                        i = after_nested;
                    }
                    Some(b'[') => {
                        i = skip_array(bytes, value_start);
                    }
                    _ => {
                        // A number or other bare literal: read to the next delimiter.
                        let mut end = value_start;
                        while end < bytes.len() && !matches!(bytes[end], b',' | b'}' | b']') {
                            end += 1;
                        }
                        let text = String::from_utf8_lossy(&bytes[value_start..end])
                            .trim()
                            .to_string();
                        pairs.push((key, text));
                        i = end;
                    }
                }
            }
            b'{' => {
                let (_, after_nested) = read_object(bytes, i);
                i = after_nested;
            }
            b'[' => {
                i = skip_array(bytes, i);
            }
            _ => i += 1,
        }
    }
    (pairs, i)
}

/// Walk past a `[` … `]` run, respecting nested brackets and quoted text.
fn skip_array(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'"' => match read_string(bytes, i) {
                Some((_, after)) => {
                    i = after;
                    continue;
                }
                None => break,
            },
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    // `get_imgs` is a `Downloader` trait method, so the trait itself has to be
    // in scope for the call in `works_as_the_adapter_s_image_source` to resolve.
    use crate::core::adapter::Downloader;
    use crate::core::adapter::DownloaderHitomi;

    /// The shape a gallery block is served in: a JSON array inside an HTML
    /// comment. Key order and extra keys are both left to chance here.
    const PAYLOAD: &str = "<!--[{\"n\":2,\"url\":\"0123456789abcdef0123456789abcdef.webp\",\"\
h\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"},{\"\
h\":\"abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789\",\
\"url\":\"abcdef0123456789abcdef0123456789abcdef.webp\",\"n\":1,\"extra\":\"x\"}]-->";

    const GOOD_HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn reads_every_entry_in_the_order_the_payload_has_them() {
        let images = RecordedGalleryBlock::parse(PAYLOAD);
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].filename, "0123456789abcdef0123456789abcdef.webp");
        assert_eq!(images[0].hash, GOOD_HASH);
        assert_eq!(images[0].file_no, 2);
        assert_eq!(images[1].file_no, 1);
    }

    #[test]
    fn skips_an_entry_whose_hash_the_ported_code_would_reject() {
        // Right length, wrong characters: `ImageRef::checked` refuses it, so the
        // entry disappears instead of becoming a URL nothing can fetch.
        let payload = format!(r#"[{{"url":"x.webp","h":"{}", "n":1}}"#, "z".repeat(64));
        assert!(RecordedGalleryBlock::parse(&payload).is_empty());
    }

    #[test]
    fn junk_is_no_data_and_never_a_panic() {
        let mut source = RecordedGalleryBlock::with_payload("not json at all <<<>>>");
        assert!(matches!(
            source.fetch_image_list("https://hitomi.la/galleries/1.html", ""),
            Err(AdapterError::NoData)
        ));
    }

    #[test]
    fn records_every_call_it_is_asked_about() {
        let mut source = RecordedGalleryBlock::with_payload(PAYLOAD);
        let _ = source.fetch_image_list("https://hitomi.la/galleries/1.html", "https://hitomi.la/");
        let _ = source.fetch_image_list("https://hitomi.la/galleries/2.html", "");
        assert_eq!(source.calls.len(), 2);
        assert_eq!(source.calls[0].0, "https://hitomi.la/galleries/1.html");
        assert_eq!(source.calls[0].1, "https://hitomi.la/");
        assert_eq!(source.calls[1].1, "");
    }

    #[test]
    fn nothing_recorded_is_no_data() {
        let mut source = RecordedGalleryBlock::new();
        assert!(matches!(
            source.fetch_image_list("https://hitomi.la/galleries/1.html", ""),
            Err(AdapterError::NoData)
        ));
        assert_eq!(source.calls.len(), 1);
    }

    #[test]
    fn gallery_ids_come_from_the_end_of_the_url() {
        assert_eq!(
            RecordedGalleryBlock::gallery_id("https://hitomi.la/galleries/1234567.html"),
            Some("1234567")
        );
        assert_eq!(
            RecordedGalleryBlock::gallery_id("https://hitomi.la/galleries/1234567.html#a"),
            Some("1234567")
        );
        assert_eq!(RecordedGalleryBlock::gallery_id("nonsense"), None);
    }

    #[test]
    fn reads_a_recorded_file_out_of_a_directory() {
        let dir = std::env::temp_dir().join(format!(
            "hitomi-image-source-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("7654321.html");
        std::fs::write(&path, format!(r#"[{{"url":"a.webp","h":"{GOOD_HASH}","n":1}}]"#)).ok();
        let mut source = RecordedGalleryBlock::with_dir(dir.clone());
        let images = source.fetch_image_list("https://hitomi.la/galleries/7654321.html", "");
        assert_eq!(images.ok().map(|v| v.len()), Some(1));
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn works_as_the_adapter_s_image_source() {
        // The whole point: this type must satisfy the trait the adapter already
        // calls, with no changes to the adapter at all.
        let mut source = RecordedGalleryBlock::with_payload(PAYLOAD);
        let adapter = DownloaderHitomi::default();
        let settings = crate::core::adapter::Settings {
            server: "hitomi".to_string(),
            ..Default::default()
        };
        let images = adapter
            .get_imgs(
                "https://hitomi.la/galleries/1.html",
                &settings,
                &mut source,
            )
            .expect("the recorded payload should give the adapter its images");
        assert_eq!(images.len(), 2);
        assert_eq!(source.calls.len(), 1);
        assert_eq!(source.calls[0].1, "https://hitomi.la/");
    }
}