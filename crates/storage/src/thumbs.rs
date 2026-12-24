use crossbeam_channel::{Sender, bounded};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, thread::JoinHandle, time::{SystemTime, UNIX_EPOCH}};

pub(crate) const FILES: [&str; 4] = ["thumbs.db", "thumbs.db-wal", "thumbs.db-shm", "thumbs.db-journal"];

/// Identifies one version of one file. The path goes in only as a keyed hash.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ThumbKey([u8; 16]);
impl ThumbKey {
    pub fn new(cache: &ThumbCache, path: &Path, size: u64, modified: u64) -> Self {
        let mut h = blake3::Hasher::new_keyed(&cache.salt);
        h.update(path.as_os_str().as_encoded_bytes()).update(&size.to_le_bytes()).update(&modified.to_le_bytes());
        Self(h.finalize().as_bytes()[..16].try_into().unwrap())
    }
}

enum Msg { Put(ThumbKey, u32, u32, Vec<u8>), Used(ThumbKey), Flush(Sender<()>) }

/// Thumbnails in one SQLite file. If the file cannot be used, the cache does nothing and the app carries on.
pub struct ThumbCache { read: Mutex<Option<Connection>>, send: Mutex<Option<Sender<Msg>>>, writer: Mutex<Option<JoinHandle<()>>>, salt: [u8; 32] }

fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

fn connect(dir: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(dir.join(FILES[0]))?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    c.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=OFF; PRAGMA journal_size_limit=16777216;
        CREATE TABLE IF NOT EXISTS thumbs(key BLOB PRIMARY KEY, w INTEGER, h INTEGER, used INTEGER, data BLOB) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS by_use ON thumbs(used);
        CREATE TABLE IF NOT EXISTS meta(id INTEGER PRIMARY KEY, salt BLOB);
        INSERT OR IGNORE INTO meta VALUES(1, randomblob(32));")?;
    Ok(c)
}

impl ThumbCache {
    pub(crate) fn open(dir: &Path, limit: u64) -> Self {
        let _ = std::fs::create_dir_all(dir);
        let opened = connect(dir).or_else(|_| {
            // A damaged cache holds nothing of value, so start again.
            for f in FILES { let _ = std::fs::remove_file(dir.join(f)); }
            connect(dir)
        });
        let pair = opened.and_then(|c| { let w = connect(dir)?; let salt: [u8; 32] = c.query_row("SELECT salt FROM meta", [], |r| r.get(0))?; Ok((c, w, salt)) });
        let Ok((read, write, salt)) = pair else { return Self { read: Mutex::new(None), send: Mutex::new(None), writer: Mutex::new(None), salt: [0; 32] } };
        let (send, recv) = bounded::<Msg>(1024);
        let writer = std::thread::Builder::new().name("thumb-writer".into()).spawn(move || {
            let mut since_trim = 0u64;
            trim(&write, limit);
            while let Ok(first) = recv.recv() {
                let _ = write.execute_batch("BEGIN");
                let mut waiting = Vec::new();
                for msg in std::iter::once(first).chain(recv.try_iter().take(500)) {
                    match msg {
                        Msg::Put(k, w, h, data) => {
                            since_trim += data.len() as u64;
                            let _ = write.prepare_cached("INSERT OR REPLACE INTO thumbs VALUES(?,?,?,?,?)").and_then(|mut s| s.execute(params![&k.0[..], w, h, now(), data]));
                        }
                        Msg::Used(k) => { let _ = write.prepare_cached("UPDATE thumbs SET used=? WHERE key=? AND used<?").and_then(|mut s| s.execute(params![now(), &k.0[..], now() - 3600])); }
                        Msg::Flush(done) => waiting.push(done),
                    }
                }
                let _ = write.execute_batch("COMMIT");
                if since_trim > (limit / 20).max(1) { trim(&write, limit); since_trim = 0 }
                drop(waiting);
            }
        }).ok();
        Self { read: Mutex::new(Some(read)), send: Mutex::new(Some(send)), writer: Mutex::new(writer), salt }
    }

