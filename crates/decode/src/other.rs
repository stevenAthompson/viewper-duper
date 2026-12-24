//! Formats that need little code of their own.
use crate::{Context, Format, Picture, Pixels, Result, check_size, color, container, err, meta};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use rayon::prelude::*;
use std::{io::Cursor, sync::OnceLock};

fn limits() -> image::Limits { let mut l = image::Limits::default(); l.max_alloc = Some(4 << 30); l }

pub(crate) fn finish(img: DynamicImage, icc: Option<Vec<u8>>, orientation: u8) -> Result<Picture> {
    let alpha = img.color().has_alpha();
    let b = img.into_rgba8();
    let (w, h) = b.dimensions();
    let mut px = b.into_raw();
    color::to_srgb(&mut px, icc.as_deref());
    let mut p = Picture::single(Pixels::straight(w, h, px, alpha));
    p.orientation = orientation;
    Ok(p)
}

pub fn with_image(data: &[u8], format: Format) -> Result<Picture> {
    let kind = match format { Format::Png => ImageFormat::Png, Format::Gif => ImageFormat::Gif, Format::Bmp => ImageFormat::Bmp, _ => ImageFormat::Tga };
    let mut r = ImageReader::with_format(Cursor::new(data), kind);
    r.limits(limits());
    let mut d = r.into_decoder().why()?;
    let (w, h) = d.dimensions();
    check_size(w, h)?;
    let icc = d.icc_profile().ok().flatten();
    let img = DynamicImage::from_decoder(d).why()?;
    let orientation = if format == Format::Png { container::blocks(data, format).exif.and_then(meta::orientation).unwrap_or(1) } else { 1 };
    finish(img, icc, orientation)
}

/// Icon files hold the same picture in several sizes. Each size is one page, largest first.
pub fn ico(data: &[u8], page: u32) -> Result<Picture> {
    let n = data.get(4..6).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let mut list: Vec<&[u8]> = data.get(6..).unwrap_or(&[]).chunks_exact(16).take(n).collect();
    if list.is_empty() { return err("The icon is empty.") }
    let edge = |e: &[u8]| if e[0] == 0 { 256u32 } else { e[0] as u32 };
    let depth = |e: &[u8]| u16::from_le_bytes([e[6], e[7]]);
    list.sort_by_key(|e| std::cmp::Reverse((edge(e), depth(e))));
    let pages = list.len() as u32;
    let page = page.min(pages - 1);
    let e = list[page as usize];
    let (len, at) = (u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize, u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize);
    let Some(body) = at.checked_add(len).and_then(|end| data.get(at..end)) else { return err("The icon is damaged.") };
    let mut p = if body.starts_with(b"\x89PNG") { with_image(body, Format::Png)? } else { Picture::single(icon_bitmap(body)?) };
    (p.page, p.pages) = (page, pages);
    Ok(p)
}

