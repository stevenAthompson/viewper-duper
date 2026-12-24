use crate::{Cancel, Kind, check_path, kind_of};
use std::{ffi::{OsStr, OsString, c_void}, io, os::windows::ffi::{OsStrExt, OsStringExt}, path::{Path, PathBuf}, time::{Duration, Instant}};
use windows::{Win32::{Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE}, Storage::FileSystem::*}, core::PCWSTR};

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: Box<OsStr>,
    pub size: u64,
    /// Windows FILETIME: 100 ns steps since 1601.
    pub modified: u64,
    pub kind: Kind,
    /// Stored in the cloud only. Reading it would make Windows download it.
    pub online_only: bool,
}

#[derive(Clone, Debug)]
pub struct Folder { pub name: OsString, pub path: PathBuf, pub hidden: bool }

struct Raw { name: OsString, attrs: u32, size: u64, modified: u64 }

struct Find(HANDLE);
impl Drop for Find { fn drop(&mut self) { unsafe { let _ = FindClose(self.0); } } }

pub(crate) const ONLINE_ONLY: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | FILE_ATTRIBUTE_RECALL_ON_OPEN.0 | FILE_ATTRIBUTE_OFFLINE.0;

fn wide_pattern(dir: &Path) -> Vec<u16> {
    let mut w: Vec<u16> = dir.as_os_str().encode_wide().map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c }).collect();
    let starts = |p: &str| w.iter().copied().zip(p.encode_utf16()).filter(|(a, b)| a == b).count() == p.len();
    // The \\?\ form allows paths longer than 260 characters.
    if !starts(r"\\?\") && dir.is_absolute() {
        let (prefix, skip) = if starts(r"\\") { (r"\\?\UNC\", 2) } else { (r"\\?\", 0) };
        w = prefix.encode_utf16().chain(w[skip..].iter().copied()).collect();
    }
    if w.last() != Some(&(b'\\' as u16)) { w.push(b'\\' as u16) }
    w.extend([b'*' as u16, 0]);
    w
}

fn scan(dir: &Path, mut f: impl FnMut(Raw) -> bool) -> io::Result<()> {
    check_path(dir).map_err(io::Error::other)?;
    let pattern = wide_pattern(dir);
    let mut data = WIN32_FIND_DATAW::default();
    let ptr = &mut data as *mut _ as *mut c_void;
    let find = match unsafe { FindFirstFileExW(PCWSTR(pattern.as_ptr()), FindExInfoBasic, ptr, FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH) } {
        Ok(h) => Find(h),
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    loop {
        let len = data.cFileName.iter().position(|c| *c == 0).unwrap_or(data.cFileName.len());
        let name = &data.cFileName[..len];
        if name != [b'.' as u16] && name != [b'.' as u16; 2] {
            let raw = Raw {
                name: OsString::from_wide(name),
                attrs: data.dwFileAttributes,
                size: (data.nFileSizeHigh as u64) << 32 | data.nFileSizeLow as u64,
                modified: (data.ftLastWriteTime.dwHighDateTime as u64) << 32 | data.ftLastWriteTime.dwLowDateTime as u64,
            };
            if !f(raw) { return Ok(()) }
        }
        if let Err(e) = unsafe { FindNextFileW(find.0, &mut data) } {
            return if e.code() == ERROR_NO_MORE_FILES.to_hresult() { Ok(()) } else { Err(e.into()) };
        }
    }
}

fn hidden(attrs: u32) -> bool { attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0 }
/// Windows' own folders, such as the recycle bin, have both flags. A folder with only the system flag is a normal one with its own icon.
fn protected(attrs: u32) -> bool { hidden(attrs) && attrs & FILE_ATTRIBUTE_SYSTEM.0 != 0 }
fn is_dir(attrs: u32) -> bool { attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0 }

/// The subfolders of `dir`, in natural order.
pub fn list_folders(dir: &Path, cancel: &Cancel) -> io::Result<Vec<Folder>> {
    let mut out = Vec::new();
    scan(dir, |r| {
        if is_dir(r.attrs) && !protected(r.attrs) {
            out.push(Folder { path: dir.join(&r.name), name: r.name, hidden: hidden(r.attrs) });
        }
        !cancel.is_cancelled()
    })?;
    out.sort_by(|a, b| crate::natural_cmp(&a.name, &b.name));
    Ok(out)
}

/// Sends the files of `dir` in batches as they are found, so the first rows can show at once.
/// With `recursive`, subfolders follow. Links to folders are skipped, so loops cannot happen.
pub fn stream_files(dir: &Path, recursive: bool, cancel: &Cancel, mut batch: impl FnMut(&Path, Vec<Entry>)) -> io::Result<()> {
    let mut queue = vec![dir.to_path_buf()];
    let mut first = true;
    while let Some(dir) = queue.pop() {
        let mut list = Vec::new();
        let mut last = Instant::now();
        let mut subs = Vec::new();
        let result = scan(&dir, |r| {
            if is_dir(r.attrs) {
                if recursive && !hidden(r.attrs) && r.attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 { subs.push(dir.join(&r.name)) }
            } else if !hidden(r.attrs) {
                list.push(Entry { kind: kind_of(&r.name), name: r.name.into_boxed_os_str(), size: r.size, modified: r.modified, online_only: r.attrs & ONLINE_ONLY != 0 });
                if list.len() >= 4096 || (list.len() >= 64 && last.elapsed() > Duration::from_millis(40)) {
                    batch(&dir, std::mem::take(&mut list));
                    last = Instant::now();
                }
            }
            !cancel.is_cancelled()
        });
        if !list.is_empty() { batch(&dir, list) }
        // An unreadable subfolder must not stop the rest, but an unreadable top folder is an error.
        if first { result? }
        first = false;
        if cancel.is_cancelled() { break }
        subs.sort_by(|a, b| crate::natural_cmp(b.as_os_str(), a.as_os_str()));
        queue.extend(subs);
    }
    Ok(())
}
