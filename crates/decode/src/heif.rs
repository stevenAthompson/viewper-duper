use crate::{Context, Options, Picture, Pixels, Result, check_size, color, container::Blocks, err};
use libheif_rs::{ColorSpace, HeifContext, ImageHandle, LibHeif, RgbChroma, TransferCharacteristics};
use rayon::prelude::*;

fn image(data: &[u8], page: u32) -> Result<(HeifContext<'_>, ImageHandle, u32)> {
    let ctx = HeifContext::read_from_bytes(data).why()?;
    let pages = ctx.image_ids().len().max(1) as u32;
    let handle = if page == 0 || pages == 1 { ctx.primary_image_handle().why()? } else {
        // Page 0 is the main picture. The others follow in file order.
        let mut all = ctx.top_level_image_handles();
        all.retain(|h| !h.is_primary());
        if all.is_empty() { return err("The page does not exist.") }
        all.swap_remove((page as usize - 1).min(all.len() - 1))
    };
    check_size(handle.width(), handle.height())?;
    Ok((ctx, handle, pages))
}

pub fn decode(data: &[u8], o: Options) -> Result<Picture> {
    let (_ctx, mut handle, pages) = image(data, o.page)?;
    let full = (handle.width(), handle.height());
    let mut preview = false;
    if let Some(edge) = o.edge && handle.number_of_thumbnails() > 0 {
        let mut ids = [0; 1];
        if handle.thumbnail_ids(&mut ids) == 1 && let Ok(t) = handle.thumbnail(ids[0]) && t.width().max(t.height()) >= edge { handle = t; preview = true }
    }
    let lib = LibHeif::new();
    let transfer = handle.color_profile_nclx().map(|n| n.transfer_characteristics());
    let hdr: Option<fn(f32) -> f32> = match transfer {
        Some(TransferCharacteristics::ITU_R_BT_2100_0_PQ) => Some(color::pq),
        Some(TransferCharacteristics::ITU_R_BT_2100_0_HLG) => Some(color::hlg),
        _ => None,
    };
    let alpha = handle.has_alpha_channel();
    let chroma = if hdr.is_some() { RgbChroma::HdrRgbaLe } else { RgbChroma::Rgba };
    let img = lib.decode(&handle, ColorSpace::Rgb(chroma), None).why()?;
    let planes = img.planes();
    let Some(p) = planes.interleaved else { return err("The picture has no colour data.") };
    let (w, h) = (p.width as usize, p.height as usize);
    check_size(p.width, p.height)?;
    let mut rgba = vec![0u8; w * h * 4];
    if let Some(curve) = hdr {
        let max = ((1u32 << p.bits_per_pixel) - 1) as f32;
        let lut: Vec<f32> = (0..=max as usize).map(|v| curve(v as f32 / max)).collect();
        rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, row)| {
            let src = &p.data[y * p.stride..][..w * 8];
            for (o, s) in row.chunks_exact_mut(4).zip(src.chunks_exact(8)) {
                let v = |i: usize| (u16::from_le_bytes([s[i * 2], s[i * 2 + 1]]) as usize).min(lut.len() - 1);
                let c = color::tone_map_rgb([lut[v(0)], lut[v(1)], lut[v(2)]]);
                for i in 0..3 { o[i] = (c[i] * 255.0 + 0.5) as u8 }
                o[3] = (v(3) as f32 / max * 255.0 + 0.5) as u8;
            }
        });
    } else {
        rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, row)| row.copy_from_slice(&p.data[y * p.stride..][..w * 4]));
        color::to_srgb(&mut rgba, handle.color_profile_raw().map(|c| c.data).as_deref());
    }
    // libheif has already applied rotation and mirroring.
    Ok(Picture { pixels: Pixels::straight(p.width, p.height, rgba, alpha), orientation: 1, full, preview, page: o.page, pages })
}

pub fn blocks(data: &[u8]) -> Blocks {
    let mut b = Blocks::default();
    let Ok((_ctx, handle, _)) = image(data, 0) else { return b };
    for m in handle.all_metadata() {
        if m.item_type.0 == *b"Exif" {
            // The block starts with the distance to the TIFF header.
            let skip = m.raw_data.get(..4).map(|v| u32::from_be_bytes(v.try_into().unwrap()) as usize + 4);
            b.exif = skip.and_then(|s| m.raw_data.get(s..)).map(Into::into);
        } else if m.content_type.contains("rdf+xml") { b.xmp = Some(m.raw_data) }
    }
    b
}
