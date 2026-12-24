//! Small pictures for the files pane. The pane says each frame what it wants to show, and workers take from the top of that list.
use crate::{shared::*, tex::{Drawable, Turn}};
use decode::{Format, Hdr, Options, Pixels};
use files::Kind;
use parking_lot::{Condvar, Mutex};
use render::ImageTexture;
use std::{collections::{HashMap, HashSet}, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}}, time::Duration};
use storage::ThumbKey;

/// Longest side of a stored thumbnail.
const EDGE: u32 = 320;
const HEAD: usize = 128 << 10;
/// Thumbnails kept in graphics memory.
const KEEP_BYTES: u64 = 400 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What { Thumb, Details }

/// Work on a whole folder: thumbnails for later, or details to sort by.
pub struct Batch { pub items: Items, pub what: What, next: AtomicUsize, done: AtomicUsize, pub paused: AtomicBool, pub cancelled: AtomicBool, /** Also runs while a video plays. */ pub asked: bool }
impl Batch {
    pub fn new(items: Items, what: What, asked: bool) -> Arc<Self> { Arc::new(Self { items, what, next: 0.into(), done: 0.into(), paused: false.into(), cancelled: false.into(), asked }) }
    pub fn progress(&self) -> (usize, usize) { (self.done.load(Relaxed), self.items.len()) }
    pub fn finished(&self) -> bool { self.done.load(Relaxed) >= self.items.len() || self.cancelled.load(Relaxed) }
}

#[derive(Default)]
struct State { wanted: Vec<(Arc<Item>, What)>, busy: HashSet<u64>, /** Wanted while a worker was making them for the batch, so they come again after that. */ again: Vec<(Arc<Item>, What)>, batch: Option<Arc<Batch>> }
#[derive(Default)]
pub struct Queue { state: Mutex<State>, pub wake: Condvar }
impl Queue {
    /// Replaces the list of wanted items. The most important one comes first.
    pub fn want(&self, mut list: Vec<(Arc<Item>, What)>) {
        list.reverse();
        let mut s = self.state.lock();
        let more = !list.is_empty();
        s.wanted = list;
        s.again.clear();
        if more { self.wake.notify_all(); }
    }
    pub fn batch(&self, b: Option<Arc<Batch>>) { self.state.lock().batch = b; self.wake.notify_all(); }
    fn done(&self, id: u64) {
        let mut s = self.state.lock();
        s.busy.remove(&id);
        if let Some(i) = s.again.iter().position(|a| a.0.id == id) { let a = s.again.swap_remove(i); s.wanted.push(a); drop(s); self.wake.notify_one(); }
    }
    fn next(&self, sh: &Shared) -> Option<(Arc<Item>, What, Option<Arc<Batch>>)> {
        let mut s = self.state.lock();
        loop {
            if sh.closing() { return None }
            while let Some((i, w)) = s.wanted.pop() { if s.busy.insert(i.id) { return Some((i, w, None)) } s.again.push((i, w)) }
            if let Some(b) = &s.batch {
                if b.cancelled.load(Relaxed) || b.next.load(Relaxed) >= b.items.len() { s.batch = None; continue }
                if !b.paused.load(Relaxed) && (b.asked || !sh.playing.load(Relaxed)) {
                    let b = b.clone();
                    let i = b.items[b.next.fetch_add(1, Relaxed)].clone();
                    s.busy.insert(i.id);
                    return Some((i, b.what, Some(b)));
                }
                self.wake.wait_for(&mut s, Duration::from_millis(500));
            } else { self.wake.wait(&mut s) }
        }
    }
}

pub struct Done { pub id: u64, pub result: Result<Option<ImageTexture>, String> }

