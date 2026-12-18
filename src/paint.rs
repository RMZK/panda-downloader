//! Colours, drawn icons and small custom widgets for the window.
//!
//! Colours were picked from the original's screenshots: a dark slate window,
//! a slightly darker menu/status bar, lavender accent, light-blue row titles.

use eframe::egui::{self, pos2, vec2, Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};

pub const BG: Color32 = Color32::from_rgb(39, 42, 51);
pub const BAR: Color32 = Color32::from_rgb(32, 35, 42);
pub const FIELD: Color32 = Color32::from_rgb(44, 47, 57);
pub const FIELD_STROKE: Color32 = Color32::from_rgb(66, 69, 82);
pub const LINE: Color32 = Color32::from_rgb(50, 53, 63);
pub const TEXT: Color32 = Color32::from_rgb(212, 214, 220);
pub const WEAK: Color32 = Color32::from_rgb(150, 153, 163);
pub const TITLE_BLUE: Color32 = Color32::from_rgb(138, 180, 248);
pub const TRACK: Color32 = Color32::from_rgb(62, 65, 76);
pub const SELECTED: Color32 = Color32::from_rgb(55, 51, 72);
pub const RED: Color32 = Color32::from_rgb(229, 83, 83);
pub const EH_BADGE: Color32 = Color32::from_rgb(110, 18, 24);

fn s(r: Rect) -> f32 {
    r.width().min(r.height()) / 24.0
}

fn p(r: Rect, x: f32, y: f32) -> Pos2 {
    // Map a 24×24 design grid into `r` (centred square).
    let k = s(r);
    let o = r.center() - vec2(12.0 * k, 12.0 * k);
    pos2(o.x + x * k, o.y + y * k)
}

/// Tray with a down arrow (the big download button, status bar speed).
pub fn download_tray(pa: &Painter, r: Rect, c: Color32) {
    let w = 2.2 * s(r);
    let st = Stroke::new(w, c);
    pa.line_segment([p(r, 12.0, 3.0), p(r, 12.0, 15.0)], st);
    pa.line_segment([p(r, 7.0, 10.5), p(r, 12.0, 15.5)], st);
    pa.line_segment([p(r, 17.0, 10.5), p(r, 12.0, 15.5)], st);
    pa.add(Shape::line(vec![p(r, 3.5, 14.0), p(r, 3.5, 20.5), p(r, 20.5, 20.5), p(r, 20.5, 14.0)], st));
}

/// Solid down arrow (status bar).
pub fn down_arrow(pa: &Painter, r: Rect, c: Color32) {
    pa.rect_filled(Rect::from_min_max(p(r, 10.0, 3.0), p(r, 14.0, 13.0)), 0.0, c);
    pa.add(Shape::convex_polygon(vec![p(r, 5.0, 12.0), p(r, 19.0, 12.0), p(r, 12.0, 20.0)], c, Stroke::NONE));
    pa.rect_filled(Rect::from_min_max(p(r, 4.0, 20.5), p(r, 20.0, 22.0)), 0.0, c);
}

/// Two chain links (left of the URL box).
pub fn link(pa: &Painter, r: Rect, c: Color32) {
    let k = s(r);
    let st = Stroke::new(1.8 * k, c);
    for (cx, cy) in [(9.0, 15.0), (15.0, 9.0)] {
        let centre = p(r, cx, cy);
        let a = vec2(3.2, -3.2) * k; // along the 45° axis
        let n = vec2(2.6, 2.6) * k; // across it
        let pts = [centre - a - n, centre + a - n, centre + a + n, centre - a + n];
        pa.add(Shape::closed_line(round_poly(&pts, 2.4 * k), st));
    }
}

fn round_poly(pts: &[Pos2; 4], rad: f32) -> Vec<Pos2> {
    // A rounded quadrilateral as a polyline.
    let mut out = Vec::new();
    for i in 0..4 {
        let prev = pts[(i + 3) % 4];
        let cur = pts[i];
        let next = pts[(i + 1) % 4];
        let d1 = (prev - cur).normalized();
        let d2 = (next - cur).normalized();
        let a = cur + d1 * rad;
        let b = cur + d2 * rad;
        // Quadratic curve from `a` to `b` with the corner as control point.
        for t in 0..=4 {
            let t = t as f32 / 4.0;
            let u = 1.0 - t;
            out.push(pos2(
                u * u * a.x + 2.0 * t * u * cur.x + t * t * b.x,
                u * u * a.y + 2.0 * t * u * cur.y + t * t * b.y,
            ));
        }
    }
    out
}

