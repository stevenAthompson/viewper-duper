use crate::{Picture, Pixels, Result, check_size, color, container, err, meta};
use libwebp_sys::*;

pub fn features(data: &[u8]) -> Result<WebPBitstreamFeatures> {
    let mut f = unsafe { std::mem::zeroed::<WebPBitstreamFeatures>() };
    if unsafe { WebPGetFeatures(data.as_ptr(), data.len(), &mut f) } != VP8StatusCode::VP8_STATUS_OK { return err("The WebP file is damaged.") }
    check_size(f.width as u32, f.height as u32)?;
    Ok(f)
}

pub fn decode(data: &[u8], edge: Option<u32>) -> Result<Picture> {
    let f = features(data)?;
    let blocks = container::blocks(data, crate::Format::WebP);
    if f.has_animation != 0 {
        let mut a = crate::animation::WebP::new(data.into())?;
        let Some((mut pixels, _)) = crate::Animation::next(&mut a)? else { return err("The animation has no frames.") };
        if pixels.opaque { color::to_srgb(&mut pixels.rgba, blocks.icc.as_deref()) }
        return Ok(Picture::single(pixels));
    }
    let (fw, fh) = (f.width as u32, f.height as u32);
    let long = fw.max(fh);
    let (w, h) = match edge {
        Some(e) if long > e * 2 => ((fw as u64 * e as u64 * 2 / long as u64).max(1) as u32, (fh as u64 * e as u64 * 2 / long as u64).max(1) as u32),
        _ => (fw, fh),
    };
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    unsafe {
        let mut c = std::mem::zeroed::<WebPDecoderConfig>();
        if !WebPInitDecoderConfig(&mut c) { return err("The WebP decoder does not match its headers.") }
        c.options.use_threads = 1;
        if (w, h) != (fw, fh) { c.options.use_scaling = 1; c.options.scaled_width = w as i32; c.options.scaled_height = h as i32; }
        c.output.colorspace = WEBP_CSP_MODE::MODE_RGBA;
        c.output.is_external_memory = 1;
        c.output.u.RGBA = WebPRGBABuffer { rgba: buf.as_mut_ptr(), stride: w as i32 * 4, size: buf.len() };
        if WebPDecode(data.as_ptr(), data.len(), &mut c) != VP8StatusCode::VP8_STATUS_OK { return err("The WebP file is damaged.") }
    }
    color::to_srgb(&mut buf, blocks.icc.as_deref());
    let orientation = blocks.exif.and_then(meta::orientation).unwrap_or(1);
    Ok(Picture { pixels: Pixels::straight(w, h, buf, f.has_alpha != 0), orientation, full: (fw, fh), preview: (w, h) != (fw, fh), page: 0, pages: 1 })
}

/// Lossy WebP, used for cached thumbnails with transparency.
pub fn encode(p: &Pixels) -> Option<Vec<u8>> {
    let mut straight = p.rgba.clone();
    for c in straight.chunks_exact_mut(4) { let a = c[3] as u32; if a != 0 && a != 255 { for v in &mut c[..3] { *v = (*v as u32 * 255 / a).min(255) as u8 } } }
    let mut out = std::ptr::null_mut();
    unsafe {
        let n = WebPEncodeRGBA(straight.as_ptr(), p.w as i32, p.h as i32, p.w as i32 * 4, 85.0, &mut out);
        if n == 0 { return None }
        let v = std::slice::from_raw_parts(out, n).to_vec();
        WebPFree(out as *mut _);
        Some(v)
    }
}
