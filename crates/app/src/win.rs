//! Small pieces of Windows.
use std::path::{Path, PathBuf};
use windows::{Win32::{Foundation::{FILETIME, HWND, SYSTEMTIME}, System::{Com::*, Threading::*, Time::*}, UI::{Input::KeyboardAndMouse::GetActiveWindow, Shell::*, WindowsAndMessaging::SW_SHOWNORMAL}}, core::{HSTRING, PCWSTR, w}};

/// Keeps background threads from slowing down the interface.
pub fn lower_priority() { unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL); } }

/// `2026-12-23 17:05` in local time, from a Windows file time.
pub fn date(filetime: u64) -> String {
    let ft = FILETIME { dwLowDateTime: filetime as u32, dwHighDateTime: (filetime >> 32) as u32 };
    let (mut utc, mut t) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe { if FileTimeToSystemTime(&ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut t).is_err() { return String::new() } }
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}

fn with_com(f: impl FnOnce()) { unsafe { let ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok(); f(); if ok { CoUninitialize() } } }

/// Opens Explorer with the file selected. Started directly, because the Windows function for this opens the folder in
/// another file manager when one has taken over folders, and that one does not learn which file it is.
pub fn show_in_explorer(path: PathBuf) {
    use std::os::windows::process::CommandExt;
    crate::shared::spawn("explorer", move || {
        let windows = std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into());
        // File names cannot contain quotes, so nothing can break out of them.
        let mut arg = std::ffi::OsString::from("/select,\"");
        arg.push(&path);
        arg.push("\"");
        let _ = std::process::Command::new(Path::new(&windows).join("explorer.exe")).raw_arg(arg).spawn();
    });
}

/// Starts another program with the file.
pub fn open_with(exe: &Path, file: &Path) -> std::io::Result<()> { std::process::Command::new(exe).arg(file).spawn().map(drop) }

/// The name must be the one that `associations::register` puts into the list of programs.
pub fn open_default_apps() { crate::shared::spawn("settings", || with_com(|| unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=ViewperDuper"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL); })) }

/// Asks for a program. The dialog leaves nothing in the list of recent files. Call it from the thread of the window.
pub fn pick_program(done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    // With an owner, the dialog cannot get lost behind the window.
    let owner = unsafe { GetActiveWindow() }.0 as usize;
    crate::shared::spawn("dialog", move || with_com(|| {
        let ask = || unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_DONTADDTORECENT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
            d.SetFileTypes(&[Common::COMDLG_FILTERSPEC { pszName: w!("Programs"), pszSpec: w!("*.exe") }])?;
            d.Show((owner != 0).then_some(HWND(owner as *mut _)))?;
            let p = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            windows::core::Result::Ok(PathBuf::from(s))
        };
        done(ask().ok())
    }));
}

pub fn copy_text(text: String) { crate::shared::spawn("copy", move || { let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)); }) }
/// `rgba` has straight alpha.
pub fn copy_image(w: usize, h: usize, rgba: Vec<u8>) -> bool { arboard::Clipboard::new().and_then(|mut c| c.set_image(arboard::ImageData { width: w, height: h, bytes: rgba.into() })).is_ok() }

pub fn bytes(n: u64) -> String {
    match n { 0..1024 => format!("{n} B"), 1024..1_048_576 => format!("{:.0} KB", n as f64 / 1024.0), 1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.0), _ => format!("{:.2} GB", n as f64 / 1_073_741_824.0) }
}
/// `48210` becomes `48,210`.
pub fn count(n: usize) -> String { let s = n.to_string(); let mut o = String::new(); for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i).is_multiple_of(3) { o.push(',') } o.push(c) } o }

/// Shows a plain message. For errors that leave no window to show them in.
pub fn message(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("Viewper Duper"), MB_OK | MB_ICONERROR); }
}

/// Time between two screen refreshes.
pub fn refresh_interval() -> std::time::Duration {
    use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    let mut t = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let rate = match unsafe { DwmGetCompositionTimingInfo(Default::default(), &mut t) } { Ok(()) => t.rateRefresh, Err(_) => Default::default() };
    let (n, d) = (rate.uiNumerator, rate.uiDenominator);
    std::time::Duration::from_secs_f64(if n > 0 && d > 0 { (d as f64 / n as f64).clamp(0.002, 0.05) } else { 1.0 / 60.0 })
}

/// While a video plays, busy programs in the background must not make it stutter.
pub fn playing(on: bool) { unsafe { let _ = SetPriorityClass(GetCurrentProcess(), if on { ABOVE_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS }); } }

/// Gives the window the icons from the program file, which has a drawing for every size.
pub fn use_program_icon(cc: &eframe::CreationContext<'_>) {
    use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{Foundation::{LPARAM, WPARAM}, System::LibraryLoader::GetModuleHandleW, UI::{HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi}, WindowsAndMessaging::*}};
    let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) else { return };
    let window = HWND(h.hwnd.get() as *mut _);
    unsafe {
        let (Ok(program), dpi) = (GetModuleHandleW(None), GetDpiForWindow(window)) else { return };
        for (kind, size) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let size = GetSystemMetricsForDpi(size, dpi);
            // The build script gives the icon the number 1.
            if let Ok(i) = LoadImageW(Some(program.into()), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, size, size, LR_DEFAULTCOLOR) { SendMessageW(window, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(i.0 as isize))); }
        }
    }
}