pub fn start(sh: &Arc<Shared>, src: &Arc<Source>) {
    for _ in 0..if src.network { 4 } else { worker_count() } {
        let (sh, src) = (sh.clone(), src.clone());
        spawn("thumbnails", move || {
            crate::win::lower_priority();
            while let Some((item, what, batch)) = src.thumbs.next(&sh) {
                let _busy = sh.work();
                if what == What::Details { details(&src, &item) } else {
                    let r = make(&sh, &src, &item, batch.is_none());
                    if batch.is_none() { let _ = sh.thumb_done.send(Done { id: item.id, result: r }); }
                }
                src.thumbs.done(item.id);
                match batch { Some(b) => { let n = b.done.fetch_add(1, Relaxed) + 1; if n % 32 == 0 || n == b.items.len() { sh.ctx.request_repaint() } } None => sh.ctx.request_repaint() }
            }
        });
    }
}

fn text(e: impl std::fmt::Display) -> String { e.to_string() }

fn make(sh: &Shared, src: &Source, item: &Item, show: bool) -> Result<Option<ImageTexture>, String> {
    let path = item.path();
    let key = ThumbKey::new(&sh.cache, &path, item.size, item.modified);
    let up = |p: Pixels| -> Result<Option<ImageTexture>, String> { if show { sh.gpu.upload(p.w, p.h, &p.rgba, p.opaque).map(Some).ok_or("Graphics memory is full.".into()) } else { Ok(None) } };
    if !show && sh.cache.has(key) { return Ok(None) }
    if let Some((w, h, data)) = sh.cache.get(key) && let Some(p) = decode::unpack(&data) {
        let _ = item.dims.set((w > 0).then_some((w, h)));
        return up(p);
    }
    if item.online_only { return Err("Online only".into()) }
    if item.size == 0 { return Err("The file is empty.".into()) }
    let (pixels, dims) = read(sh, src, item, &path)?;
    let _ = item.dims.set(Some(dims));
    if let Some(data) = decode::pack(&pixels) { sh.cache.put(key, dims.0, dims.1, data) }
    up(pixels)
}

fn read(sh: &Shared, src: &Source, item: &Item, path: &std::path::Path) -> Result<(Pixels, (u32, u32)), String> {
    let look = src.network || item.kind != Kind::Image;
    let mut data = { let _p = src.gate.enter(false); if look { files::read_head(path, HEAD) } else { files::read_all(path, decode::MAX_IMAGE_BYTES) }.map_err(text)? };
    let format = decode::sniff(&data[..data.len().min(4096)], &item.ext());
    if format == Format::Video {
        let _p = src.gate.enter(false);
        let mut s = video::Still::open(files::open_read(path).map_err(text)?, sh.closing.clone()).map_err(text)?;
        let (i, at) = (s.info().clone(), (s.info().duration * 0.1).min(30.0));
        let shot = s.at(at, EDGE).map_err(text)?;
        let p = still(shot);
        let (w, h) = ((i.width as f64 * i.aspect).round() as u32, i.height);
        return Ok((p, if i.rotation % 2 == 1 { (h, w) } else { (w, h) }));
    }
    if src.network && let Some(p) = decode::embedded_preview(&data, format, 150) {
        let size = true_size(&data, format, p.shown_size());
        return Ok((p.pixels.orient(p.orientation), size));
    }
    if look && data.len() == HEAD { let _p = src.gate.enter(false); data = files::read_all(path, decode::MAX_IMAGE_BYTES).map_err(text)? }
    let p = decode::decode(&data, format, Options { edge: Some(EDGE), ..Default::default() }).map_err(text)?;
    let size = true_size(&data, format, p.shown_size());
    Ok((p.pixels.shrink(EDGE).orient(p.orientation), size))
}

/// A thumbnail of a camera file comes from a preview, which can be smaller than the photo.
fn true_size(data: &[u8], format: Format, shown: (u32, u32)) -> (u32, u32) { if format != Format::Raw { return shown } decode::probe(data, format).size.filter(|s| s.0 > shown.0).unwrap_or(shown) }

