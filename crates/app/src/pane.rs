//! The files pane: thumbnails, filmstrip and details. Only visible files are drawn, however many there are.
use crate::{scroll::Scroll, shared::*, theme::{self, ACCENT, icon}, thumbs::{Thumb, Thumbs, What}, win};
use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use files::Kind;
use std::{path::PathBuf, sync::Arc};
use storage::{FilesView, Settings, SortBy};

#[derive(Default)]
pub struct Pane { pub scroll: Scroll, columns: usize, rows: usize, step: f64, page: f64, first: f64, sent: Vec<u64>, shown: Option<usize>, pub width: f32 }

pub enum PaneAct { Focus, Select(usize), Mark(usize), Resize(f32), Open(usize), CopyPath(usize), Explorer(usize), OpenWith(usize, PathBuf), Sort(SortBy) }

const LINE: f32 = 24.0;
const LABEL: f32 = 20.0;

pub fn sort_name(s: SortBy) -> &'static str { match s { SortBy::Name => "Name", SortBy::Modified => "Date modified", SortBy::Taken => "Date taken", SortBy::Size => "Size", SortBy::Type => "Type", SortBy::Dimensions => "Dimensions" } }
fn width(s: SortBy) -> f32 { match s { SortBy::Name => 0.0, SortBy::Modified | SortBy::Taken => 130.0, SortBy::Size => 80.0, SortBy::Type => 60.0, SortBy::Dimensions => 100.0 } }

impl Pane {
    /// How far up, down and a page go. In the filmstrip and details these are single files.
    pub fn row(&self) -> usize { self.columns.max(1) }
    pub fn page(&self) -> usize { (self.rows.max(1)) * self.columns.max(1) }
    pub fn reveal(&mut self, i: usize) {
        if self.step <= 0.0 { self.shown = Some(i); return }
        self.scroll.reveal((i / self.columns.max(1)) as f64 * self.step + self.first, self.step, self.page)
    }

