use crate::{Format, container, heif, raw::{self, Part}};
use exif::{Context, Exif, In, Reader, Tag, Value};

/// Everything the Info panel shows, in groups.
#[derive(Default, Debug, Clone)]
pub struct Metadata { pub groups: Vec<(String, Vec<(String, String)>)>, pub taken: Option<String>, pub gps: Option<(f64, f64)> }

fn read(raw: Vec<u8>) -> Option<Exif> {
    let mut r = Reader::new();
    // Damaged fields are common. Keep the good ones.
    r.continue_on_error(true);
    r.read_raw(raw).or_else(|e| e.distill_partial_result(|_| {})).ok()
}
fn number(e: &Exif, t: Tag, ifd: In) -> Option<u32> { e.get_field(t, ifd)?.value.get_uint(0) }

pub fn orientation(raw: Vec<u8>) -> Option<u8> { number(&read(raw)?, Tag::Orientation, In::PRIMARY).map(|v| v as u8).filter(|v| (1..=8).contains(v)) }

/// When the photo was taken, as `2024-05-06 07:08:09`.
pub fn taken(raw: Vec<u8>) -> Option<String> {
    let e = read(raw)?;
    // Canon CR3 keeps this tag in a block of its own, where it has no context.
    let f = e.get_field(Tag::DateTimeOriginal, In::PRIMARY).or_else(|| e.fields().find(|f| f.tag.number() == Tag::DateTimeOriginal.number()))?;
    Some(f.value.display_as(Tag::DateTimeOriginal).to_string()).filter(|s| s.len() >= 10 && !s.starts_with("0000"))
}

/// Whether the block says anything about the camera.
pub fn taken_or_model(raw: &[u8]) -> bool { read(raw.to_vec()).is_some_and(|e| e.get_field(Tag::Model, In::PRIMARY).is_some() || e.get_field(Tag::DateTimeOriginal, In::PRIMARY).is_some()) }

pub fn thumbnail(raw: Vec<u8>) -> Option<(Vec<u8>, u8)> {
    let e = read(raw)?;
    let (at, len) = (number(&e, Tag::JPEGInterchangeFormat, In::THUMBNAIL)? as usize, number(&e, Tag::JPEGInterchangeFormatLength, In::THUMBNAIL)? as usize);
    let o = number(&e, Tag::Orientation, In::PRIMARY).filter(|v| (1..=8).contains(v)).unwrap_or(1);
    Some((e.buf().get(at..at.checked_add(len)?)?.to_vec(), o as u8))
}

pub fn metadata(data: &[u8], format: Format) -> Metadata {
    crate::guard(|| Ok(collect(data, format))).unwrap_or_default()
}

/// How the file is stored, which says nothing about the photo. In camera files these describe a tiny preview.
const STORAGE: &[Tag] = &[Tag::ImageWidth, Tag::ImageLength, Tag::BitsPerSample, Tag::Compression, Tag::PhotometricInterpretation, Tag::SamplesPerPixel, Tag::RowsPerStrip, Tag::PlanarConfiguration, Tag::ReferenceBlackWhite, Tag::YCbCrPositioning, Tag::YCbCrSubSampling, Tag::YCbCrCoefficients, Tag::ComponentsConfiguration, Tag::JPEGInterchangeFormat, Tag::JPEGInterchangeFormatLength, Tag::ExifVersion, Tag::FlashpixVersion, Tag::SceneType, Tag::FileSource, Tag::CFAPattern];

fn collect(data: &[u8], format: Format) -> Metadata {
    let mut m = Metadata::default();
    let b = match format { Format::Heic | Format::Avif => heif::blocks(data), Format::Jxl => jxl(data), _ => container::blocks(data, format) };
    let (mut xmp, mut iptc) = (b.xmp, b.iptc);
    let parts = if format == Format::Raw { raw::exif(data) } else { b.exif.into_iter().map(|e| (e, Part::Main)).collect() };
    let mut fields: Vec<(Tag, Value, String)> = Vec::new();
    for (block, part) in parts {
        let Some(e) = read(block) else { continue };
        for f in e.fields().filter(|f| f.ifd_num == In::PRIMARY) {
            let context = match part { Part::Main => f.tag.context(), Part::Photo => Context::Exif, Part::Gps => Context::Gps };
            let tag = Tag(context, f.tag.number());
            fields.push((tag, f.value.clone(), f.value.display_as(tag).to_string()));
            if part == Part::Main { fields.last_mut().unwrap().2 = f.display_value().with_unit(&e).to_string() }
        }
    }
    let mut list = Vec::new();
    for (tag, value, text) in &fields {
        // TIFF keeps XMP and IPTC in ordinary fields.
        match (tag.number(), value) {
            (700, Value::Byte(v) | Value::Undefined(v, _)) => { xmp.get_or_insert_with(|| v.clone()); continue }
            (33723, Value::Undefined(v, _) | Value::Byte(v)) => { iptc.get_or_insert_with(|| v.clone()); continue }
            _ => {}
        }
        if matches!(*tag, Tag::MakerNote | Tag::UserComment | Tag::StripOffsets | Tag::StripByteCounts | Tag::TileOffsets | Tag::TileByteCounts) || STORAGE.contains(tag) || tag.description().is_none() { continue }
        let v = text.trim_matches(|c: char| c == '"' || c.is_whitespace()).to_string();
        if !v.is_empty() && v.len() < 400 { list.push((spaced(&tag.to_string()), v)) }
    }
    m.taken = [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime].iter().find_map(|t| fields.iter().find(|f| f.0 == *t)).map(|f| f.2.clone()).filter(|s| s.len() >= 10 && !s.starts_with("0000"));
    m.gps = gps(&fields);
    if let Some((a, o)) = m.gps { list.push(("GPS Position".into(), format!("{a:.6}, {o:.6}"))) }
    if !list.is_empty() { m.groups.push(("EXIF".into(), list)) }
    if let Some(list) = iptc.map(|d| read_iptc(&d)).filter(|l| !l.is_empty()) { m.groups.push(("IPTC".into(), list)) }
    if let Some(list) = xmp.map(|d| read_xmp(&d)).filter(|l| !l.is_empty()) { m.groups.push(("XMP".into(), list)) }
    m
}

