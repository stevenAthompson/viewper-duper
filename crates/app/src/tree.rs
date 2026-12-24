//! The folder tree. Folders are read when they are opened.
use crate::{scroll::Scroll, shared::*, theme::{self, icon}};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, FontId, Rect, Sense, Ui, pos2, vec2};
use files::{Cancel, Folder, Root};
use std::{collections::HashMap, path::{Path, PathBuf}};

#[derive(Default)]
struct Node { open: bool, loading: bool, kids: Option<Result<Vec<Folder>, String>> }
struct Row { path: PathBuf, name: String, depth: usize, icon: char, dim: bool }

pub struct Tree {
    roots: Vec<Root>, servers: Vec<PathBuf>, /** Shares visited since the start. Servers do not list hidden ones. */ shares: Vec<PathBuf>, nodes: HashMap<PathBuf, Node>, rows: Vec<Row>, dirty: bool, hidden: bool,
    pub selected: PathBuf, reveal: Option<PathBuf>, scroll: Scroll, /** How far the rows are moved left, for deep folders. */ left: f32, show_selected: bool,
    tx: Sender<Msg>, rx: Receiver<Msg>,
}
enum Msg { Roots(Vec<Root>), Kids(PathBuf, Result<Vec<Folder>, String>) }

pub enum TreeAct { Open(PathBuf, bool), Reveal(PathBuf), CopyPath(PathBuf) }

const ROW: f32 = 24.0;
const STEP: f32 = 16.0;
/// Windows treats paths that differ only in case as the same.
pub fn same(a: &Path, b: &Path) -> bool { a == b || a.as_os_str().len() == b.as_os_str().len() && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase() }
fn server(p: &Path) -> bool { let s = p.to_string_lossy(); s.starts_with(r"\\") && !s[2..].trim_end_matches('\\').contains('\\') }

impl Tree {
    pub fn new(sh: &Shared) -> Self {
        let (tx, rx) = unbounded();
        let t = Self { roots: Vec::new(), servers: Vec::new(), shares: Vec::new(), nodes: HashMap::new(), rows: Vec::new(), dirty: true, hidden: false, selected: PathBuf::new(), reveal: None, scroll: Scroll::default(), left: 0.0, show_selected: false, tx, rx };
        t.load_roots(sh);
        t
    }
    fn load_roots(&self, sh: &Shared) { let (tx, ctx) = (self.tx.clone(), sh.ctx.clone()); spawn("drives", move || { let _ = tx.send(Msg::Roots(files::roots())); ctx.request_repaint(); }) }

