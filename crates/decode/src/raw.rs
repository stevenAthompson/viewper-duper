//! Camera RAW files. The camera's own JPEG preview is used when it is good enough, because it is fast and works for unknown cameras.
use crate::{Context, Options, Picture, Result, check_size, err, jpeg, meta, other};
use memchr::memmem;
use std::{borrow::Cow, sync::Arc};

struct Preview { at: usize, long: u32, shape: f32 }

/// Size of the ordinary JPEG that starts here. Sensor data uses the lossless kind, which is not a preview.
fn jpeg_size(d: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    loop {
        if *d.get(i)? != 0xff { return None }
        let marker = *d.get(i + 1)?;
        if marker == 0xff { i += 1; continue }
        let len = u16::from_be_bytes(d.get(i + 2..i + 4)?.try_into().ok()?) as usize;
        match marker {
            0xc0..=0xc2 => {
                let s = d.get(i + 4..i + 9)?;
                return (s[0] == 8 && len >= 11).then(|| (u16::from_be_bytes([s[3], s[4]]) as u32, u16::from_be_bytes([s[1], s[2]]) as u32));
            }
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe if len >= 2 => i += 2 + len,
            _ => return None,
        }
    }
}

/// All previews in the file, smallest first.
fn previews(data: &[u8]) -> Vec<Preview> {
    let all: Vec<(usize, (u32, u32))> = memmem::find_iter(data, b"\xff\xd8\xff").filter_map(|i| Some((i, jpeg_size(&data[i..])?))).take(2000).collect();
    // Many pictures of one size are the tiles of a compressed DNG.
    let mut v: Vec<Preview> = all.iter().filter(|(_, s)| s.0.min(s.1) >= 100 && all.iter().filter(|o| o.1 == *s).count() <= 3).map(|(at, s)| Preview { at: *at, long: s.0.max(s.1), shape: s.0 as f32 / s.1 as f32 }).collect();
    v.sort_by_key(|p| p.long);
    // Small previews with black bars have a different shape from the largest one.
    if let Some(shape) = v.last().map(|p| p.shape) { v.retain(|p| (p.shape / shape - 1.0).abs() < 0.03) }
    v
}

/// Size of the largest preview, which is what the viewer shows.
pub fn size(data: &[u8]) -> Option<(u32, u32)> { previews(data).last().and_then(|p| jpeg_size(&data[p.at..])) }

pub fn decode(data: &[u8], o: Options) -> Result<Picture> {
    let list = if o.develop { Vec::new() } else { previews(data) };
    let show = |p: &Preview| -> Result<Picture> {
        let mut pic = jpeg::decode(&data[p.at..], o.edge)?;
        if let Some(turn) = exif(data).into_iter().find_map(|(b, _)| meta::orientation(b)) { pic.orientation = turn }
        pic.preview = true;
        Ok(pic)
    };
    let best = match o.edge { Some(e) => list.iter().find(|p| p.long >= e), None => list.last().filter(|p| p.long >= 1000) };
    if let Some(Ok(p)) = best.map(show) { return Ok(p) }
    match develop(data) {
        Err(_) if !list.is_empty() => show(&list[list.len() - 1]),
        Err(e) if e.0.contains("Unknown camera") => err("This camera model is not supported yet."),
        r => r,
    }
}

fn develop(data: &[u8]) -> Result<Picture> {
    use rawler::{decoders::RawDecodeParams, imgop::develop::RawDevelop, rawsource::RawSource};
    let src = RawSource::new_from_shared_vec(Arc::new(data.to_vec()));
    let dec = rawler::get_decoder(&src).why()?;
    let params = RawDecodeParams::default();
    let orientation = dec.raw_metadata(&src, &params).ok().and_then(|m| m.exif.orientation).unwrap_or(1) as u8;
    let img = dec.raw_image(&src, &params, false).why()?;
    check_size(img.width as u32, img.height as u32)?;
    let dev = RawDevelop::default().develop_intermediate(&img).why()?;
    let Some(img) = dev.to_dynamic_image() else { return err("The RAW file cannot be developed.") };
    other::finish(img, None, orientation)
}

/// What the tags in the first directory of a block mean.
#[derive(Clone, Copy, PartialEq)]
pub enum Part { Main, Photo, Gps }

/// The EXIF blocks of a RAW file.
pub fn exif(data: &[u8]) -> Vec<(Vec<u8>, Part)> {
    let tiff = |d: &[u8]| -> Option<Vec<u8>> {
        // Olympus and Panasonic changed the TIFF signature.
        let mut head: Cow<[u8]> = d.into();
        if d.starts_with(b"IIRO") || d.starts_with(b"IIRS") || d.starts_with(b"IIU\0") { head.to_mut()[2..4].copy_from_slice(b"*\0") } else if d.starts_with(b"MMOR") { head.to_mut()[2..4].copy_from_slice(b"\0*") }
        (head.starts_with(b"II*\0") || head.starts_with(b"MM\0*")).then(|| head.into_owned())
    };
    if data.get(4..8) == Some(b"ftyp") {
        // Canon CR3 has one small TIFF for each kind of information, near the start.
        let start = &data[..data.len().min(1 << 20)];
        return [(b"CMT1", Part::Main), (b"CMT2", Part::Photo), (b"CMT4", Part::Gps)].iter().filter_map(|(name, part)| {
            let i = memmem::find(start, *name)?;
            let len = u32::from_be_bytes(start.get(i.checked_sub(4)?..i)?.try_into().ok()?) as usize;
            Some((tiff(start.get(i + 4..i + len.checked_sub(4)?)?)?, *part))
        }).collect();
    }
    if let Some(t) = tiff(data) && meta::taken_or_model(&t) && !data.starts_with(b"IIU\0") { return vec![(t, Part::Main)] }
    // Fujifilm and Panasonic keep it in the preview.
    previews(data).iter().rev().find_map(|p| crate::container::blocks(&data[p.at..], crate::Format::Jpeg).exif).map(|e| vec![(e, Part::Main)]).or_else(|| Some(vec![(tiff(data)?, Part::Main)])).unwrap_or_default()
}
