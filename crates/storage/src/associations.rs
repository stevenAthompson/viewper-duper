//! Tells Windows which file types the app can open. Runs only when the user asks for it, and only touches this user's settings.
use std::{io, path::Path};
use windows::{Win32::{Foundation::WIN32_ERROR, System::Registry::*, UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify}}, core::HSTRING};

const CLASS: &str = r"Software\Classes\ViewperDuper.File";
const APP: &str = r"Software\ViewperDuper";
const LIST: &str = r"Software\RegisteredApplications";

fn ok(e: WIN32_ERROR) -> io::Result<()> { if e.0 == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(e.0 as i32)) } }

fn set(key: &str, name: &str, value: &str) -> io::Result<()> {
    let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
    ok(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr() as *const _), (v.len() * 2) as u32) })
}

/// Adds the app to the "Open with" list and to Windows' default apps page. It does not take over any file type by itself.
pub fn register(exe: &Path, extensions: &[&str]) -> io::Result<()> {
    let exe = exe.display();
    set(CLASS, "", "Picture or video")?;
    set(&format!(r"{CLASS}\DefaultIcon"), "", &format!("\"{exe}\",0"))?;
    set(&format!(r"{CLASS}\shell\open\command"), "", &format!("\"{exe}\" \"%1\""))?;
    let caps = format!(r"{APP}\Capabilities");
    set(&caps, "ApplicationName", "Viewper Duper")?;
    set(&caps, "ApplicationDescription", "A fast viewer for pictures, animations and video")?;
    for e in extensions {
        set(&format!(r"{caps}\FileAssociations"), &format!(".{e}"), "ViewperDuper.File")?;
        set(&format!(r"Software\Classes\.{e}\OpenWithProgids"), "ViewperDuper.File", "")?;
    }
    set(LIST, "ViewperDuper", &caps)?;
    notify();
    Ok(())
}

/// Deletes a key that has no values and no keys below it.
fn delete_if_empty(key: &str) -> bool {
    let (name, mut k, mut keys, mut values) = (HSTRING::from(key), HKEY::default(), 1u32, 1u32);
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, &name, None, KEY_READ, &mut k).0 != 0 { return false }
        let known = RegQueryInfoKeyW(k, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None).0 == 0;
        let _ = RegCloseKey(k);
        known && keys == 0 && values == 0 && RegDeleteKeyW(HKEY_CURRENT_USER, &name).0 == 0
    }
}

/// Removes everything `register` added.
pub fn unregister(extensions: &[&str]) -> io::Result<()> {
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(LIST), &HSTRING::from("ViewperDuper"));
        for e in extensions {
            let kind = format!(r"Software\Classes\.{e}");
            let list = format!(r"{kind}\OpenWithProgids");
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&list), &HSTRING::from("ViewperDuper.File"));
            if delete_if_empty(&list) { delete_if_empty(&kind); }
        }
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(CLASS));
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(APP));
    }
    notify();
    Ok(())
}

pub fn registered() -> bool {
    let mut size = 0;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(LIST), &HSTRING::from("ViewperDuper"), RRF_RT_REG_SZ, None, None, Some(&mut size)).0 == 0 }
}

fn notify() { unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) } }