    fn load(&mut self, sh: &Shared, path: &Path) {
        let n = self.nodes.entry(path.into()).or_default();
        if n.loading { return }
        n.loading = true;
        let (p, tx, ctx) = (path.to_path_buf(), self.tx.clone(), sh.ctx.clone());
        spawn("tree", move || {
            let r = if server(&p) { files::list_shares(&p.to_string_lossy()).map(|v| v.into_iter().map(|path| Folder { name: path.file_name().unwrap_or(path.as_os_str()).into(), path, hidden: false }).map(|mut f| { if f.name.to_string_lossy().starts_with(r"\\") { f.name = f.path.to_string_lossy().rsplit('\\').next().unwrap_or_default().into() } f }).collect()) } else { files::list_folders(&p, &Cancel::new()) };
            let _ = tx.send(Msg::Kids(p, r.map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self, sh: &Shared, hidden: bool) {
        if hidden != self.hidden { self.hidden = hidden; self.dirty = true }
        for m in self.rx.try_iter().collect::<Vec<_>>() {
            match m { Msg::Roots(r) => self.roots = r, Msg::Kids(p, r) => { let n = self.nodes.entry(p).or_default(); n.loading = false; n.kids = Some(r) } }
            self.dirty = true;
            self.follow(sh);
        }
    }

    /// Selects a folder and opens the tree down to it.
    pub fn select(&mut self, sh: &Shared, path: &Path) {
        if same(&self.selected, path) && !self.rows.is_empty() { return }
        self.selected = path.into();
        self.dirty = true;
        self.reveal = Some(path.into());
        let s = path.to_string_lossy();
        if s.starts_with(r"\\") {
            let host = PathBuf::from(format!(r"\\{}", s[2..].split('\\').next().unwrap_or_default()));
            if !self.servers.iter().any(|h| same(h, &host)) { self.servers.push(host.clone()) }
            if let Some(share) = s[2..].split('\\').nth(1).filter(|n| !n.is_empty()) {
                let share = host.join(share);
                if !self.shares.iter().any(|h| same(h, &share)) { self.shares.push(share) }
            }
        }
        self.follow(sh);
    }
    fn follow(&mut self, sh: &Shared) {
        let Some(target) = self.reveal.clone() else { return };
        let mut above: Vec<PathBuf> = target.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()).map(Into::into).collect();
        if target.to_string_lossy().starts_with(r"\\") && !server(&target) { above.push(PathBuf::from(format!(r"\\{}", target.to_string_lossy()[2..].split('\\').next().unwrap_or_default()))) }
        for p in above.iter().rev() {
            let known = self.nodes.keys().find(|k| same(k, p)).cloned().unwrap_or_else(|| p.clone());
            let n = self.nodes.entry(known.clone()).or_default();
            n.open = true;
            if n.kids.is_none() { if !n.loading { self.load(sh, &known) } self.dirty = true; return }
        }
        self.reveal = None;
        self.show_selected = true;
        self.dirty = true;
    }
    pub fn refresh(&mut self, sh: &Shared) {
        self.load_roots(sh);
        let open: Vec<PathBuf> = self.nodes.iter().filter(|(_, n)| n.open).map(|(p, _)| p.clone()).collect();
        self.nodes.retain(|_, n| n.open);
        for p in open { self.load(sh, &p) }
    }

    fn rebuild(&mut self) {
        self.dirty = false;
        let mut rows = Vec::new();
        for r in &self.roots { self.add(&mut rows, r.path.clone(), r.label.clone(), 0, if r.network { icon::NETWORK } else { icon::DRIVE }) }
        for s in &self.servers { self.add(&mut rows, s.clone(), s.to_string_lossy().into_owned(), 0, icon::NETWORK) }
        self.rows = rows;
    }
    /// Visited shares of this server that are missing from its own list.
    fn unlisted<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a PathBuf> {
        let listed = self.nodes.get(path).and_then(|n| n.kids.as_ref()).and_then(|k| k.as_ref().ok()).map_or(&[][..], |k| k);
        let host = server(path).then(|| format!(r"{}\", path.to_string_lossy().to_lowercase()));
        self.shares.iter().filter(move |s| host.as_ref().is_some_and(|h| s.to_string_lossy().to_lowercase().starts_with(h)) && !listed.iter().any(|f| same(&f.path, s)))
    }
    fn add(&self, rows: &mut Vec<Row>, path: PathBuf, name: String, depth: usize, icon: char) {
        let node = self.nodes.get(&path);
        let open = node.is_some_and(|n| n.open);
        let at = path.clone();
        rows.push(Row { path, name, depth, icon, dim: false });
        if !open { return }
        let note = |t: &str| Row { path: PathBuf::new(), name: t.into(), depth: depth + 1, icon: ' ', dim: true };
        match node.and_then(|n| n.kids.as_ref()) {
            None => rows.push(note("Loading\u{2026}")),
            Some(Err(_)) if self.unlisted(&at).next().is_some() => {}
            Some(Err(e)) => rows.push(note(e.split(" (os error").next().unwrap_or(e))),
            Some(Ok(k)) => for f in k.iter().filter(|f| self.hidden || !f.hidden || self.selected.starts_with(&f.path)) { self.add(rows, f.path.clone(), f.name.to_string_lossy().into_owned(), depth + 1, icon::FOLDER) },
        }
        for s in self.unlisted(&at).cloned().collect::<Vec<_>>() { let name = s.to_string_lossy().rsplit('\\').next().unwrap_or_default().to_string(); self.add(rows, s, name, depth + 1, icon::FOLDER) }
    }

    fn toggle(&mut self, sh: &Shared, path: &Path, open: bool) {
        let n = self.nodes.entry(path.into()).or_default();
        n.open = open;
        self.dirty = true;
        if open { self.load(sh, path) }
    }

    /// Up, down, left and right while the tree has focus.
    pub fn key(&mut self, sh: &Shared, dx: i32, dy: i32) -> Option<PathBuf> {
        if self.dirty { self.rebuild() }
        let at = self.rows.iter().position(|r| !r.dim && same(&r.path, &self.selected))?;
        let path = self.rows[at].path.clone();
        let open = self.nodes.get(&path).is_some_and(|n| n.open);
        if dx > 0 && !open { self.toggle(sh, &path, true); return None }
        if dx < 0 && open { self.toggle(sh, &path, false); return None }
        if dx < 0 { return self.rows[..at].iter().rev().find(|r| r.depth < self.rows[at].depth).map(|r| r.path.clone()) }
        let step = if dx > 0 { 1 } else { dy };
        let mut i = at as i32 + step;
        while let Some(r) = usize::try_from(i).ok().and_then(|i| self.rows.get(i)) { if !r.dim { return Some(r.path.clone()) } i += step.signum() }
        None
    }

    pub fn ui(&mut self, ui: &mut Ui, sh: &Shared, focused: bool) -> Vec<TreeAct> {
        let mut acts = Vec::new();
        if self.dirty { self.rebuild() }
        let rect = ui.available_rect_before_wrap();
        let resp = ui.interact(rect, ui.scope_id().with("tree"), Sense::click());
        let height = self.rows.len() as f64 * ROW as f64 + 8.0;
        if std::mem::take(&mut self.show_selected) && let Some(i) = self.rows.iter().position(|r| !r.dim && same(&r.path, &self.selected)) {
            self.scroll.reveal(i as f64 * ROW as f64, ROW as f64 * 2.0, rect.height() as f64);
            let start = self.rows[i].depth as f32 * STEP;
            self.left = self.left.max(start + 60.0 + (self.rows[i].name.chars().count() as f32 * 7.5).clamp(130.0, 200.0) - rect.width()).min(start - STEP).max(0.0);
        }
        let view = self.scroll.show(ui, rect, height, false);
        let p = ui.painter_at(view);
        let v = ui.visuals().clone();
        let first = (self.scroll.pos / ROW as f64) as usize;
        // Shift with the wheel, or a sideways wheel.
        if ui.rect_contains_pointer(rect) { self.left -= ui.input(|i| i.smooth_scroll_delta.x) }
        let deepest = self.rows[first.min(self.rows.len())..].iter().take((view.height() / ROW) as usize + 1).map(|r| r.depth).max().unwrap_or(0);
        self.left = self.left.clamp(0.0, deepest as f32 * STEP);
        let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| view.contains(*p) && resp.hovered());
        let mut hit = None;
        for i in first..self.rows.len() {
            let y = view.top() + 4.0 + (i as f64 * ROW as f64 - self.scroll.pos) as f32;
            if y > view.bottom() { break }
            let r = Rect::from_min_size(pos2(view.left(), y), vec2(view.width(), ROW));
            let row = &self.rows[i];
            let selected = !row.dim && same(&row.path, &self.selected);
            if pointer.is_some_and(|p| r.contains(p)) { hit = Some(i) }
            if selected { p.rect_filled(r.shrink2(vec2(4.0, 0.0)), 4.0, if focused { v.selection.bg_fill } else { v.widgets.active.weak_bg_fill }); }
            else if hit == Some(i) && !row.dim { p.rect_filled(r.shrink2(vec2(4.0, 0.0)), 4.0, v.widgets.hovered.weak_bg_fill); }
            let x = view.left() + 10.0 + row.depth as f32 * STEP - self.left;
            let color = if row.dim { v.weak_text_color() } else if selected && focused { v.strong_text_color() } else { v.text_color() };
            if !row.dim {
                crate::drive::mark(&format!("tree:{}", row.name), r);
                let n = self.nodes.get(&row.path);
                if !matches!(n.and_then(|n| n.kids.as_ref()), Some(Ok(k)) if k.is_empty() && self.unlisted(&row.path).next().is_none()) { theme::glyph(&p, pos2(x + 4.0, r.center().y), if n.is_some_and(|n| n.open) { icon::DOWN } else { icon::RIGHT }, 9.0, v.weak_text_color()) }
                theme::glyph(&p, pos2(x + 20.0, r.center().y), row.icon, 14.0, if row.icon == icon::FOLDER { theme::FOLDER } else { v.weak_text_color() });
            }
            let text = egui::text::LayoutJob { wrap: egui::text::TextWrapping::truncate_at_width((view.right() - x - 36.0).max(20.0)), ..egui::text::LayoutJob::simple_singleline(row.name.clone(), FontId::proportional(13.0), color) };
            let g = p.layout_job(text);
            p.galley(pos2(x + 32.0, r.center().y - g.size().y / 2.0), g, color);
        }
        let row = hit.map(|i| (self.rows[i].path.clone(), self.rows[i].dim, self.rows[i].depth, i));
        if let Some((path, false, depth, _)) = &row {
            let open = self.nodes.get(path).is_some_and(|n| n.open);
            if resp.double_clicked() { self.toggle(sh, path, !open) }
            else if resp.clicked() {
                if pointer.is_some_and(|p| p.x < view.left() + 22.0 + *depth as f32 * STEP - self.left) { self.toggle(sh, path, !open) }
                else if server(path) { self.toggle(sh, path, true) } else { self.selected = path.clone(); acts.push(TreeAct::Open(path.clone(), false)) }
            }
        }
        // The menu stays with the row that was clicked, also when the pointer moves on.
        let id = ui.scope_id().with("tree-menu");
        if resp.secondary_clicked() { ui.data_mut(|d| d.insert_temp(id, row.filter(|r| !r.1).map(|r| r.0))); }
        if let Some(path) = ui.data(|d| d.get_temp::<Option<PathBuf>>(id)).flatten() {
            resp.context_menu(|ui| {
                if ui.button("Open").clicked() { acts.push(TreeAct::Open(path.clone(), false)) }
                if ui.button("Show files in subfolders").clicked() { acts.push(TreeAct::Open(path.clone(), true)) }
                ui.separator();
                if ui.button("Show in Explorer").clicked() { acts.push(TreeAct::Reveal(path.clone())) }
                if ui.button("Copy path").clicked() { acts.push(TreeAct::CopyPath(path.clone())) }
            });
        }
        acts
    }
}