/// `ExposureTime` becomes `Exposure Time`.
fn spaced(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut o = String::new();
    for i in 0..c.len() {
        if i > 0 && c[i].is_uppercase() && (c[i - 1].is_lowercase() || c.get(i + 1).is_some_and(|n| n.is_lowercase())) { o.push(' ') }
        o.push(c[i]);
    }
    o
}

fn gps(fields: &[(Tag, Value, String)]) -> Option<(f64, f64)> {
    let get = |t: Tag| fields.iter().find(|f| f.0 == t).map(|f| &f.1);
    let part = |t, r, neg: u8| {
        let Value::Rational(v) = get(t)? else { return None };
        let d = v.first()?.to_f64() + v.get(1)?.to_f64() / 60.0 + v.get(2).map_or(0.0, |s| s.to_f64()) / 3600.0;
        let minus = matches!(get(r)?, Value::Ascii(a) if a.first().is_some_and(|s| s.first() == Some(&neg)));
        d.is_finite().then_some(if minus { -d } else { d })
    };
    Some((part(Tag::GPSLatitude, Tag::GPSLatitudeRef, b'S')?, part(Tag::GPSLongitude, Tag::GPSLongitudeRef, b'W')?)).filter(|p| *p != (0.0, 0.0))
}

fn read_iptc(d: &[u8]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while let Some(h) = d.get(i..i + 5) {
        if h[0] != 0x1c { i += 1; continue }
        let len = u16::from_be_bytes([h[3], h[4]]) as usize;
        let Some(v) = d.get(i + 5..i + 5 + len) else { break };
        i += 5 + len;
        if h[1] != 2 { continue }
        let name = match h[2] { 5 => "Title", 25 => "Keywords", 40 => "Instructions", 55 => "Date Created", 80 => "Author", 85 => "Author Title", 90 => "City", 95 => "State", 101 => "Country", 105 => "Headline", 110 => "Credit", 115 => "Source", 116 => "Copyright", 120 => "Caption", 122 => "Caption Writer", _ => continue };
        let text = String::from_utf8(v.to_vec()).unwrap_or_else(|_| v.iter().map(|b| *b as char).collect());
        match out.iter_mut().find(|(n, _)| n == name) { Some((_, o)) => { o.push_str(", "); o.push_str(&text) } None => out.push((name.into(), text)) }
    }
    out
}

fn read_xmp(d: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(d);
    let text = text.trim_matches(|c: char| c == '\0' || c == '\u{feff}' || c.is_whitespace());
    let Ok(doc) = roxmltree::Document::parse(text) else { return Vec::new() };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, v: &str| { let v = v.trim(); if !v.is_empty() && v.len() < 400 && out.len() < 200 { let n = spaced(&name[..1].to_uppercase()) + &spaced(&name[1..]); if !out.contains(&(n.clone(), v.into())) { out.push((n, v.into())) } } };
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    for desc in doc.descendants().filter(|n| n.has_tag_name((RDF, "Description"))) {
        // Nested descriptions hold editing history, which nobody reads.
        if desc.ancestors().skip(1).any(|a| a.has_tag_name((RDF, "Description"))) { continue }
        for a in desc.attributes().filter(|a| a.namespace() != Some(RDF)) { add(a.name(), a.value()) }
        for c in desc.children().filter(|c| c.is_element()) {
            let items: Vec<&str> = c.descendants().filter(|n| n.has_tag_name((RDF, "li")) && !n.children().any(|x| x.is_element())).filter_map(|n| n.text()).collect();
            if !items.is_empty() { add(c.tag_name().name(), &items.join(", ")) } else if let Some(t) = c.text() { add(c.tag_name().name(), t) }
        }
    }
    out
}

fn jxl(data: &[u8]) -> container::Blocks {
    use jxl_oxide::{AuxBoxData, JxlImage};
    let mut b = container::Blocks::default();
    if let Ok(img) = JxlImage::builder().read(std::io::Cursor::new(data)) {
        if let Ok(AuxBoxData::Data(e)) = img.aux_boxes().first_exif() { b.exif = Some(e.payload().to_vec()) }
        if let AuxBoxData::Data(x) = img.aux_boxes().first_xml() { b.xmp = Some(x.to_vec()) }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_iptc_and_xmp() {
        let iptc = [&[0x1c, 2, 25, 0, 3][..], b"cat", &[0x1c, 2, 25, 0, 3], b"dog", &[0x1c, 2, 120, 0, 2], b"Hi"].concat();
        assert_eq!(read_iptc(&iptc), [("Keywords".into(), "cat, dog".into()), ("Caption".into(), "Hi".into())]);
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        assert_eq!(read_xmp(xmp), [("Rating".into(), "4".into()), ("Subject".into(), "a, b".into())]);
        assert_eq!(spaced("ISOSpeedRatings"), "ISO Speed Ratings");
    }
}
