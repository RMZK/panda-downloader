//! Site readers: turn a pasted link into a gallery (title + list of files).
//!
//! The original app ran hitomi.la's own `gg.js`/`common.js` inside an embedded
//! JavaScript interpreter (js2py) to find the image servers. Here the same rule
//! is implemented natively: `gg.js` is downloaded and its switch table parsed,
//! then the address is built exactly like `common.js` builds it. See
//! MECHANICS.md §7 for the formulas.

use crate::config::{ImageFormat, Settings};
use crate::net::{Net, NetError};
use crate::util::{ext_of, html_unescape};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

pub const DOMAIN2: &str = "gold-usergeneratedcontent.net";
pub const HITOMI_REFERER: &str = "https://hitomi.la/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Site {
    Hitomi,
    EHentai,
    Direct,
}

impl Site {
    pub fn label(self) -> &'static str {
        match self {
            Site::Hitomi => "hitomi.la",
            Site::EHentai => "E(x)Hentai",
            Site::Direct => "file",
        }
    }
}

/// Where one page/file comes from.
#[derive(Clone, Debug)]
pub enum Source {
    /// Final file address.
    Url(String),
    /// An E-Hentai viewer page that still has to be opened to find the image.
    EhPage(String),
}

#[derive(Clone, Debug)]
pub struct FileItem {
    pub source: Source,
    /// Fallback addresses tried in order when the first one fails.
    pub alt: Vec<String>,
    /// Name the gallery gives this file (without folder).
    pub original_name: String,
    /// Extension the saved file gets.
    pub ext: String,
    pub referer: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Gallery {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub groups: Vec<String>,
    pub kind: String,
    pub language: String,
    pub tags: Vec<String>,
    pub url: String,
    pub files: Vec<FileItem>,
    pub thumb_url: Option<String>,
    pub thumb_referer: Option<String>,
    /// Save the single file directly in the download folder (direct links).
    pub single: bool,
}

/// What a gallery is, kept with its task (tasks.json) so tags can be exported
/// later (LANraragi) without asking the site again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GalleryMeta {
    pub title: String,
    /// "e-hentai", "exhentai" or "hitomi".
    pub site: String,
    pub gid: String,
    /// E-Hentai gallery token (empty for hitomi.la).
    pub token: String,
    /// "doujinshi", "manga", "artist cg", …
    pub category: String,
    pub url: String,
    /// Namespace → tags, e.g. "female" → ["glasses"], "artist" → ["moebius"].
    pub tags: std::collections::BTreeMap<String, Vec<String>>,
}

impl Gallery {
    pub fn meta(&self) -> GalleryMeta {
        let mut tags: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        let mut add = |ns: &str, v: &str| {
            let v = v.trim().to_lowercase();
            if v.is_empty() {
                return;
            }
            // E-Hentai calls the miscellaneous namespace "other"; EZE files use "misc".
            let ns = match ns.trim().to_lowercase().as_str() {
                "" | "other" | "misc" => "misc".to_string(),
                "f" => "female".to_string(),
                "m" => "male".to_string(),
                "a" => "artist".to_string(),
                "g" => "group".to_string(),
                "p" | "series" => "parody".to_string(),
                "c" => "character".to_string(),
                "l" => "language".to_string(),
                x => x.to_string(),
            };
            let list = tags.entry(ns).or_default();
            if !list.contains(&v) {
                list.push(v);
            }
        };
        for t in &self.tags {
            match t.split_once(':') {
                Some((ns, v)) => add(ns, v),
                None => add("misc", t),
            }
        }
        for a in &self.artists {
            add("artist", a);
        }
        for g in &self.groups {
            add("group", g);
        }
        if !self.language.is_empty() {
            add("language", &self.language);
        }
        let (site, gid, token) = match detect(&self.url) {
            Some(Site::EHentai) => {
                let (base, gid, token) = eh_parse(&self.url).unwrap_or_default();
                (if base.contains("exhentai") { "exhentai" } else { "e-hentai" }.to_string(), gid, token)
            }
            Some(Site::Hitomi) => ("hitomi".to_string(), self.id.clone(), String::new()),
            _ => (String::new(), self.id.clone(), String::new()),
        };
        GalleryMeta { title: self.title.clone(), site, gid, token, category: self.kind.clone(), url: self.url.clone(), tags }
    }
}