/// Finishes a picture from a video: HDR to normal, and upright.
pub fn still(s: video::Shot) -> Pixels {
    let kind = match s.transfer { video::Transfer::Sdr => None, video::Transfer::Pq => Some(Hdr::Pq), video::Transfer::Hlg => Some(Hdr::Hlg) };
    let p = match kind { Some(k) => decode::from_hdr48(s.width, s.height, &s.rgb48, k), None => Pixels { w: s.width, h: s.height, rgba: s.rgba, opaque: true } };
    p.orient([1, 6, 3, 8][s.rotation as usize % 4])
}

fn details(src: &Source, item: &Item) {
    if item.taken.get().is_some() && item.dims.get().is_some() { return }
    let look = || -> Option<decode::Probe> {
        if item.online_only || item.size == 0 { return None }
        let path = item.path();
        let _p = src.gate.enter(false);
        let head = files::read_head(&path, HEAD).ok()?;
        let format = decode::sniff(&head[..head.len().min(4096)], &item.ext());
        if format == Format::Video {
            let i = video::Still::open(files::open_read(&path).ok()?, Default::default()).ok()?.info().clone();
            return Some(decode::Probe { size: Some(if i.rotation % 2 == 1 { (i.height, i.width) } else { (i.width, i.height) }), taken: i.tags.iter().find(|t| t.0 == "creation_time").map(|t| t.1.replace('T', " ")) });
        }
        let p = decode::probe(&head, format);
        // HEIC and AVIF keep the date anywhere in the file.
        if p.size.is_some() && !matches!(format, Format::Heic | Format::Avif) || head.len() < HEAD { return Some(p) }
        Some(decode::probe(&files::read_all(&path, decode::MAX_IMAGE_BYTES).ok()?, format))
    };
    let p = look().unwrap_or_default();
    let _ = item.dims.set(p.size);
    let _ = item.taken.set(p.taken.map(Into::into));
}

pub enum Thumb { Ready(Drawable), Failed(String) }

/// Thumbnails in graphics memory.
#[derive(Default)]
pub struct Thumbs { map: HashMap<u64, (Thumb, u64)>, tick: u64, bytes: u64 }
impl Thumbs {
    pub fn receive(&mut self, sh: &Shared, done: Done) {
        let t = match done.result { Ok(Some(t)) => { self.bytes += t.bytes(); Thumb::Ready(Drawable::new(&sh.textures, t)) } Ok(None) => return, Err(e) => Thumb::Failed(e) };
        if let Some((Thumb::Ready(old), _)) = self.map.insert(done.id, (t, self.tick)) { self.bytes -= old.tex.bytes() }
    }
    pub fn get(&mut self, id: u64) -> Option<&Thumb> { let e = self.map.get_mut(&id)?; e.1 = self.tick; Some(&e.0) }
    pub fn ready(&self, id: u64) -> Option<&Drawable> { match self.map.get(&id)? { (Thumb::Ready(d), _) => Some(d), _ => None } }
    pub fn known(&self, id: u64) -> bool { self.map.contains_key(&id) }
    pub fn forget(&mut self) { self.map.retain(|_, t| matches!(t.0, Thumb::Ready(_))) }
    /// Drops the ones not shown for the longest time.
    pub fn next_frame(&mut self) {
        self.tick += 1;
        if self.bytes <= KEEP_BYTES { return }
        let mut old: Vec<(u64, u64)> = self.map.iter().filter(|(_, t)| t.1 + 2 < self.tick).map(|(id, t)| (t.1, *id)).collect();
        old.sort_unstable();
        for (_, id) in old {
            if self.bytes <= KEEP_BYTES / 4 * 3 { break }
            if let Some((Thumb::Ready(d), _)) = self.map.remove(&id) { self.bytes -= d.tex.bytes() }
        }
    }
    pub fn draw(d: &Drawable, sh: &Shared, painter: &eframe::egui::Painter, rect: eframe::egui::Rect, tint: eframe::egui::Color32) { d.fill(&sh.textures, painter, rect, Turn::default(), tint) }
}
