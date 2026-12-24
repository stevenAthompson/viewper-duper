//! The window: panels, navigation, dialogs, and what happens at the start and the end.
use crate::{commands::{Command, Keys}, listing::{Listing, State}, load, options, pane::{Pane, PaneAct, sort_name}, shared::*, tex::Textures, theme::{self, icon}, thumbs::{self, Batch, Thumbs, What}, tree::{Tree, TreeAct, same}, viewer::{MOST_COMPARED, Viewer, ViewerAct}, win::{self, count}};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Panel, Ui, ViewportCommand, vec2};
use files::Kind;
use parking_lot::Mutex;
use std::{path::{Path, PathBuf}, sync::{Arc, atomic::Ordering::Relaxed}, time::{Duration, Instant}};
use storage::{FilesView, OnExit, Place, Settings, SortBy, Storage, Theme};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Focus { Tree, Viewer, Files }

enum Dialog { GenerateAll(usize), Subfolders, ReadForSort(SortBy, bool, usize), Exit(u64) }

enum Save { Settings(Settings), Place(Place) }

pub struct App {
    sh: Arc<Shared>, storage: Arc<Mutex<Option<Storage>>>, save: Option<Sender<Save>>, saver: Option<std::thread::JoinHandle<()>>,
    settings: Settings, saved: Settings, changed: Instant, place: Option<Place>,
    keys: Keys, key_settings: std::collections::BTreeMap<String, Vec<String>>,
    listing: Listing, tree: Tree, pane: Pane, thumbs: Thumbs, viewer: Viewer,
    thumb_rx: Receiver<thumbs::Done>, view_rx: Receiver<load::Done>,
    index: Option<usize>, want_file: Option<PathBuf>, want_scroll: Option<f64>, marked: Vec<Arc<Item>>, forward: bool,
    focus: Focus, bare: bool, full: bool, /** Set after leaving full screen, until the window has its old size again. */ resize: Option<Instant>,
    back: Vec<PathBuf>, ahead: Vec<PathBuf>,
    address: String, address_focus: bool, filter_focus: bool, address_editing: bool,
    batch: Option<Arc<Batch>>, bar_hidden: bool, asked_folder: bool, sort_after: bool,
    slides: Option<(Instant, Vec<usize>)>,
    dialog: Option<Dialog>, options: Option<options::Window>, temp: u64, leaving: bool, clear: bool,
    start_rx: Option<(Receiver<Option<PathBuf>>, Instant)>, start_place: Option<Place>,
    #[cfg(feature = "drive")] driver: Option<crate::drive::Driver>, #[cfg(feature = "drive")] laps: Vec<(&'static str, Duration)>,
    started: Option<Instant>, frame_start: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, storage: Storage, settings: Settings, arg: Option<PathBuf>, started: Instant) -> Self {
        win::use_program_icon(cc);
        let ctx = cc.egui_ctx.clone();
        ctx.set_fonts(theme::fonts());
        theme::apply(&ctx);
        // Ctrl with + - 0 belongs to the picture, not to the size of the buttons.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let state = cc.wgpu_render_state.clone().expect("Viewper Duper needs a graphics card with DirectX 12.");
        let gpu = render::Gpu::new(&state.device, &state.queue);
        gpu.defer();
        let (thumb_done, thumb_rx) = unbounded();
        let (view_done, view_rx) = unbounded();
        let cache = storage.thumbs(settings.cache_limit_mb << 20);
        let sh = Arc::new(Shared::new(ctx, gpu, Textures::new(state), cache, thumb_done, view_done));
        let mut place = storage.place();
        if let Some(a) = arg { let a = std::path::absolute(&a).unwrap_or(a); place = Some(Place { folder: a, ..Default::default() }) }
        let storage = Arc::new(Mutex::new(Some(storage)));
        let (save, rx) = unbounded::<Save>();
        let st = storage.clone();
        let saver = std::thread::Builder::new().name("save".into()).spawn(move || for m in rx { if let Some(s) = &*st.lock() { let _ = match m { Save::Settings(v) => s.save_settings(&v), Save::Place(v) => s.save_place(&v) }; } }).ok();
        // Look for the last folder away from the window, because its share may be gone.
        let (tx, start) = unbounded();
        let (folder, c) = (place.as_ref().map(|p| p.folder.clone()), sh.ctx.clone());
        spawn("start folder", move || { let _ = tx.send(folder.and_then(|f| if f.is_file() { Some(f) } else { files::nearest_existing(&f) })); c.request_repaint(); });
        let mut listing = Listing::new();
        (listing.spec.sort, listing.spec.descending, listing.spec.everything) = (settings.sort, settings.descending, settings.show_all_files);
        // Dates and sizes of pictures are not known at the start, so do not begin by reading them all.
        if matches!(settings.sort, SortBy::Taken | SortBy::Dimensions) { listing.spec.sort = SortBy::Name }
        Self {
            tree: Tree::new(&sh), keys: Keys::new(&settings.shortcuts), key_settings: settings.shortcuts.clone(), saved: settings.clone(), settings, storage, save: Some(save), saver, changed: Instant::now(), place: None,
            listing, pane: Pane::default(), thumbs: Thumbs::default(), viewer: Viewer::new(), thumb_rx, view_rx, index: None, want_file: None, want_scroll: None, marked: Vec::new(), forward: true,
            focus: Focus::Files, bare: false, full: false, resize: None, back: Vec::new(), ahead: Vec::new(), address: String::new(), address_focus: false, filter_focus: false, address_editing: false,
            batch: None, bar_hidden: false, asked_folder: false, sort_after: false, slides: None, dialog: None, options: None, temp: 0, leaving: false, clear: false,
            start_rx: Some((start, Instant::now())), start_place: place,
            #[cfg(feature = "drive")] driver: crate::drive::Driver::new(), #[cfg(feature = "drive")] laps: Vec::new(),
            started: Some(started), frame_start: Instant::now(), sh,
        }
    }

    // --- folders
    fn home() -> PathBuf { std::env::var_os("USERPROFILE").map(PathBuf::from).map(|p| { let q = p.join("Pictures"); if q.is_dir() { q } else { p } }).unwrap_or_else(|| r"C:\".into()) }

    fn go(&mut self, folder: &Path, recursive: bool) {
        if !self.listing.folder.as_os_str().is_empty() && !same(&self.listing.folder, folder) { self.back.push(self.listing.folder.clone()); self.ahead.clear() }
        self.enter(folder, recursive);
    }
    fn enter(&mut self, folder: &Path, recursive: bool) {
        self.stop_batch();
        if !self.listing.folder.as_os_str().is_empty() { self.sh.source(&self.listing.folder).thumbs.want(Vec::new()) }
        self.listing.spec.text.clear();
        self.listing.spec.kind = None;
        self.listing.open(&self.sh, folder, recursive);
        self.tree.select(&self.sh, folder);
        self.address = folder.display().to_string();
        self.index = None;
        self.marked.clear();
        self.viewer.compare.clear();
        self.pane.scroll = Default::default();
        self.viewer.open(&self.sh, None, &[], &self.settings);
        (self.bar_hidden, self.asked_folder, self.slides) = (false, false, None);
    }
    fn stop_batch(&mut self) {
        if let Some(b) = self.batch.take() { b.cancelled.store(true, Relaxed) }
        self.sort_after = false;
    }
    fn start_batch(&mut self, what: What, asked: bool) {
        self.stop_batch();
        let items: Items = Arc::new(self.listing.list.iter().filter(|i| i.kind != Kind::Other && !i.online_only && (what == What::Thumb || i.taken.get().is_none())).cloned().collect());
        if items.is_empty() { return }
        let b = Batch::new(items, what, asked);
        self.sh.source(&self.listing.folder).thumbs.batch(Some(b.clone()));
        self.batch = Some(b);
    }
    fn limit(&self) -> usize { if self.sh.source(&self.listing.folder).network { self.settings.auto_thumbs_network } else { self.settings.auto_thumbs_local } }

    /// The address box takes folders, files, and `\\server`.
    fn typed(&mut self) {
        let t = self.address.trim().trim_matches('"').to_string();
        if t.is_empty() { return }
        let p = PathBuf::from(&t);
        if let Err(e) = files::check_path(&p) { self.viewer.say(e.to_string()); return }
        if t.starts_with(r"\\") && !t[2..].trim_end_matches('\\').contains('\\') { self.tree.select(&self.sh, Path::new(t.trim_end_matches('\\'))); return }
        let (tx, rx) = unbounded();
        let c = self.sh.ctx.clone();
        spawn("typed folder", move || { let _ = tx.send(p.exists().then_some(p)); c.request_repaint(); });
        self.start_place = None;
        self.start_rx = Some((rx, Instant::now()));
    }

    fn started(&mut self) {
        let Some((rx, since)) = &self.start_rx else { return };
        let first = self.listing.folder.as_os_str().is_empty();
        let found = match rx.try_recv() {
            Ok(f) => f,
            // Do not wait for a share that is gone.
            Err(_) if since.elapsed() > Duration::from_secs(2) && first => None,
            Err(_) => { if first { self.sh.ctx.request_repaint_after(Duration::from_millis(100)) } return }
        };
        self.start_rx = None;
        let place = self.start_place.take();
        match found {
            Some(f) if f.is_file() => { let dir = f.parent().unwrap_or(Path::new(r"C:\")).to_path_buf(); if !same(&dir, &self.listing.folder) { self.go(&dir, false) } self.want_file = Some(f); self.focus = Focus::Viewer; self.pick(true) }
            Some(f) => {
                let same_place = place.as_ref().is_some_and(|p| same(&p.folder, &f));
                self.go(&f, same_place && place.as_ref().is_some_and(|p| p.subfolders));
                if same_place && let Some(p) = place { self.want_scroll = Some(p.scroll as f64); self.want_file = p.file }
            }
            None if first => { let h = Self::home(); self.go(&h, false) }
            None => self.viewer.say("This folder was not found"),
        }
    }

    // --- files
    /// After the list changed: find the selected file again.
    fn pick(&mut self, new: bool) {
        if !new { return }
        let list = self.listing.list.clone();
        if let Some(f) = &self.want_file {
            if let Some(i) = list.iter().position(|i| f.file_name().is_some_and(|n| n.eq_ignore_ascii_case(&*i.name)) && f.parent().is_some_and(|d| same(d, &i.dir))) { self.want_file = None; let s = self.want_scroll.take(); self.select(i); if let Some(s) = s { self.pane.scroll.pos = s } }
            else if self.listing.state != State::Loading { self.want_file = None; self.want_scroll = None }
        } else if let Some(cur) = self.viewer.item.clone() {
            let at = self.index.filter(|i| list.get(*i).is_some_and(|x| x.id == cur.id)).or_else(|| list.iter().position(|i| i.id == cur.id)).or_else(|| list.iter().position(|i| i.name == cur.name && i.dir == cur.dir));
            match at {
                Some(i) => { let moved = self.index != Some(i); self.index = Some(i); if list[i].id != cur.id { self.select(i) } else if moved { self.pane.reveal(i) } }
                // The file is gone, so show the one that took its place. A filter only hides it.
                None if self.listing.state == State::Done && !self.listing.everything().iter().any(|i| i.id == cur.id) => match self.index.filter(|_| !list.is_empty()) { Some(i) => self.select(i.min(list.len() - 1)), None => { self.index = None; self.viewer.open(&self.sh, None, &[], &self.settings) } },
                None => self.index = None,
            }
        }
        self.marked.retain(|m| list.iter().any(|i| i.id == m.id));
        if self.listing.state == State::Done && self.batch.is_none() && !self.asked_folder {
            self.asked_folder = true;
            if self.listing.found <= self.limit() { self.start_batch(What::Thumb, false) }
        }
    }
    fn select(&mut self, i: usize) {
        let list = &self.listing.list;
        let Some(item) = list.get(i).cloned() else { return };
        if let Some(o) = self.index { self.forward = i >= o }
        self.index = Some(i);
        self.pane.reveal(i);
        // Most people go on in the direction they were going.
        let near: Vec<Arc<Item>> = if self.forward { [i + 1, i + 2, i.wrapping_sub(1)] } else { [i.wrapping_sub(1), i.wrapping_sub(2), i + 1] }.iter().filter_map(|n| list.get(*n).cloned()).collect();
        self.viewer.compare.clear();
        self.viewer.open(&self.sh, Some(item), &near, &self.settings);
        if let Some(s) = &mut self.slides { s.0 = Instant::now() }
    }
    fn step(&mut self, by: i64) {
        let n = self.listing.list.len() as i64;
        if n == 0 { return }
        let i = match self.index { Some(i) => (i as i64 + by).clamp(0, n - 1), None => if by < 0 && by != i64::MIN { n - 1 } else { 0 } };
        if Some(i as usize) != self.index { self.select(i as usize) }
    }
    fn mark(&mut self, i: usize) {
        let Some(item) = self.listing.list.get(i).cloned() else { return };
        // The file on screen is the first one to compare.
        if self.marked.is_empty() && let Some(cur) = self.index.filter(|c| *c != i).and_then(|c| self.listing.list.get(c)) { self.marked.push(cur.clone()) }
        if let Some(at) = self.marked.iter().position(|m| m.id == item.id) { self.marked.remove(at); } else if self.marked.len() < MOST_COMPARED { self.marked.push(item) } else { self.viewer.say(format!("Up to {MOST_COMPARED} pictures can be compared")) }
        let m = if self.marked.len() > 1 { self.marked.clone() } else { Vec::new() };
        self.viewer.set_compare(&self.sh, m);
    }

    fn sort(&mut self, by: SortBy, descending: bool) {
        let missing = if matches!(by, SortBy::Taken | SortBy::Dimensions) { self.listing.everything().iter().filter(|i| i.taken.get().is_none() && i.kind != Kind::Other).count() } else { 0 };
        if missing > self.limit() { self.dialog = Some(Dialog::ReadForSort(by, descending, missing)); return }
        self.sort_now(by, descending, missing);
    }
    fn sort_now(&mut self, by: SortBy, descending: bool, missing: usize) {
        (self.settings.sort, self.settings.descending) = (by, descending);
        if missing > 0 { self.start_batch(What::Details, true); self.sort_after = true }
    }

    // --- commands
    fn run(&mut self, c: Command, ctx: &egui::Context) {
        use Command::*;
        let files = self.focus == Focus::Files && !self.bare;
        if self.focus == Focus::Tree && !self.bare {
            let d = match c { Down => (0, 1), Up => (0, -1), Next => (1, 0), Previous => (-1, 0), _ => (0, 0) };
            if d != (0, 0) { if let Some(p) = self.tree.key(&self.sh, d.0, d.1) { self.go(&p, false) } return }
        }
        let row = if files { self.pane.row() as i64 } else { 1 };
        let page = if files { self.pane.page() as i64 } else { 1 };
        match c {
            Next => self.step(1), Previous => self.step(-1), Down => self.step(row), Up => self.step(-row), PageDown => self.step(page), PageUp => self.step(-page),
            First => self.step(i64::MIN / 2), Last => self.step(i64::MAX / 2),
            ViewerOnly => if self.focus == Focus::Tree && !self.bare { let p = self.tree.selected.clone(); self.go(&p, false); self.focus = Focus::Files } else { self.set_bare(!self.bare, false, ctx) },
            FullScreen => self.set_bare(!self.full, !self.full, ctx),
            Leave => if self.dialog.is_some() { self.dialog = None } else if self.options.is_some() { self.options = None } else if self.slides.is_some() { self.stop_slides(ctx) } else if self.bare { self.set_bare(false, false, ctx) } else if !self.marked.is_empty() { self.marked.clear(); self.viewer.set_compare(&self.sh, Vec::new()); if let Some(i) = self.index { self.select(i) } } else if !self.listing.spec.text.is_empty() { self.listing.spec.text.clear() },
            InfoPanel => self.settings.info_panel = !self.settings.info_panel,
            Slideshow => if self.slides.is_some() { self.stop_slides(ctx) } else { self.start_slides(ctx) },
            Mark => if let Some(i) = self.index { self.mark(i) },
            Compare => if self.viewer.compare.is_empty() && self.marked.len() > 1 { let m = self.marked.clone(); self.viewer.set_compare(&self.sh, m) } else { self.viewer.compare.clear() },
            CopyPath => if let Some(i) = &self.viewer.item { win::copy_text(i.path().display().to_string()); self.viewer.say("Path copied") },
            ShowInExplorer => if let Some(i) = &self.viewer.item { win::show_in_explorer(i.path()) } else { win::show_in_explorer(self.listing.folder.clone()) },
            Filter => { self.filter_focus = true; self.set_bare(false, false, ctx) }
            Address => { self.address_focus = true; self.set_bare(false, false, ctx) }
            Refresh => { self.thumbs.forget(); self.listing.refresh(&self.sh); self.tree.refresh(&self.sh) }
            Parent => if let Some(p) = self.listing.folder.parent().map(Path::to_path_buf) { if p.components().count() > 0 { self.go(&p, false) } },
            Back => if let Some(p) = self.back.pop() { self.ahead.push(self.listing.folder.clone()); self.enter(&p, false) },
            Forward => if let Some(p) = self.ahead.pop() { self.back.push(self.listing.folder.clone()); self.enter(&p, false) },
            Settings => if self.options.take().is_none() { self.open_options() },
            Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            _ => { self.viewer.command(c, &self.sh, &self.thumbs, &mut self.settings); }
        }
    }
    fn open_options(&mut self) { self.temp = self.storage.lock().as_ref().map_or(0, Storage::temp_bytes); self.options = Some(Default::default()) }
    fn set_bare(&mut self, bare: bool, full: bool, ctx: &egui::Context) {
        if full != self.full { ctx.send_viewport_cmd(ViewportCommand::Fullscreen(full)); self.resize = (!full).then(Instant::now) }
        (self.bare, self.full) = (bare, full);
        if let Some(i) = self.index { self.pane.reveal(i) }
    }

    // --- slideshow
    fn start_slides(&mut self, ctx: &egui::Context) {
        let n = self.listing.list.len();
        if n == 0 { return }
        let mut order: Vec<usize> = Vec::new();
        if self.settings.slideshow.shuffle {
            order = (0..n).collect();
            let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
            for i in (1..n).rev() { x ^= x << 13; x ^= x >> 7; x ^= x << 17; order.swap(i, (x % (i as u64 + 1)) as usize) }
        }
        self.slides = Some((Instant::now(), order));
        self.viewer.fade = self.settings.slideshow.fade;
        self.set_bare(true, self.settings.slideshow.fullscreen, ctx);
        if self.index.is_none() { self.select(0) }
    }
    fn stop_slides(&mut self, ctx: &egui::Context) { self.slides = None; self.viewer.fade = false; self.set_bare(false, false, ctx) }
    fn slideshow(&mut self, ctx: &egui::Context) {
        let Some((since, order)) = &mut self.slides else { return };
        let wait = Duration::from_secs_f32(self.settings.slideshow.seconds);
        if self.viewer.is_still_loading() && since.elapsed() < wait * 4 || !self.viewer.finished() { ctx.request_repaint_after(Duration::from_millis(100)); return }
        if since.elapsed() < wait && self.viewer.movie().is_none() { ctx.request_repaint_after(wait - since.elapsed()); return }
        let n = self.listing.list.len();
        order.retain(|i| *i < n);
        let next = if order.is_empty() { self.index.map_or(0, |i| i + 1) } else { let p = order.iter().position(|i| Some(*i) == self.index).unwrap_or(0) + 1; order.get(p).copied().unwrap_or(if self.settings.slideshow.repeat { order[0] } else { n }) };
        if next < n { self.select(next) } else if self.settings.slideshow.repeat && n > 0 { self.select(0) } else { self.stop_slides(ctx) }
    }

    // --- panels
    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let mut run = None;
            if theme::button(ui, icon::BACK, "Previous folder", false, !self.back.is_empty()).clicked() { run = Some(Command::Back) }
            if theme::button(ui, icon::FORWARD, "Next folder", false, !self.ahead.is_empty()).clicked() { run = Some(Command::Forward) }
            if theme::button(ui, icon::UP, "Parent folder", false, self.listing.folder.parent().is_some()).clicked() { run = Some(Command::Parent) }
            if theme::button(ui, icon::REFRESH, "Refresh", false, true).clicked() { run = Some(Command::Refresh) }
            let room = ui.available_width() - 640.0;
            let id = egui::Id::unique("address");
            let e = ui.add(egui::TextEdit::singleline(&mut self.address).id(id).desired_width(room.max(160.0)).hint_text(r"Folder or \\server\share"));
            crate::drive::mark("address", e.rect);
            if std::mem::take(&mut self.address_focus) { e.request_focus(); select_all(ui, id, &self.address) }
            if e.lost_focus() { if ui.input(|i| i.key_pressed(egui::Key::Enter)) { self.typed() } else { self.address = self.listing.folder.display().to_string() } }
            self.address_editing = e.has_focus();
            ui.separator();
            for (v, c, t) in [(FilesView::Thumbnails, icon::GRID, "Thumbnails"), (FilesView::Filmstrip, icon::STRIP, "Filmstrip"), (FilesView::Details, icon::LIST, "Details")] {
                if theme::button(ui, c, t, self.settings.view == v, true).clicked() { self.settings.view = v; if let Some(i) = self.index { self.pane.reveal(i) } }
            }
            ui.spacing_mut().slider_width = 70.0;
            ui.add_enabled(self.settings.view == FilesView::Thumbnails, egui::Slider::new(&mut self.settings.thumb_size, 64.0..=320.0).show_value(false)).on_hover_text("Thumbnail size");
            let b = theme::button(ui, icon::SORT, "Sort", false, true);
            let mut sort = None;
            egui::Popup::menu(&b).show(|ui| {
                for s in [SortBy::Name, SortBy::Modified, SortBy::Taken, SortBy::Size, SortBy::Type, SortBy::Dimensions] { let r = ui.radio(self.settings.sort == s, sort_name(s)); crate::drive::mark(&format!("sort:{}", sort_name(s)), r.rect); if r.clicked() { sort = Some((s, self.settings.descending)) } }
                ui.separator();
                for (d, t) in [(false, "Ascending"), (true, "Descending")] { if ui.radio(self.settings.descending == d, t).clicked() { sort = Some((self.settings.sort, d)) } }
            });
            if let Some((s, d)) = sort { self.sort(s, d) }
            ui.separator();
            egui::ComboBox::from_id_salt("kind").width(78.0).selected_text(match self.listing.spec.kind { None => "All types", Some(Kind::Image) => "Pictures", Some(Kind::Raw) => "RAW", _ => "Videos" }).show_ui(ui, |ui| for (k, t) in [(None, "All types"), (Some(Kind::Image), "Pictures"), (Some(Kind::Raw), "RAW"), (Some(Kind::Video), "Videos")] { ui.selectable_value(&mut self.listing.spec.kind, k, t); });
            let f = ui.add(egui::TextEdit::singleline(&mut self.listing.spec.text).id(egui::Id::unique("filter")).desired_width(130.0).hint_text("Filter"));
            crate::drive::mark("filter", f.rect);
            if std::mem::take(&mut self.filter_focus) { f.request_focus() }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if theme::button(ui, icon::SETTINGS, "Settings", self.options.is_some(), true).clicked() { run = Some(Command::Settings) }
                if theme::button(ui, icon::FULL, "Full screen", false, true).clicked() { run = Some(Command::FullScreen) }
                if theme::button(ui, icon::SLIDES, "Slideshow", false, true).clicked() { run = Some(Command::Slideshow) }
                if theme::button(ui, icon::INFO, "Information panel", self.settings.info_panel, true).clicked() { run = Some(Command::InfoPanel) }
            });
            if let Some(c) = run { let ctx = ui.ctx().clone(); self.run(c, &ctx) }
        });
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let n = self.listing.list.len();
            let mut t = match self.index { Some(i) => format!("{} / {}", count(i + 1), count(n)), None => format!("{} files", count(n)) };
            if self.listing.state == State::Loading { t += &format!("  (reading\u{2026} {})", count(self.listing.found)) }
            ui.label(t);
            if let Some(i) = &self.viewer.item {
                ui.label(i.label());
                ui.label(win::bytes(i.size));
                if let Some(Some((w, h))) = i.dims.get() { ui.label(format!("{w} \u{D7} {h}")); }
                ui.label(win::date(i.modified));
                ui.label(self.viewer.zoom_text(&self.thumbs, ui.ctx().pixels_per_point(), &self.settings));
                if self.settings.lock_zoom { ui.weak("zoom kept"); }
                if let Some(m) = self.viewer.movie() { ui.weak(m.note()); }
            }
            if self.listing.recursive { ui.weak("with subfolders"); }
        });
    }

    /// Notes above the files: large folders, progress, and shares that do not answer.
    fn bars(&mut self, ui: &mut Ui) {
        let mut stop = false;
        if let Some(b) = self.batch.clone() && (b.asked || b.what == What::Details) {
            let (done, all) = b.progress();
            bar(ui, |ui| {
                ui.label(format!("{} {} / {}", if b.what == What::Thumb { "Making thumbnails:" } else { "Reading details to sort:" }, count(done), count(all)));
                ui.add(egui::ProgressBar::new(done as f32 / all.max(1) as f32).desired_width(160.0));
                let paused = b.paused.load(Relaxed);
                if ui.button(if paused { "Go on" } else { "Pause" }).clicked() { b.paused.store(!paused, Relaxed); }
                if ui.button("Cancel").clicked() { stop = true }
            });
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        } else if self.listing.state == State::Done && self.listing.found > self.limit() && !self.bar_hidden && self.settings.view != FilesView::Details {
            bar(ui, |ui| {
                ui.label(format!("This folder has {} files. Thumbnails will load as you scroll.", count(self.listing.found)));
                let r = ui.button("Generate all");
                crate::drive::mark("generate", r.rect);
                if r.clicked() { self.dialog = Some(Dialog::GenerateAll(self.listing.list.len())) }
                if ui.button("Hide").clicked() { self.bar_hidden = true }
            });
        }
        if stop { self.stop_batch() }
        if self.listing.recursive && self.listing.state == State::Loading && self.listing.found > self.limit() && self.dialog.is_none() {
            let paused = self.listing.paused.load(Relaxed);
            bar(ui, |ui| {
                ui.label(format!("Reading subfolders: {} files so far", count(self.listing.found)));
                if ui.button(if paused { "Go on" } else { "Pause" }).clicked() { self.listing.paused.store(!paused, Relaxed); self.listing.last_news = Instant::now() }
                if ui.button("Stop here").clicked() { self.listing.stop() }
            });
        }
        if let Some((_, since)) = &self.start_rx {
            let wait = Duration::from_secs(1).saturating_sub(since.elapsed());
            if wait.is_zero() { bar(ui, |ui| { ui.label("Waiting for the folder to answer\u{2026}"); }) } else { ui.ctx().request_repaint_after(wait) }
        }
        if self.listing.folder.as_os_str().is_empty() { return }
        let src = self.sh.source(&self.listing.folder);
        let silent = self.listing.state == State::Loading && !self.listing.paused.load(Relaxed) && self.listing.last_news.elapsed() > Duration::from_secs(5) || src.gate.waiting() > Duration::from_secs(8);
        if src.network && silent { bar(ui, |ui| { ui.label("Not responding: this network folder is not answering. Other folders still work."); }) }
        if self.listing.state == State::Loading { ui.ctx().request_repaint_after(Duration::from_secs(1)) }
    }

    fn files_ui(&mut self, ui: &mut Ui) {
        self.bars(ui);
        if self.listing.list.is_empty() {
            let r = ui.available_rect_before_wrap();
            if ui.interact(r, ui.scope_id().with("empty"), egui::Sense::click()).clicked() { self.focus = Focus::Files }
            let t = match &self.listing.state { _ if self.listing.folder.as_os_str().is_empty() => if self.start_rx.is_some() { "Opening the folder\u{2026}" } else { "Choose a folder" }.into(), State::Loading => "Reading the folder\u{2026}".into(), State::Failed(e) => format!("This folder cannot be read.\n{e}"), State::Done if self.listing.found > 0 && (!self.listing.spec.text.is_empty() || self.listing.spec.kind.is_some()) => "No files match the filter".into(), State::Done => "No pictures or videos in this folder".into() };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t, egui::FontId::proportional(13.0), ui.visuals().weak_text_color());
            return;
        }
        let list = self.listing.list.clone();
        for a in self.pane.ui(ui, &self.sh, &list, self.index, &self.marked, &mut self.thumbs, &self.settings, self.focus == Focus::Files) {
            match a {
                PaneAct::Focus => self.focus = Focus::Files,
                PaneAct::Select(i) => { if !self.marked.is_empty() { self.marked.clear(); self.viewer.compare.clear(); } self.select(i) }
                PaneAct::Mark(i) => self.mark(i),
                PaneAct::Resize(k) => self.settings.thumb_size = (self.settings.thumb_size * k).clamp(64.0, 320.0),
                PaneAct::Open(i) => { self.select(i); let ctx = ui.ctx().clone(); self.set_bare(true, false, &ctx) }
                PaneAct::CopyPath(i) => win::copy_text(list[i].path().display().to_string()),
                PaneAct::Explorer(i) => win::show_in_explorer(list[i].path()),
                PaneAct::OpenWith(i, exe) => if let Err(e) = win::open_with(&exe, &list[i].path()) { self.viewer.say(e.to_string()) },
                PaneAct::Sort(c) => { let d = if self.settings.sort == c { !self.settings.descending } else { false }; self.sort(c, d) }
            }
        }
    }

    fn viewer_ui(&mut self, ui: &mut Ui) {
        for a in self.viewer.ui(ui, &self.sh, &self.thumbs, &mut self.settings, &self.keys, self.bare) {
            let ctx = ui.ctx().clone();
            match a {
                ViewerAct::Focus => self.focus = Focus::Viewer,
                ViewerAct::Next => self.step(1), ViewerAct::Previous => self.step(-1),
                ViewerAct::ViewerOnly => self.run(if self.full { Command::FullScreen } else { Command::ViewerOnly }, &ctx),
                ViewerAct::Menu(c) => self.run(c, &ctx),
                ViewerAct::OpenWith(exe) => if let Some(i) = &self.viewer.item && let Err(e) = win::open_with(&exe, &i.path()) { self.viewer.say(e.to_string()) },
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(d) = &self.dialog else { return };
        let (text, yes, no) = match d {
            Dialog::GenerateAll(n) => (format!("Make thumbnails for all {} files?\nThis reads every file once and can take a long time. You can pause or cancel it.", count(*n)), "Generate all", "Cancel"),
            Dialog::Subfolders => (format!("{} files found so far, and more are coming.\nGo on reading the subfolders?", count(self.listing.found)), "Go on", "Stop here"),
            Dialog::ReadForSort(by, _, n) => (format!("Sorting by {} reads all {} files first.\nThis can take a long time. You can pause or cancel it.", sort_name(*by).to_lowercase(), count(*n)), "Read and sort", "Cancel"),
            Dialog::Exit(b) => (format!("Clear temporary files?\nThumbnails are using {}. Keeping them makes these folders open faster next time.", win::bytes(*b)), "Clear", "Keep"),
        };
        let mut answer = None;
        let exit = matches!(d, Dialog::Exit(_));
        let m = egui::Modal::new(egui::Id::unique("question")).show(ctx, |ui| {
            ui.set_width(380.0);
            let (head, rest) = text.split_once('\n').unwrap_or((&text, ""));
            ui.heading(head);
            ui.add_space(4.0);
            ui.label(rest);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                for (t, v) in [(yes, true), (no, false)] { let r = ui.add(egui::Button::new(t).min_size(vec2(96.0, 28.0))); crate::drive::mark(&format!("dialog:{t}"), r.rect); if r.clicked() { answer = Some(v) } }
            });
        });
        if m.should_close() && answer.is_none() {
            // Esc on the exit question means: do not close after all.
            if exit { self.leaving = false; self.dialog = None; return }
            answer = Some(false);
        }
        let Some(yes) = answer else { return };
        match self.dialog.take() {
            Some(Dialog::GenerateAll(_)) if yes => self.start_batch(What::Thumb, true),
            Some(Dialog::Subfolders) if !yes => self.listing.stop(),
            Some(Dialog::ReadForSort(by, d, n)) if yes => self.sort_now(by, d, n),
            Some(Dialog::Exit(_)) => { self.clear = yes; self.leaving = true; ctx.send_viewport_cmd(ViewportCommand::Close) }
            _ => {}
        }
    }

    fn closing(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.leaving { return }
        self.sh.cache.flush();
        let bytes = { let mut s = self.storage.lock(); s.as_mut().map_or(0, |s| if s.shared_with_others() { 0 } else { s.temp_bytes() }) };
        match self.settings.on_exit {
            OnExit::Ask if bytes > 0 => { ctx.send_viewport_cmd(ViewportCommand::CancelClose); if self.full { self.set_bare(false, false, ctx) } self.slides = None; self.dialog = Some(Dialog::Exit(bytes)) }
            OnExit::Clear => { self.clear = true; self.leaving = true }
            _ => self.leaving = true,
        }
    }

    fn remember(&mut self, ctx: &egui::Context, now: bool) {
        let w = ctx.input(|i| { let v = i.viewport(); (v.outer_rect, v.inner_rect, v.maximized, v.minimized, v.fullscreen) });
        // The window library brings the window back a little larger than it was, so put the old size back.
        if let Some(t) = self.resize {
            let old = vec2(self.settings.window.width, self.settings.window.height);
            if t.elapsed() < Duration::from_millis(150) { ctx.request_repaint_after(Duration::from_millis(50)) } else {
                self.resize = None;
                if w.2 != Some(true) && self.settings.window.known && w.1.is_some_and(|r| (r.size() - old).abs().max_elem() > 0.6) { ctx.send_viewport_cmd(ViewportCommand::InnerSize(old)) }
            }
            return;
        }
        if w.3 != Some(true) && w.4 != Some(true) {
            let win = &mut self.settings.window;
            win.maximized = w.2 == Some(true);
            if !win.maximized && let (Some(o), Some(i)) = (w.0, w.1) { *win = storage::Window { x: o.left(), y: o.top(), width: i.width(), height: i.height(), maximized: false, known: true } }
        }
        let place = Place { folder: self.listing.folder.clone(), file: self.viewer.item.as_ref().map(|i| i.path()).or_else(|| self.want_file.clone()), scroll: self.pane.scroll.pos as f32, subfolders: self.listing.recursive };
        // Wait until things settle, so scrolling does not write all the time.
        if self.settings != self.saved || self.place.as_ref() != Some(&place) {
            if now || self.changed.elapsed() > Duration::from_secs(2) {
                self.changed = Instant::now();
                if let Some(tx) = &self.save {
                    if self.settings != self.saved { let _ = tx.send(Save::Settings(self.settings.clone())); }
                    if self.place.as_ref() != Some(&place) && !place.folder.as_os_str().is_empty() { let _ = tx.send(Save::Place(place.clone())); }
                }
                self.saved = self.settings.clone();
                self.place = Some(place);
            } else { ctx.request_repaint_after(Duration::from_millis(2100)) }
        }
    }
}

