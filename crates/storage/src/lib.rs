//! The only crate that writes. It writes to two folders and nowhere else:
//! `%APPDATA%\ViewperDuper` for settings and the last place, `%TEMP%\ViewperDuper` for thumbnails.
pub mod associations;
mod settings;
mod thumbs;

pub use settings::*;
pub use thumbs::{ThumbCache, ThumbKey};

use serde::{Serialize, de::DeserializeOwned};
use std::{fs::{self, File, OpenOptions}, io, os::windows::fs::OpenOptionsExt, path::{Path, PathBuf}};

pub struct Storage { data: PathBuf, temp: PathBuf, lock: Option<File> }

const LOCK: &str = "in-use.lock";

impl Storage {
    /// Uses the standard folders. `VIEWPER_DATA_DIR` and `VIEWPER_TEMP_DIR` replace them for tests.
    pub fn open() -> Self {
        let dir = |over: &str, base: &str| std::env::var_os(over).map(PathBuf::from)
            .unwrap_or_else(|| std::env::var_os(base).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ViewperDuper"));
        Self::at(dir("VIEWPER_DATA_DIR", "APPDATA"), dir("VIEWPER_TEMP_DIR", "TEMP"))
    }

    pub fn at(data: PathBuf, temp: PathBuf) -> Self {
        let mut s = Self { data, temp, lock: None };
        s.take_lock();
        s
    }

    fn take_lock(&mut self) {
        let _ = fs::create_dir_all(&self.temp);
        // Every window holds this file open and shared. Opening it unshared succeeds only when no window has it.
        self.lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(3).open(self.temp.join(LOCK)).ok();
    }

    pub fn settings(&self) -> Settings { load(&self.data.join("settings.json")).unwrap_or_default() }
    pub fn save_settings(&self, s: &Settings) -> io::Result<()> { save(&self.data, "settings.json", s) }
    pub fn place(&self) -> Option<Place> { load(&self.data.join("place.json")) }
    pub fn save_place(&self, p: &Place) -> io::Result<()> { save(&self.data, "place.json", p) }
    pub fn thumbs(&self, limit_bytes: u64) -> ThumbCache { ThumbCache::open(&self.temp, limit_bytes) }

    /// Size of the temporary files, or 0 when there is nothing worth asking about.
    pub fn temp_bytes(&self) -> u64 {
        fs::read_dir(&self.temp).into_iter().flatten().flatten().filter(|e| e.file_name() != LOCK).filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
    }

    /// True when another window of the app still uses the temporary files.
    pub fn shared_with_others(&mut self) -> bool {
        self.lock = None;
        let path = self.temp.join(LOCK);
        let alone = !path.exists() || OpenOptions::new().read(true).write(true).share_mode(0).open(&path).is_ok();
        self.take_lock();
        !alone
    }

    /// Deletes the app's own temporary files. Close the `ThumbCache` first.
    pub fn clear_temp(mut self) -> io::Result<()> {
        if self.shared_with_others() { return Ok(()) }
        self.lock = None;
        for name in thumbs::FILES.iter().copied().chain([LOCK]) {
            match fs::remove_file(self.temp.join(name)) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} }
        }
        // Fails, on purpose, if anything that is not ours is in there.
        let _ = fs::remove_dir(&self.temp);
        Ok(())
    }
}

fn load<T: DeserializeOwned>(path: &Path) -> Option<T> { serde_json::from_slice(&fs::read(path).ok()?).ok() }

fn save(dir: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!("{name}.{}.new", std::process::id()));
    fs::write(&temp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&temp, dir.join(name))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    /// A folder for one test. It goes away with the test.
    pub struct TestDir(pub PathBuf);
    impl TestDir { pub fn new(name: &str) -> Self { let d = std::env::temp_dir().join(format!("viewper-test-{}-{name}", std::process::id())); let _ = fs::remove_dir_all(&d); Self(d) } }
    impl Drop for TestDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    fn dirs(name: &str) -> (TestDir, PathBuf, PathBuf) { let base = TestDir::new(name); let (data, temp) = (base.0.join("data"), base.0.join("temp")); (base, data, temp) }

    #[test]
    fn settings_and_place_round_trip() {
        let (_dir, d, t) = dirs("round");
        let s = Storage::at(d.clone(), t);
        assert_eq!(s.settings(), Settings::default());
        let set = Settings { thumb_size: 200.0, ..Default::default() };
        s.save_settings(&set).unwrap();
        assert_eq!(s.settings(), set);
        let p = Place { folder: r"C:\x".into(), file: Some("a.jpg".into()), scroll: 12.0, subfolders: false };
        s.save_place(&p).unwrap();
        s.save_place(&Place { folder: r"C:\y".into(), ..p.clone() }).unwrap();
        assert_eq!(s.place().unwrap().folder, Path::new(r"C:\y"));
        // One place only, and no leftovers.
        let mut names: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["place.json", "settings.json"]);
        assert!(!fs::read_to_string(d.join("place.json")).unwrap().contains(r"C:\\x"));
    }

    #[test]
    fn broken_or_old_settings_do_not_stop_the_app() {
        let (_dir, d, t) = dirs("broken");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("settings.json"), "{ nope").unwrap();
        assert_eq!(Storage::at(d.clone(), t.clone()).settings(), Settings::default());
        fs::write(d.join("settings.json"), r#"{"thumb_size": 99.0, "from_the_future": 1}"#).unwrap();
        assert_eq!(Storage::at(d, t).settings(), Settings { thumb_size: 99.0, ..Default::default() });
    }

    #[test]
    fn clears_only_when_no_other_window_is_open() {
        let (_dir, d, t) = dirs("clear");
        let mut a = Storage::at(d.clone(), t.clone());
        let c = a.thumbs(1 << 30);
        c.put(ThumbKey::new(&c, Path::new("a"), 1, 2), 10, 10, vec![1; 5000]);
        c.flush();
        assert!(a.temp_bytes() > 0);
        let b = Storage::at(d, t.clone());
        assert!(a.shared_with_others());
        drop(b);
        assert!(!a.shared_with_others());
        drop(c);
        a.clear_temp().unwrap();
        assert!(!t.exists());
    }

    #[test]
    fn clearing_leaves_files_that_are_not_ours() {
        let (_dir, d, t) = dirs("foreign");
        let s = Storage::at(d, t.clone());
        fs::write(t.join("other.txt"), "x").unwrap();
        s.clear_temp().unwrap();
        assert!(t.join("other.txt").exists());
    }
}
