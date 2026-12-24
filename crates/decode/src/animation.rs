use crate::{Context, Error, Format, Pixels, Result, err, webp};
use image::{AnimationDecoder, codecs::{gif::GifDecoder, png::PngDecoder}, metadata::LoopCount};
use libwebp_sys::*;
use std::{io::Cursor, sync::Arc, time::Duration};

/// Frames of a moving picture, decoded one at a time so long files do not fill memory.
pub trait Animation {
    fn size(&self) -> (u32, u32);
    /// How often to play. `None` means forever.
    fn loops(&self) -> Option<u32>;
    /// How many frames there are, if the file says so.
    fn total(&self) -> Option<usize>;
    /// The next frame and how long it shows, or `None` at the end.
    fn next(&mut self) -> Result<Option<(Pixels, Duration)>>;
    fn rewind(&mut self) -> Result<()>;
}

/// `None` when the file is a still picture.
pub fn open_animation(data: Arc<[u8]>, format: Format) -> Result<Option<Box<dyn Animation>>> {
    fn boxed(a: impl Animation + 'static) -> Box<dyn Animation> { Box::new(a) }
    crate::guard(|| Ok(match format {
        Format::Gif => { let a = Frames::new(data, false)?; a.moving()?.then(|| boxed(a)) }
        Format::Png if PngDecoder::new(Cursor::new(&data[..])).why()?.is_apng().why()? => { let a = Frames::new(data, true)?; a.moving()?.then(|| boxed(a)) }
        Format::WebP if webp::features(&data)?.has_animation != 0 => Some(boxed(WebP::new(data)?)),
        Format::Avif | Format::Heic => Sequence::new(data)?.map(boxed),
        _ => None,
    }))
}

/// Very short times are a habit from old files that expect 0.1 s, and all browsers do the same.
fn delay(ms: f64) -> Duration { Duration::from_secs_f64(if ms <= 10.0 { 0.1 } else { ms / 1000.0 }) }

/// Counts the pictures in a GIF by walking over its blocks, without decoding any. `None` when the file is cut off.
fn gif_frames(d: &[u8]) -> Option<usize> {
    let table = |flags: u8| if flags & 0x80 != 0 { 3usize << ((flags & 7) + 1) } else { 0 };
    let skip = |mut at: usize| loop { let n = *d.get(at)? as usize; at += n + 1; if n == 0 { return Some(at) } };
    let (mut at, mut n) = (13 + table(*d.get(10)?), 0);
    loop {
        match d.get(at)? {
            0x21 => at = skip(at + 2)?,
            0x2C => { n += 1; at = skip(at + 11 + table(*d.get(at + 9)?))? }
            _ => return (n > 0).then_some(n),
        }
    }
}
fn apng_frames(d: &[u8]) -> Option<usize> {
    let at = memchr::memmem::find(&d[..d.len().min(1 << 16)], b"acTL")? + 4;
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?) as usize).filter(|n| *n > 0)
}

struct Bytes(Arc<[u8]>);
impl AsRef<[u8]> for Bytes { fn as_ref(&self) -> &[u8] { &self.0 } }

