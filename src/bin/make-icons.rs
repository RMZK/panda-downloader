//! Turn `assets/panda.svg` into the icon pictures the program and packages use:
//!
//!   assets/panda-256.png   window icon, About logo, AppImage icon (built into the program)
//!   assets/panda.ico       Windows program icon (16–256 px, built into the .exe)
//!
//! Run after changing the logo:
//!   cargo run --release --features packaging --bin make-icons

use std::io::Cursor;
use std::path::Path;

fn render(tree: &resvg::usvg::Tree, n: u32) -> Vec<u8> {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(n, n).expect("pixmap");
    let size = tree.size();
    // Fit the (wider than tall) logo into the square with a small margin, centred.
    let margin = if n <= 32 { 0.0 } else { n as f32 * 0.02 };
    let avail = n as f32 - 2.0 * margin;
    let s = (avail / size.width()).min(avail / size.height());
    let dx = (n as f32 - size.width() * s) / 2.0;
    let dy = (n as f32 - size.height() * s) / 2.0;
    let ts = resvg::tiny_skia::Transform::from_scale(s, s).post_translate(dx, dy);
    resvg::render(tree, ts, &mut pixmap.as_mut());
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn png(rgba: Vec<u8>, n: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_raw(n, n, rgba).expect("image");
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

/// An .ico whose entries are PNG pictures (understood by Windows Vista and later).
fn ico(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * entries.len() as u32;
    for (n, data) in entries {
        let dim = if *n >= 256 { 0u8 } else { *n as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in entries {
        out.extend_from_slice(data);
    }
    out
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let svg = std::fs::read(root.join("panda.svg")).expect("assets/panda.svg");
    let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default()).expect("readable SVG");

    let big = png(render(&tree, 256), 256);
    std::fs::write(root.join("panda-256.png"), &big).expect("write png");

    let entries: Vec<(u32, Vec<u8>)> = [16u32, 24, 32, 48, 64, 128, 256].iter().map(|&n| (n, png(render(&tree, n), n))).collect();
    std::fs::write(root.join("panda.ico"), ico(&entries)).expect("write ico");

    println!("wrote assets/panda-256.png ({} bytes) and assets/panda.ico ({} sizes)", big.len(), entries.len());
}
