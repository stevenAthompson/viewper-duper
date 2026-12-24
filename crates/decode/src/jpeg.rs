use crate::{Context, Picture, Pixels, Result, check_size, color, container, meta, parallel};
use turbojpeg::{Colorspace, Decompressor, Image, PixelFormat, ScalingFactor};

pub fn decode(data: &[u8], edge: Option<u32>) -> Result<Picture> {
    let mut d = Decompressor::new().why()?;
    // Files cut short still show the part that is there.
    d.set_accept_warnings(true);
    let _ = d.set_scan_limit(500);
    let head = d.read_header(data).why()?;
    check_size(head.width as u32, head.height as u32)?;
    let blocks = container::blocks(data, crate::Format::Jpeg);
    let mut scale = ScalingFactor::ONE;
    if let Some(edge) = edge && !head.is_lossless {
        // The JPEG decoder can work at 1/2, 1/4 or 1/8 size, which is several times faster.
        for n in [8, 4, 2] {
            let s = ScalingFactor::new(1, n);
            if s.scale(head.width.max(head.height)) >= edge as usize { scale = s; break }
        }
        d.set_scaling_factor(scale).why()?;
    }
    let cmyk = matches!(head.colorspace, Colorspace::CMYK | Colorspace::YCCK);
    let (w, h) = (scale.scale(head.width), scale.scale(head.height));
    let whole = scale == ScalingFactor::ONE && !cmyk && w * h > 2_000_000;
    let mut buf = if whole && let Some((pw, ph, b)) = parallel::decode(data, rayon::current_num_threads().min(16)) && (pw, ph) == (w, h) { b } else {
        let mut buf = vec![0u8; w * h * 4];
        let format = if cmyk { PixelFormat::CMYK } else { PixelFormat::RGBA };
        d.decompress(data, Image { pixels: &mut buf[..], width: w, pitch: w * 4, height: h, format }).why()?;
        buf
    };
    if cmyk {
        // Adobe stores CMYK inverted. Profiles expect 255 to mean full ink.
        buf.iter_mut().for_each(|v| *v = 255 - *v);
        buf = color::cmyk_to_rgba(&buf, blocks.icc.as_deref());
    } else {
        color::to_srgb(&mut buf, blocks.icc.as_deref());
    }
    let orientation = blocks.exif.and_then(meta::orientation).unwrap_or(1);
    let pixels = Pixels { w: w as u32, h: h as u32, rgba: buf, opaque: true };
    Ok(Picture { pixels, orientation, full: (head.width as u32, head.height as u32), preview: scale != ScalingFactor::ONE, page: 0, pages: 1 })
}

/// Cameras with 3:2 pictures store a 4:3 preview with black bars. Cuts it to the shape of the photo.
/// Returns `None` when the parts to cut off are not black, because then the preview shows something else.
fn without_bars(p: &Pixels, shape: f32) -> Option<Pixels> {
    let (w, h) = (p.w as usize, p.h as usize);
    let (cw, ch) = if shape > w as f32 / h as f32 { (w, (w as f32 / shape).round() as usize) } else { ((h as f32 * shape).round() as usize, h) };
    if cw < 16 || ch < 16 || cw > w || ch > h { return None }
    let (x, y) = ((w - cw) / 2, (h - ch) / 2);
    // The rows and columns next to the photo can be mixed with it.
    let bar = |i: usize| { let (px, py) = (i % w, i / w); px + 2 < x || px >= x + cw + 2 || py + 2 < y || py >= y + ch + 2 };
    let (mut sum, mut n) = (0u32, 0u32);
    for (_, c) in p.rgba.chunks_exact(4).enumerate().filter(|(i, _)| bar(*i)) { sum += c[0].max(c[1]).max(c[2]) as u32; n += 1 }
    if n == 0 || sum / n > 12 { return None }
    // One more pixel on each side that was cut, so that no dark line stays.
    let (dx, dy) = ((x > 0) as usize, (y > 0) as usize);
    let (x, y, cw, ch) = (x + dx, y + dy, cw - 2 * dx, ch - 2 * dy);
    let rgba = (y..y + ch).flat_map(|r| p.rgba[(r * w + x) * 4..][..cw * 4].iter().copied()).collect();
    Some(Pixels { w: cw as u32, h: ch as u32, rgba, opaque: true })
}

/// The small picture inside the EXIF block.
pub fn embedded(head: &[u8]) -> Option<Picture> {
    let blocks = container::blocks(head, crate::Format::Jpeg);
    let exif = blocks.exif?;
    let (thumb, orientation) = meta::thumbnail(exif)?;
    let mut p = decode(&thumb, None).ok()?;
    let full = Decompressor::new().ok()?.read_header(head).ok()?;
    let (a, b) = (full.width as f32 / full.height as f32, p.pixels.w as f32 / p.pixels.h as f32);
    if (a / b - 1.0).abs() > 0.03 { p.pixels = without_bars(&p.pixels, a)? }
    p.full = (full.width as u32, full.height as u32);
    p.orientation = orientation;
    p.preview = true;
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn preview(w: usize, h: usize, photo: impl Fn(usize, usize) -> bool, bar: u8) -> Pixels {
        Pixels { w: w as u32, h: h as u32, rgba: (0..w * h).flat_map(|i| if photo(i % w, i / w) { [200, 100, 50, 255] } else { [bar, bar, bar, 255] }).collect(), opaque: true }
    }
    #[test]
    fn black_bars_are_cut_off() {
        let p = without_bars(&preview(160, 120, |_, y| (7..113).contains(&y), 2), 1.5).unwrap();
        assert!(p.w == 160 && (103..=106).contains(&p.h) && p.rgba.chunks_exact(4).all(|c| c[0] == 200), "{}x{}", p.w, p.h);
        let p = without_bars(&preview(160, 120, |x, _| (40..120).contains(&x), 0), 0.667).unwrap();
        assert!(p.h == 120 && (76..=79).contains(&p.w) && p.rgba.chunks_exact(4).all(|c| c[0] == 200), "{}x{}", p.w, p.h);
        // Without black bars it is a different picture.
        assert!(without_bars(&preview(160, 120, |_, _| true, 0), 1.5).is_none());
        assert!(without_bars(&preview(160, 120, |_, _| true, 0), 20.0).is_none());
    }
}
