//! The brand's logo: MappaGIS's icon, decoded from the PNGs shipped with the build in
//! `brand-assets/`. The upstream logo is drawn in code; this one is our own artwork, embedded
//! whole, so the window icon, the `.ico` resource and the installer images can never drift apart.

use tiny_skia::{Pixmap, PremultipliedColorU8};

/// The 512 px master. Every size the app asks for is resampled from it.
const MASTER: &[u8] = include_bytes!("../../../brand-assets/mappagis-512.png");

/// The logo as a premultiplied RGBA pixmap of `size`×`size` pixels (16..=1024).
pub fn pixmap(size: u32) -> Option<Pixmap> {
    let size = size.clamp(16, 1024);
    let decoded = image::load_from_memory(MASTER).ok()?.to_rgba8();
    let scaled = image::imageops::resize(&decoded, size, size, image::imageops::FilterType::Lanczos3);
    let mut pm = Pixmap::new(size, size)?;
    for (pixel, src) in pm.pixels_mut().iter_mut().zip(scaled.pixels()) {
        let alpha = src[3];
        let premultiply = |v: u8| (u16::from(v) * u16::from(alpha) / 255) as u8;
        *pixel = PremultipliedColorU8::from_rgba(premultiply(src[0]), premultiply(src[1]), premultiply(src[2]), alpha)?;
    }
    Some(pm)
}

/// The logo as one opaque white shape on a transparent background, `size`×`size` pixels
/// (16..=1024): the artwork's alpha in a single colour, for themed icons.
pub fn monochrome(size: u32) -> Option<Pixmap> {
    let mut pm = pixmap(size)?;
    for pixel in pm.pixels_mut() {
        let alpha = pixel.alpha();
        *pixel = PremultipliedColorU8::from_rgba(alpha, alpha, alpha, alpha)?;
    }
    Some(pm)
}
