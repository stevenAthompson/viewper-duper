use crate::{Context, Format, Pixels, container, meta, raw, webp};
use std::io::Cursor;

/// What sorting and the details view need, without decoding the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Probe { pub size: Option<(u32, u32)>, pub taken: Option<String> }

/// Works on the first part of a file for most formats. When `size` is missing, try again with the whole file.
pub fn probe(data: &[u8], format: Format) -> Probe {
    crate::guard(|| {
        let mut turned = false;
        let exif = match format { Format::Raw => raw::exif(data).into_iter().map(|p| p.0).collect(), Format::Heic | Format::Avif => crate::heif::blocks(data).exif.into_iter().collect(), _ => container::blocks(data, format).exif.into_iter().collect::<Vec<_>>() };
        if format == Format::Jpeg || format == Format::Raw { turned = exif.iter().find_map(|e| meta::orientation(e.clone())).unwrap_or(1) >= 5 }
        let taken = exif.into_iter().find_map(meta::taken);
        let size = match format {
            Format::Jpeg => turbojpeg::read_header(data).ok().map(|h| (h.width as u32, h.height as u32)),
            Format::Raw => raw::size(data),
            Format::WebP => webp::features(data).ok().map(|f| (f.width as u32, f.height as u32)),
            Format::Png => be(data, 16).zip(be(data, 20)),
            Format::Gif => data.get(6..10).map(|b| (u16::from_le_bytes([b[0], b[1]]) as u32, u16::from_le_bytes([b[2], b[3]]) as u32)),
            Format::Bmp => image(data, image::ImageFormat::Bmp),
            Format::Tga => image(data, image::ImageFormat::Tga),
            Format::Psd => be(data, 18).zip(be(data, 14)),
            Format::Tiff => tiff::decoder::Decoder::new(Cursor::new(data)).ok().and_then(|mut d| d.dimensions().ok()),
            Format::Jxl => jxl_oxide::JxlImage::builder().read(Cursor::new(data)).ok().map(|i| (i.width(), i.height())),
            Format::Heic | Format::Avif => libheif_rs::HeifContext::read_from_bytes(data).why().and_then(|c| c.primary_image_handle().why()).ok().map(|h| (h.width(), h.height())),
            _ => None,
        };
        Ok(Probe { size: size.map(|(w, h)| if turned { (h, w) } else { (w, h) }), taken })
    }).unwrap_or_default()
}
fn be(d: &[u8], i: usize) -> Option<u32> { Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?)) }
fn image(d: &[u8], f: image::ImageFormat) -> Option<(u32, u32)> { image::ImageReader::with_format(Cursor::new(d), f).into_dimensions().ok() }

/// Pixel counts for red, green, blue and brightness.
pub type Histogram = Box<[[u32; 256]; 4]>;

/// Large pictures are sampled, which looks the same and takes a few milliseconds.
pub fn histogram(p: &Pixels) -> Histogram {
    let mut h: Histogram = Box::new([[0; 256]; 4]);
    let step = (p.rgba.len() / 4 / 2_000_000).max(1);
    for c in p.rgba.chunks_exact(4).step_by(step).filter(|c| c[3] > 0) {
        for i in 0..3 { h[i][c[i] as usize] += 1 }
        h[3][((c[0] as u32 * 54 + c[1] as u32 * 183 + c[2] as u32 * 19) >> 8) as usize] += 1;
    }
    h
}
