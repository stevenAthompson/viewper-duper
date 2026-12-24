//! Times the steps of opening a JPEG, and compares the pixels with those of libjpeg-turbo alone. Usage: jpeg_speed FILE...
use std::time::Instant;
use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};
#[allow(clippy::disallowed_methods)]
fn main() {
    for f in std::env::args().skip(1) {
        let t = Instant::now();
        let data = std::fs::read(&f).unwrap();
        let read = t.elapsed();
        let best = |g: &mut dyn FnMut()| (0..5).map(|_| { let t = Instant::now(); g(); t.elapsed().as_secs_f64() * 1e3 }).fold(f64::MAX, f64::min);
        let raw = |n: usize, format: PixelFormat| { let mut d = Decompressor::new().unwrap(); let h = d.read_header(&data).unwrap(); let s = ScalingFactor::new(1, n); d.set_scaling_factor(s).unwrap(); let (w, h) = (s.scale(h.width), s.scale(h.height)); let mut b = vec![0u8; w * h * 4]; d.decompress(&data, Image { pixels: &mut b[..], width: w, pitch: w * 4, height: h, format }).unwrap(); };
        let (a, b, c) = (best(&mut || raw(1, PixelFormat::RGBA)), best(&mut || raw(2, PixelFormat::RGBA)), best(&mut || raw(8, PixelFormat::RGBA)));
        let whole = best(&mut || { decode::decode(&data, decode::Format::Jpeg, Default::default()).unwrap(); });
        let p = decode::decode(&data, decode::Format::Jpeg, Default::default()).unwrap();
        let mut d = Decompressor::new().unwrap();
        let mut plain = vec![0u8; p.pixels.rgba.len()];
        let (w, h) = (p.pixels.w as usize, p.pixels.h as usize);
        d.decompress(&data, Image { pixels: &mut plain[..], width: w, pitch: w * 4, height: h, format: PixelFormat::RGBA }).unwrap();
        let same = if plain == p.pixels.rgba { "same pixels" } else if data.windows(11).any(|w| w == b"ICC_PROFILE") { "other pixels, because the colour profile was applied" } else { "OTHER PIXELS" };
        let h = best(&mut || { decode::histogram(&p.pixels); });
        println!("{:.1} MB: read {:.1}, turbojpeg full {a:.0}, half {b:.0}, eighth {c:.0}, our decode {whole:.0}, histogram {h:.1} ms, {same}", data.len() as f64 / 1e6, read.as_secs_f64() * 1e3);
    }
}
