//! The video part of the viewer: the player, its texture, the controls and subtitles.
use crate::{shared::*, tex::{Drawable, Place, TexId, Turn}, theme::{self, icon}};
use crossbeam_channel::{Receiver, bounded};
use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Ui, Vec2, pos2, vec2};
use parking_lot::{Condvar, Mutex};
use render::{ImageTexture, VideoTexture};
use std::{collections::HashMap, sync::{Arc, atomic::Ordering::Relaxed}, time::{Duration, Instant}};
use storage::Settings;
use video::{Closing, Frame, Options, Player, State};

pub struct Movie {
    item: Arc<Item>, options: Options,
    created: Instant, opening: Option<Receiver<Result<Player, String>>>,
    pub player: Option<Player>, pub error: Option<String>,
    target: VideoTexture, id: Option<TexId>, frame: Option<Arc<Frame>>, small: bool,
    peek: Option<Peek>, subs: HashMap<usize, Drawable>,
    /// Where the pointer drags the position to.
    drag: Option<f64>, last_drag: Instant, /** Time between two screen refreshes. */ refresh: Duration,
}

/// Decodes the small pictures above the seek bar.
struct Peek { slot: Arc<(Mutex<(Option<f64>, bool)>, Condvar)>, rx: Receiver<(f64, ImageTexture)>, shown: Option<(f64, Drawable)>, asked: f64 }
impl Drop for Peek { fn drop(&mut self) { self.slot.0.lock().1 = true; self.slot.1.notify_all(); } }
impl Peek {
    fn new(sh: &Arc<Shared>, item: &Arc<Item>) -> Self {
        let slot = Arc::new((Mutex::new((None, false)), Condvar::new()));
        let (tx, rx) = bounded(4);
        let (sh, item, s) = (sh.clone(), item.clone(), slot.clone());
        spawn("seek preview", move || {
            let Some(mut still) = files::open_read(&item.path()).ok().and_then(|f| video::Still::open(f, sh.closing.clone()).ok()) else { return };
            loop {
                let t = { let mut g = s.0.lock(); loop { if g.1 || sh.closing() { return } if let Some(t) = g.0.take() { break t } s.1.wait_for(&mut g, Duration::from_secs(1)); } };
                if let Ok(p) = still.at(t, 240) {
                    let p = crate::thumbs::still(p);
                    if let Some(tex) = sh.gpu.upload(p.w, p.h, &p.rgba, true) { let _ = tx.try_send((t, tex)); sh.ctx.request_repaint(); }
                }
            }
        });
        Self { slot, rx, shown: None, asked: -1.0 }
    }
    fn ask(&mut self, sh: &Shared, t: f64) {
        if (t - self.asked).abs() > 0.25 { self.asked = t; self.slot.0.lock().0 = Some(t); self.slot.1.notify_all(); }
        for (t, tex) in self.rx.try_iter() { self.shown = Some((t, Drawable::new(&sh.textures, tex))) }
    }
}

pub fn time(t: f64) -> String { let s = t.max(0.0) as u64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }

/// Height of the control bar.
pub const BAR: f32 = 62.0;

impl Movie {
    pub fn new(sh: &Arc<Shared>, item: Arc<Item>, s: &Settings) -> Self {
        let options = Options { device: sh.gpu.raw_device(), muted: s.muted, volume: s.volume, repeat: s.loop_video, ..Default::default() };
        Self { item, options, created: Instant::now(), opening: None, player: None, error: None, target: VideoTexture::new(&sh.gpu), id: None, frame: None, small: false, peek: None, subs: HashMap::new(), drag: None, last_drag: Instant::now(), refresh: crate::win::refresh_interval() }
    }
    fn open(&mut self, sh: &Arc<Shared>) {
        let (tx, rx) = bounded(1);
        let (item, o, ctx) = (self.item.clone(), self.options.clone(), sh.ctx.clone());
        self.opening = Some(rx);
        spawn("open video", move || {
            let r = files::open_read(&item.path()).map_err(|e| e.to_string()).and_then(|f| Player::open(f, o).map_err(|e| e.to_string()));
            let _ = tx.send(r);
            ctx.request_repaint();
        });
    }
    /// Stops the sound at once. The caller waits for the rest before the app ends.
    pub fn close(self) -> Option<Closing> { self.player.map(Player::close) }

