use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use rayon::prelude::*;

/// Converts straight-alpha RGBA from the colour space of `icc` to sRGB.
pub fn to_srgb(rgba: &mut [u8], icc: Option<&[u8]>) {
    let Some(profile) = icc.and_then(|b| ColorProfile::new_from_slice(b).ok()) else { return };
    if profile.color_space != DataColorSpace::Rgb { return }
    let Ok(t) = profile.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgba, TransformOptions::default()) else { return };
    // Most profiles describe sRGB itself. Try a few colours, and skip the work when nothing would change.
    let probe: Vec<u8> = (0..125u32).flat_map(|i| [(i % 5 * 63) as u8, (i / 5 % 5 * 63) as u8, (i / 25 * 63) as u8, 255]).collect();
    let mut out = vec![0; probe.len()];
    if t.transform(&probe, &mut out).is_err() || probe.iter().zip(&out).all(|(a, b)| a.abs_diff(*b) <= 2) { return }
    rgba.par_chunks_mut(4 * 16384).for_each_init(|| vec![0u8; 4 * 16384], |tmp, c| {
        let tmp = &mut tmp[..c.len()];
        if t.transform(c, tmp).is_ok() { c.copy_from_slice(tmp) }
    });
}

/// Grey profiles only change the tone curve, which sRGB is close enough to, so they are ignored.
/// `cmyk` holds ink amounts, where 255 is full ink.
pub fn cmyk_to_rgba(cmyk: &[u8], icc: Option<&[u8]>) -> Vec<u8> {
    let mut out = vec![255u8; cmyk.len()];
    let t = icc.and_then(|b| ColorProfile::new_from_slice(b).ok()).filter(|p| p.color_space == DataColorSpace::Cmyk)
        .and_then(|p| p.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgba, TransformOptions::default()).ok());
    out.par_chunks_mut(4 * 16384).zip(cmyk.par_chunks(4 * 16384)).for_each(|(o, c)| {
        if t.as_ref().is_some_and(|t| t.transform(c, o).is_ok()) {
            o.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        } else {
            for (o, c) in o.chunks_exact_mut(4).zip(c.chunks_exact(4)) {
                for i in 0..3 { o[i] = ((255 - c[i] as u32) * (255 - c[3] as u32) / 255) as u8 }
                o[3] = 255;
            }
        }
    });
    out
}

/// One HDR pixel to SDR. Input is linear light in nits with BT.2020 colours. Output is sRGB, 0 to 1.
/// The video shader in `render` uses the same steps.
pub fn tone_map_rgb(rgb: [f32; 3]) -> [f32; 3] {
    const WHITE: f32 = 203.0;
    let [r, g, b] = rgb.map(|v| v / WHITE);
    let lin = [1.6605 * r - 0.5876 * g - 0.0728 * b, -0.1246 * r + 1.1329 * g - 0.0083 * b, -0.0182 * r - 0.1006 * g + 1.1187 * b];
    // Scale all channels together, so bright colours keep their hue.
    let peak = lin[0].max(lin[1]).max(lin[2]).max(1e-6);
    let scale = shoulder(peak) / peak;
    lin.map(|v| { let v = (v * scale).clamp(0.0, 1.0); if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } })
}

/// Leaves values up to 0.75 alone and bends the rest so 1000 nits lands on 1.0.
fn shoulder(x: f32) -> f32 {
    const KNEE: f32 = 0.75;
    const TOP: f32 = 1000.0 / 203.0;
    if x <= KNEE { return x }
    let t = ((x - KNEE) / (TOP - KNEE)).min(1.0);
    KNEE + (1.0 - KNEE) * (1.0 - (1.0 - t).powi(4))
}

/// PQ code value (0 to 1) to nits.
pub fn pq(v: f32) -> f32 {
    let p = v.max(0.0).powf(1.0 / 78.84375);
    10000.0 * ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.1593017578125)
}

/// HLG code value (0 to 1) to nits on a 1000 nit screen, without the hue-dependent part of the system gamma.
pub fn hlg(v: f32) -> f32 {
    let scene = if v <= 0.5 { v * v / 3.0 } else { (((v - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0 };
    1000.0 * scene.powf(1.2)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hdr { Pq, Hlg }

/// HDR pixels with 16 bits per colour, as video stills have them, to normal ones.
pub fn from_hdr48(w: u32, h: u32, rgb: &[u16], kind: Hdr) -> crate::Pixels {
    let lut: Vec<f32> = (0..4096).map(|v| { let v = v as f32 / 4095.0; if kind == Hdr::Pq { pq(v) } else { hlg(v) } }).collect();
    let mut rgba = vec![255u8; rgb.len() / 3 * 4];
    rgba.par_chunks_exact_mut(4).zip(rgb.par_chunks_exact(3)).for_each(|(o, c)| { let t = tone_map_rgb([0, 1, 2].map(|i| lut[c[i] as usize >> 4])); for i in 0..3 { o[i] = (t[i] * 255.0 + 0.5) as u8 } });
    crate::Pixels { w, h, rgba, opaque: true }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hdr_curves_hit_known_points() {
        assert!((pq(0.5081) - 100.0).abs() < 1.0);
        assert!((pq(1.0) - 10000.0).abs() < 1.0);
        assert!((hlg(1.0) - 1000.0).abs() < 2.0);
        let white = tone_map_rgb([203.0; 3]);
        assert!(white[0] > 0.88 && white[0] < 1.0 && (white[0] - white[2]).abs() < 0.01, "{white:?}");
        assert!(tone_map_rgb([1000.0; 3])[1] > 0.99);
        assert!(tone_map_rgb([0.0; 3])[1] < 0.001);
    }
    #[test]
    fn plain_srgb_profile_changes_nothing() {
        let icc = ColorProfile::new_srgb().encode().unwrap();
        let mut px = vec![10, 200, 90, 255];
        to_srgb(&mut px, Some(&icc));
        assert_eq!(px, [10, 200, 90, 255]);
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        let mut px = vec![200, 60, 60, 255];
        to_srgb(&mut px, Some(&p3));
        assert!(px[0] > 210, "{px:?}");
    }
}
