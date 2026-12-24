//! Turns file contents into pixels. Input is always bytes that `files` has read, so nothing here opens a path.
mod animation;
mod color;
mod container;
mod heif;
mod jpeg;
mod meta;
mod other;
mod parallel;
mod probe;
mod raw;
mod sniff;
mod webp;

pub use animation::{Animation, may_move, open_animation};
pub use color::{Hdr, from_hdr48, tone_map_rgb};
pub use meta::{Metadata, metadata};
pub use probe::{Histogram, Probe, histogram, probe};
pub use sniff::{Format, sniff};

use std::{fmt, panic::{AssertUnwindSafe, catch_unwind}};

/// Largest picture we decode. 500 megapixels need 2 GB.
const MAX_PIXELS: u64 = 500_000_000;
pub const MAX_IMAGE_BYTES: u64 = 4 << 30;

#[derive(Debug, Clone)]
pub struct Error(pub String);
impl fmt::Display for Error { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
pub(crate) fn err<T>(m: impl fmt::Display) -> Result<T> { Err(Error(m.to_string())) }
pub(crate) trait Context<T> { fn why(self) -> Result<T>; }
impl<T, E: fmt::Display> Context<T> for std::result::Result<T, E> { fn why(self) -> Result<T> { self.map_err(|e| Error(e.to_string())) } }

pub(crate) fn check_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 { return err("The image has no pixels.") }
    if w as u64 * h as u64 > MAX_PIXELS { return err(format!("The image is too large ({w} x {h}).")) }
    Ok(())
}

/// sRGB pixels, 4 bytes each, with alpha already multiplied in.
#[derive(Clone)]
pub struct Pixels { pub w: u32, pub h: u32, pub rgba: Vec<u8>, pub opaque: bool }
impl fmt::Debug for Pixels { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "Pixels({}x{})", self.w, self.h) } }

impl Pixels {
    /// Takes straight alpha and multiplies it in.
    pub(crate) fn straight(w: u32, h: u32, mut rgba: Vec<u8>, has_alpha: bool) -> Self {
        use rayon::prelude::*;
        let opaque = !has_alpha || rgba.par_chunks(1 << 16).all(|c| c.chunks_exact(4).all(|p| p[3] == 255));
        if !opaque {
            rgba.par_chunks_mut(1 << 16).for_each(|c| for p in c.chunks_exact_mut(4) {
                let a = p[3] as u32;
                if a != 255 { for v in &mut p[..3] { *v = ((*v as u32 * a + 127) / 255) as u8 } }
            });
        }
        Self { w, h, rgba, opaque }
    }

