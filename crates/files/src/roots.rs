use std::{ffi::OsString, io, os::windows::ffi::{OsStrExt, OsStringExt}, path::{Component, Path, PathBuf, Prefix}};
use windows::{Win32::{Foundation::WIN32_ERROR, NetworkManagement::{NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree}, WNet::WNetGetConnectionW}, Storage::FileSystem::*}, core::{PCWSTR, PWSTR}};

#[derive(Clone, Debug)]
pub struct Root { pub path: PathBuf, pub label: String, pub network: bool }

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> { s.as_ref().encode_wide().chain([0]).collect() }
fn text(w: &[u16]) -> String { OsString::from_wide(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())]).to_string_lossy().into_owned() }

/// All drives. Network and removable drives are not touched, because a dead one could block for a long time.
pub fn roots() -> Vec<Root> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| {
        let letter = (b'A' + i) as char;
        let path = format!("{letter}:\\");
        let w = wide(&path);
        let ty = unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) };
        let name = match ty {
            DRIVE_REMOTE => {
                let mut buf = [0u16; 512];
                let mut len = buf.len() as u32;
                let local = wide(format!("{letter}:"));
                let r = unsafe { WNetGetConnectionW(PCWSTR(local.as_ptr()), Some(PWSTR(buf.as_mut_ptr())), &mut len) };
                if r == WIN32_ERROR(0) { text(&buf) } else { "Network drive".into() }
            }
            DRIVE_REMOVABLE => "Removable drive".into(),
            DRIVE_CDROM => "Disc drive".into(),
            _ => {
                let mut buf = [0u16; 261];
                let ok = unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut buf), None, None, None, None) }.is_ok();
                let t = if ok { text(&buf) } else { String::new() };
                if t.is_empty() { "Local disk".into() } else { t }
            }
        };
        Root { path: path.into(), label: format!("{name} ({letter}:)"), network: ty == DRIVE_REMOTE }
    }).collect()
}

fn prefix(path: &Path) -> Option<Prefix<'_>> {
    match path.components().next() { Some(Component::Prefix(p)) => Some(p.kind()), _ => None }
}

pub fn is_network(path: &Path) -> bool {
    match prefix(path) {
        Some(Prefix::UNC(..) | Prefix::VerbatimUNC(..)) => true,
        Some(Prefix::Disk(d) | Prefix::VerbatimDisk(d)) => {
            let w = wide(format!("{}:\\", d as char));
            unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) == DRIVE_REMOTE }
        }
        _ => path.as_os_str().as_encoded_bytes().starts_with(br"\\"),
    }
}

/// Names the share a path lives on, so each share can have its own workers. `None` for local disks.
pub fn share_key(path: &Path) -> Option<String> {
    if !is_network(path) { return None }
    Some(match prefix(path) {
        Some(Prefix::UNC(s, h) | Prefix::VerbatimUNC(s, h)) => format!(r"\\{}\{}", s.to_string_lossy(), h.to_string_lossy()).to_lowercase(),
        Some(Prefix::Disk(d) | Prefix::VerbatimDisk(d)) => format!("{}:", (d as char).to_ascii_lowercase()),
        _ => path.to_string_lossy().to_lowercase(),
    })
}

/// The shares of `\\server`. Hidden ones, which end in `$`, are left out.
pub fn list_shares(server: &str) -> io::Result<Vec<PathBuf>> {
    let host = format!(r"\\{}", server.trim_matches('\\'));
    crate::check_path(Path::new(&format!(r"{host}\x"))).map_err(io::Error::other)?;
    let w = wide(&host);
    let (mut buf, mut read, mut total) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
    let code = unsafe { NetShareEnum(PCWSTR(w.as_ptr()), 1, &mut buf, MAX_PREFERRED_LENGTH, &mut read, &mut total, None) };
    if code != 0 { return Err(io::Error::from_raw_os_error(code as i32)) }
    let items = unsafe { std::slice::from_raw_parts(buf as *const SHARE_INFO_1, read as usize) };
    let mut out: Vec<PathBuf> = items.iter().filter(|s| s.shi1_type.0 & 0xff == 0).filter_map(|s| unsafe { s.shi1_netname.to_string() }.ok())
        .filter(|n| !n.ends_with('$')).map(|n| PathBuf::from(format!(r"{host}\{n}"))).collect();
    unsafe { NetApiBufferFree(Some(buf as *const _)) };
    out.sort();
    Ok(out)
}

/// `path` itself, or the closest parent folder that exists.
pub fn nearest_existing(path: &Path) -> Option<PathBuf> { path.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf) }