pub fn play(pa: &Painter, r: Rect, c: Color32) {
    pa.add(Shape::convex_polygon(vec![p(r, 8.5, 6.0), p(r, 18.5, 12.0), p(r, 8.5, 18.0)], c, Stroke::NONE));
}

pub fn pause(pa: &Painter, r: Rect, c: Color32) {
    pa.rect_filled(Rect::from_min_max(p(r, 7.0, 6.0), p(r, 10.5, 18.0)), 1.0, c);
    pa.rect_filled(Rect::from_min_max(p(r, 13.5, 6.0), p(r, 17.0, 18.0)), 1.0, c);
}

pub fn folder(pa: &Painter, r: Rect, c: Color32) {
    pa.add(Shape::convex_polygon(
        vec![p(r, 2.0, 5.0), p(r, 9.0, 5.0), p(r, 11.0, 7.5), p(r, 22.0, 7.5), p(r, 22.0, 20.0), p(r, 2.0, 20.0)],
        c,
        Stroke::NONE,
    ));
}

pub fn search(pa: &Painter, r: Rect, c: Color32) {
    let k = s(r);
    pa.circle_stroke(p(r, 10.0, 10.0), 6.0 * k, Stroke::new(2.2 * k, c));
    pa.line_segment([p(r, 14.5, 14.5), p(r, 20.5, 20.5)], Stroke::new(2.8 * k, c));
}

/// Three lines of decreasing length (sort).
pub fn sort(pa: &Painter, r: Rect, c: Color32) {
    let st = Stroke::new(2.0 * s(r), c);
    pa.line_segment([p(r, 3.0, 7.0), p(r, 21.0, 7.0)], st);
    pa.line_segment([p(r, 3.0, 12.0), p(r, 16.0, 12.0)], st);
    pa.line_segment([p(r, 3.0, 17.0), p(r, 10.0, 17.0)], st);
}

/// Lines of text (log).
pub fn list(pa: &Painter, r: Rect, c: Color32) {
    let st = Stroke::new(2.0 * s(r), c);
    for y in [6.0, 10.5, 15.0, 19.5] {
        pa.line_segment([p(r, 4.0, y), p(r, if y > 18.0 { 14.0 } else { 20.0 }, y)], st);
    }
}

/// Box with a down arrow (row size).
pub fn archive(pa: &Painter, r: Rect, c: Color32, fg: Color32) {
    pa.rect_filled(Rect::from_min_max(p(r, 3.0, 4.0), p(r, 21.0, 21.0)), 2.0 * s(r), c);
    let st = Stroke::new(2.0 * s(r), fg);
    pa.line_segment([p(r, 12.0, 8.0), p(r, 12.0, 16.0)], st);
    pa.line_segment([p(r, 8.5, 12.5), p(r, 12.0, 16.0)], st);
    pa.line_segment([p(r, 15.5, 12.5), p(r, 12.0, 16.0)], st);
}

pub fn chevron(pa: &Painter, r: Rect, c: Color32, left: bool) {
    let st = Stroke::new(2.2 * s(r), c);
    let (a, b) = if left { (15.0, 8.0) } else { (9.0, 16.0) };
    pa.line_segment([p(r, a, 5.0), p(r, b, 12.0)], st);
    pa.line_segment([p(r, b, 12.0), p(r, a, 19.0)], st);
}

pub fn caret_down(pa: &Painter, r: Rect, c: Color32) {
    pa.add(Shape::convex_polygon(vec![p(r, 7.0, 9.5), p(r, 17.0, 9.5), p(r, 12.0, 15.0)], c, Stroke::NONE));
}

