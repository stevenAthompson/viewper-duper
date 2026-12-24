//! The picture area: zooming, turning, overlays, comparing, and the controls of animations and videos.
use crate::{anim::Anim, commands::{Command, Keys}, load::{self, Key, Request}, movie::{self, BAR, Movie}, shared::*, tex::{Drawable, Place, Turn}, theme::{self, icon}, thumbs::Thumbs, win};
use crossbeam_channel::{Receiver, Sender, unbounded};
use decode::{Format, Histogram, Metadata};
use eframe::egui::{self, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::{cell::OnceCell, rc::Rc, sync::Arc, time::{Duration, Instant}};
use storage::{FitMode, Settings};
use video::Closing;

/// Pictures decoded in advance and kept, not counting the one on screen.
const CACHE_BYTES: u64 = 900 << 20;
pub const MOST_COMPARED: usize = 4;

pub struct Pic { id: u64, draw: Drawable, clip: OnceCell<Drawable>, orientation: u8, full: Vec2, pub preview: bool, page: u32, pub pages: u32, histogram: Histogram, pub format: Format }
enum Show { Nothing, Pic(Rc<Pic>), Movie(Box<Movie>), Failed(String) }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zoom { Fit(FitMode), /** Screen pixels per picture pixel. */ Free(f32) }

enum News { Pixels(u64, Vec<u8>), Info(u64, Box<Metadata>), Copied(bool) }

pub struct Viewer {
    pub item: Option<Arc<Item>>, key: Key, since: Instant,
    show: Show, anim: Option<Anim>,
    /// The last picture, shown until the new one is there, and for fading.
    before: Option<(Rc<Pic>, Turn, Instant)>, pub fade: bool,
    zoom: Zoom, center: Vec2, turn: Turn,
    cache: Vec<(Key, Rc<Pic>)>, wanted: Vec<Request>, /** The current picture and the ones around it. */ keep: Vec<u64>,
    pub compare: Vec<Arc<Item>>, compare_zoom: f32, compare_center: Vec2, compare_failed: Vec<u64>,
    /// Pixels of the picture with this number, for showing their values.
    pixels: Option<(u64, Vec<u8>)>, pixels_asked: u64, info: Option<(u64, Box<Metadata>)>, info_asked: u64,
    pub show_pixels: bool, pub show_histogram: bool, pub show_clipping: bool,
    pub closing: Vec<Closing>, moved: Instant, bar_menu: bool, last_rect: Rect,
    /// Milliseconds until the preview and the full picture were there. Nothing means they were ready before.
    #[cfg(feature = "drive")] took: (Option<f32>, Option<f32>),
    pub message: Option<(String, Instant)>,
    tx: Sender<News>, rx: Receiver<News>,
}

pub enum ViewerAct { Focus, Next, Previous, ViewerOnly, Menu(Command), OpenWith(std::path::PathBuf) }

impl Viewer {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        let now = Instant::now();
        Self {
            item: None, key: Key { id: 0, page: 0, develop: false }, since: now, show: Show::Nothing, anim: None, before: None, fade: false,
            zoom: Zoom::Fit(FitMode::Fit), center: Vec2::splat(0.5), turn: Turn::default(), cache: Vec::new(), wanted: Vec::new(), keep: Vec::new(),
            compare: Vec::new(), compare_zoom: 1.0, compare_center: Vec2::splat(0.5), compare_failed: Vec::new(),
            pixels: None, pixels_asked: 0, info: None, info_asked: 0, show_pixels: false, show_histogram: false, show_clipping: false,
            closing: Vec::new(), moved: now, bar_menu: false, last_rect: Rect::ZERO, #[cfg(feature = "drive")] took: (None, None), message: None, tx, rx,
        }
    }

    pub fn say(&mut self, t: impl Into<String>) { self.message = Some((t.into(), Instant::now())) }

    fn stop(&mut self) {
        self.anim = None;
        let old = std::mem::replace(&mut self.show, Show::Nothing);
        match old { Show::Movie(m) => self.closing.extend(m.close()), Show::Pic(p) => self.before = Some((p, self.turn, Instant::now())), _ => {} }
    }
    /// Shows a file. `near` holds the ones likely to come next.
    pub fn open(&mut self, sh: &Arc<Shared>, item: Option<Arc<Item>>, near: &[Arc<Item>], s: &Settings) {
        let Some(item) = item else { self.stop(); self.before = None; self.item = None; self.key.id = 0; self.want(sh, &[]); return };
        if self.item.as_ref().is_none_or(|i| i.id != item.id) {
            self.stop();
            self.since = Instant::now();
            #[cfg(feature = "drive")] { self.took = (None, None) }
            self.key = Key { id: item.id, page: 0, develop: false };
            self.item = Some(item);
            self.turn = Turn::default();
            if !s.lock_zoom { self.zoom = Zoom::Fit(s.fit); self.center = if s.fit == FitMode::Fit { Vec2::splat(0.5) } else { vec2(0.5, 0.0) } }
            self.pixels = None;
            self.from_cache();
        }
        self.want(sh, near);
    }
    fn from_cache(&mut self) { if let Some((_, p)) = self.cache.iter().find(|c| c.0 == self.key) { self.show = Show::Pic(p.clone()) } }

    fn want(&mut self, sh: &Arc<Shared>, near: &[Arc<Item>]) {
        let mut list: Vec<Request> = Vec::new();
        let have = |k: Key| self.cache.iter().any(|c| c.0 == k && !(c.1.preview && c.1.format != Format::Raw));
        if let Some(i) = &self.item && matches!(self.show, Show::Nothing | Show::Pic(_)) && !(have(self.key) && !matches!(&self.show, Show::Pic(p) if p.preview && self.cache.iter().all(|c| c.0 != self.key))) { list.push(Request { item: i.clone(), key: self.key, preview: true }) }
        for i in &self.compare { list.push(Request { item: i.clone(), key: Key { id: i.id, page: 0, develop: false }, preview: false }) }
        for i in near.iter().filter(|i| i.kind != files::Kind::Video && i.kind != files::Kind::Other && i.size < 300 << 20) { list.push(Request { item: i.clone(), key: Key { id: i.id, page: 0, develop: false }, preview: false }) }
        // Also the ones that are ready. They must not make room for others now.
        self.keep = list.iter().map(|r| r.key.id).collect();
        list.retain(|r| r.key == self.key || !have(r.key));
        let mut groups: Vec<(Arc<Source>, Vec<Request>)> = Vec::new();
        for r in &list { let src = sh.source(&r.item.dir); match groups.iter_mut().find(|g| Arc::ptr_eq(&g.0, &src)) { Some(g) => g.1.push(r.clone()), None => groups.push((src, vec![r.clone()])) } }
        // Tell the drive we left that its work is no longer needed.
        for r in &self.wanted { let src = sh.source(&r.item.dir); if !groups.iter().any(|g| Arc::ptr_eq(&g.0, &src)) { groups.push((src, Vec::new())) } }
        for (src, l) in groups { src.views.want(l) }
        self.wanted = list;
    }

    fn trim(&mut self) {
        let mut used = 0;
        // The newest entries are at the end.
        let mut i = self.cache.len();
        while i > 0 {
            i -= 1;
            used += self.cache[i].1.draw.tex.bytes();
            let (key, bytes) = (self.cache[i].0, self.cache[i].1.draw.tex.bytes());
            let limit = if self.keep.contains(&key.id) { CACHE_BYTES * 2 } else { CACHE_BYTES };
            if key != self.key && (used > limit || self.cache.len() > 12 && i == 0 && !self.keep.contains(&key.id)) { used -= bytes; self.cache.remove(i); }
        }
    }

    pub fn receive(&mut self, sh: &Arc<Shared>, done: load::Done, s: &Settings) {
        let now = done.key == self.key && self.item.is_some();
        match done.result {
            load::Result::Picture(l) => {
                let l = *l;
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let pic = Rc::new(Pic { id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed), draw: Drawable::new(&sh.textures, l.tex), clip: OnceCell::new(), orientation: l.orientation, full: vec2(l.full.0 as f32, l.full.1 as f32), preview: l.preview, page: l.page, pages: l.pages, histogram: l.histogram, format: l.format });
                // A late preview must not replace the real picture.
                if pic.preview && self.cache.iter().any(|c| c.0 == done.key && !c.1.preview) { return }
                self.cache.retain(|c| c.0 != done.key);
                self.cache.push((done.key, pic.clone()));
                if now && !matches!(self.show, Show::Movie(_)) {
                    #[cfg(feature = "drive")] { let t = Some(self.since.elapsed().as_secs_f32() * 1e3); if pic.preview { self.took.0 = t } else { self.took.1 = t } }
                    self.show = Show::Pic(pic);
                    if let Some(data) = l.moving { self.anim = Some(Anim::new(sh, data, l.format)) }
                } else if l.moving.is_some() { self.cache.pop(); }
                self.trim();
            }
            load::Result::Video if now => if let Some(i) = &self.item { self.show = Show::Movie(Box::new(Movie::new(sh, i.clone(), s))) },
            load::Result::Failed(e) => { if now { self.show = Show::Failed(e) } self.compare_failed.push(done.key.id) }
            _ => {}
        }
    }

    /// Keeps things moving, also while the window is hidden. Returns when to look again.
    pub fn tick(&mut self, sh: &Arc<Shared>, s: &Settings) -> Option<Duration> {
        self.closing.retain(|c| !c.done());
        for n in self.rx.try_iter().collect::<Vec<_>>() {
            match n { News::Pixels(k, p) => if k == self.pixels_asked { self.pixels = Some((k, p)) }, News::Info(id, m) => self.info = Some((id, m)), News::Copied(ok) => self.say(if ok { "Picture copied" } else { "The picture could not be copied" }) }
        }
        let mut again = None;
        let before = sh.playing.swap(false, std::sync::atomic::Ordering::Relaxed);
        if let Show::Movie(m) = &mut self.show { m.settings(s); again = m.tick(sh); m.set_playing(sh); if let Some(e) = &m.error { self.show = Show::Failed(e.clone()) } }
        if let Some(a) = &mut self.anim { again = a.tick(sh) }
        let now = sh.playing.load(std::sync::atomic::Ordering::Relaxed);
        if now != before { win::playing(now) }
        again
    }

    pub fn movie(&self) -> Option<&Movie> { match &self.show { Show::Movie(m) => Some(m), _ => None } }
    pub fn is_still_loading(&self) -> bool { match &self.show { Show::Nothing => self.item.is_some(), Show::Pic(p) => p.preview && p.format != Format::Raw, Show::Movie(m) => !m.has_picture(), _ => false } }
    #[cfg(feature = "drive")]
    pub fn failed(&self) -> Option<&str> { match &self.show { Show::Failed(e) => Some(e), _ => None } }
    /// False while a video or a counted animation still plays.
    pub fn finished(&self) -> bool { match &self.show { Show::Movie(m) => m.ended(), Show::Nothing => false, _ => self.anim.as_ref().is_none_or(|a| a.finished || a.picture().is_none() || self.since.elapsed() > Duration::from_secs(2)) } }

    /// Size in pixels and how the file wants to be turned.
    fn content(&self, thumbs: &Thumbs) -> Option<(Vec2, Turn)> {
        match &self.show {
            Show::Pic(p) => Some((p.full, Turn::exif(p.orientation))),
            Show::Movie(m) if m.has_picture() => Some((m.size()?, m.turn())),
            Show::Failed(_) => None,
            // Thumbnails are upright already.
            _ => { let d = thumbs.ready(self.item.as_ref()?.id)?; let dims = self.item.as_ref()?.dims.get().copied().flatten(); Some((dims.map_or(d.size(), |(w, h)| vec2(w as f32, h as f32)), Turn::default())) }
        }
    }
    fn scale(&self, shown: Vec2, rect: Rect, ppp: f32, s: &Settings) -> f32 {
        // Videos always fill the viewer.
        let fill = s.enlarge_small || self.item.as_ref().is_some_and(|i| i.kind == files::Kind::Video);
        let fit = |f: f32| if fill { f } else { f.min(1.0) };
        let k = rect.size() * ppp / shown;
        match self.zoom { Zoom::Free(z) => z, Zoom::Fit(FitMode::Fit) => fit(k.x.min(k.y)), Zoom::Fit(FitMode::Width) => fit(k.x), Zoom::Fit(FitMode::Height) => fit(k.y), Zoom::Fit(FitMode::Actual) => 1.0 }
    }
    fn place(&mut self, size: Vec2, turn: Turn, rect: Rect, ppp: f32, s: &Settings) -> Place {
        let turn = turn.then(self.turn);
        let shown = turn.turned(size);
        let scale = self.scale(shown, rect, ppp, s) / ppp;
        let (origin, center) = position(shown * scale, rect, self.center, ppp);
        self.center = center;
        Place { size, turn, scale, origin }
    }
    pub fn zoom_text(&self, thumbs: &Thumbs, ppp: f32, s: &Settings) -> String {
        let Some((size, turn)) = self.content(thumbs) else { return String::new() };
        format!("{:.0}%", self.scale(turn.then(self.turn).turned(size), self.last_rect, ppp, s) * 100.0)
    }
    fn zoom_by(&mut self, factor: f32, at: Option<Pos2>, thumbs: &Thumbs, ppp: f32, s: &Settings) {
        let rect = self.last_rect;
        let at = at.unwrap_or(rect.center());
        if !self.compare.is_empty() {
            let new = (self.compare_zoom * factor).clamp(1.0, 64.0);
            self.compare_zoom = new;
            return;
        }
        let Some((size, turn)) = self.content(thumbs) else { return };
        let old = self.place(size, turn, rect, ppp, s);
        let z = old.scale * ppp;
        let new = (z * factor).clamp(0.01f32.min(z), 64.0);
        // Stop at 100% on the way past it.
        let new = if (z < 0.999 && new > 1.0) || (z > 1.001 && new < 1.0) { 1.0 } else { new };
        let shown = turn.then(self.turn).turned(size);
        let q = (at - old.origin) / old.scale;
        let origin = at - q * (new / ppp);
        self.center = (rect.center() - origin) / (new / ppp) / shown;
        self.zoom = Zoom::Free(new);
    }

    /// Returns false when the command means nothing for what is on screen.
    pub fn command(&mut self, c: Command, sh: &Arc<Shared>, thumbs: &Thumbs, s: &mut Settings) -> bool {
        use Command::*;
        use storage::Settings;
        let ppp = sh.ctx.pixels_per_point();
        let fit = |v: &mut Self, f: FitMode, s: &mut Settings| { v.zoom = Zoom::Fit(f); s.fit = f; v.center = if f == FitMode::Fit { Vec2::splat(0.5) } else { vec2(0.5, 0.0) }; v.compare_zoom = 1.0; v.compare_center = Vec2::splat(0.5) };
        let movie = matches!(self.show, Show::Movie(_));
        match c {
            ZoomIn => self.zoom_by(1.25, None, thumbs, ppp, s),
            ZoomOut => self.zoom_by(0.8, None, thumbs, ppp, s),
            Actual => { self.zoom = Zoom::Free(1.0); self.center = Vec2::splat(0.5) }
            Fit => fit(self, FitMode::Fit, s), FitWidth => fit(self, FitMode::Width, s), FitHeight => fit(self, FitMode::Height, s),
            LockZoom => { s.lock_zoom = !s.lock_zoom; self.say(if s.lock_zoom { "Zoom stays the same for all files" } else { "Zoom starts fresh for each file" }) }
            RotateRight | RotateLeft if movie => if let Show::Movie(m) = &self.show { m.seek_by(if c == RotateRight { 5.0 } else { -5.0 }) },
            RotateRight => self.rotate(Turn { quarters: 1, flip: false }),
            RotateLeft => self.rotate(Turn { quarters: 3, flip: false }),
            FlipSideways => self.rotate(Turn { quarters: 0, flip: true }),
            FlipOver => self.rotate(Turn { quarters: 2, flip: true }),
            PlayPause => match (&mut self.show, &mut self.anim) { (Show::Movie(m), _) => m.toggle(), (_, Some(a)) => a.toggle(), _ => return false },
            FrameForward | FrameBack => match (&mut self.show, &mut self.anim) { (Show::Movie(m), _) => m.step(c == FrameForward), (_, Some(a)) => a.step(sh, c == FrameForward), _ => return false },
            Faster | Slower => match (&mut self.show, &mut self.anim) { (Show::Movie(m), _) => m.speed_by(c == Faster), (_, Some(a)) => { a.speed = (a.speed * if c == Faster { 2.0 } else { 0.5 }).clamp(0.125, 8.0); let t = format!("Speed {}\u{D7}", a.speed); self.say(t) } _ => return false },
            Mute => { s.muted = !s.muted; self.say(if s.muted { "Sound off" } else { "Sound on" }) }
            VolumeUp | VolumeDown => { s.volume = (s.volume + if c == VolumeUp { 0.05 } else { -0.05 }).clamp(0.0, 1.0); s.muted = false; self.say(format!("Volume {:.0}%", s.volume * 100.0)) }
            Repeat => { s.loop_video = !s.loop_video; self.say(if s.loop_video { "Repeat on" } else { "Repeat off" }) }
            NextPage | PreviousPage => {
                let Show::Pic(p) = &self.show else { return false };
                let page = if c == NextPage { (p.page + 1).min(p.pages - 1) } else { p.page.saturating_sub(1) };
                if page != self.key.page { self.key.page = page; self.since = Instant::now(); self.from_cache(); let i = self.item.clone().unwrap(); self.want(sh, &[]); let _ = i; }
            }
            Develop => match &self.show {
                Show::Pic(p) if p.format == Format::Raw => {
                    self.key.develop = !self.key.develop;
                    let t = if self.key.develop { "Developing\u{2026}" } else { "Camera preview" };
                    self.say(t);
                    self.from_cache();
                    self.want(sh, &[]);
                }
                _ => return false,
            },
            Info => s.overlay_info = !s.overlay_info,
            Pixels => self.show_pixels = !self.show_pixels,
            Histogram => self.show_histogram = !self.show_histogram,
            Clipping => self.show_clipping = !self.show_clipping,
            CopyImage => {
                let Show::Pic(p) = &self.show else { self.say("Only pictures can be copied"); return true };
                let (sh, tx, turn, tex) = (sh.clone(), self.tx.clone(), Turn::exif(p.orientation).then(self.turn), self.anim.as_ref().and_then(|a| a.picture()).unwrap_or(&p.draw).tex.share());
                self.say("Copying\u{2026}");
                spawn("copy", move || {
                    let rgba = sh.gpu.read_image(&tex);
                    let (w, h, px) = straight(rgba, tex.width, tex.height, turn);
                    let _ = tx.send(News::Copied(win::copy_image(w as usize, h as usize, px)));
                    sh.ctx.request_repaint();
                });
            }
            _ => return false,
        }
        true
    }
    fn rotate(&mut self, t: Turn) {
        self.turn = self.turn.then(t);
        if t.quarters % 2 == 1 { self.center = if t.quarters == 1 { vec2(1.0 - self.center.y, self.center.x) } else { vec2(self.center.y, 1.0 - self.center.x) } }
        else if t.quarters == 2 { self.center.y = 1.0 - self.center.y } else { self.center.x = 1.0 - self.center.x }
    }

    pub fn ui(&mut self, ui: &mut Ui, sh: &Arc<Shared>, thumbs: &Thumbs, s: &mut Settings, keys: &Keys, bare: bool) -> Vec<ViewerAct> {
        let mut acts = Vec::new();
        let area = ui.available_rect_before_wrap();
        // In the normal layout the video controls always show, below the picture. Without the other panels they lie over it and hide.
        let docked = !bare && self.compare.is_empty() && area.height() > 3.0 * BAR && !matches!(self.show, Show::Failed(_)) && self.item.as_ref().is_some_and(|i| i.kind == files::Kind::Video);
        let rect = area.with_max_y(area.bottom() - if docked { BAR } else { 0.0 });
        if docked { ui.painter().rect_filled(area.with_min_y(rect.bottom()), 0.0, Color32::from_gray(28)); }
        self.last_rect = rect;
        crate::drive::mark("viewer", rect);
        let ppp = ui.ctx().pixels_per_point();
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, if bare { Color32::BLACK } else { theme::canvas(ui.visuals()) });
        // The edges belong to the dividers next to the viewer.
        let free = if bare { rect } else { rect.with_min_x(rect.left() + 6.0).with_max_y(rect.bottom().min(area.bottom() - 6.0)) };
        let r = ui.interact(free, ui.scope_id().with("viewer"), Sense::click_and_drag());
        if r.clicked() || r.drag_started() || r.secondary_clicked() { acts.push(ViewerAct::Focus) }
        let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| rect.contains(*p) && ui.rect_contains_pointer(rect));
        if ui.input(|i| i.pointer.is_moving() || i.pointer.any_down()) && pointer.is_some() { self.moved = Instant::now() }
        self.wheel(ui, pointer, thumbs, ppp, s, &mut acts);
        if !self.compare.is_empty() { self.compare_ui(ui, sh, rect, &r, ppp); self.text(ui, rect); return acts }

        let busy = self.since.elapsed();
        let place = self.content(thumbs).map(|(size, turn)| self.place(size, turn, rect, ppp, s));
        if r.dragged_by(egui::PointerButton::Primary) || r.dragged_by(egui::PointerButton::Middle) {
            if let Some(pl) = &place { let shown = pl.rect().size(); self.center -= r.drag_delta() / shown; if shown.x > rect.width() || shown.y > rect.height() { ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing) } }
        }
        let place = place.map(|pl| self.content(thumbs).map_or(pl, |(size, turn)| self.place(size, turn, rect, ppp, s)));

        // Fading from the last picture, in slideshows
        let mut alpha = 1.0;
        if let Some((old, turn, at)) = &self.before {
            let t = at.elapsed().as_secs_f32();
            let ready = !matches!(self.show, Show::Nothing);
            if self.fade && t < 0.5 || !ready && t < 0.15 {
                let turn = Turn::exif(old.orientation).then(*turn);
                let shown = turn.turned(old.full);
                let k = (rect.size() * ppp / shown).min_elem().min(if s.enlarge_small { f32::MAX } else { 1.0 }) / ppp;
                old.draw.draw(&sh.textures, &p, &Place { size: old.full, turn, scale: k, origin: rect.center() - shown * k / 2.0 }, Color32::WHITE);
                if self.fade && ready { alpha = (t / 0.5).clamp(0.0, 1.0); p.rect_filled(rect, 0.0, Color32::BLACK.gamma_multiply(alpha)); }
                ui.ctx().request_repaint();
            } else { self.before = None }
        }
        let tint = Color32::WHITE.gamma_multiply(alpha);
        match (&mut self.show, &place) {
            (Show::Pic(pic), Some(pl)) => {
                let moving = self.anim.as_ref().and_then(|a| a.picture());
                let d = moving.unwrap_or(&pic.draw);
                if !d.tex.opaque { checkers(&p, pl.rect().intersect(rect), ui.visuals().dark_mode) }
                d.draw(&sh.textures, &p, pl, tint);
                if self.show_clipping && moving.is_none() { pic.clip.get_or_init(|| Drawable::new(&sh.textures, sh.gpu.clipping(&pic.draw.tex))).draw(&sh.textures, &p, pl, Color32::WHITE) }
            }
            (Show::Movie(m), Some(pl)) if m.has_picture() => m.draw(sh, &p, pl),
            (Show::Nothing | Show::Movie(_), Some(pl)) => if let Some(d) = self.item.as_ref().and_then(|i| thumbs.ready(i.id)) { d.draw(&sh.textures, &p, pl, Color32::WHITE) },
            (Show::Failed(e), _) => {
                let c = rect.center();
                theme::glyph(&p, c - vec2(0.0, 30.0), icon::ERROR, 36.0, Color32::from_gray(130));
                let g = p.layout(format!("{}\n{e}", self.item.as_ref().map(|i| i.label().into_owned()).unwrap_or_default()), FontId::proportional(14.0), Color32::from_gray(150), rect.width() * 0.8);
                p.galley(pos2(c.x - g.size().x / 2.0, c.y), g, Color32::GRAY);
            }
            (Show::Nothing, None) if self.item.is_none() => { p.text(rect.center(), Align2::CENTER_CENTER, "Select a file to view it", FontId::proportional(14.0), Color32::from_gray(120)); }
            _ => {}
        }
        if matches!(self.show, Show::Nothing) && self.item.is_some() {
            if busy > Duration::from_millis(500) {
                let slow = self.item.as_ref().map(|i| sh.source(&i.dir)).is_some_and(|src| src.network && busy > Duration::from_secs(5));
                p.text(rect.center_bottom() - vec2(0.0, 24.0), Align2::CENTER_CENTER, if slow { "The network folder is not responding" } else { "Loading\u{2026}" }, FontId::proportional(13.0), Color32::from_gray(160));
            } else { ui.ctx().request_repaint_after(Duration::from_millis(510).saturating_sub(busy)) }
        }
        if self.anim.is_none() && matches!(&self.show, Show::Movie(_)) && r.clicked() && let Show::Movie(m) = &self.show { m.toggle() }
        if r.double_clicked() { acts.push(ViewerAct::ViewerOnly) }
        self.menu(&r, s, keys, &mut acts);
        if let Some(pl) = &place { self.overview(ui, sh, rect, pl); self.overlays(ui, sh, rect, pl, pointer, s) }

        // Controls appear when the pointer moves
        // Menus of the controls can reach over other panels.
        let awake = self.moved.elapsed() < Duration::from_millis(2500) && pointer.is_some() || self.bar_menu;
        self.bar_menu = false;
        if awake { ui.ctx().request_repaint_after(Duration::from_millis(2510).saturating_sub(self.moved.elapsed())) }
        if bare && !awake { ui.ctx().set_cursor_icon(egui::CursorIcon::None) }
        if let Show::Movie(m) = &mut self.show { if awake || docked || !m.playing() { self.closing.extend(m.controls(ui, sh, area, s)); self.bar_menu = egui::Popup::is_any_open(ui.ctx()) } }
        else if awake || self.anim.as_ref().is_some_and(|a| a.paused || a.dragging() || !bare) { self.small_controls(ui, sh, rect) }
        self.text(ui, rect);
        acts
    }

    fn wheel(&mut self, ui: &Ui, pointer: Option<Pos2>, thumbs: &Thumbs, ppp: f32, s: &Settings, acts: &mut Vec<ViewerAct>) {
        let Some(at) = pointer else { return };
        for (unit, d, m) in ui.input(|i| i.events.iter().filter_map(|e| match e { egui::Event::MouseWheel { unit, delta, modifiers, .. } => Some((*unit, delta.y, *modifiers)), _ => None }).collect::<Vec<_>>()) {
            let lines = match unit { egui::MouseWheelUnit::Line => d, egui::MouseWheelUnit::Page => d * 3.0, egui::MouseWheelUnit::Point => d / 50.0 };
            if s.wheel_zooms != m.ctrl { self.zoom_by(1.2f32.powf(lines), Some(at), thumbs, ppp, s) } else if lines <= -0.5 { acts.push(ViewerAct::Next) } else if lines >= 0.5 { acts.push(ViewerAct::Previous) }
        }
        let pinch = ui.input(|i| i.multi_touch().map_or(1.0, |t| t.zoom_delta));
        if pinch != 1.0 { self.zoom_by(pinch, Some(at), thumbs, ppp, s) }
    }

    fn menu(&mut self, r: &egui::Response, s: &Settings, keys: &Keys, acts: &mut Vec<ViewerAct>) {
        use Command::*;
        r.context_menu(|ui| {
            let mut item = |ui: &mut Ui, c: Command, text: &str| if ui.add(egui::Button::new(text).shortcut_text(keys.hint(&s.shortcuts, c))).clicked() { acts.push(ViewerAct::Menu(c)) };
            item(ui, Fit, "Fit in the window"); item(ui, Actual, "Actual size"); item(ui, RotateRight, "Rotate right"); item(ui, RotateLeft, "Rotate left"); item(ui, FlipSideways, "Flip left to right"); item(ui, FlipOver, "Flip top to bottom");
            ui.separator();
            item(ui, FullScreen, "Full screen"); item(ui, Slideshow, "Slideshow"); item(ui, InfoPanel, "Information panel");
            if matches!(&self.show, Show::Pic(p) if p.format == Format::Raw) { item(ui, Develop, if self.key.develop { "Show the camera preview" } else { "Develop the RAW file" }) }
            ui.separator();
            item(ui, CopyImage, "Copy picture"); item(ui, CopyPath, "Copy file path"); item(ui, ShowInExplorer, "Show in Explorer");
            if !s.programs.is_empty() { ui.menu_button("Open with", |ui| for p in &s.programs { if ui.button(&p.name).clicked() { acts.push(ViewerAct::OpenWith(p.exe.clone())) } }); }
        });
    }

    /// A small copy of the picture that shows which part is visible.
    fn overview(&mut self, ui: &mut Ui, sh: &Shared, rect: Rect, pl: &Place) {
        let whole = pl.rect();
        let Show::Pic(pic) = &self.show else { return };
        if rect.width() < 400.0 || rect.height() < 300.0 || (whole.width() <= rect.width() + 1.0 && whole.height() <= rect.height() + 1.0) { return }
        let size = whole.size() * (150.0 / whole.width().max(whole.height()));
        let b = Rect::from_min_size(rect.max - size - vec2(14.0, 14.0), size);
        let r = ui.interact(b, ui.scope_id().with("overview"), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(b.expand(2.0), 2.0, Color32::from_black_alpha(200));
        pic.draw.fill(&sh.textures, &p, b, pl.turn, Color32::from_gray(170));
        let k = b.size() / whole.size();
        let part = Rect::from_min_max(b.min + (rect.min - whole.min).max(Vec2::ZERO) * k, b.min + ((rect.max - whole.min).min(whole.size())) * k);
        p.rect_stroke(part, 0.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
        if let Some(at) = r.interact_pointer_pos() { self.center = (at - b.min) / b.size() }
    }

    fn overlays(&mut self, ui: &mut Ui, sh: &Arc<Shared>, rect: Rect, pl: &Place, pointer: Option<Pos2>, s: &Settings) {
        let p = ui.painter_at(rect);
        if s.overlay_info && let Some(i) = &self.item {
            let mut t = format!("{}\n{} \u{D7} {}   {}   {}", i.label(), pl.size.x, pl.size.y, win::bytes(i.size), win::date(i.modified));
            if let Show::Movie(m) = &self.show { t += &format!("\n{}", m.note()) }
            boxed(&p, rect.min + vec2(10.0, 10.0), &t);
        }
        let Show::Pic(pic) = &self.show else { return };
        if self.show_histogram { histogram(&p, Rect::from_min_size(pos2(rect.right() - 276.0, rect.top() + 10.0), vec2(266.0, 110.0)), &pic.histogram) }
        if self.show_pixels && self.anim.is_none() {
            let (w, h) = (pic.draw.tex.width, pic.draw.tex.height);
            match &self.pixels {
                Some((k, px)) if *k == pic.id && px.len() == w as usize * h as usize * 4 => if let Some(at) = pointer {
                    let q = pl.to_picture(at);
                    if Rect::from_min_size(Pos2::ZERO, pl.size).contains(q) {
                        let (x, y) = (((q.x / pl.size.x * w as f32) as u32).min(w - 1), ((q.y / pl.size.y * h as f32) as u32).min(h - 1));
                        let c = &px[(y as usize * w as usize + x as usize) * 4..][..4];
                        // Alpha is multiplied in, so take it out again for display.
                        let v = |i: usize| if c[3] == 0 { 0 } else { (c[i] as u32 * 255 / c[3] as u32).min(255) };
                        let shown = pl.turn.point(q, pl.size);
                        let t = format!("{}, {}   R {}  G {}  B {}{}   #{:02X}{:02X}{:02X}", shown.x as u32, shown.y as u32, v(0), v(1), v(2), if c[3] < 255 { format!("  A {}", c[3]) } else { String::new() }, v(0), v(1), v(2));
                        boxed(&p, pos2((at.x + 18.0).min(rect.right() - 300.0), (at.y + 18.0).min(rect.bottom() - 34.0)), &t);
                    }
                },
                _ if self.pixels_asked != pic.id && (!pic.preview || pic.format == Format::Raw) => {
                    self.pixels_asked = pic.id;
                    let (sh, tx, k, tex) = (sh.clone(), self.tx.clone(), pic.id, pic.draw.tex.share());
                    spawn("pixels", move || { let _ = tx.send(News::Pixels(k, sh.gpu.read_image(&tex))); sh.ctx.request_repaint(); });
                }
                _ => {}
            }
        } else { self.pixels_asked = 0; self.pixels = None }
    }

    /// Page buttons and animation buttons.
    fn small_controls(&mut self, ui: &mut Ui, sh: &Arc<Shared>, rect: Rect) {
        let pages = match &self.show { Show::Pic(p) if p.pages > 1 => Some((p.page, p.pages)), _ => None };
        let moving = self.anim.as_ref().is_some_and(|a| a.picture().is_some());
        if pages.is_none() && !moving { return }
        let long = moving && self.anim.as_ref().is_some_and(|a| a.long);
        let width = if long { 480f32.min(rect.width() - 24.0).max(210.0) } else if moving { 210.0 } else { 170.0 };
        let b = Rect::from_center_size(rect.center_bottom() - vec2(0.0, 30.0), vec2(width, 36.0));
        ui.interact(b, ui.scope_id().with("small-controls"), Sense::click());
        ui.painter().rect_filled(b, 6.0, Color32::from_black_alpha(180));
        let mut wish = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(b.shrink(4.0)).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.style_mut().visuals = egui::Visuals::dark();
            if let (Some(a), true) = (&mut self.anim, moving) {
                if theme::button(ui, if a.paused { icon::PLAY } else { icon::PAUSE }, if a.paused { "Play" } else { "Pause" }, false, true).clicked() { a.toggle() }
                if theme::button(ui, icon::PREVIOUS, "Previous frame", false, true).clicked() { a.step(sh, false) }
                if theme::button(ui, icon::NEXT, "Next frame", false, true).clicked() { a.step(sh, true) }
                if long {
                    let (line, r) = ui.allocate_exact_size(vec2((ui.available_width() - 96.0).max(20.0), 26.0), Sense::click_and_drag());
                    let line = line.shrink2(vec2(9.0, 0.0));
                    crate::drive::mark("anim:seek", line);
                    match r.interact_pointer_pos().filter(|_| r.dragged() || r.is_pointer_button_down_on()) { Some(at) => a.drag(sh, ((at.x - line.left()) / line.width()).clamp(0.0, 1.0)), None => a.release(sh) }
                    let (n, all) = a.position();
                    theme::progress(ui.painter(), line, (n - 1) as f32 / (all.unwrap_or(2).max(2) - 1) as f32, r.hovered() || a.dragging());
                }
                let (n, all) = a.position();
                ui.colored_label(Color32::from_gray(225), all.map_or(format!("{n}"), |a| format!("{n} / {a}")));
            } else if let Some((n, all)) = pages {
                if theme::button(ui, icon::LEFT, "Previous page", false, n > 0).clicked() { wish = Some(Command::PreviousPage) }
                ui.colored_label(Color32::from_gray(225), format!("Page {} / {all}", n + 1));
                if theme::button(ui, icon::RIGHT, "Next page", false, n + 1 < all).clicked() { wish = Some(Command::NextPage) }
            }
        });
        if let Some(c) = wish { self.command(c, sh, &Thumbs::default(), &mut Settings::default()); }
    }

    /// Short messages, such as "Volume 40%".
    fn text(&mut self, ui: &Ui, rect: Rect) {
        let Some((t, at)) = &self.message else { return };
        let left = 1.8 - at.elapsed().as_secs_f32();
        if left <= 0.0 { self.message = None; return }
        let p = ui.painter_at(rect);
        let g = p.layout_no_wrap(t.clone(), FontId::proportional(15.0), Color32::WHITE);
        let b = Rect::from_center_size(pos2(rect.center().x, rect.top() + 40.0), g.size() + vec2(24.0, 12.0));
        p.rect_filled(b, 6.0, Color32::from_black_alpha(190));
        p.galley(b.min + vec2(12.0, 6.0), g, Color32::WHITE);
        ui.ctx().request_repaint_after(Duration::from_secs_f32(left + 0.01));
    }

    // --- comparing
    fn compare_ui(&mut self, ui: &mut Ui, sh: &Arc<Shared>, rect: Rect, r: &egui::Response, ppp: f32) {
        let n = self.compare.len();
        let (cols, rows) = if n <= 3 { (n, 1) } else { (2, 2) };
        let cell = vec2(rect.width() / cols as f32, rect.height() / rows as f32);
        for (i, item) in self.compare.iter().enumerate() {
            let b = Rect::from_min_size(rect.min + vec2((i % cols) as f32 * cell.x, (i / cols) as f32 * cell.y), cell).shrink(2.0);
            crate::drive::mark(&format!("compare:{i}"), b);
            let p = ui.painter_at(b);
            if let Some((_, pic)) = self.cache.iter().find(|c| c.0.id == item.id && !c.0.develop && c.0.page == 0) {
                let turn = Turn::exif(pic.orientation).then(self.turn);
                let shown = turn.turned(pic.full);
                let scale = (b.size() / shown).min_elem() * self.compare_zoom;
                let (origin, center) = position(shown * scale, b, self.compare_center, ppp);
                if i == 0 { if r.dragged() { self.compare_center = center - r.drag_delta() / (shown * scale) } else if self.compare_zoom > 1.0 { self.compare_center = center } }
                let pl = Place { size: pic.full, turn, scale, origin };
                if !pic.draw.tex.opaque { checkers(&p, pl.rect().intersect(b), ui.visuals().dark_mode) }
                pic.draw.draw(&sh.textures, &p, &pl, Color32::WHITE);
            } else {
                let t = if item.kind == files::Kind::Video || self.compare_failed.contains(&item.id) { "This file cannot be compared" } else { "Loading\u{2026}" };
                p.text(b.center(), Align2::CENTER_CENTER, t, FontId::proportional(13.0), Color32::from_gray(150));
            }
            boxed(&p, b.min + vec2(6.0, 6.0), &item.label());
        }
    }
    pub fn set_compare(&mut self, sh: &Arc<Shared>, items: Vec<Arc<Item>>) {
        self.compare = items;
        self.compare_zoom = 1.0;
        self.compare_center = Vec2::splat(0.5);
        self.compare_failed.clear();
        if let Show::Movie(m) = &self.show && m.playing() { m.toggle() }
        self.want(sh, &[]);
    }

    // --- information panel
    pub fn info_ui(&mut self, ui: &mut Ui, sh: &Arc<Shared>) {
        let Some(item) = self.item.clone() else { ui.weak("No file selected"); return };
        if self.info_asked != item.id && self.since.elapsed() > Duration::from_millis(150) {
            self.info_asked = item.id;
            let (sh, tx, i) = (sh.clone(), self.tx.clone(), item.clone());
            spawn("details", move || {
                if i.online_only || i.kind == files::Kind::Video { return }
                let src = sh.source(&i.dir);
                let data = { let _p = src.gate.enter(false); files::read_all(&i.path(), decode::MAX_IMAGE_BYTES) };
                if let Ok(d) = data { let f = decode::sniff(&d[..d.len().min(4096)], &i.ext()); let _ = tx.send(News::Info(i.id, Box::new(decode::metadata(&d, f)))); sh.ctx.request_repaint(); }
            });
        } else if self.info_asked != item.id { ui.ctx().request_repaint_after(Duration::from_millis(160)) }
        if let Show::Pic(p) = &self.show { let (b, _) = ui.allocate_exact_size(vec2(ui.available_width(), 100.0), Sense::hover()); histogram(ui.painter(), b, &p.histogram); ui.add_space(6.0) }
        let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut file = vec![("Name".to_string(), item.label().into_owned()), ("Folder".into(), item.dir.display().to_string()), ("Size".into(), win::bytes(item.size)), ("Modified".into(), win::date(item.modified))];
        if let Some(Some((w, h))) = item.dims.get() { file.push(("Dimensions".into(), format!("{w} \u{D7} {h} ({:.1} MP)", *w as f64 * *h as f64 / 1e6))) }
        if let Show::Pic(p) = &self.show { file.push(("Type".into(), p.format.name().into())) }
        groups.push(("File".into(), file));
        if let Show::Movie(m) = &self.show && let Some(p) = &m.player {
            let i = p.info();
            let mut v = vec![("Container".to_string(), i.container.clone()), ("Video".into(), i.codec.clone()), ("Dimensions".into(), format!("{} \u{D7} {}", i.width, i.height)), ("Frame rate".into(), format!("{:.3}", i.fps)), ("Length".into(), movie::time(i.duration)), ("Bit rate".into(), format!("{:.1} Mbit/s", i.bit_rate as f64 / 1e6)), ("Decoded by".into(), if p.hardware() { "GPU" } else { "CPU" }.into())];
            v.extend(i.audio.iter().map(|t| ("Sound".to_string(), format!("{} ({})", t.name, t.codec))));
            v.extend(i.subtitles.iter().map(|t| ("Subtitles".to_string(), format!("{} ({})", t.name, t.codec))));
            groups.push(("Video".into(), v));
            if !i.tags.is_empty() { groups.push(("Tags".into(), i.tags.clone())) }
        }
        if let Some((id, m)) = &self.info && *id == item.id { groups.extend(m.groups.iter().cloned()) }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| for (title, rows) in &groups {
            egui::CollapsingHeader::new(title).default_open(true).show(ui, |ui| for (k, v) in rows {
                ui.horizontal_top(|ui| {
                    let w = (ui.available_width() * 0.4).min(130.0);
                    ui.allocate_ui_with_layout(vec2(w, 16.0), egui::Layout::left_to_right(egui::Align::TOP), |ui| { ui.set_min_width(w); ui.add(egui::Label::new(egui::RichText::new(k).weak()).truncate()) });
                    ui.add(egui::Label::new(v).wrap());
                });
            });
        });
    }

    #[cfg(feature = "drive")]
    pub fn report(&self, thumbs: &Thumbs, ppp: f32, s: &Settings) -> String {
        let what = match &self.show { Show::Nothing => "nothing".into(), Show::Pic(p) => format!("picture {}x{} took={:?} preview={} page={}/{} opaque={}", p.full.x, p.full.y, self.took, p.preview, p.page + 1, p.pages, p.draw.tex.opaque), Show::Failed(e) => format!("failed: {e}"),
            Show::Movie(m) => m.player.as_ref().map_or("video opening".into(), |p| format!("video {:?} at {:.2}/{:.2} hw={} counts={:?} speed={} sub={:?} audio={:?} cues={:?}", p.state(), p.position(), p.info().duration, p.hardware(), p.counts(), p.speed(), p.subtitle_track(), p.audio_track(), p.cues().iter().map(|c| c.text.clone()).collect::<Vec<_>>())) };
        let anim = self.anim.as_ref().filter(|a| a.picture().is_some()).map_or(String::new(), |a| format!(" anim={:?} paused={}", a.position(), a.paused));
        format!("{what}{anim} zoom={} turn={:?} cached={} compare={} info={}", self.zoom_text(thumbs, ppp, s), self.turn, self.cache.len(), self.compare.len(), self.info.as_ref().map_or(0, |i| i.1.groups.iter().map(|g| g.1.len()).sum::<usize>()))
    }
}