struct Frames { data: Arc<[u8]>, png: bool, iter: image::Frames<'static>, size: (u32, u32), loops: Option<u32>, total: Option<usize> }
impl Frames {
    fn new(data: Arc<[u8]>, png: bool) -> Result<Self> {
        let (iter, size, loops) = Self::start(&data, png)?;
        let total = if png { apng_frames(&data) } else { gif_frames(&data) };
        Ok(Self { data, png, iter, size, loops, total })
    }
    fn start(data: &Arc<[u8]>, png: bool) -> Result<(image::Frames<'static>, (u32, u32), Option<u32>)> {
        let count = |l| match l { LoopCount::Infinite => None, LoopCount::Finite(n) => Some(n.get()) };
        let src = Cursor::new(Bytes(data.clone()));
        use image::ImageDecoder;
        if png {
            let d = PngDecoder::new(src).why()?;
            let size = d.dimensions();
            crate::check_size(size.0, size.1)?;
            let a = d.apng().why()?;
            let l = count(a.loop_count());
            Ok((a.into_frames(), size, l))
        } else {
            let d = GifDecoder::new(src).why()?;
            let size = d.dimensions();
            crate::check_size(size.0, size.1)?;
            let l = count(d.loop_count());
            Ok((d.into_frames(), size, l))
        }
    }
    fn moving(&self) -> Result<bool> { Ok(Self::start(&self.data, self.png)?.0.take(2).filter(|f| f.is_ok()).count() > 1) }
}
impl Animation for Frames {
    fn size(&self) -> (u32, u32) { self.size }
    fn loops(&self) -> Option<u32> { self.loops }
    fn total(&self) -> Option<usize> { self.total }
    fn next(&mut self) -> Result<Option<(Pixels, Duration)>> {
        crate::guard(|| {
            let Some(f) = self.iter.next() else { return Ok(None) };
            let f = f.why()?;
            let (n, d) = f.delay().numer_denom_ms();
            let b = f.into_buffer();
            Ok(Some((Pixels::straight(b.width(), b.height(), b.into_raw(), true), delay(n as f64 / d.max(1) as f64))))
        })
    }
    fn rewind(&mut self) -> Result<()> { self.iter = Self::start(&self.data, self.png)?.0; Ok(()) }
}

pub struct WebP { _data: Arc<[u8]>, dec: *mut WebPAnimDecoder, info: WebPAnimInfo, last: i32 }
impl Drop for WebP { fn drop(&mut self) { unsafe { WebPAnimDecoderDelete(self.dec) } } }
impl WebP {
    pub fn new(data: Arc<[u8]>) -> Result<Self> {
        unsafe {
            let mut o = std::mem::zeroed::<WebPAnimDecoderOptions>();
            if WebPAnimDecoderOptionsInit(&mut o) == 0 { return err("The WebP decoder does not match its headers.") }
            o.color_mode = WEBP_CSP_MODE::MODE_rgbA;
            o.use_threads = 1;
            let d = WebPData { bytes: data.as_ptr(), size: data.len() };
            let dec = WebPAnimDecoderNew(&d, &o);
            if dec.is_null() { return err("The WebP file is damaged.") }
            let mut this = Self { _data: data, dec, info: std::mem::zeroed(), last: 0 };
            if WebPAnimDecoderGetInfo(dec, &mut this.info) == 0 { return err("The WebP file is damaged.") }
            crate::check_size(this.info.canvas_width, this.info.canvas_height)?;
            Ok(this)
        }
    }
}
impl Animation for WebP {
    fn size(&self) -> (u32, u32) { (self.info.canvas_width, self.info.canvas_height) }
    fn loops(&self) -> Option<u32> { (self.info.loop_count > 0).then_some(self.info.loop_count) }
    fn total(&self) -> Option<usize> { Some(self.info.frame_count as usize) }
    fn next(&mut self) -> Result<Option<(Pixels, Duration)>> {
        unsafe {
            if WebPAnimDecoderHasMoreFrames(self.dec) == 0 { return Ok(None) }
            let (mut buf, mut at) = (std::ptr::null_mut(), 0);
            if WebPAnimDecoderGetNext(self.dec, &mut buf, &mut at) == 0 { return Err(Error("The WebP file is damaged.".into())) }
            let (w, h) = self.size();
            let rgba = std::slice::from_raw_parts(buf, w as usize * h as usize * 4).to_vec();
            let d = delay((at - self.last) as f64);
            self.last = at;
            let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
            Ok(Some((Pixels { w, h, rgba, opaque }, d)))
        }
    }
    fn rewind(&mut self) -> Result<()> { unsafe { WebPAnimDecoderReset(self.dec) }; self.last = 0; Ok(()) }
}

/// Animated AVIF and HEIC.
struct Sequence { track: libheif_rs::Track, _ctx: Box<libheif_rs::HeifContext<'static>>, data: Arc<[u8]>, size: (u32, u32), scale: u32 }
impl Sequence {
    fn new(data: Arc<[u8]>) -> Result<Option<Self>> {
        // SAFETY: the bytes live in `data`, which is dropped after the track and context that read them.
        let bytes: &'static [u8] = unsafe { &*(&data[..] as *const [u8]) };
        let ctx = Box::new(libheif_rs::HeifContext::read_from_bytes(bytes).why()?);
        if !ctx.has_sequence() { return Ok(None) }
        let Some(track) = ctx.track_ids().into_iter().find_map(|id| ctx.track(id).filter(|t| t.image_resolution().is_ok())) else { return Ok(None) };
        let r = track.image_resolution().why()?;
        let size = (r.width as u32, r.height as u32);
        crate::check_size(size.0, size.1)?;
        let scale = track.timescale().max(1);
        Ok(Some(Self { track, _ctx: ctx, data, size, scale }))
    }
}
impl Animation for Sequence {
    fn size(&self) -> (u32, u32) { self.size }
    fn loops(&self) -> Option<u32> { None }
    fn total(&self) -> Option<usize> { None }
    fn next(&mut self) -> Result<Option<(Pixels, Duration)>> {
        use libheif_rs::{ColorSpace, RgbChroma};
        // The end of the sequence is reported as an error.
        let Ok(img) = self.track.decode_next_image(ColorSpace::Rgb(RgbChroma::Rgba), None) else { return Ok(None) };
        let planes = img.planes();
        let Some(p) = planes.interleaved else { return err("The picture has no colour data.") };
        let row = p.width as usize * 4;
        let rgba = (0..p.height as usize).flat_map(|y| &p.data[y * p.stride..][..row]).copied().collect();
        Ok(Some((Pixels::straight(p.width, p.height, rgba, self.track.has_alpha_channel()), delay(img.duration() as f64 * 1000.0 / self.scale as f64))))
    }
    fn rewind(&mut self) -> Result<()> { if let Some(s) = Self::new(self.data.clone())? { *self = s }; Ok(()) }
}

/// A quick look at whether a file can be an animation. `open_animation` gives the final answer.
pub fn may_move(data: &[u8], format: Format) -> bool {
    match format {
        Format::Gif => true,
        Format::Png => memchr::memmem::find(&data[..data.len().min(1 << 16)], b"acTL").is_some(),
        Format::WebP => webp::features(data).is_ok_and(|f| f.has_animation != 0),
        Format::Avif | Format::Heic => { let head = &data[..data.len().min(64)]; [&b"avis"[..], b"msf1", b"hevc"].iter().any(|b| memchr::memmem::find(head, b).is_some()) }
        _ => false,
    }
}
