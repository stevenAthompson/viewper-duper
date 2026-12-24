//! Colours, fonts and symbols.
use eframe::egui::{self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2, Visuals};
use std::{path::Path, sync::Arc};

/// Symbols from the icon font that comes with Windows.
pub mod icon {
    pub const PLAY: char = '\u{E768}'; pub const PAUSE: char = '\u{E769}'; pub const PREVIOUS: char = '\u{E892}'; pub const NEXT: char = '\u{E893}';
    pub const VOLUME: char = '\u{E767}'; pub const MUTE: char = '\u{E74F}'; pub const REPEAT: char = '\u{E8EE}';
    pub const SUBTITLES: char = '\u{E7F0}'; pub const AUDIO: char = '\u{E8D6}'; pub const FOLDER: char = '\u{E8B7}'; pub const DRIVE: char = '\u{EDA2}'; pub const NETWORK: char = '\u{E8CE}';
    pub const SETTINGS: char = '\u{E713}'; pub const BACK: char = '\u{E72B}'; pub const FORWARD: char = '\u{E72A}'; pub const UP: char = '\u{E74A}'; pub const REFRESH: char = '\u{E72C}';
    pub const GRID: char = '\u{E8A9}'; pub const STRIP: char = '\u{E8B2}'; pub const LIST: char = '\u{E8FD}'; pub const INFO: char = '\u{E946}'; pub const FULL: char = '\u{E740}';
    pub const RIGHT: char = '\u{E76C}'; pub const LEFT: char = '\u{E76B}'; pub const DOWN: char = '\u{E70D}'; pub const CLOUD: char = '\u{E753}'; pub const ERROR: char = '\u{E783}';
    pub const PHOTO: char = '\u{EB9F}'; pub const VIDEO: char = '\u{E714}'; pub const FILE: char = '\u{E7C3}'; pub const SLIDES: char = '\u{E786}';
    pub const SORT: char = '\u{E8CB}';
}
pub const FOLDER: Color32 = Color32::from_rgb(222, 176, 88);
pub const ACCENT: Color32 = Color32::from_rgb(74, 144, 226);

fn icons() -> FontFamily { FontFamily::Name("icons".into()) }

pub fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let mut load = |name: &str, file: &str| {
        let dir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
        files::read_all(&Path::new(&dir).join("Fonts").join(file), 64 << 20).ok().map(|d| { f.font_data.insert(name.into(), Arc::new(FontData::from_owned(d))); name.to_string() })
    };
    let ui = load("ui", "segoeui.ttf");
    let sym = load("symbols", "SegoeIcons.ttf").or_else(|| load("symbols", "segmdl2.ttf"));
    let rest = f.families[&FontFamily::Proportional].clone();
    f.families.insert(icons(), sym.into_iter().chain(rest).collect());
    if let Some(n) = ui { f.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, n) }
    f
}

pub fn apply(ctx: &egui::Context) {
    for (theme, dark) in [(egui::Theme::Dark, true), (egui::Theme::Light, false)] {
        let g = |d: u8, l: u8| Color32::from_gray(if dark { d } else { l });
        ctx.style_mut_of(theme, |s| {
            let mut v = if dark { Visuals::dark() } else { Visuals::light() };
            v.panel_fill = g(32, 246);
            v.window_fill = g(40, 252);
            v.extreme_bg_color = g(22, 255);
            v.faint_bg_color = g(37, 240);
            v.override_text_color = None;
            v.selection.bg_fill = if dark { Color32::from_rgb(38, 79, 128) } else { Color32::from_rgb(178, 212, 250) };
            v.selection.stroke = Stroke::new(1.0, if dark { Color32::WHITE } else { Color32::BLACK });
            v.hyperlink_color = ACCENT;
            let radius = CornerRadius::same(4);
            for (w, fill, line, text) in [(&mut v.widgets.noninteractive, g(32, 246), g(52, 218), g(205, 40)), (&mut v.widgets.inactive, g(50, 230), g(60, 205), g(215, 40)), (&mut v.widgets.hovered, g(62, 220), g(84, 180), g(240, 10)), (&mut v.widgets.active, g(76, 208), g(100, 160), g(255, 0)), (&mut v.widgets.open, g(56, 224), g(70, 195), g(225, 20))] {
                w.bg_fill = fill; w.weak_bg_fill = fill; w.bg_stroke = Stroke::new(1.0, line); w.fg_stroke = Stroke::new(1.0, text); w.corner_radius = radius; w.expansion = 0.0;
            }
            v.widgets.inactive.bg_fill = g(84, 180);
            s.visuals = v;
            s.spacing.item_spacing = Vec2::new(6.0, 5.0);
            s.spacing.button_padding = Vec2::new(8.0, 3.0);
            s.spacing.interact_size.y = 24.0;
            for (k, f) in s.text_styles.iter_mut() { f.size = match k { egui::TextStyle::Heading => 17.0, egui::TextStyle::Small => 11.0, _ => 13.0 } }
        });
    }
}

/// Background behind pictures. Neutral, so it does not change how colours look.
pub fn canvas(v: &Visuals) -> Color32 { if v.dark_mode { Color32::from_gray(20) } else { Color32::from_gray(228) } }

pub fn glyph(p: &Painter, at: Pos2, c: char, size: f32, color: Color32) { p.text(at, Align2::CENTER_CENTER, c, FontId::new(size, icons()), color); }

/// A flat button with one symbol.
pub fn button(ui: &mut Ui, c: char, hint: &str, on: bool, enabled: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(28.0), if enabled { Sense::click() } else { Sense::hover() });
    let r = r.on_hover_text(hint);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, hint));
    crate::drive::mark(&format!("btn:{hint}"), rect);
    paint(ui, rect, &r, c, on, enabled);
    r
}
fn paint(ui: &Ui, rect: Rect, r: &Response, c: char, on: bool, enabled: bool) {
    let v = ui.visuals();
    if enabled && (r.hovered() || r.has_focus()) { ui.painter().rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill) ; }
    glyph(ui.painter(), rect.center(), c, 15.0, if !enabled { v.weak_text_color().gamma_multiply(0.4) } else if on { ACCENT } else { v.text_color() });
}

/// A progress bar with a knob at `part` of its length.
pub fn progress(p: &egui::Painter, line: egui::Rect, part: f32, big: bool) {
    let (y, thick, x) = (line.center().y, if big { 6.0 } else { 4.0 }, line.left() + line.width() * part.clamp(0.0, 1.0));
    p.line_segment([egui::pos2(line.left(), y), egui::pos2(line.right(), y)], egui::Stroke::new(thick, egui::Color32::from_white_alpha(70)));
    p.line_segment([egui::pos2(line.left(), y), egui::pos2(x, y)], egui::Stroke::new(thick, ACCENT));
    p.circle_filled(egui::pos2(x, y), thick + 1.0, egui::Color32::WHITE);
}