    pub fn get(&self, key: ThumbKey) -> Option<(u32, u32, Vec<u8>)> {
        let found = {
            let guard = self.read.lock();
            let mut s = guard.as_ref()?.prepare_cached("SELECT w,h,data FROM thumbs WHERE key=?").ok()?;
            s.query_row([&key.0[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().ok()??
        };
        if let Some(s) = self.sender() { let _ = s.try_send(Msg::Used(key)); }
        Some(found)
    }

    pub fn put(&self, key: ThumbKey, w: u32, h: u32, data: Vec<u8>) {
        if let Some(s) = self.sender() { let _ = s.send(Msg::Put(key, w, h, data)); }
    }

    /// Waits until everything sent so far is stored.
    pub fn flush(&self) {
        let (done, wait) = bounded(1);
        if let Some(s) = self.sender() && s.send(Msg::Flush(done)).is_ok() { let _ = wait.recv(); }
    }

    fn sender(&self) -> Option<Sender<Msg>> { self.send.lock().clone() }

    /// Whether a thumbnail is stored, without loading it.
    pub fn has(&self, key: ThumbKey) -> bool {
        let guard = self.read.lock();
        guard.as_ref().and_then(|c| c.prepare_cached("SELECT 1 FROM thumbs WHERE key=?").ok()?.exists([&key.0[..]]).ok()).unwrap_or(false)
    }

    /// Stores what is waiting and closes the file. Threads that still hold the cache get nothing from then on.
    pub fn close(&self) {
        self.send.lock().take();
        if let Some(w) = self.writer.lock().take() { let _ = w.join(); }
        self.read.lock().take();
    }
}

impl Drop for ThumbCache {
    fn drop(&mut self) { self.close() }
}

fn used_bytes(c: &Connection) -> u64 {
    let n = |p: &str| c.query_row(&format!("PRAGMA {p}"), [], |r| r.get::<_, i64>(0)).unwrap_or(0) as u64;
    (n("page_count") - n("freelist_count").min(n("page_count"))) * n("page_size")
}

/// Drops the thumbnails used longest ago until the file is 10% below its limit.
fn trim(c: &Connection, limit: u64) {
    if used_bytes(c) <= limit { return }
    while used_bytes(c) > limit / 10 * 9 {
        match c.execute("DELETE FROM thumbs WHERE key IN (SELECT key FROM thumbs ORDER BY used LIMIT 256)", []) { Ok(n) if n > 0 => {} _ => break }
    }
    // This pragma gives back one page per step, so it has to be stepped to the end.
    if let Ok(mut s) = c.prepare("PRAGMA incremental_vacuum") && let Ok(mut rows) = s.query([]) { while let Ok(Some(_)) = rows.next() {} }
    let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TestDir;
    #[test]
    fn stores_without_names_and_notices_changed_files() {
        let dir = TestDir::new("thumbs-names");
        let d = dir.0.clone();
        let c = ThumbCache::open(&d, 1 << 30);
        let p = Path::new(r"C:\secret-folder\holiday.jpg");
        let k = ThumbKey::new(&c, p, 10, 20);
        c.put(k, 4, 3, vec![7; 100]);
        c.flush();
        assert_eq!(c.get(k), Some((4, 3, vec![7; 100])));
        assert_eq!(c.get(ThumbKey::new(&c, p, 10, 21)), None);
        drop(c);
        for f in FILES {
            let bytes = std::fs::read(d.join(f)).unwrap_or_default();
            assert!(!bytes.windows(6).any(|w| w == b"secret" || w == b"holida"), "{f}");
        }
        // The same file is found again after a restart.
        let c = ThumbCache::open(&d, 1 << 30);
        assert!(c.get(ThumbKey::new(&c, p, 10, 20)).is_some());
    }

    #[test]
    fn stays_under_its_limit() {
        let dir = TestDir::new("thumbs-limit");
        let d = dir.0.clone();
        let c = ThumbCache::open(&d, 4 << 20);
        for i in 0..1000u64 { c.put(ThumbKey::new(&c, Path::new("x"), i, 0), 1, 1, vec![i as u8; 20_000]); }
        c.flush();
        drop(c);
        let size: u64 = FILES.iter().filter_map(|f| std::fs::metadata(d.join(f)).ok()).map(|m| m.len()).sum();
        assert!(size < 6 << 20, "{size}");
    }

    #[test]
    fn recovers_from_a_damaged_file() {
        let dir = TestDir::new("thumbs-damaged");
        let d = dir.0.clone();
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(FILES[0]), vec![0x55; 50_000]).unwrap();
        let c = ThumbCache::open(&d, 1 << 30);
        let k = ThumbKey::new(&c, Path::new("x"), 0, 0);
        c.put(k, 1, 1, vec![1]);
        c.flush();
        assert!(c.get(k).is_some());
    }
}