fn bar(ui: &mut Ui, add: impl FnOnce(&mut Ui)) { egui::Frame::new().fill(ui.visuals().widgets.active.weak_bg_fill).inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| ui.horizontal(|ui| { add(ui); ui.allocate_space(vec2(ui.available_width(), 0.0)); })); }

fn select_all(ui: &Ui, id: egui::Id, text: &str) {
    if let Some(mut s) = egui::TextEdit::load_state(ui.ctx(), id) { s.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count())))); s.store(ui.ctx(), id) }
}

impl eframe::App for App {
    #[cfg(feature = "drive")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(mut d) = self.driver.take() else { return };
        d.feed(ctx, raw, |what| match what {
            "rows" => !self.listing.list.is_empty(),
            "listed" => self.listing.state != State::Loading && self.start_rx.is_none() && !self.listing.folder.as_os_str().is_empty(),
            "loaded" => !self.viewer.is_still_loading() && self.viewer.item.is_some() || self.viewer.failed().is_some(),
            "thumbs" => self.sh.busy.load(Relaxed) == 0,
            "batch" => self.batch.is_none(),
            "ended" => self.viewer.finished(),
            _ => { println!("NO SUCH CONDITION {what}"); true }
        });
        self.driver = Some(d);
    }

    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.frame_start = Instant::now();
        #[cfg(feature = "drive")] self.laps.clear();
        self.sh.textures.collect();
        self.thumbs.next_frame();
        #[cfg(feature = "drive")] self.laps.push(("collect", self.frame_start.elapsed()));
        // A few textures per frame keep scrolling smooth when hundreds arrive at once.
        for d in self.thumb_rx.try_iter().take(48).collect::<Vec<_>>() { self.thumbs.receive(&self.sh, d) }
        if !self.thumb_rx.is_empty() { ctx.request_repaint() }
        #[cfg(feature = "drive")] self.laps.push(("thumbs", self.frame_start.elapsed()));
        for d in self.view_rx.try_iter().collect::<Vec<_>>() { self.viewer.receive(&self.sh, d, &self.settings) }
        #[cfg(feature = "drive")] self.laps.push(("pictures", self.frame_start.elapsed()));
        self.started();
        #[cfg(feature = "drive")] self.laps.push(("start", self.frame_start.elapsed()));
        (self.listing.spec.sort, self.listing.spec.descending, self.listing.spec.everything) = (if self.sort_after || self.listing.spec.sort != self.settings.sort && matches!(self.settings.sort, SortBy::Taken | SortBy::Dimensions) && self.batch.is_none() && self.listing.everything().iter().any(|i| i.taken.get().is_none() && i.kind != Kind::Other) { self.listing.spec.sort } else { self.settings.sort }, self.settings.descending, self.settings.show_all_files);
        let new = self.listing.poll(&self.sh);
        #[cfg(feature = "drive")] self.laps.push(("poll", self.frame_start.elapsed()));
        self.pick(new);
        #[cfg(feature = "drive")] self.laps.push(("list", self.frame_start.elapsed()));
        self.tree.poll(&self.sh, self.settings.show_hidden_folders);
        if let Some(b) = self.batch.take_if(|b| b.finished()) { if b.what == What::Thumb { self.bar_hidden = true } if std::mem::take(&mut self.sort_after) { self.listing.spec.sort = self.settings.sort; self.listing.resort(&self.sh) } }
        // Subfolder views can grow without end, so ask once.
        if self.listing.recursive && self.listing.state == State::Loading && self.listing.found > self.limit() && !self.asked_folder && self.dialog.is_none() { self.asked_folder = true; self.dialog = Some(Dialog::Subfolders) }
        if matches!(self.dialog, Some(Dialog::Subfolders)) && self.listing.state != State::Loading { self.dialog = None }
        #[cfg(feature = "drive")] self.laps.push(("tree", self.frame_start.elapsed()));
        if let Some(t) = self.viewer.tick(&self.sh, &self.settings) { ctx.request_repaint_after(t) }
        #[cfg(feature = "drive")] self.laps.push(("tick", self.frame_start.elapsed()));
        self.slideshow(ctx);
        self.closing(ctx);
        self.remember(ctx, false);
        #[cfg(feature = "drive")] self.laps.push(("rest", self.frame_start.elapsed()));
        self.sh.gpu.flush();
        #[cfg(feature = "drive")] self.laps.push(("flush", self.frame_start.elapsed()));
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.set_theme(match self.settings.theme { Theme::Dark => egui::ThemePreference::Dark, Theme::Light => egui::ThemePreference::Light, Theme::System => egui::ThemePreference::System });
        if self.key_settings != self.settings.shortcuts { self.key_settings = self.settings.shortcuts.clone(); self.keys = Keys::new(&self.key_settings) }
        // Network shares do not always report changes, so look again when the window comes back.
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) && self.started.is_none() && self.listing.state == State::Done && self.sh.source(&self.listing.folder).network { self.listing.refresh(&self.sh) }
        // After a click on a button, keys belong to the viewer again.
        if ctx.input(|i| i.pointer.any_released()) && !ctx.text_edit_focused() && let Some(id) = ctx.memory(|m| m.focused()) { ctx.memory_mut(|m| m.surrender_focus(id)) }
        let typing = ctx.text_edit_focused() || self.options.as_ref().is_some_and(|o| o.learning());
        if !typing {
            for c in self.keys.pressed(&ctx) {
                if (self.dialog.is_some() || egui::Popup::is_any_open(&ctx)) && c != Command::Quit { continue }
                if ctx.memory(|m| m.focused()).is_some() && matches!(c, Command::PlayPause | Command::ViewerOnly) { continue }
                self.run(c, &ctx);
            }
        }
        if self.bare { self.viewer_ui(ui) } else {
            let flat = |ui: &Ui, x: i8, y: i8| egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(egui::Margin::symmetric(x, y));
            let f = flat(ui, 6, 2);
            Panel::top("tools").exact_size(36.0).frame(f).show(ui, |ui| self.toolbar(ui));
            let f = flat(ui, 10, 0);
            Panel::bottom("status").exact_size(24.0).frame(f).show(ui, |ui| self.status(ui));
            let f = flat(ui, 0, 0);
            let r = Panel::left("tree").resizable(true).default_size(self.settings.tree_width).size_range(120.0..=700.0).frame(f).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                for a in self.tree.ui(ui, &self.sh, self.focus == Focus::Tree) {
                    match a { TreeAct::Open(p, sub) => { self.focus = Focus::Tree; if sub || !same(&p, &self.listing.folder) || self.listing.recursive { self.go(&p, sub) } } TreeAct::Reveal(p) => win::show_in_explorer(p), TreeAct::CopyPath(p) => win::copy_text(p.display().to_string()) }
                }
            });
            self.settings.tree_width = r.response.rect.width();
            if self.settings.info_panel { let f = flat(ui, 8, 6); Panel::right("info").resizable(true).default_size(290.0).size_range(200.0..=600.0).frame(f).show(ui, |ui| { ui.set_min_size(ui.available_size()); self.viewer.info_ui(ui, &self.sh) }); }
            let most = (ui.available_height() - 120.0).max(100.0);
            let r = Panel::bottom("files").resizable(true).default_size(self.settings.files_height).size_range(90.0..=most).frame(f).show(ui, |ui| { ui.set_min_size(ui.available_size()); self.files_ui(ui) });
            self.settings.files_height = r.response.rect.height();
            egui::CentralPanel::no_frame().show(ui, |ui| self.viewer_ui(ui));
        }
        if let Some(mut o) = self.options.take() { if o.ui(&ctx, &mut self.settings, self.temp) { self.options = Some(o) } }
        self.dialogs(&ctx);
        if let Some(t) = self.started.take() {
            #[cfg(feature = "drive")] println!("first frame after {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
            let _ = t;
        }
        #[cfg(feature = "drive")] self.drive(&ctx);
        self.sh.gpu.flush();
    }

    fn on_exit(&mut self) {
        let ctx = self.sh.ctx.clone();
        self.remember(&ctx, true);
        self.stop_batch();
        self.viewer.open(&self.sh, None, &[], &self.settings);
        self.sh.close();
        // Players must let go of the GPU before it goes away. A dead share gets two seconds.
        let until = Instant::now() + Duration::from_secs(2);
        for c in self.viewer.closing.drain(..) { c.wait(until.saturating_duration_since(Instant::now())); }
        while self.sh.busy.load(Relaxed) > 0 && Instant::now() < until { self.sh.gpu.flush(); std::thread::sleep(Duration::from_millis(5)) }
        self.sh.cache.close();
        self.save = None;
        if let Some(t) = self.saver.take() { let _ = t.join(); }
        if self.clear && let Some(s) = self.storage.lock().take() { let _ = s.clear_temp(); }
    }
}

