use notify::{Config, Event, EventKind, ReadDirectoryChangesWatcher, RecursiveMode, Watcher as _};
use std::path::Path;

/// Calls back when something in a folder changes. Some network shares never report changes, so callers must also refresh by hand.
pub struct Watcher { _inner: ReadDirectoryChangesWatcher }
impl Watcher {
    pub fn new(dir: &Path, changed: impl Fn() + Send + 'static) -> Option<Self> {
        let handler = move |e: notify::Result<Event>| if !matches!(e, Ok(Event { kind: EventKind::Access(_), .. })) { changed() };
        let mut inner = ReadDirectoryChangesWatcher::new(handler, Config::default()).ok()?;
        inner.watch(dir, RecursiveMode::NonRecursive).ok()?;
        Some(Self { _inner: inner })
    }
}