/// Square site badge ("E·H", "H", "F") like the original's per-site icons.
pub fn site_badge(pa: &Painter, r: Rect, site: Option<hitomi_downloader::sites::Site>) {
    use hitomi_downloader::sites::Site;
    let (bg, text) = match site {
        Some(Site::EHentai) => (EH_BADGE, "E·H"),
        Some(Site::Hitomi) => (Color32::from_rgb(20, 20, 24), "H"),
        _ => (Color32::from_rgb(80, 84, 96), "F"),
    };
    pa.rect_filled(r, 4.0, bg);
    let size = if text.len() > 2 { r.height() * 0.48 } else { r.height() * 0.62 };
    pa.text(r.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::new(size, egui::FontFamily::Name("bold".into())), Color32::WHITE);
}

/// An icon-only button: hover highlight, returns the response.
pub fn icon_button(ui: &mut Ui, size: f32, tip: &str, draw: impl FnOnce(&Painter, Rect, Color32)) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let c = if resp.hovered() { TEXT } else { Color32::from_rgb(190, 192, 200) };
    if resp.hovered() {
        ui.painter().rect_filled(rect.expand(3.0), 5.0, Color32::from_white_alpha(14));
    }
    draw(ui.painter(), rect, c);
    resp.on_hover_text(tip)
}

/// Lavender pill switch like the original's preference toggles.
pub fn toggle(ui: &mut Ui, on: &mut bool, accent: Color32) -> Response {
    let size = vec2(38.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let bg = if *on { accent } else { Color32::from_rgb(70, 73, 84) };
    ui.painter().rect_filled(rect, rect.height() / 2.0, bg);
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    resp
}

/// Toggle + label on one line.
pub fn toggle_row(ui: &mut Ui, on: &mut bool, label: &str, accent: Color32) -> Response {
    ui.horizontal(|ui| {
        let r = toggle(ui, on, accent);
        ui.label(label);
        r
    })
    .inner
}

/// A thin rounded progress bar painted into `bar`.
pub fn thin_bar(pa: &Painter, bar: Rect, frac: f32, fill: Color32, track: Color32) {
    let r = bar.height() / 2.0;
    pa.rect_filled(bar, r, track);
    if frac > 0.0 {
        let mut f = bar;
        f.set_width((bar.width() * frac.clamp(0.0, 1.0)).max(bar.height()));
        pa.rect_filled(f, r, fill);
    }
}

/// Colours for the current theme (the original is dark; light is a courtesy).
#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub bar: Color32,
    pub field: Color32,
    pub field_stroke: Color32,
    pub line: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub title: Color32,
    pub track: Color32,
    pub selected: Color32,
    pub card: Color32,
}

pub fn pal(dark: bool) -> Pal {
    if dark {
        Pal {
            bg: BG,
            bar: BAR,
            field: FIELD,
            field_stroke: FIELD_STROKE,
            line: LINE,
            text: TEXT,
            weak: WEAK,
            title: TITLE_BLUE,
            track: TRACK,
            selected: SELECTED,
            card: Color32::from_rgb(35, 38, 47),
        }
    } else {
        Pal {
            bg: Color32::from_rgb(246, 246, 250),
            bar: Color32::from_rgb(232, 233, 240),
            field: Color32::WHITE,
            field_stroke: Color32::from_rgb(200, 202, 214),
            line: Color32::from_rgb(222, 223, 231),
            text: Color32::from_rgb(35, 37, 45),
            weak: Color32::from_rgb(110, 113, 125),
            title: Color32::from_rgb(40, 100, 210),
            track: Color32::from_rgb(214, 216, 226),
            selected: Color32::from_rgb(232, 224, 250),
            card: Color32::WHITE,
        }
    }
}

/// Paint `text` on one line, cut with "…" past `max_w`. Returns the width used.
pub fn text_trunc(pa: &Painter, left_center: Pos2, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> f32 {
    use egui::text::{LayoutJob, TextFormat, TextWrapping};
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap = TextWrapping { max_width: max_w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = pa.layout_job(job);
    let w = galley.size().x;
    let pos = pos2(left_center.x, left_center.y - galley.size().y / 2.0);
    pa.galley(pos, galley, color);
    w
}