/// Only the gallery's details and tags (no page list): used when exporting a
/// task that was downloaded before details were kept.
pub fn read_meta(input: &str, settings: &Settings, net: &Net) -> Result<GalleryMeta, String> {
    match detect(input) {
        Some(Site::Hitomi) => hitomi_read(input, settings, net, &|_| {}).map(|g| g.meta()),
        Some(Site::EHentai) => {
            let (base, gid, token) = eh_parse(input).ok_or("Not an E-Hentai gallery link")?;
            let url = format!("{base}/g/{gid}/{token}/");
            let html = net.get_text(&url, None).map_err(|e| format!("gallery page: {e}"))?;
            let head = eh_head(&html)?;
            let g = Gallery {
                id: gid,
                title: head.title,
                artists: head.artists,
                groups: head.groups,
                kind: head.kind,
                language: head.language,
                tags: head.tags,
                url,
                ..Default::default()
            };
            Ok(g.meta())
        }
        _ => Err("Direct file links have no gallery details or tags".into()),
    }
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

/// Which reader handles this text, if any (original: constants.isValidURL).
pub fn detect(input: &str) -> Option<Site> {
    let s = input.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    if s.chars().all(|c| c.is_ascii_digit()) && s.len() <= 9 {
        return Some(Site::Hitomi);
    }
    let lower = s.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    let host = lower.split('/').nth(2).unwrap_or("");
    if host == "hitomi.la" || host.ends_with(".hitomi.la") {
        return hitomi_id(s).map(|_| Site::Hitomi);
    }
    if host.ends_with("e-hentai.org") || host.ends_with("exhentai.org") {
        return eh_parse(s).map(|_| Site::EHentai);
    }
    Some(Site::Direct)
}

/// Canonical form of a link, used to spot duplicates in the list.
pub fn canonical(input: &str) -> String {
    let s = input.trim();
    match detect(s) {
        Some(Site::Hitomi) => format!("https://hitomi.la/galleries/{}.html", hitomi_id(s).unwrap_or_default()),
        Some(Site::EHentai) => {
            let (base, gid, token) = eh_parse(s).unwrap_or_default();
            format!("{base}/g/{gid}/{token}/")
        }
        _ => s.to_string(),
    }
}

pub fn read(input: &str, settings: &Settings, net: &Net, log: &dyn Fn(String)) -> Result<Gallery, String> {
    match detect(input) {
        Some(Site::Hitomi) => hitomi_read(input, settings, net, log),
        Some(Site::EHentai) => eh_read(input, net, log),
        Some(Site::Direct) => Ok(direct_read(input)),
        None => Err("Not a link this app understands. Paste a hitomi.la or e-hentai.org gallery link, a gallery number, or a direct file link.".into()),
    }
}

// ------------------------------------------------------------------ hitomi.la

/// Gallery number from any hitomi.la page address (gallery, reader, galleries/).
pub fn hitomi_id(input: &str) -> Option<String> {
    static BARE: OnceLock<Regex> = OnceLock::new();
    static HTML: OnceLock<Regex> = OnceLock::new();
    static PATH: OnceLock<Regex> = OnceLock::new();
    let s = input.trim();
    if re(&BARE, r"^\d{1,9}$").is_match(s) {
        return Some(s.to_string());
    }
    let path = s.split(['?', '#']).next().unwrap_or(s);
    // ".../title-language-123456.html", "/reader/123456.html", "/galleries/123456.html"
    if let Some(c) = re(&HTML, r"(\d+)\.html$").captures(path) {
        return Some(c[1].to_string());
    }
    // "/galleries/123456/" style
    re(&PATH, r"/(?:galleries|reader)/(\d+)").captures(path).map(|c| c[1].to_string())
}

/// The parsed `gg.js` table: `m(g)` gives 0/1/… per shard number, `b` the path prefix.
#[derive(Clone, Debug, Default)]
pub struct Gg {
    pub default: u32,
    pub cases: HashMap<u32, u32>,
    pub b: String,
}

impl Gg {
    pub fn parse(js: &str) -> Result<Gg, String> {
        static DEF: OnceLock<Regex> = OnceLock::new();
        static TOK: OnceLock<Regex> = OnceLock::new();
        static B: OnceLock<Regex> = OnceLock::new();
        let default = re(&DEF, r"var\s+o\s*=\s*(\d+)")
            .captures(js)
            .and_then(|c| c[1].parse().ok())
            .ok_or("gg.js: no default value (var o = …)")?;
        let mut cases = HashMap::new();
        let mut pending: Vec<u32> = Vec::new();
        for c in re(&TOK, r"case\s+(\d+)\s*:|o\s*=\s*(\d+)\s*;\s*break").captures_iter(js) {
            if let Some(n) = c.get(1) {
                if let Ok(v) = n.as_str().parse() {
                    pending.push(v);
                }
            } else if let Some(v) = c.get(2).and_then(|v| v.as_str().parse().ok()) {
                for k in pending.drain(..) {
                    cases.insert(k, v);
                }
            }
        }
        let b = re(&B, r#"b\s*:\s*['"]([^'"]*)['"]"#)
            .captures(js)
            .map(|c| c[1].to_string())
            .ok_or("gg.js: no path prefix (b: '…')")?;
        if cases.is_empty() {
            return Err("gg.js: switch table is empty".into());
        }
        Ok(Gg { default, cases, b })
    }

    pub fn m(&self, g: u32) -> u32 {
        *self.cases.get(&g).unwrap_or(&self.default)
    }

    /// `gg.s(hash)`: last hex digit followed by the two before it, read as hex.
    pub fn s(hash: &str) -> Option<u32> {
        let n = hash.len();
        if n < 3 || !hash.is_ascii() {
            return None;
        }
        let digits = format!("{}{}", &hash[n - 1..], &hash[n - 3..n - 1]);
        u32::from_str_radix(&digits, 16).ok()
    }

    /// Full-size image address (common.js url_from_url_from_hash with dir webp/avif).
    pub fn image_url(&self, hash: &str, format: ImageFormat) -> Option<String> {
        let g = Gg::s(hash)?;
        let (letter, ext) = match format {
            ImageFormat::Webp => ('w', "webp"),
            ImageFormat::Avif => ('a', "avif"),
        };
        Some(format!("https://{letter}{}.{DOMAIN2}/{}{g}/{hash}.{ext}", 1 + self.m(g), self.b))
    }

    /// List thumbnail (common.js with base "tn", dir webpbigtn).
    pub fn thumb_url(&self, hash: &str) -> Option<String> {
        let g = Gg::s(hash)?;
        let n = hash.len();
        let sub = format!("{}tn", (b'a' + self.m(g) as u8) as char);
        Some(format!(
            "https://{sub}.{DOMAIN2}/webpbigtn/{}/{}/{hash}.webp",
            &hash[n - 1..],
            &hash[n - 3..n - 1]
        ))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HitomiInfo {
    id: serde_json::Value,
    title: String,
    japanese_title: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    language: Option<String>,
    artists: Option<Vec<HashMap<String, serde_json::Value>>>,
    groups: Option<Vec<HashMap<String, serde_json::Value>>>,
    tags: Option<Vec<HashMap<String, serde_json::Value>>>,
    parodys: Option<Vec<HashMap<String, serde_json::Value>>>,
    characters: Option<Vec<HashMap<String, serde_json::Value>>>,
    files: Vec<HitomiFile>,
    video: Option<String>,
    videofilename: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HitomiFile {
    name: String,
    hash: String,
    hasavif: serde_json::Value,
}

fn names(list: &Option<Vec<HashMap<String, serde_json::Value>>>, key: &str) -> Vec<String> {
    list.iter()
        .flatten()
        .filter_map(|m| m.get(key).and_then(|v| v.as_str()).map(str::to_string))
        .collect()
}

fn truthy(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        serde_json::Value::String(s) => !s.is_empty() && s != "0",
        _ => false,
    }
}

fn hitomi_read(input: &str, settings: &Settings, net: &Net, log: &dyn Fn(String)) -> Result<Gallery, String> {
    let id = hitomi_id(input).ok_or("Could not find a gallery number in the link")?;
    let gg_js = net
        .get_text(&format!("https://ltn.{DOMAIN2}/gg.js"), Some(HITOMI_REFERER))
        .map_err(|e| format!("gg.js: {e}"))?;
    let gg = Gg::parse(&gg_js)?;
    log(format!("gg.js: {} shard rules, default {}, b = {}", gg.cases.len(), gg.default, gg.b));

    let js = net
        .get_text(&format!("https://ltn.{DOMAIN2}/galleries/{id}.js"), Some(HITOMI_REFERER))
        .map_err(|e| match e {
            NetError::Status(404) => format!("Gallery {id} does not exist (404)"),
            e => format!("gallery info: {e}"),
        })?;
    let json = js.find('{').map(|i| &js[i..]).ok_or("gallery info: no JSON")?;
    let json = json.trim_end().trim_end_matches(';');
    let info: HitomiInfo = serde_json::from_str(json).map_err(|e| format!("gallery info: {e}"))?;

    let kind = info.kind.clone().unwrap_or_default();
    let mut tags = Vec::new();
    for t in info.tags.iter().flatten() {
        let Some(name) = t.get("tag").and_then(|v| v.as_str()) else { continue };
        let prefix = if t.get("female").map(truthy).unwrap_or(false) {
            "female:"
        } else if t.get("male").map(truthy).unwrap_or(false) {
            "male:"
        } else {
            ""
        };
        tags.push(format!("{prefix}{name}"));
    }
    for p in names(&info.parodys, "parody") {
        tags.push(format!("parody:{p}"));
    }
    for c in names(&info.characters, "character") {
        tags.push(format!("character:{c}"));
    }

    let mut files = Vec::new();
    if kind == "anime" {
        if let Some(v) = info.video.as_ref().filter(|v| !v.is_empty()) {
            let url = if v.starts_with("//") { format!("https:{v}") } else { v.clone() };
            let name = info.videofilename.clone().unwrap_or_else(|| "video.mp4".into());
            files.push(FileItem {
                ext: ext_of(&name).unwrap_or_else(|| "mp4".into()),
                source: Source::Url(url),
                alt: vec![],
                original_name: name,
                referer: Some(HITOMI_REFERER.into()),
            });
        }
    }
    if files.is_empty() {
        for f in &info.files {
            let want = if settings.image_format == ImageFormat::Avif && !truthy(&f.hasavif) {
                ImageFormat::Webp
            } else {
                settings.image_format
            };
            let Some(url) = gg.image_url(&f.hash, want) else { continue };
            let other = if want == ImageFormat::Webp { ImageFormat::Avif } else { ImageFormat::Webp };
            let alt = if truthy(&f.hasavif) || other == ImageFormat::Webp {
                gg.image_url(&f.hash, other).into_iter().collect()
            } else {
                vec![]
            };
            files.push(FileItem {
                ext: if want == ImageFormat::Webp { "webp".into() } else { "avif".into() },
                source: Source::Url(url),
                alt,
                original_name: f.name.clone(),
                referer: Some(HITOMI_REFERER.into()),
            });
        }
    }
    let thumb_url = info.files.first().and_then(|f| gg.thumb_url(&f.hash));
    let id_text = match &info.id {
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) if !s.is_empty() => s.clone(),
        _ => id.clone(),
    };
    let title = if info.title.trim().is_empty() {
        info.japanese_title.clone().unwrap_or_else(|| format!("Gallery {id_text}"))
    } else {
        info.title.clone()
    };
    Ok(Gallery {
        id: id_text.clone(),
        title,
        artists: names(&info.artists, "artist"),
        groups: names(&info.groups, "group"),
        kind,
        language: info.language.clone().unwrap_or_default(),
        tags,
        url: format!("https://hitomi.la/galleries/{id_text}.html"),
        files,
        thumb_url,
        thumb_referer: Some(HITOMI_REFERER.into()),
        single: false,
    })
}

// ------------------------------------------------------------------ E-Hentai

/// (base, gid, token) from a /g/ or /mpv/ link.
pub fn eh_parse(input: &str) -> Option<(String, String, String)> {
    static G: OnceLock<Regex> = OnceLock::new();
    let c = re(&G, r"(?i)^https?://((?:[a-z0-9-]+\.)?(?:e-hentai|exhentai)\.org)/(?:g|mpv)/(\d+)/([0-9a-f]+)")
        .captures(input.trim())?;
    let host = c[1].to_ascii_lowercase();
    let host = if host.ends_with("exhentai.org") { "exhentai.org" } else { "e-hentai.org" };
    Some((format!("https://{host}"), c[2].to_string(), c[3].to_ascii_lowercase()))
}

/// The top of an E-Hentai gallery page: title, length, tags, category, cover.
struct EhHead {
    title: String,
    length: usize,
    tags: Vec<String>,
    artists: Vec<String>,
    groups: Vec<String>,
    language: String,
    kind: String,
    thumb_url: Option<String>,
}

fn eh_head(first: &str) -> Result<EhHead, String> {
    static TITLE: OnceLock<Regex> = OnceLock::new();
    static TITLE_JP: OnceLock<Regex> = OnceLock::new();
    static LEN: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    static CAT: OnceLock<Regex> = OnceLock::new();
    static COVER: OnceLock<Regex> = OnceLock::new();
    if first.trim().is_empty() {
        return Err("ExHentai answered with an empty page: add your login cookies in Settings → Network.".into());
    }
    if first.contains("Your IP address has been temporarily banned") {
        return Err("E-Hentai has temporarily banned this IP address. Try again later.".into());
    }
    if first.contains("This gallery has been removed") || first.contains("Gallery Not Available") {
        return Err("This gallery has been removed or is unavailable.".into());
    }
    let title = re(&TITLE, r#"<h1 id="gn">([^<]*)</h1>"#)
        .captures(first)
        .map(|c| html_unescape(&c[1]))
        .filter(|t| !t.trim().is_empty())
        .or_else(|| re(&TITLE_JP, r#"<h1 id="gj">([^<]*)</h1>"#).captures(first).map(|c| html_unescape(&c[1])))
        .ok_or("Could not read the gallery title (page layout changed?)")?;
    let length: usize = re(&LEN, r">(\d+) pages<").captures(first).and_then(|c| c[1].parse().ok()).unwrap_or(0);

    let mut tags = Vec::new();
    let (mut artists, mut groups, mut language) = (Vec::new(), Vec::new(), String::new());
    for c in re(&TAG, r#"id="td_([^"]+)""#).captures_iter(first) {
        let t = c[1].replace('_', " ");
        // Tags are lowercase; the original shows names capitalised ("[Moebius] …").
        if let Some(a) = t.strip_prefix("artist:") {
            artists.push(title_case(a));
        } else if let Some(g) = t.strip_prefix("group:") {
            groups.push(title_case(g));
        } else if let Some(l) = t.strip_prefix("language:") {
            if l != "translated" && l != "rewrite" && language.is_empty() {
                language = l.to_string();
            }
        }
        tags.push(t);
    }
    let kind = re(&CAT, r#"id="gdc"><div[^>]*>([^<]+)<"#)
        .captures(first)
        .map(|c| html_unescape(c[1].trim()).to_lowercase())
        .unwrap_or_default();
    let thumb_url = re(&COVER, r#"id="gd1"[^>]*>\s*<div[^>]*url\(([^)]+)\)"#)
        .captures(first)
        .map(|c| c[1].trim_matches(['\'', '"']).to_string());
    Ok(EhHead { title, length, tags, artists, groups, language, kind, thumb_url })
}

fn eh_read(input: &str, net: &Net, log: &dyn Fn(String)) -> Result<Gallery, String> {
    static PAGE: OnceLock<Regex> = OnceLock::new();

    let (base, gid, token) = eh_parse(input).ok_or("Not an E-Hentai gallery link (…/g/<number>/<token>/)")?;
    let gallery_url = format!("{base}/g/{gid}/{token}/");
    let first = net.get_text(&gallery_url, None).map_err(|e| format!("gallery page: {e}"))?;
    let EhHead { title, length, tags, artists, groups, language, kind, thumb_url } = eh_head(&first)?;

    // Viewer page links, paged 40 (or more) per gallery page.
    let page_re = re(&PAGE, r#"href="(https?://(?:e-hentai|exhentai)\.org/s/[0-9a-f]+/\d+-(\d+))""#);
    let mut pages: Vec<(usize, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut collect = |html: &str, pages: &mut Vec<(usize, String)>| -> usize {
        let mut added = 0;
        for c in page_re.captures_iter(html) {
            let n: usize = c[2].parse().unwrap_or(0);
            if seen.insert(n) {
                pages.push((n, c[1].to_string()));
                added += 1;
            }
        }
        added
    };
    collect(&first, &mut pages);
    let mut p = 1;
    while (length == 0 || pages.len() < length) && p < 1000 {
        let html = net.get_text(&format!("{gallery_url}?p={p}"), Some(&gallery_url)).map_err(|e| format!("gallery page {p}: {e}"))?;
        if collect(&html, &mut pages) == 0 {
            break;
        }
        p += 1;
    }
    if pages.is_empty() {
        return Err("No pages found in this gallery".into());
    }
    pages.sort_by_key(|(n, _)| *n);
    log(format!("E-Hentai: {} of {} pages listed", pages.len(), length.max(pages.len())));

    let files = pages
        .into_iter()
        .map(|(n, url)| FileItem {
            source: Source::EhPage(url.clone()),
            alt: vec![],
            original_name: format!("{n}.jpg"),
            ext: "jpg".into(),
            referer: Some(url),
        })
        .collect();
    Ok(Gallery {
        id: gid,
        title,
        artists,
        groups,
        kind,
        language,
        tags,
        url: gallery_url.clone(),
        files,
        thumb_url,
        thumb_referer: Some(gallery_url),
        single: false,
    })
}

/// "moebius" → "Moebius", "hiroshi tsuruta" → "Hiroshi Tsuruta".
pub fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Open one E-Hentai viewer page and return (image address, original file name).
pub fn eh_resolve_page(net: &Net, page_url: &str) -> Result<(String, Option<String>), NetError> {
    static IMG: OnceLock<Regex> = OnceLock::new();
    static NAME: OnceLock<Regex> = OnceLock::new();
    let html = net.get_text(page_url, None)?;
    let img = re(&IMG, r#"<img id="img" src="([^"]+)""#)
        .captures(&html)
        .map(|c| html_unescape(&c[1]))
        .ok_or_else(|| NetError::Other("viewer page has no image (layout changed or limit reached)".into()))?;
    if img.contains("509.gif") || img.contains("/509s.gif") {
        return Err(NetError::Other("E-Hentai image limit reached (509). Wait or log in.".into()));
    }
    let name = re(&NAME, r"<div>([^<>]+?\.[A-Za-z0-9]{2,5}) :: \d+ x \d+")
        .captures(&html)
        .map(|c| html_unescape(&c[1]));
    Ok((img, name))
}

// ------------------------------------------------------------------ direct links

fn direct_read(input: &str) -> Gallery {
    let url = input.trim().to_string();
    let path = url.split(['?', '#']).next().unwrap_or(&url);
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("download");
    let last = percent_decode(last);
    let name = if last.is_empty() || last.contains(':') { "download".to_string() } else { last };
    let ext = ext_of(&name).unwrap_or_else(|| "bin".into());
    let is_image = matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp");
    Gallery {
        id: String::new(),
        title: name.clone(),
        kind: "file".into(),
        url: url.clone(),
        files: vec![FileItem { source: Source::Url(url.clone()), alt: vec![], original_name: name, ext, referer: None }],
        thumb_url: if is_image { Some(url) } else { None },
        single: true,
        ..Default::default()
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GG: &str = "'use strict';\ngg = { m: function(g) {\nvar o = 1;\nswitch (g) {\ncase 2390:\ncase 55:\no = 0; break;\n}\nreturn o;\n},\ns: function(h) { var m = /(..)(.)$/.exec(h); return parseInt(m[2]+m[1], 16).toString(10); },\nb: '1797570001/'\n};\n";

    #[test]
    fn gg_parse_and_urls() {
        let gg = Gg::parse(GG).unwrap();
        assert_eq!(gg.default, 1);
        assert_eq!(gg.m(55), 0);
        assert_eq!(gg.m(56), 1);
        assert_eq!(gg.b, "1797570001/");
        // hash ending "…84f": s = "f" + "84" = 0xf84 = 3972
        let h = "96b433969109b31eac74e567cd5d087cfaf1dbb7008958fa15c972baef29284f";
        assert_eq!(Gg::s(h), Some(0xf84));
        assert_eq!(
            gg.image_url(h, ImageFormat::Webp).unwrap(),
            format!("https://w2.gold-usergeneratedcontent.net/1797570001/3972/{h}.webp")
        );
        assert_eq!(
            gg.thumb_url(h).unwrap(),
            format!("https://btn.gold-usergeneratedcontent.net/webpbigtn/f/84/{h}.webp")
        );
    }

    #[test]
    fn ids() {
        assert_eq!(hitomi_id("https://hitomi.la/doujinshi/some-title-english-1234567.html").as_deref(), Some("1234567"));
        assert_eq!(hitomi_id("https://hitomi.la/reader/1234567.html#3").as_deref(), Some("1234567"));
        assert_eq!(hitomi_id("1234567").as_deref(), Some("1234567"));
        assert_eq!(detect("https://e-hentai.org/g/123/abcdef0123/"), Some(Site::EHentai));
        assert_eq!(detect("https://example.com/a.zip"), Some(Site::Direct));
        assert_eq!(detect("hello world"), None);
        assert_eq!(canonical("https://exhentai.org/mpv/9/ab12/"), "https://exhentai.org/g/9/ab12/");
    }
}