    /// Scales down so the longer edge is at most `edge`. Smaller pictures stay as they are.
    pub fn shrink(self, edge: u32) -> Self {
        let long = self.w.max(self.h);
        if long <= edge { return self }
        let f = |v: u32| ((v as u64 * edge as u64 + long as u64 / 2) / long as u64).max(1) as u32;
        let (w, h) = (f(self.w), f(self.h));
        use fast_image_resize as fir;
        let mut out = fir::images::Image::new(w, h, fir::PixelType::U8x4);
        let options = fir::ResizeOptions::new().use_alpha(false).resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::CatmullRom));
        let Ok(src) = fir::images::ImageRef::new(self.w, self.h, &self.rgba, fir::PixelType::U8x4) else { return self };
        if fir::Resizer::new().resize(&src, &mut out, &options).is_err() { return self }
        Self { w, h, rgba: out.into_vec(), opaque: self.opaque }
    }

    /// Applies an EXIF orientation (1 to 8).
    pub fn orient(self, o: u8) -> Self {
        if !(2..=8).contains(&o) { return self }
        let (w, h) = (self.w as usize, self.h as usize);
        let (nw, nh) = if o >= 5 { (h, w) } else { (w, h) };
        let mut out = vec![0u8; self.rgba.len()];
        use rayon::prelude::*;
        out.par_chunks_exact_mut(nw * 4).enumerate().for_each(|(y, row)| for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let (sx, sy) = match o { 2 => (w - 1 - x, y), 3 => (w - 1 - x, h - 1 - y), 4 => (x, h - 1 - y), 5 => (y, x), 6 => (y, h - 1 - x), 7 => (w - 1 - y, h - 1 - x), _ => (w - 1 - y, x) };
            let i = (sy * w + sx) * 4;
            p.copy_from_slice(&self.rgba[i..i + 4]);
        });
        debug_assert_eq!(nw * nh, w * h);
        Self { w: nw as u32, h: nh as u32, rgba: out, opaque: self.opaque }
    }
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub pixels: Pixels,
    /// EXIF orientation still to be applied. The viewer does this on the GPU.
    pub orientation: u8,
    /// Size of the full picture before orientation. Larger than `pixels` for previews.
    pub full: (u32, u32),
    /// True when a better version can be decoded.
    pub preview: bool,
    pub page: u32,
    pub pages: u32,
}
impl Picture {
    pub(crate) fn single(pixels: Pixels) -> Self { Self { full: (pixels.w, pixels.h), pixels, orientation: 1, preview: false, page: 0, pages: 1 } }
    /// Size as shown, after orientation.
    pub fn shown_size(&self) -> (u32, u32) { if self.orientation >= 5 { (self.full.1, self.full.0) } else { self.full } }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub page: u32,
    /// The caller needs no more than this many pixels on the longer edge.
    pub edge: Option<u32>,
    /// Develop a camera RAW file instead of showing the camera's preview.
    pub develop: bool,
}

/// Decoders handle untrusted files, so a panic in one becomes an ordinary error.
fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| err("The file is damaged."))
}

pub fn decode(data: &[u8], format: Format, o: Options) -> Result<Picture> {
    guard(|| match format {
        Format::Jpeg => jpeg::decode(data, o.edge),
        Format::WebP => webp::decode(data, o.edge),
        Format::Heic | Format::Avif => heif::decode(data, o),
        Format::Png | Format::Gif | Format::Bmp | Format::Tga => other::with_image(data, format),
        Format::Ico => other::ico(data, o.page),
        Format::Tiff => other::tiff(data, o.page),
        Format::Jxl => other::jxl(data),
        Format::Psd => other::psd(data),
        Format::Svg => other::svg(data, o.edge),
        Format::Raw => raw::decode(data, o),
        Format::Video => err("This is a video."),
        Format::Unknown => err("This file type is not supported."),
    })
}

/// A small upright picture for the files pane.
pub fn thumbnail(data: &[u8], format: Format, edge: u32) -> Result<Pixels> {
    let p = decode(data, format, Options { edge: Some(edge), ..Default::default() })?;
    Ok(p.pixels.shrink(edge).orient(p.orientation))
}

/// The preview stored in the first part of a photo, if it is at least `min` pixels long. Saves reading whole files over a network.
pub fn embedded_preview(head: &[u8], format: Format, min: u32) -> Option<Picture> {
    if format != Format::Jpeg { return None }
    guard(|| jpeg::embedded(head).ok_or(Error(String::new()))).ok().filter(|p| p.pixels.w.max(p.pixels.h) >= min)
}

/// Packs a thumbnail for the cache: JPEG, or WebP when it has transparency.
pub fn pack(p: &Pixels) -> Option<Vec<u8>> {
    if !p.opaque { return webp::encode(p) }
    let image = turbojpeg::Image { pixels: &p.rgba[..], width: p.w as usize, pitch: p.w as usize * 4, height: p.h as usize, format: turbojpeg::PixelFormat::RGBA };
    turbojpeg::compress(image, 88, turbojpeg::Subsamp::Sub2x2).ok().map(|b| b.to_vec())
}

pub fn unpack(data: &[u8]) -> Option<Pixels> {
    let format = sniff(data, "");
    guard(|| decode(data, format, Options::default())).ok().map(|p| p.pixels)
}
