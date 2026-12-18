//! Panda Downloader (Rust rebuild of Hitomi Downloader) — core library.
//!
//! Everything except the window lives here so it can be tested without a GUI.

pub mod config;
pub mod dpi;
pub mod engine;
pub mod icon;
pub mod lanraragi;
pub mod net;
pub mod sites;
pub mod task;
pub mod util;