/// The classic icon picture: a bitmap with double height, whose second half says what is see-through.
fn icon_bitmap(b: &[u8]) -> Result<Pixels> {
    if b.len() < 40 { return err("The icon is damaged.") }
    let int = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let (w, h, bits) = (int(4) as usize, (int(8) as i32).unsigned_abs() as usize / 2, u16::from_le_bytes([b[14], b[15]]) as usize);
    if !matches!(bits, 1 | 4 | 8 | 24 | 32) || w == 0 || h == 0 || w > 1024 || h > 1024 { return err("This kind of icon is not supported.") }
    let head = int(0) as usize;
    let colors = if bits > 8 { 0 } else if int(32) == 0 { 1 << bits } else { (int(32) as usize).min(256) };
    let row = |bits: usize| (w * bits).div_ceil(32) * 4;
    let color_at = head.saturating_add(colors * 4);
    let mask_at = color_at.saturating_add(row(bits) * h);
    let (Some(table), Some(data)) = (b.get(head..color_at), b.get(color_at..mask_at)) else { return err("The icon is cut short.") };
    let mut px = vec![0u8; w * h * 4];
    for y in 0..h {
        let src = &data[(h - 1 - y) * row(bits)..][..row(bits)];
        // Files without the mask exist too. Then everything is visible.
        let mask = b.get(mask_at + (h - 1 - y) * row(1)..mask_at + (h - y) * row(1));
        for x in 0..w {
            let c: [u8; 4] = match bits {
                32 => src[x * 4..][..4].try_into().unwrap(),
                24 => [src[x * 3], src[x * 3 + 1], src[x * 3 + 2], 255],
                _ => { let v = src[x * bits / 8] as usize >> (8 - bits - x * bits % 8) & ((1 << bits) - 1); table.get(v * 4..v * 4 + 3).map_or([0, 0, 0, 255], |c| [c[0], c[1], c[2], 255]) }
            };
            let hidden = bits != 32 && mask.is_some_and(|m| m[x / 8] >> (7 - x % 8) & 1 == 1);
            px[(y * w + x) * 4..][..4].copy_from_slice(&[c[2], c[1], c[0], if hidden { 0 } else { c[3] }]);
        }
    }
    // Some 32-bit icons leave alpha empty and rely on the mask.
    if bits == 32 && px.chunks_exact(4).all(|p| p[3] == 0) {
        for y in 0..h { for x in 0..w {
            let m = b.get(mask_at + (h - 1 - y) * row(1) + x / 8).copied().unwrap_or(0);
            px[(y * w + x) * 4 + 3] = if m >> (7 - x % 8) & 1 == 1 { 0 } else { 255 };
        } }
    }
    Ok(Pixels::straight(w as u32, h as u32, px, true))
}