/// Places something of `size` in `rect`. Centred when it fits, otherwise moved so `center` is in the middle, without leaving a gap.
fn position(size: Vec2, rect: Rect, center: Vec2, ppp: f32) -> (Pos2, Vec2) {
    let one = |size: f32, lo: f32, hi: f32, c: f32| { let room = hi - lo; if size <= room { (lo + (room - size) / 2.0, 0.5) } else { let o = ((lo + hi) / 2.0 - c * size).clamp(hi - size, lo); (o, ((lo + hi) / 2.0 - o) / size) } };
    let (x, cx) = one(size.x, rect.left(), rect.right(), center.x);
    let (y, cy) = one(size.y, rect.top(), rect.bottom(), center.y);
    // Whole screen pixels keep a picture at 100% perfectly sharp.
    (pos2((x * ppp).round() / ppp, (y * ppp).round() / ppp), vec2(cx, cy))
}

fn boxed(p: &egui::Painter, at: Pos2, t: &str) {
    let g = p.layout_no_wrap(t.into(), FontId::proportional(12.5), Color32::from_gray(235));
    p.rect_filled(Rect::from_min_size(at, g.size() + vec2(14.0, 8.0)), 4.0, Color32::from_black_alpha(170));
    p.galley(at + vec2(7.0, 4.0), g, Color32::WHITE);
}

