//! Read-only access to folders and files. Nothing in this crate writes.
mod kind;
mod listing;
mod natural;
mod open;
mod roots;
mod watch;

pub use kind::{Kind, kind_of};
pub use listing::{Entry, Folder, list_folders, stream_files};
pub use natural::natural_cmp;
pub use open::{OpenError, check_path, is_online_only, open_read, read_all, read_head};
pub use roots::{Root, is_network, list_shares, nearest_existing, roots, share_key};
pub use watch::Watcher;

use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

/// A flag shared by a job and whoever may want to stop it.
#[derive(Clone, Default, Debug)]
pub struct Cancel(Arc<AtomicBool>);
impl Cancel {
    pub fn new() -> Self { Self::default() }
    pub fn cancel(&self) { self.0.store(true, Ordering::Relaxed) }
    pub fn is_cancelled(&self) -> bool { self.0.load(Ordering::Relaxed) }
}
