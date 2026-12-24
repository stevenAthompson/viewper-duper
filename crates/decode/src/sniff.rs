#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Format { Jpeg, Png, Gif, WebP, Bmp, Tiff, Ico, Avif, Heic, Jxl, Psd, Tga, Svg, Raw, Video, Unknown }
impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG", Self::Png => "PNG", Self::Gif => "GIF", Self::WebP => "WebP", Self::Bmp => "BMP", Self::Tiff => "TIFF", Self::Ico => "Icon", Self::Avif => "AVIF",
            Self::Heic => "HEIC", Self::Jxl => "JPEG XL", Self::Psd => "Photoshop", Self::Tga => "TGA", Self::Svg => "SVG", Self::Raw => "Camera RAW", Self::Video => "Video", Self::Unknown => "Unknown",
        }
    }
}

/// Finds the format from the content. The extension only decides where the content cannot: TGA has no
/// signature, and most camera RAW files look like TIFF. 4 KB of `head` is enough.
pub fn sniff(head: &[u8], ext: &str) -> Format {
    let ext = ext.to_ascii_lowercase();
    let raw = matches!(ext.as_str(), "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "raf" | "rw2" | "nrw" | "pef" | "srw" | "crw" | "sr2");
    let at = |i: usize, s: &[u8]| head.get(i..i + s.len()) == Some(s);
    if at(0, b"\xff\xd8\xff") { return Format::Jpeg }
    if at(0, b"\x89PNG\r\n\x1a\n") { return Format::Png }
    if at(0, b"GIF8") { return Format::Gif }
    if at(0, b"RIFF") && at(8, b"WEBP") { return Format::WebP }
    if at(0, b"FUJIFILM") || at(0, b"IIRO") || at(0, b"IIRS") || at(0, b"MMOR") || at(0, b"IIU\0") || at(6, b"HEAPCCDR") { return Format::Raw }
    if at(0, b"II*\0") || at(0, b"MM\0*") || at(0, b"II+\0") || at(0, b"MM\0+") { return if raw || at(8, b"CR") { Format::Raw } else { Format::Tiff } }
    if at(0, b"\xff\x0a") || at(0, b"\0\0\0\x0cJXL \r\n\x87\n") { return Format::Jxl }
    if at(0, b"8BPS") { return Format::Psd }
    if at(0, b"BM") && head.len() > 18 && matches!(head[14], 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124) { return Format::Bmp }
    if at(4, b"ftyp") {
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let brands = head.get(8..len.clamp(12, 256).min(head.len())).unwrap_or(&[]);
        let has = |b: &[u8]| brands.chunks_exact(4).enumerate().any(|(i, c)| i != 1 && c == b);
        if has(b"crx ") { return Format::Raw }
        if has(b"avif") || has(b"avis") { return Format::Avif }
        if [&b"heic"[..], b"heix", b"hevc", b"hevx", b"heim", b"heis", b"mif1", b"msf1"].iter().any(|b| has(b)) { return Format::Heic }
        return Format::Video;
    }
    let video = at(0, b"\x1aE\xdf\xa3") || (at(0, b"RIFF") && at(8, b"AVI ")) || at(0, b"\x30\x26\xb2\x75\x8e\x66\xcf\x11") || at(0, b"\0\0\x01\xba") || at(0, b"\0\0\x01\xb3")
        || at(0, b"FLV\x01") || at(0, b"OggS") || at(0, b"\x06\x0e\x2b\x34\x02\x05\x01\x01") || at(4, b"moov") || at(4, b"mdat") || at(4, b"wide") || at(4, b"free") || at(4, b"skip")
        || (at(0, b"\x47") && (at(188, b"\x47") && at(376, b"\x47"))) || (at(4, b"\x47") && at(196, b"\x47") && at(388, b"\x47"));
    if video { return Format::Video }
    if at(0, b"\0\0\x01\0") || at(0, b"\0\0\x02\0") && matches!(ext.as_str(), "ico" | "cur") { return Format::Ico }
    if matches!(ext.as_str(), "svg" | "svgz") && at(0, b"\x1f\x8b") { return Format::Svg }
    let text = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    if text.contains("<svg") { return Format::Svg }
    if ext == "tga" { return Format::Tga }
    if raw { return Format::Raw }
    Format::Unknown
}