pub fn tiff(data: &[u8], page: u32) -> Result<Picture> {
    use tiff::{ColorType::*, decoder::{Decoder, DecodingResult as R, Limits}, tags::Tag};
    let mut l = Limits::default();
    l.decoding_buffer_size = 4 << 30;
    l.intermediate_buffer_size = 1 << 30;
    let mut d = Decoder::new(Cursor::new(data)).why()?.with_limits(l.clone());
    let (mut pages, mut want) = (1u32, 0);
    // Some files loop back to an earlier page, so there is an upper bound.
    while d.more_images() && pages < 10_000 && d.next_image().is_ok() { pages += 1; if pages - 1 <= page { want = pages - 1 } }
    d.seek_to_image(want as usize).why()?;
    let (w, h) = d.dimensions().why()?;
    check_size(w, h)?;
    let mut map: Option<Vec<u16>> = None;
    let fixed;
    if d.find_tag(Tag::PhotometricInterpretation).ok().flatten().and_then(|v| v.into_u16().ok()) == Some(3) {
        // The tiff crate has no palettes. Read the numbers as grey levels and look the colours up here.
        map = d.find_tag(Tag::ColorMap).ok().flatten().and_then(|v| v.into_u16_vec().ok());
        let Some(copy) = d.ifd_pointer().and_then(|at| palette_as_gray(data, at.0 as usize)) else { return err("The TIFF file is damaged.") };
        fixed = copy;
        d = Decoder::new(Cursor::new(&fixed[..])).why()?.with_limits(l);
        d.seek_to_image(want as usize).why()?;
    }
    let mut kind = d.colortype().why()?;
    if let Multiband { bit_depth, num_samples: 2 } = kind { kind = GrayA(bit_depth) }
    let planar = d.find_tag(Tag::PlanarConfiguration).ok().flatten().and_then(|v| v.into_u16().ok()) == Some(2);
    let icc = d.get_tag_u8_vec(Tag::IccProfile).ok();
    let orientation = d.find_tag(Tag::Orientation).ok().flatten().and_then(|v| v.into_u16().ok()).unwrap_or(1) as u8;
    // Bring everything to 8 bits per sample, except packed samples, which are unpacked below.
    let mut raw = R::U8(Vec::new());
    d.read_image_to_buffer(&mut raw).why()?;
    let mut s: Vec<u8> = match raw {
        R::U8(v) => v,
        R::U16(v) => v.par_iter().map(|x| (x >> 8) as u8).collect(),
        R::U32(v) => v.par_iter().map(|x| (x >> 24) as u8).collect(),
        R::U64(v) => v.par_iter().map(|x| (x >> 56) as u8).collect(),
        R::F16(v) => v.par_iter().map(|x| float(x.to_f32())).collect(),
        R::F32(v) => v.par_iter().map(|x| float(*x)).collect(),
        R::F64(v) => v.par_iter().map(|x| float(*x as f32)).collect(),
        R::I8(v) => v.iter().map(|x| (*x as i16 + 128) as u8).collect(),
        R::I16(v) => v.iter().map(|x| ((*x as i32 + 32768) >> 8) as u8).collect(),
        _ => return err("This kind of TIFF is not supported."),
    };
    let n = w as usize * h as usize;
    // Files with one plane per colour are brought into the usual order.
    if planar && s.len() > n { let c = s.len() / n; let old = s; s = vec![0; n * c]; s.par_chunks_exact_mut(c).enumerate().for_each(|(i, p)| for (k, v) in p.iter_mut().enumerate() { *v = old[k * n + i] }) }
    let mut px = vec![255u8; n * 4];
    let need = |c: usize| if s.len() >= n * c { Ok(()) } else { err("The TIFF file is cut short.") };
    let mut alpha = false;
    match kind {
        Gray(b @ (1 | 2 | 4)) => {
            let row = (w as usize * b as usize).div_ceil(8);
            if s.len() < row * h as usize { return err("The TIFF file is cut short.") }
            let top = (1u16 << b) - 1;
            px.par_chunks_exact_mut(w as usize * 4).enumerate().for_each(|(y, out)| for (x, p) in out.chunks_exact_mut(4).enumerate() {
                let bit = x * b as usize;
                let v = (s[y * row + bit / 8] >> (8 - b as usize - bit % 8)) as u16 & top;
                match &map { Some(m) => pick(p, m, v as usize), None => p[..3].fill((v * 255 / top) as u8) }
            });
        }
        Gray(8) if map.is_some() => { need(1)?; let m = map.unwrap(); px.par_chunks_exact_mut(4).zip(&s).for_each(|(p, v)| pick(p, &m, *v as usize)) }
        Gray(_) => { need(1)?; px.par_chunks_exact_mut(4).zip(&s).for_each(|(p, v)| p[..3].fill(*v)) }
        GrayA(_) => { need(2)?; alpha = true; px.par_chunks_exact_mut(4).zip(s.par_chunks_exact(2)).for_each(|(p, v)| { p[..3].fill(v[0]); p[3] = v[1] }) }
        RGB(_) | YCbCr(_) => { need(3)?; px.par_chunks_exact_mut(4).zip(s.par_chunks_exact(3)).for_each(|(p, v)| p[..3].copy_from_slice(v)) }
        RGBA(_) => { need(4)?; alpha = true; px = s; px.truncate(n * 4) }
        CMYK(_) => { need(4)?; px = color::cmyk_to_rgba(&s[..n * 4], icc.as_deref()) }
        CMYKA(_) => { need(5)?; let c: Vec<u8> = s.chunks_exact(5).flat_map(|c| [c[0], c[1], c[2], c[3]]).collect(); px = color::cmyk_to_rgba(&c[..n * 4], icc.as_deref()) }
        _ => return err("This kind of TIFF is not supported."),
    }
    color::to_srgb(&mut px, icc.as_deref());
    let mut p = Picture::single(Pixels::straight(w, h, px, alpha));
    (p.orientation, p.page, p.pages) = (orientation, want, pages);
    Ok(p)
}
/// A copy of the file in which the directory at `at` says "grey" where it said "palette".
fn palette_as_gray(data: &[u8], at: usize) -> Option<Vec<u8>> {
    let little = data.first()? == &b'I';
    let short = |i: usize| data.get(i..i + 2).map(|b| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    // BigTIFF has wider fields.
    let (count, first, size, value) = if short(2)? == 43 { (short(if little { at } else { at + 6 })?, at + 8, 20, 12) } else { (short(at)?, at + 2, 12, 8) };
    let i = (0..count as usize).map(|n| first + n * size).find(|i| short(*i) == Some(262))? + value;
    let mut out = data.to_vec();
    out.get_mut(i..i + 2)?.copy_from_slice(&if little { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() });
    Some(out)
}
/// Floating point pictures hold linear light.
fn float(v: f32) -> u8 { let v = v.clamp(0.0, 1.0); ((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0 + 0.5) as u8 }
fn pick(p: &mut [u8], map: &[u16], i: usize) { let n = map.len() / 3; if i < n { for c in 0..3 { p[c] = (map[c * n + i] >> 8) as u8 } } }

pub fn jxl(data: &[u8]) -> Result<Picture> {
    use jxl_oxide::{EnumColourEncoding, JxlImage, RenderingIntent};
    let mut img = JxlImage::builder().read(Cursor::new(data)).why()?;
    check_size(img.width(), img.height())?;
    img.set_cms(jxl_oxide::Moxcms);
    img.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let r = img.render_frame(0).why()?;
    let mut s = r.stream();
    let (w, h, c) = (s.width(), s.height(), s.channels() as usize);
    check_size(w, h)?;
    let mut raw = vec![0u8; w as usize * h as usize * c];
    s.write_to_buffer(&mut raw);
    let gray = c <= 2;
    let alpha = c == 2 || c == 4;
    let mut px = vec![255u8; w as usize * h as usize * 4];
    px.par_chunks_exact_mut(4).zip(raw.par_chunks_exact(c)).for_each(|(p, v)| {
        if gray { p[..3].fill(v[0]) } else { p[..3].copy_from_slice(&v[..3]) }
        if alpha { p[3] = v[c - 1] }
    });
    Ok(Picture::single(Pixels::straight(w, h, px, alpha)))
}

/// Reads the flattened picture that Photoshop stores at the end of the file.
pub fn psd(data: &[u8]) -> Result<Picture> {
    let u16_at = |i: usize| data.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let u32_at = |i: usize| data.get(i..i + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize);
    let read = || -> Option<(bool, usize, usize, usize, usize, usize, usize)> {
        let big = u16_at(4)? == 2;
        let (channels, h, w, depth, mode) = (u16_at(12)?, u32_at(14)?, u32_at(18)?, u16_at(22)?, u16_at(24)?);
        let palette = 30;
        let mut at = palette + u32_at(26)?;
        at += 4 + u32_at(at)?;
        at += if big { 8 + ((u32_at(at)? << 32) | u32_at(at + 4)?) } else { 4 + u32_at(at)? };
        Some((big, channels, w, h, depth, mode, at))
    };
    let Some((big, channels, w, h, depth, mode, at)) = read() else { return err("The Photoshop file is cut short.") };
    check_size(w as u32, h as u32)?;
    let want = match mode { 0 | 1 | 2 | 8 => 1, 3 | 9 => 3, 4 => 4, _ => return err("This Photoshop colour mode is not supported.") };
    if channels < want || channels > 56 || !matches!(depth, 1 | 8 | 16 | 32) { return err("This kind of Photoshop file is not supported.") }
    let used = channels.min(if mode == 3 || mode == 1 { want + 1 } else { want });
    let row = (w * depth).div_ceil(8);
    let Some(body) = data.get(at + 2..) else { return err("The Photoshop file is cut short.") };
    let mut planes = vec![0u8; row * h * used];
    match u16_at(at) {
        Some(0) => { let n = planes.len().min(body.len()); planes[..n].copy_from_slice(&body[..n]) }
        Some(1) => {
            // Row lengths come first, then PackBits data.
            let size = if big { 4 } else { 2 };
            let mut pos = size * h * channels;
            for (i, out) in planes.chunks_exact_mut(row).enumerate() {
                let Some(b) = body.get(i * size..(i + 1) * size) else { break };
                let len = b.iter().fold(0usize, |a, b| a << 8 | *b as usize);
                let Some(src) = body.get(pos..pos + len) else { break };
                unpack_bits(src, out);
                pos += len;
            }
        }
        _ => return err("This Photoshop file has no flattened picture. Save it with 'Maximize compatibility'."),
    }
    let blocks = container::blocks(data, Format::Psd);
    let value = |c: usize, x: usize, y: usize| -> u8 {
        let r = &planes[(c * h + y) * row..][..row];
        match depth { 1 => if r[x / 8] >> (7 - x % 8) & 1 == 1 { 0 } else { 255 }, 8 => r[x], 16 => r[x * 2], _ => float(f32::from_be_bytes(r[x * 4..][..4].try_into().unwrap())) }
    };
    let alpha = used > want;
    let table = data.get(30..30 + 768);
    let mut px = vec![255u8; w * h * 4];
    px.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, out)| for (x, p) in out.chunks_exact_mut(4).enumerate() {
        match mode {
            2 => { let i = value(0, x, y) as usize; if let Some(t) = table { for c in 0..3 { p[c] = t[c * 256 + i] } } }
            0 | 1 | 8 => p[..3].fill(value(0, x, y)),
            9 => { let lab = [0, 1, 2].map(|c| value(c, x, y) as f32); p[..3].copy_from_slice(&lab_to_srgb(lab)) }
            4 => for c in 0..4 { p[c] = 255 - value(c, x, y) },
            _ => for c in 0..3 { p[c] = value(c, x, y) },
        }
        if alpha { p[3] = value(want, x, y) }
    });
    if mode == 4 { px = color::cmyk_to_rgba(&px, blocks.icc.as_deref()) } else if mode == 3 { color::to_srgb(&mut px, blocks.icc.as_deref()) }
    Ok(Picture::single(Pixels::straight(w as u32, h as u32, px, alpha)))
}
fn unpack_bits(src: &[u8], out: &mut [u8]) {
    let (mut i, mut o) = (0, 0);
    while i < src.len() && o < out.len() {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let len = (n as usize + 1).min(out.len() - o).min(src.len() - i);
            out[o..o + len].copy_from_slice(&src[i..i + len]);
            (i, o) = (i + len, o + len);
        } else if n != -128 && i < src.len() {
            let len = (1 - n as isize) as usize;
            let len = len.min(out.len() - o);
            out[o..o + len].fill(src[i]);
            (i, o) = (i + 1, o + len);
        }
    }
}
fn lab_to_srgb([l, a, b]: [f32; 3]) -> [u8; 3] {
    let fy = (l / 255.0 * 100.0 + 16.0) / 116.0;
    let g = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f32 / 29.0).powi(2) * (t - 4.0 / 29.0) };
    // Photoshop uses D50. These numbers go from there straight to linear sRGB.
    let (x, y, z) = (0.9642 * g(fy + (a - 128.0) / 500.0), g(fy), 0.8249 * g(fy - (b - 128.0) / 200.0));
    [3.1339 * x - 1.6169 * y - 0.4906 * z, -0.9788 * x + 1.9161 * y + 0.0335 * z, 0.0719 * x - 0.2290 * y + 1.4052 * z].map(float)
}

pub fn svg(data: &[u8], edge: Option<u32>) -> Result<Picture> {
    use resvg::{tiny_skia::{Pixmap, Transform}, usvg};
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    // Pictures inside the file are fine. Links to other files or addresses are not followed.
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver { resolve_data: usvg::ImageHrefResolver::default_data_resolver(), resolve_string: Box::new(|_, _, _| None) },
        font: FONTS.get_or_init(usvg::FontdbResolver::system),
    };
    let tree = usvg::Tree::from_data(data, &usvg::Options::default(), &resolvers).why()?;
    let s = tree.size();
    // Drawings have no fixed resolution, so small ones are drawn larger to look sharp.
    let long = s.width().max(s.height());
    let k = edge.map_or((2048.0 / long).max(1.0), |e| e as f32 / long).min(8192.0 / long);
    let (w, h) = ((s.width() * k).ceil().max(1.0) as u32, (s.height() * k).ceil().max(1.0) as u32);
    let Some(mut map) = Pixmap::new(w, h) else { return err("The drawing is too large.") };
    resvg::render(&tree, Transform::from_scale(k, k), &mut map.as_mut());
    let rgba = map.take();
    let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
    Ok(Picture::single(Pixels { w, h, rgba, opaque }))
}
