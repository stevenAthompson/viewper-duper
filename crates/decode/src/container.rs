//! Finds the EXIF, XMP, IPTC and ICC blocks inside image files.
use crate::Format;

#[derive(Default, Debug)]
pub struct Blocks { pub exif: Option<Vec<u8>>, pub xmp: Option<Vec<u8>>, pub iptc: Option<Vec<u8>>, pub icc: Option<Vec<u8>> }

fn be16(d: &[u8], i: usize) -> Option<usize> { Some(u16::from_be_bytes(d.get(i..i + 2)?.try_into().ok()?) as usize) }
fn be32(d: &[u8], i: usize) -> Option<usize> { Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?) as usize) }
fn le32(d: &[u8], i: usize) -> Option<usize> { Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?) as usize) }

pub fn blocks(data: &[u8], format: Format) -> Blocks {
    let mut b = Blocks::default();
    let _ = match format {
        Format::Jpeg => jpeg(data, &mut b),
        Format::Png => png(data, &mut b),
        Format::WebP => webp(data, &mut b),
        Format::Psd => psd(data, &mut b),
        Format::Tiff => { b.exif = Some(data.to_vec()); None }
        _ => None,
    };
    b
}

fn jpeg(d: &[u8], b: &mut Blocks) -> Option<()> {
    let mut i = 2;
    let mut icc: Vec<(u8, &[u8])> = Vec::new();
    loop {
        while *d.get(i)? == 0xff && *d.get(i + 1)? == 0xff { i += 1 }
        let marker = *d.get(i + 1)?;
        if d[i] != 0xff || marker == 0xda || marker == 0xd9 { break }
        let len = be16(d, i + 2)?;
        let Some(seg) = d.get(i + 4..i + 2 + len) else { break };
        match marker {
            0xe1 if seg.starts_with(b"Exif\0") && b.exif.is_none() => b.exif = seg.get(6..).map(Into::into),
            0xe1 if seg.starts_with(b"http://ns.adobe.com/xap/1.0/\0") => b.xmp = Some(seg[29..].into()),
            0xe2 if seg.starts_with(b"ICC_PROFILE\0") && seg.len() > 14 => icc.push((seg[12], &seg[14..])),
            0xed if seg.starts_with(b"Photoshop 3.0\0") => resources(&seg[14..], b),
            _ => {}
        }
        i += 2 + len;
    }
    if !icc.is_empty() {
        icc.sort_by_key(|(n, _)| *n);
        b.icc = Some(icc.into_iter().flat_map(|(_, s)| s.iter().copied()).collect());
    }
    Some(())
}

/// Photoshop image resources, found in JPEG and PSD files.
fn resources(d: &[u8], b: &mut Blocks) {
    let mut i = 0;
    let mut next = || {
        if d.get(i..i + 4)? != b"8BIM" { return None }
        let id = be16(d, i + 4)?;
        let name = (*d.get(i + 6)? as usize + 2) & !1;
        let len = be32(d, i + 6 + name)?;
        let start = i + 10 + name;
        i = start + ((len + 1) & !1);
        Some((id, d.get(start..start + len)?))
    };
    while let Some((id, v)) = next() {
        match id { 0x0404 => b.iptc = Some(v.into()), 0x040f => b.icc = Some(v.into()), 0x0422 => b.exif = Some(v.into()), 0x0424 => b.xmp = Some(v.into()), _ => {} }
    }
}

fn png(d: &[u8], b: &mut Blocks) -> Option<()> {
    let mut i = 8;
    loop {
        let len = be32(d, i)?;
        let (kind, v) = (d.get(i + 4..i + 8)?, d.get(i + 8..i + 8 + len)?);
        match kind {
            b"eXIf" => b.exif = Some(v.into()),
            b"iTXt" if v.starts_with(b"XML:com.adobe.xmp\0\0\0") => {
                let mut parts = v[20..].splitn(3, |c| *c == 0);
                b.xmp = parts.nth(2).map(Into::into);
            }
            b"IEND" => return Some(()),
            _ => {}
        }
        i += 12 + len;
    }
}

fn webp(d: &[u8], b: &mut Blocks) -> Option<()> {
    let mut i = 12;
    loop {
        let len = le32(d, i + 4)?;
        let v = d.get(i + 8..i + 8 + len)?;
        match &d[i..i + 4] {
            b"ICCP" => b.icc = Some(v.into()),
            b"EXIF" => b.exif = Some(v.strip_prefix(b"Exif\0\0").unwrap_or(v).into()),
            b"XMP " => b.xmp = Some(v.into()),
            _ => {}
        }
        i += 8 + ((len + 1) & !1);
    }
}

fn psd(d: &[u8], b: &mut Blocks) -> Option<()> {
    let colors = be32(d, 26)?;
    let len = be32(d, 30 + colors)?;
    resources(d.get(34 + colors..34 + colors + len)?, b);
    Some(())
}