    pub fn ui(&mut self, ui: &mut Ui, sh: &Arc<Shared>, list: &Items, index: Option<usize>, marked: &[Arc<Item>], thumbs: &mut Thumbs, s: &Settings, focused: bool) -> Vec<PaneAct> {
        let mut acts = Vec::new();
        let mut rect = ui.available_rect_before_wrap();
        self.width = rect.width();
        crate::drive::mark("files", rect);
        let resp = ui.interact(rect, ui.scope_id().with("files"), Sense::click());
        if resp.clicked() || resp.secondary_clicked() { acts.push(PaneAct::Focus) }
        if s.view == FilesView::Details { rect = self.header(ui, rect, s, &mut acts) }
        let grow = ui.input(|i| i.zoom_delta());
        if grow != 1.0 && ui.rect_contains_pointer(rect) && s.view == FilesView::Thumbnails { acts.push(PaneAct::Resize(grow)) }
        let ppp = ui.ctx().pixels_per_point();
        let strip = s.view == FilesView::Filmstrip;
        let size = if strip { (rect.height() - LABEL - 24.0).clamp(48.0, 320.0) } else { s.thumb_size };
        let cell = if s.view == FilesView::Details { vec2(rect.width(), LINE) } else { vec2(size + 12.0, size + LABEL + 10.0) };
        let fit = ((rect.width() - 18.0) / cell.x) as usize;
        self.columns = if s.view == FilesView::Thumbnails { fit.max(1) } else { 1 };
        // Spread the spare room between the columns.
        let wide = if s.view == FilesView::Thumbnails { (rect.width() - 14.0) / self.columns as f32 } else { cell.x };
        self.step = if strip { cell.x } else { cell.y } as f64;
        self.first = 4.0;
        self.page = if strip { rect.width() } else { rect.height() } as f64 - 8.0;
        self.rows = (self.page / self.step) as usize;
        let lines = list.len().div_ceil(self.columns);
        if let Some(i) = self.shown.take() { self.reveal(i) }
        let view = self.scroll.show(ui, rect, lines as f64 * self.step + 8.0, strip);
        let p = ui.painter_at(view);
        let v = ui.visuals().clone();
        let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| view.contains(*p) && resp.hovered());
        let begin = (self.scroll.pos / self.step) as usize * self.columns;
        let (mut hit, mut end) = (None, begin);
        let mut wanted: Vec<(Arc<Item>, What)> = Vec::new();
        let details = s.view == FilesView::Details;
        let need = details && s.columns.iter().any(|c| matches!(c, SortBy::Taken | SortBy::Dimensions));
        for i in begin..list.len() {
            let at = (4.0 + (i / self.columns) as f64 * self.step - self.scroll.pos) as f32;
            if at > if strip { view.width() } else { view.height() } { break }
            end = i + 1;
            let r = if strip { Rect::from_min_size(view.min + vec2(at, 4.0), cell) } else { Rect::from_min_size(view.min + vec2((i % self.columns) as f32 * wide + if details { 0.0 } else { 2.0 }, at), vec2(wide, cell.y)) };
            let item = &list[i];
            crate::drive::mark(&format!("file:{i}"), r.intersect(view));
            if pointer.is_some_and(|p| r.contains(p)) { hit = Some(i) }
            let (chosen, mark) = (index == Some(i), marked.iter().any(|m| m.id == item.id));
            let back = r.shrink2(vec2(if details { 4.0 } else { 2.0 }, if details { 0.0 } else { 2.0 }));
            if chosen { p.rect_filled(back, 4.0, if focused { v.selection.bg_fill } else { v.widgets.active.weak_bg_fill }); } else if hit == Some(i) { p.rect_filled(back, 4.0, v.widgets.hovered.weak_bg_fill); }
            if mark { p.rect_stroke(back, 4.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside); }
            if details { self.line(&p, r, item, s, &v, chosen); if need && item.taken.get().is_none() { wanted.push((item.clone(), What::Details)) } continue }
            let square = Rect::from_center_size(pos2(r.center().x, r.top() + 4.0 + size / 2.0), Vec2::splat(size));
            match thumbs.get(item.id) {
                Some(Thumb::Ready(d)) => {
                    // Small pictures are not enlarged past their own size.
                    let k = (size / d.size().max_elem()).min(if d.size().max_elem() < 300.0 { 1.0 } else { f32::MAX });
                    let b = Rect::from_center_size(square.center(), d.size() * k);
                    Thumbs::draw(d, sh, &p, Rect::from_min_size(pos2((b.left() * ppp).round() / ppp, (b.top() * ppp).round() / ppp), b.size()), Color32::WHITE);
                }
                Some(Thumb::Failed(_)) => theme::glyph(&p, square.center(), if item.online_only { icon::CLOUD } else { icon::ERROR }, size * 0.25, v.weak_text_color()),
                None => {
                    if item.kind != Kind::Other { wanted.push((item.clone(), What::Thumb)) }
                    theme::glyph(&p, square.center(), kind_icon(item), size * 0.22, v.weak_text_color().gamma_multiply(0.45));
                }
            }
            if item.kind == Kind::Video { let c = square.left_bottom() + vec2(14.0, -14.0); p.circle_filled(c, 10.0, Color32::from_black_alpha(170)); theme::glyph(&p, c, icon::PLAY, 9.0, Color32::WHITE) }
            if item.online_only { theme::glyph(&p, square.right_top() + vec2(-12.0, 12.0), icon::CLOUD, 14.0, ACCENT) }
            let text = egui::text::LayoutJob { wrap: egui::text::TextWrapping::truncate_at_width(r.width() - 10.0), ..egui::text::LayoutJob::simple_singleline(item.label().into_owned(), FontId::proportional(12.0), v.text_color()) };
            let g = p.layout_job(text);
            p.galley(pos2(r.center().x - g.size().x / 2.0, square.bottom() + 3.0), g, v.text_color());
        }
        // One screen ahead, then one screen back.
        if !details {
            let n = end - begin;
            for i in (end..(end + n).min(list.len())).chain(begin.saturating_sub(n)..begin) { if !thumbs.known(list[i].id) && list[i].kind != Kind::Other { wanted.push((list[i].clone(), What::Thumb)) } }
        }
        let ids: Vec<u64> = wanted.iter().map(|w| w.0.id).collect();
        if ids != self.sent && let Some(i) = list.first() { sh.source(&i.dir).thumbs.want(wanted); self.sent = ids }