    pub fn size(&self) -> Option<Vec2> { self.player.as_ref().map(|p| { let i = p.info(); vec2((i.width as f64 * i.aspect) as f32, i.height as f32) }) }
    pub fn turn(&self) -> Turn { Turn { quarters: self.player.as_ref().map_or(0, |p| p.info().rotation), flip: false } }
    pub fn playing(&self) -> bool { self.player.as_ref().is_some_and(|p| p.state() == State::Playing) }
    pub fn ended(&self) -> bool { self.error.is_some() || self.player.as_ref().is_some_and(|p| p.state() == State::Ended) }

    /// Gets the frame for this moment onto the GPU. Returns when to look again.
    pub fn tick(&mut self, sh: &Arc<Shared>) -> Option<Duration> {
        if self.player.is_none() && self.error.is_none() {
            match &self.opening {
                // Running past many videos with a held key should not open each one.
                None => { let wait = Duration::from_millis(80).saturating_sub(self.created.elapsed()); if !wait.is_zero() { return Some(wait) } self.open(sh) }
                Some(rx) => match rx.try_recv() { Ok(Ok(p)) => { self.player = Some(p); self.opening = None } Ok(Err(e)) => self.error = Some(e), Err(_) => return None },
            }
        }
        let p = self.player.as_mut()?;
        if let Some(e) = p.error() { self.error = Some(e); return None }
        if let Some(f) = p.frame() && self.frame.as_ref().is_none_or(|o| !Arc::ptr_eq(o, &f)) {
            if self.target.draw(&f, self.small) && let Some(v) = self.target.view() {
                match &self.id { Some(id) => sh.textures.replace(id, v, false), None => self.id = Some(sh.textures.add(v, false)) }
            }
            self.frame = Some(f);
        }
        // Close to the next frame, draw at every screen refresh. A timer would land between two refreshes and make the picture uneven.
        p.next_change().map(|t| t.saturating_sub(self.refresh))
    }

    pub fn draw(&mut self, sh: &Shared, painter: &egui::Painter, place: &Place) {
        self.small = place.scale * painter.pixels_per_point() < 0.7;
        if let Some(id) = &self.id { place.draw_whole(painter, id.id, Color32::WHITE) }
        self.subtitles(sh, painter, place.rect().intersect(painter.clip_rect()), place);
    }
    pub fn has_picture(&self) -> bool { self.id.is_some() }

    fn subtitles(&mut self, sh: &Shared, painter: &egui::Painter, area: Rect, place: &Place) {
        let Some(p) = &self.player else { return };
        if p.subtitle_track().is_none() { return }
        let cues = p.cues();
        let mut y = area.bottom() - area.height() * 0.05;
        for c in cues.iter().rev().filter(|c| !c.text.is_empty()) {
            let size = (area.height() * 0.05).clamp(15.0, 54.0);
            let g = painter.layout(c.text.clone(), FontId::proportional(size), Color32::WHITE, area.width() * 0.9);
            y -= g.size().y;
            for (dx, dy) in [(-1., -1.), (0., -1.), (1., -1.), (-1., 0.), (1., 0.), (-1., 1.), (0., 1.), (1., 1.)] {
                let o = size * 0.06;
                painter.galley_with_override_text_color(pos2(area.center().x - g.size().x / 2.0 + dx * o, y + dy * o), g.clone(), Color32::from_black_alpha(230));
            }
            painter.galley(pos2(area.center().x - g.size().x / 2.0, y), g, Color32::WHITE);
        }
        let live: Vec<usize> = cues.iter().flat_map(|c| &c.images).map(|i| Arc::as_ptr(i) as usize).collect();
        self.subs.retain(|k, _| live.contains(k));
        let whole = place.rect();
        for c in &cues { for i in &c.images {
            let d = match self.subs.entry(Arc::as_ptr(i) as usize) { std::collections::hash_map::Entry::Occupied(e) => e.into_mut(), std::collections::hash_map::Entry::Vacant(e) => match sh.gpu.upload(i.w, i.h, &i.rgba, false) { Some(t) => e.insert(Drawable::new(&sh.textures, t)), None => continue } };
            let (cw, ch) = if c.canvas.0 > 0 && c.canvas.1 > 0 { (c.canvas.0 as f32, c.canvas.1 as f32) } else { (place.size.x, place.size.y) };
            let k = vec2(whole.width() / cw, whole.height() / ch);
            let r = Rect::from_min_size(whole.min + vec2(i.x as f32 * k.x, i.y as f32 * k.y), vec2(i.w as f32 * k.x, i.h as f32 * k.y));
            d.fill(&sh.textures, painter, r, Turn::default(), Color32::WHITE);
        } }
    }