#[cfg(feature = "drive")]
impl App {
    #[allow(clippy::disallowed_methods)]
    fn drive(&mut self, ctx: &egui::Context) {
        use crate::drive::Ask;
        let time = self.frame_start.elapsed().as_secs_f32() * 1e3;
        let Some(mut d) = self.driver.take() else { return };
        d.frames.push(time);
        if time > 10.0 { let mut last = 0.0; let t: Vec<String> = self.laps.iter().map(|(n, t)| { let v = t.as_secs_f32() * 1e3; let s = format!("{n} {:.1}", v - last); last = v; s }).collect(); println!("SLOW {time:.1} ms: {}, ui {:.1}", t.join(", "), time - last) }
        for a in d.asks.drain(..) {
            match a {
                Ask::State => println!("max={:?} size={:?} folder={} files={} of {} index={:?} name={:?} focus={:?} bare={} full={} sort={:?} batch={:?} dialog={} marked={} | {}", ctx.input(|i| i.viewport().maximized), ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())), self.listing.folder.file_name().unwrap_or(self.listing.folder.as_os_str()).to_string_lossy(), self.listing.list.len(), self.listing.found, self.index, self.viewer.item.as_ref().map(|i| i.label().into_owned()), self.focus, self.bare, self.full, self.listing.spec.sort, self.batch.as_ref().map(|b| b.progress()), self.dialog.is_some(), self.marked.len(), self.viewer.report(&self.thumbs, ctx.pixels_per_point(), &self.settings)),
                Ask::Shot(path) => ctx.request_screenshot(move |i| { let _ = save_shot(&path, &i); }),
                Ask::Size(w, h) => ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(w, h))),
                Ask::Maximize => ctx.send_viewport_cmd(ViewportCommand::Maximized(true)),
                Ask::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        self.driver = Some(d);
    }
}
/// Writes a simple uncompressed BMP, so no image encoder is needed.
#[cfg(feature = "drive")]
#[allow(clippy::disallowed_methods)]
fn save_shot(path: &str, i: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = i.resolution();
    let mut d = Vec::with_capacity(54 + w * h * 4);
    d.extend(b"BM"); d.extend((54u32 + w as u32 * h as u32 * 4).to_le_bytes()); d.extend([0; 4]); d.extend(54u32.to_le_bytes());
    d.extend(40u32.to_le_bytes()); d.extend((w as i32).to_le_bytes()); d.extend((-(h as i32)).to_le_bytes()); d.extend(1u16.to_le_bytes()); d.extend(32u16.to_le_bytes()); d.extend([0; 24]);
    for p in i.pixels() { d.extend([p.b(), p.g(), p.r(), 255]) }
    std::fs::write(path, d)
}
