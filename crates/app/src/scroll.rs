//! Scrolling for lists of any length. egui's own scroll area counts in `f32`, which gets jumpy with hundreds of thousands of files.
use eframe::egui::{Rect, Sense, Ui, pos2, vec2};

#[derive(Default, Clone, Copy)]
pub struct Scroll { pub pos: f64, grab: Option<f32> }
const BAR: f32 = 12.0;

impl Scroll {
    /// Handles the wheel and the bar, and returns the part of `rect` that is left for the content.
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, content: f64, sideways: bool) -> Rect {
        let (page, track) = if sideways { (rect.width() as f64, Rect::from_min_max(pos2(rect.left(), rect.bottom() - BAR), rect.max)) } else { (rect.height() as f64, Rect::from_min_max(pos2(rect.right() - BAR, rect.top()), rect.max)) };
        let most = (content - page).max(0.0);
        if ui.rect_contains_pointer(rect) && !ui.ctx().input(|i| i.modifiers.ctrl) {
            let d = ui.input(|i| i.smooth_scroll_delta);
            self.pos -= if sideways && d.x == 0.0 { d.y } else if sideways { d.x } else { d.y } as f64;
        }
        if most > 0.0 {
            let length = if sideways { track.width() } else { track.height() };
            let handle = ((page / content) as f32 * length).clamp(28.0, length);
            let room = (length - handle).max(1.0);
            let r = ui.interact(track, ui.scope_id().with(("bar", sideways)), Sense::click_and_drag());
            let start = (self.pos.clamp(0.0, most) / most) as f32 * room;
            if let Some(p) = r.interact_pointer_pos() && ui.input(|i| i.pointer.primary_down()) {
                let at = if sideways { p.x - track.left() } else { p.y - track.top() };
                // Grab the handle where it was hit. A click next to it jumps there.
                let grab = *self.grab.get_or_insert(if (start..start + handle).contains(&at) { at - start } else { handle / 2.0 });
                self.pos = ((at - grab) / room) as f64 * most;
            } else { self.grab = None }
            let start = (self.pos.clamp(0.0, most) / most) as f32 * room;
            let active = r.hovered() || self.grab.is_some();
            let (w, v) = (if active { 8.0 } else { 4.0 }, ui.visuals());
            let bar = if sideways { Rect::from_min_size(pos2(track.left() + start, track.center().y - w / 2.0), vec2(handle, w)) } else { Rect::from_min_size(pos2(track.center().x - w / 2.0, track.top() + start), vec2(w, handle)) };
            ui.painter().rect_filled(bar, w / 2.0, if active { v.widgets.active.bg_fill } else { v.widgets.inactive.bg_fill });
        }
        self.pos = self.pos.clamp(0.0, most);
        if most <= 0.0 { rect } else if sideways { Rect::from_min_max(rect.min, pos2(rect.right(), track.top())) } else { Rect::from_min_max(rect.min, pos2(track.left(), rect.bottom())) }
    }
    /// Moves as little as needed to bring something into view.
    pub fn reveal(&mut self, start: f64, size: f64, page: f64) {
        if start < self.pos { self.pos = start } else if start + size > self.pos + page { self.pos = start + size - page }
    }
}