        if let Some(i) = hit {
            let ctrl = ui.input(|i| i.modifiers.ctrl);
            if resp.double_clicked() && !ctrl { acts.push(PaneAct::Open(i)) } else if resp.clicked() { acts.push(if ctrl { PaneAct::Mark(i) } else { PaneAct::Select(i) }) } else if resp.secondary_clicked() { acts.push(PaneAct::Select(i)) }
        }
        let id = ui.scope_id().with("file-menu");
        if resp.secondary_clicked() { ui.data_mut(|d| d.insert_temp(id, hit)); }
        if let Some(i) = ui.data(|d| d.get_temp::<Option<usize>>(id)).flatten().filter(|i| *i < list.len()) {
            resp.context_menu(|ui| {
                if ui.button("View").clicked() { acts.push(PaneAct::Open(i)) }
                if ui.button("Mark for comparing").clicked() { acts.push(PaneAct::Mark(i)) }
                ui.separator();
                if ui.button("Copy file path").clicked() { acts.push(PaneAct::CopyPath(i)) }
                if ui.button("Show in Explorer").clicked() { acts.push(PaneAct::Explorer(i)) }
                if !s.programs.is_empty() { ui.menu_button("Open with", |ui| for p in &s.programs { if ui.button(&p.name).clicked() { acts.push(PaneAct::OpenWith(i, p.exe.clone())) } }); }
            });
        }
        if let Some(Thumb::Failed(e)) = hit.and_then(|i| thumbs.get(list[i].id)) { let e = e.clone(); resp.on_hover_text_at_pointer(e); }
        acts
    }

    fn header(&mut self, ui: &mut Ui, rect: Rect, s: &Settings, acts: &mut Vec<PaneAct>) -> Rect {
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), LINE));
        ui.painter().rect_filled(head, 0.0, ui.visuals().faint_bg_color);
        for (c, r) in columns(head, s) {
            let h = ui.interact(r, ui.scope_id().with(("column", c)), Sense::click());
            crate::drive::mark(&format!("column:{}", sort_name(c)), r);
            if h.hovered() { ui.painter().rect_filled(r, 0.0, ui.visuals().widgets.hovered.weak_bg_fill); }
            let arrow = if s.sort != c { "" } else if s.descending { "  \u{25BC}" } else { "  \u{25B2}" };
            ui.painter().text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, format!("{}{arrow}", sort_name(c)), FontId::proportional(12.0), ui.visuals().weak_text_color());
            if h.clicked() { acts.push(PaneAct::Sort(c)) }
        }
        Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max)
    }
    fn line(&self, p: &egui::Painter, r: Rect, item: &Item, s: &Settings, v: &egui::Visuals, chosen: bool) {
        for (c, b) in columns(r, s) {
            let (mut x, color) = (b.left() + 8.0, if c == SortBy::Name { if chosen { v.strong_text_color() } else { v.text_color() } } else { v.weak_text_color() });
            let t = match c {
                SortBy::Name => { theme::glyph(p, pos2(x + 8.0, r.center().y), if item.online_only { icon::CLOUD } else { kind_icon(item) }, 13.0, v.weak_text_color()); x += 24.0; item.label().into_owned() }
                SortBy::Modified => win::date(item.modified),
                SortBy::Taken => item.taken.get().map_or("\u{2026}".into(), |t| t.as_deref().map(|t| t.chars().take(16).collect()).unwrap_or_default()),
                SortBy::Size => win::bytes(item.size),
                SortBy::Type => item.ext().to_uppercase(),
                SortBy::Dimensions => match item.dims.get() { None => "\u{2026}".into(), Some(None) => String::new(), Some(Some((w, h))) => format!("{w} \u{D7} {h}") },
            };
            p.with_clip_rect(b.intersect(p.clip_rect())).text(pos2(x, r.center().y), Align2::LEFT_CENTER, t, FontId::proportional(12.5), color);
        }
    }
}

/// The name takes the room the other columns leave.
fn columns(r: Rect, s: &Settings) -> Vec<(SortBy, Rect)> {
    let rest: f32 = s.columns.iter().map(|c| width(*c)).sum();
    let name = (r.width() - rest - 14.0).max(140.0);
    let mut x = r.left();
    s.columns.iter().map(|c| { let w = if *c == SortBy::Name { name } else { width(*c) }; let b = Rect::from_min_max(pos2(x, r.top()), pos2(x + w, r.bottom())); x += w; (*c, b) }).collect()
}
fn kind_icon(i: &Item) -> char { match i.kind { Kind::Video => icon::VIDEO, Kind::Other => icon::FILE, _ => icon::PHOTO } }
