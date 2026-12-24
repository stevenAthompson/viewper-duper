use std::ffi::OsStr;

/// A first guess from the extension. The decoder checks the content before trusting it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub enum Kind { Image, Raw, Video, Other }

const IMAGE: &[&str] = &["jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "webp", "bmp", "dib", "tif", "tiff", "ico", "cur", "avif", "avifs", "heic", "heif", "hif", "jxl", "psd", "psb", "tga", "svg", "svgz"];
const RAW: &[&str] = &["cr2", "cr3", "nef", "arw", "dng", "orf", "raf", "rw2", "nrw", "pef", "srw", "crw", "sr2"];
const VIDEO: &[&str] = &["mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "asf", "mpg", "mpeg", "m2v", "ts", "mts", "m2ts", "vob", "3gp", "3g2", "flv", "ogv", "mxf"];

pub fn kind_of(name: &OsStr) -> Kind {
    let bytes = name.as_encoded_bytes();
    let Some(dot) = bytes.iter().rposition(|b| *b == b'.') else { return Kind::Other };
    let ext = &bytes[dot + 1..];
    if ext.is_empty() || ext.len() > 5 { return Kind::Other }
    let is = |list: &[&str]| list.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()));
    if is(IMAGE) { Kind::Image } else if is(RAW) { Kind::Raw } else if is(VIDEO) { Kind::Video } else { Kind::Other }
}