fn checkers(p: &egui::Painter, r: Rect, dark: bool) {
    let (a, b) = if dark { (Color32::from_gray(48), Color32::from_gray(62)) } else { (Color32::from_gray(255), Color32::from_gray(225)) };
    p.rect_filled(r, 0.0, a);
    const S: f32 = 12.0;
    let mut m = Mesh::default();
    for y in 0..(r.height() / S).ceil() as i32 { for x in 0..(r.width() / S).ceil() as i32 { if (x + y) % 2 == 0 { m.add_colored_rect(Rect::from_min_size(r.min + vec2(x as f32, y as f32) * S, Vec2::splat(S)).intersect(r), b) } } }
    p.add(m);
}

fn histogram(p: &egui::Painter, r: Rect, h: &Histogram) {
    p.rect_filled(r, 4.0, Color32::from_black_alpha(190));
    let r = r.shrink(5.0);
    // The highest bars are often just black or white areas, so they may leave the box.
    let mut all: Vec<u32> = h.iter().flat_map(|c| c[1..255].iter().copied()).collect();
    all.sort_unstable();
    let top = all[all.len() * 995 / 1000].max(1) as f32;
    let mut m = Mesh::default();
    for (c, color) in [(3, Color32::from_white_alpha(60)), (0, Color32::from_rgba_unmultiplied(255, 70, 70, 110)), (1, Color32::from_rgba_unmultiplied(70, 220, 90, 110)), (2, Color32::from_rgba_unmultiplied(80, 130, 255, 120))] {
        for i in 0..256 {
            let v = (h[c][i] as f32 / top).min(1.0) * r.height();
            m.add_colored_rect(Rect::from_min_max(pos2(r.left() + i as f32 * r.width() / 256.0, r.bottom() - v), pos2(r.left() + (i + 1) as f32 * r.width() / 256.0, r.bottom())), color);
        }
    }
    p.add(m);
}

/// Turned pixels with straight alpha, for the clipboard.
fn straight(rgba: Vec<u8>, w: u32, h: u32, turn: Turn) -> (u32, u32, Vec<u8>) {
    let s = vec2(w as f32, h as f32);
    let t = turn.turned(s);
    let (tw, th) = (t.x as usize, t.y as usize);
    let mut out = vec![0u8; rgba.len()];
    for y in 0..th { for x in 0..tw {
        let q = turn.back(pos2(x as f32 + 0.5, y as f32 + 0.5), s);
        let i = (q.y as usize * w as usize + q.x as usize) * 4;
        let a = rgba[i + 3] as u32;
        let o = &mut out[(y * tw + x) * 4..][..4];
        for c in 0..3 { o[c] = (rgba[i + c] as u32 * 255).checked_div(a).unwrap_or(0).min(255) as u8 }
        o[3] = a as u8;
    } }
    (tw as u32, th as u32, out)
}
