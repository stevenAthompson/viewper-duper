use std::{fmt, fs::{File, OpenOptions}, io::{self, Read}, os::windows::fs::{MetadataExt, OpenOptionsExt}, path::{Component, Path, Prefix}};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};

#[derive(Debug)]
pub enum OpenError { OnlineOnly, InternetPath, TooLarge, Io(io::Error) }
impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::OnlineOnly => f.write_str("This file is stored online only. Opening it would download it."),
            Self::InternetPath => f.write_str("This path can reach the internet, so it was not opened."),
            Self::TooLarge => f.write_str("This file is too large to load."),
            Self::Io(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for OpenError {}
impl From<io::Error> for OpenError { fn from(e: io::Error) -> Self { Self::Io(e) } }

/// Refuses WebDAV paths, which Windows would send over HTTP, and device paths.
pub fn check_path(path: &Path) -> Result<(), OpenError> {
    let Some(Component::Prefix(p)) = path.components().next() else { return Ok(()) };
    let (server, share) = match p.kind() {
        Prefix::UNC(s, h) | Prefix::VerbatimUNC(s, h) => (s, h),
        Prefix::DeviceNS(_) => return Err(OpenError::InternetPath),
        _ => return Ok(()),
    };
    // `\\host@SSL\...` and `\\host@8080\...` select the WebDAV redirector.
    let webdav = server.to_string_lossy().contains('@') || share.eq_ignore_ascii_case("DavWWWRoot");
    if webdav { Err(OpenError::InternetPath) } else { Ok(()) }
}

pub fn is_online_only(path: &Path) -> io::Result<bool> {
    Ok(std::fs::symlink_metadata(path)?.file_attributes() & crate::listing::ONLINE_ONLY != 0)
}

/// Opens a file for reading only. Other programs can still change, rename or delete it.
pub fn open_read(path: &Path) -> Result<File, OpenError> {
    check_path(path)?;
    let attrs = std::fs::symlink_metadata(path)?.file_attributes();
    if attrs & crate::listing::ONLINE_ONLY != 0 { return Err(OpenError::OnlineOnly) }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && let Ok(target) = std::fs::read_link(path) { check_path(&target)? }
    Ok(OpenOptions::new().read(true).share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0).open(path)?)
}

pub fn read_all(path: &Path, limit: u64) -> Result<Vec<u8>, OpenError> {
    let file = open_read(path)?;
    let len = file.metadata()?.len();
    if len > limit { return Err(OpenError::TooLarge) }
    let mut out = Vec::with_capacity(len as usize + 1);
    // `take` also covers a file that grows while it is read.
    file.take(limit).read_to_end(&mut out)?;
    Ok(out)
}

pub fn read_head(path: &Path, len: usize) -> Result<Vec<u8>, OpenError> {
    let mut out = Vec::with_capacity(len);
    open_read(path)?.take(len as u64).read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_paths_that_reach_the_internet() {
        for bad in [r"\\example.com@SSL\DavWWWRoot\a.jpg", r"\\host@8080\x\a.jpg", r"\\host\DavWWWRoot\a.jpg", r"\\?\UNC\host@SSL\x\a.jpg", r"\\.\pipe\x"] {
            assert!(matches!(check_path(Path::new(bad)), Err(OpenError::InternetPath)), "{bad}");
        }
        for ok in [r"C:\a.jpg", r"\\nas\photos\a.jpg", r"\\192.168.1.5\photos", r"\\?\C:\a.jpg", "a@b.jpg"] {
            assert!(check_path(Path::new(ok)).is_ok(), "{ok}");
        }
    }
}