    pub fn toggle(&self) { if let Some(p) = &self.player { p.toggle() } }
    pub fn step(&mut self, forward: bool) { if let Some(p) = &mut self.player { p.step(forward) } }
    pub fn seek_by(&self, seconds: f64) { if let Some(p) = &self.player { p.seek(p.position() + seconds, true) } }
    pub fn speed_by(&self, faster: bool) {
        const STEPS: [f64; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0];
        if let Some(p) = &self.player { let s = p.speed(); let n = if faster { STEPS.iter().find(|v| **v > s + 0.01) } else { STEPS.iter().rev().find(|v| **v < s - 0.01) }; if let Some(n) = n { p.set_speed(*n) } }
    }
    /// Passes changed sound and repeat settings on.
    pub fn settings(&mut self, s: &Settings) {
        (self.options.muted, self.options.volume, self.options.repeat) = (s.muted, s.volume, s.loop_video);
        if let Some(p) = &self.player { p.set_volume(s.volume, s.muted); p.set_repeat(s.loop_video) }
    }
    fn choose_audio(&mut self, sh: &Arc<Shared>, stream: usize) -> Option<Closing> {
        let p = self.player.take()?;
        self.options = Options { start: p.position(), audio_track: Some(stream), subtitle_track: p.subtitle_track(), paused: p.state() != State::Playing, ..self.options.clone() };
        self.open(sh);
        Some(p.close())
    }

