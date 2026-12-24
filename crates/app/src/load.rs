//! Loads the picture on screen, and the next ones in advance.
use crate::shared::*;
use decode::{Format, Histogram, Options};
use parking_lot::{Condvar, Mutex};
use render::ImageTexture;
use std::sync::Arc;

const HEAD: usize = 256 << 10;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key { pub id: u64, pub page: u32, pub develop: bool }
#[derive(Clone)]
pub struct Request { pub item: Arc<Item>, pub key: Key, /** Send a quick preview first. */ pub preview: bool }

pub struct Loaded {
    pub tex: ImageTexture,
    pub orientation: u8,
    /// Size of the full picture before turning.
    pub full: (u32, u32),
    /// A better version is on its way, or can be asked for.
    pub preview: bool,
    pub page: u32,
    pub pages: u32,
    pub histogram: Histogram,
    pub format: Format,
    /// The whole file, when it may be an animation.
    pub moving: Option<Arc<[u8]>>,
}
pub enum Result { Picture(Box<Loaded>), Video, Failed(String) }
pub struct Done { pub key: Key, pub result: Result }

#[derive(Default)]
struct State { list: Vec<Request>, busy: Vec<Key>, /** The picture that the user waits for. */ first: Option<Key> }
#[derive(Default)]
pub struct Queue { state: Mutex<State>, pub wake: Condvar }
impl Queue {
    /// Replaces what should be loaded, the most important first. Work that nobody wants any more is never started.
    pub fn want(&self, mut list: Vec<Request>) {
        list.reverse();
        let mut s = self.state.lock();
        s.first = list.iter().find(|r| r.preview).map(|r| r.key);
        s.list = list;
        drop(s);
        self.wake.notify_all();
    }
    fn next(&self, sh: &Shared) -> Option<Request> {
        let mut s = self.state.lock();
        loop {
            if sh.closing() { return None }
            // The pictures next to it would slow down the one that the user waits for.
            let hold = s.first.is_some_and(|k| s.busy.contains(&k));
            while !hold && let Some(r) = s.list.pop() { if !s.busy.contains(&r.key) { s.busy.push(r.key); return Some(r) } }
            self.wake.wait(&mut s);
        }
    }
}

pub fn start(sh: &Arc<Shared>, src: &Arc<Source>) {
    for _ in 0..3 {
        let (sh, src) = (sh.clone(), src.clone());
        spawn("viewer", move || while let Some(r) = src.views.next(&sh) {
            let _busy = sh.work();
            let send = |result| { let _ = sh.view_done.send(Done { key: r.key, result }); sh.ctx.request_repaint(); };
            send(load(&sh, &src, &r, &|p| send(Result::Picture(Box::new(p)))).unwrap_or_else(Result::Failed));
            src.views.state.lock().busy.retain(|k| *k != r.key);
            src.views.wake.notify_all();
        });
    }
}

fn load(sh: &Shared, src: &Source, r: &Request, early: &dyn Fn(Loaded)) -> std::result::Result<Result, String> {
    let text = |e: files::OpenError| e.to_string();
    if r.item.online_only { return Err(files::OpenError::OnlineOnly.to_string()) }
    if r.item.size == 0 { return Err("This file is empty.".into()) }
    let path = r.item.path();
    let up = |p: decode::Picture, format, moving| -> std::result::Result<Loaded, String> {
        let histogram = decode::histogram(&p.pixels);
        let tex = sh.gpu.upload(p.pixels.w, p.pixels.h, &p.pixels.rgba, p.pixels.opaque).ok_or("There is not enough graphics memory for this picture.")?;
        Ok(Loaded { tex, orientation: p.orientation, full: p.full, preview: p.preview, page: p.page, pages: p.pages, histogram, format, moving })
    };
    // Videos can be huge, and shares are slow, so look at the beginning first.
    let head_first = src.network || r.item.kind != files::Kind::Image;
    let mut data = { let _p = src.gate.enter(true); if head_first { files::read_head(&path, HEAD) } else { files::read_all(&path, decode::MAX_IMAGE_BYTES) }.map_err(text)? };
    let format = decode::sniff(&data[..data.len().min(4096)], &r.item.ext());
    if format == Format::Video { return Ok(Result::Video) }
    if r.preview && r.key.page == 0 && r.item.size > 1 << 20 && let Some(p) = decode::embedded_preview(&data, format, 100) && let Ok(p) = up(p, format, None) { early(p) }
    if head_first && data.len() == HEAD { let _p = src.gate.enter(true); data = files::read_all(&path, decode::MAX_IMAGE_BYTES).map_err(text)? }
    let p = decode::decode(&data, format, Options { page: r.key.page, edge: None, develop: r.key.develop }).map_err(|e| e.to_string())?;
    let _ = r.item.dims.set(Some(p.shown_size()));
    let moving = decode::may_move(&data, format).then(|| data.into());
    Ok(Result::Picture(Box::new(up(p, format, moving)?)))
}
