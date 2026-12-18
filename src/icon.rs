//! The app logo (the panda from `assets/panda.svg`), built into the program as
//! a 256 px PNG so no picture file has to ship next to it. Regenerate the PNG
//! with `cargo run --release --features packaging --bin make-icons`.

/// The logo as a 256×256 PNG.
pub const PNG_256: &[u8] = include_bytes!("../assets/panda-256.png");

/// Square RGBA pixels of size `n`×`n`.
pub fn rgba(n: usize) -> Vec<u8> {
    match image::load_from_memory(PNG_256) {
        Ok(img) => {
            let img = img.to_rgba8();
            if img.width() as usize == n && img.height() as usize == n {
                img.into_raw()
            } else {
                image::imageops::resize(&img, n as u32, n as u32, image::imageops::FilterType::Lanczos3).into_raw()
            }
        }
        Err(_) => vec![0u8; n * n * 4],
    }
}