    /// The bar at the bottom. Returns a player to close, after a change of sound track.
    pub fn controls(&mut self, ui: &mut Ui, sh: &Arc<Shared>, area: Rect, s: &mut Settings) -> Option<Closing> {
        let mut closing = None;
        let p = self.player.as_ref()?;
        let (info, state, now) = (p.info().clone(), p.state(), p.position());
        let bar = Rect::from_min_max(pos2(area.left(), area.bottom() - BAR), area.max);
        // The lowest part may belong to a divider.
        ui.interact(bar.with_max_y(bar.bottom() - 6.0), ui.scope_id().with("video-bar"), Sense::click_and_drag());
        ui.painter().rect_filled(bar, 0.0, Color32::from_black_alpha(170));
        // Seek bar
        let line = Rect::from_min_max(pos2(bar.left() + 14.0, bar.top() + 6.0), pos2(bar.right() - 14.0, bar.top() + 26.0));
        crate::drive::mark("video:seek", line);
        let r = ui.interact(line, ui.scope_id().with("seek"), Sense::click_and_drag());
        let at = |x: f32| ((x - line.left()) / line.width()).clamp(0.0, 1.0) as f64 * info.duration;
        if info.duration > 0.0 {
            if let Some(pt) = r.interact_pointer_pos() && (r.dragged() || r.is_pointer_button_down_on()) {
                let t = at(pt.x);
                // While dragging, jump to key frames only. That is quick enough to follow the pointer.
                if self.drag.is_none_or(|d| (d - t).abs() > 0.05) && self.last_drag.elapsed() > Duration::from_millis(60) { p.seek(t, false); self.last_drag = Instant::now() }
                self.drag = Some(t);
            } else if let Some(t) = self.drag.take() { p.seek(t, true) }
        }
        let shown = self.drag.unwrap_or(now);
        let x = line.left() + line.width() * if info.duration > 0.0 { (shown / info.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
        theme::progress(ui.painter(), line, (x - line.left()) / line.width(), r.hovered() || self.drag.is_some());
        if let Some(pt) = r.hover_pos().or(r.interact_pointer_pos()).filter(|_| info.duration > 0.0) {
            let t = at(pt.x);
            let peek = self.peek.get_or_insert_with(|| Peek::new(sh, &self.item));
            peek.ask(sh, t);
            let mut size = vec2(60.0, 0.0);
            if let Some((_, d)) = &peek.shown { size = d.size() / ui.ctx().pixels_per_point().max(1.0) }
            let left = (pt.x - size.x / 2.0).clamp(area.left() + 4.0, (area.right() - size.x - 4.0).max(area.left() + 4.0));
            let rect = Rect::from_min_size(pos2(left, bar.top() - size.y - 26.0), size + vec2(0.0, 22.0));
            ui.painter().rect_filled(rect.expand(3.0), 4.0, Color32::from_black_alpha(220));
            if let Some((_, d)) = &peek.shown { d.fill(&sh.textures, ui.painter(), Rect::from_min_size(rect.min, size), Turn::default(), Color32::WHITE) }
            ui.painter().text(pos2(rect.center().x, rect.bottom() - 11.0), Align2::CENTER_CENTER, time(t), FontId::proportional(12.0), Color32::WHITE);
        }
        // Buttons
        let row = Rect::from_min_max(pos2(bar.left() + 8.0, bar.top() + 28.0), pos2(bar.right() - 8.0, bar.bottom() - 4.0));
        let mut wish = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.style_mut().visuals = egui::Visuals::dark();
            ui.spacing_mut().item_spacing.x = 2.0;
            let playing = state == State::Playing;
            if theme::button(ui, if playing { icon::PAUSE } else { icon::PLAY }, if playing { "Pause" } else { "Play" }, false, true).clicked() { p.toggle() }
            if theme::button(ui, icon::PREVIOUS, "Previous frame", false, true).clicked() { wish = Some(false) }
            if theme::button(ui, icon::NEXT, "Next frame", false, true).clicked() { wish = Some(true) }
            ui.add_space(6.0);
            ui.colored_label(Color32::from_gray(225), format!("{} / {}", time(shown), time(info.duration)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::button(ui, icon::REPEAT, "Repeat", s.loop_video, true).clicked() { s.loop_video = !s.loop_video }
                let speed = p.speed();
                let b = ui.button(format!("{speed}\u{D7}")).on_hover_text("Speed");
                crate::drive::mark("video:speed", b.rect);
                egui::Popup::menu(&b).show(|ui| for v in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0] { if ui.selectable_label((speed - v).abs() < 0.01, format!("{v}\u{D7}")).clicked() { p.set_speed(v) } });
                if !info.subtitles.is_empty() {
                    let now = p.subtitle_track();
                    let b = theme::button(ui, icon::SUBTITLES, "Subtitles", now.is_some(), true);
                    egui::Popup::menu(&b).show(|ui| {
                        if ui.selectable_label(now.is_none(), "Off").clicked() { p.set_subtitle_track(None) }
                        for t in &info.subtitles { let r = ui.selectable_label(now == Some(t.stream), &t.name); crate::drive::mark(&format!("sub:{}", t.name), r.rect); if r.clicked() { p.set_subtitle_track(Some(t.stream)) } }
                    });
                }
                if info.audio.len() > 1 {
                    let now = p.audio_track();
                    let b = theme::button(ui, icon::AUDIO, "Sound track", false, true);
                    egui::Popup::menu(&b).show(|ui| for t in &info.audio { let r = ui.selectable_label(now == Some(t.stream), &t.name); crate::drive::mark(&format!("audio:{}", t.name), r.rect); if r.clicked() && now != Some(t.stream) { closing = Some(t.stream) } });
                }
                if !info.audio.is_empty() {
                    ui.spacing_mut().slider_width = 80.0;
                    if ui.add(egui::Slider::new(&mut s.volume, 0.0..=1.0).show_value(false)).on_hover_text("Volume").changed() { s.muted = false }
                    if theme::button(ui, if s.muted { icon::MUTE } else { icon::VOLUME }, "Mute", false, true).clicked() { s.muted = !s.muted }
                }
            });
        });
        if let Some(f) = wish { self.step(f) }
        closing.and_then(|t| self.choose_audio(sh, t))
    }

    pub fn note(&self) -> String {
        let Some(p) = &self.player else { return String::new() };
        let i = p.info();
        format!("{}, {:.4} fps, {}{}", i.codec, (i.fps * 1000.0).round() / 1000.0, time(i.duration), if p.hardware() { "" } else { ", decoded by the CPU" })
    }
    pub fn set_playing(&self, sh: &Shared) { sh.playing.store(self.playing(), Relaxed) }
}
