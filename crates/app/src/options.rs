//! The settings window.
use crate::{commands::{Command, combo_text, nice}, pane::sort_name, win};
use crossbeam_channel::{Receiver, bounded};
use eframe::egui::{self, Event, Ui};
use std::path::PathBuf;
use storage::*;

pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "apng", "gif", "webp", "bmp", "tif", "tiff", "ico", "avif", "heic", "heif", "jxl", "psd", "tga", "svg", "cr2", "cr3", "nef", "arw", "dng", "orf", "raf", "rw2", "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "mpg", "mpeg", "ts", "m2ts"];

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab { #[default] General, Viewer, Files, Keys, Programs, About }
#[derive(Default)]
pub struct Window { tab: Tab, learning: Option<Command>, registered: Option<bool>, program: Option<Receiver<Option<PathBuf>>>, note: String }

impl Window {
    /// Returns false when the window should close.
    pub fn ui(&mut self, ctx: &egui::Context, s: &mut Settings, temp: u64) -> bool {
        let mut open = true;
        egui::Window::new("Settings").open(&mut open).collapsible(false).resizable(false).default_size([600.0, 440.0]).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.horizontal(|ui| for (t, n) in [(Tab::General, "General"), (Tab::Viewer, "Viewer"), (Tab::Files, "Files"), (Tab::Keys, "Shortcuts"), (Tab::Programs, "Windows"), (Tab::About, "About")] {
                let r = ui.selectable_label(self.tab == t, n);
                crate::drive::mark(&format!("tab:{n}"), r.rect);
                if r.clicked() { self.tab = t; self.learning = None }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink(false).max_height(360.0).show(ui, |ui| match self.tab {
                Tab::General => general(ui, s, temp),
                Tab::Viewer => viewer(ui, s),
                Tab::Files => files_tab(ui, s),
                Tab::Keys => self.keys(ui, s),
                Tab::Programs => self.windows(ui, s),
                Tab::About => about(ui),
            });
        });
        open
    }

    fn keys(&mut self, ui: &mut Ui, s: &mut Settings) {
        ui.weak("Click a shortcut, then press the new keys. Esc cancels.");
        if let Some(c) = self.learning {
            let got = ui.input(|i| i.events.iter().find_map(|e| match e {
                Event::Key { key, pressed: true, modifiers, .. } => Some((*modifiers, key.name().to_string())),
                Event::Copy => Some((egui::Modifiers { ctrl: true, ..i.modifiers }, "C".into())),
                Event::Cut => Some((egui::Modifiers { ctrl: true, ..i.modifiers }, "X".into())),
                Event::Paste(_) => Some((egui::Modifiers { ctrl: true, ..i.modifiers }, "V".into())),
                Event::Text(t) if t == "*" => Some((egui::Modifiers::NONE, "*".into())),
                _ => None,
            }));
            if let Some((m, k)) = got.filter(|(_, k)| !["ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight"].contains(&k.as_str())) {
                self.learning = None;
                if k != "Escape" {
                    let combo = combo_text(m, &k);
                    // A key can only do one thing, so it is taken away from its old command.
                    for o in Command::ALL { let mut keys = current(s, *o); if keys.contains(&combo) { keys.retain(|k| *k != combo); s.shortcuts.insert(o.id().into(), keys); } }
                    s.shortcuts.insert(c.id().into(), vec![combo]);
                }
            }
        }
        egui::Grid::new("keys").num_columns(3).striped(true).show(ui, |ui| for c in Command::ALL {
            ui.label(c.text());
            let keys = current(s, *c);
            let t = if self.learning == Some(*c) { "Press keys\u{2026}".to_string() } else if keys.is_empty() { "None".into() } else { keys.iter().map(|k| nice(k)).collect::<Vec<_>>().join(", ") };
            if ui.button(t).clicked() { self.learning = Some(*c) }
            if s.shortcuts.contains_key(c.id()) && ui.small_button("Reset").clicked() { s.shortcuts.remove(c.id()); }
            ui.end_row();
        });
    }
    pub fn learning(&self) -> bool { self.learning.is_some() }

    fn windows(&mut self, ui: &mut Ui, s: &mut Settings) {
        ui.strong("File types");
        ui.label("Adds Viewper Duper to Windows' \u{201C}Open with\u{201D} list. You choose the default program yourself in Windows Settings.");
        let on = *self.registered.get_or_insert_with(associations::registered);
        ui.horizontal(|ui| {
            let r = ui.button(if on { "Remove from Windows" } else { "Add to Windows" });
            crate::drive::mark("btn:Add to Windows", r.rect);
            if r.clicked() {
                let r = if on { associations::unregister(EXTENSIONS) } else { std::env::current_exe().and_then(|e| associations::register(&e, EXTENSIONS)) };
                self.note = r.err().map(|e| e.to_string()).unwrap_or_default();
                self.registered = None;
            }
            if on {
                let r = ui.button("Choose defaults\u{2026}");
                crate::drive::mark("btn:Choose defaults", r.rect);
                if r.clicked() { win::open_default_apps() }
            }
        });
        if !self.note.is_empty() { ui.colored_label(egui::Color32::LIGHT_RED, &self.note); }
        ui.add_space(12.0);
        ui.strong("Other programs");
        ui.label("These appear under \u{201C}Open with\u{201D} in the menus.");
        let mut gone = None;
        for (i, p) in s.programs.iter_mut().enumerate() { ui.horizontal(|ui| { ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(160.0)); ui.weak(p.exe.display().to_string()); if ui.small_button("Remove").clicked() { gone = Some(i) } }); }
        if let Some(i) = gone { s.programs.remove(i); }
        let r = ui.add_enabled(self.program.is_none(), egui::Button::new("Add a program\u{2026}"));
        crate::drive::mark("btn:Add a program", r.rect);
        if r.clicked() {
            let (tx, rx) = bounded(1);
            let ctx = ui.ctx().clone();
            win::pick_program(move |p| { let _ = tx.send(p); ctx.request_repaint(); });
            self.program = Some(rx);
        }
        if let Some(r) = self.program.as_ref().and_then(|r| r.try_recv().ok()) {
            self.program = None;
            if let Some(exe) = r { s.programs.push(Program { name: exe.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), exe }) }
        }
    }
}
fn current(s: &Settings, c: Command) -> Vec<String> { s.shortcuts.get(c.id()).cloned().unwrap_or_else(|| c.default_keys().iter().map(|k| k.to_string()).collect()) }

fn choose<T: PartialEq + Copy>(ui: &mut Ui, title: &str, v: &mut T, all: &[(T, &str)]) { ui.horizontal(|ui| { ui.label(title); for (x, n) in all { ui.radio_value(v, *x, *n); } }); }

fn general(ui: &mut Ui, s: &mut Settings, temp: u64) {
    choose(ui, "Colours", &mut s.theme, &[(Theme::Dark, "Dark"), (Theme::Light, "Light"), (Theme::System, "Same as Windows")]);
    ui.separator();
    ui.strong("Temporary files");
    ui.label(format!("Thumbnails are kept in your temp folder and now use {}. File names are stored only as hashes, but the thumbnails themselves still show what was viewed.", win::bytes(temp)));
    choose(ui, "When the program closes", &mut s.on_exit, &[(OnExit::Ask, "Ask"), (OnExit::Clear, "Always clear"), (OnExit::Keep, "Always keep")]);
    ui.horizontal(|ui| { ui.label("Largest size"); ui.add(egui::DragValue::new(&mut s.cache_limit_mb).range(100..=50_000).speed(20).suffix(" MB")); ui.weak("after the next start"); });
    ui.separator();
    ui.strong("Slideshow");
    ui.horizontal(|ui| { ui.label("Show each picture for"); ui.add(egui::DragValue::new(&mut s.slideshow.seconds).range(0.5..=600.0).speed(0.1).suffix(" s")); });
    ui.checkbox(&mut s.slideshow.repeat, "Start again at the end");
    ui.checkbox(&mut s.slideshow.shuffle, "Random order");
    ui.checkbox(&mut s.slideshow.fullscreen, "Use the full screen");
    ui.checkbox(&mut s.slideshow.fade, "Fade between pictures");
}
fn viewer(ui: &mut Ui, s: &mut Settings) {
    choose(ui, "New pictures", &mut s.fit, &[(FitMode::Fit, "Fit"), (FitMode::Width, "Fit width"), (FitMode::Height, "Fit height"), (FitMode::Actual, "Actual size")]);
    ui.checkbox(&mut s.enlarge_small, "Enlarge small pictures to fit");
    ui.checkbox(&mut s.lock_zoom, "Keep zoom and position between files");
    choose(ui, "Mouse wheel", &mut s.wheel_zooms, &[(true, "Zooms"), (false, "Changes the file")]);
    ui.weak("Ctrl and the wheel does the other one.");
    ui.separator();
    ui.strong("Video");
    ui.checkbox(&mut s.muted, "Start without sound");
    ui.checkbox(&mut s.loop_video, "Repeat");
}
fn files_tab(ui: &mut Ui, s: &mut Settings) {
    ui.checkbox(&mut s.show_all_files, "Show files that cannot be viewed");
    ui.checkbox(&mut s.show_hidden_folders, "Show hidden folders");
    ui.separator();
    ui.strong("Large folders");
    ui.label("Up to these numbers, thumbnails for the whole folder are made in the background. Above them, only the ones you scroll to are made.");
    ui.horizontal(|ui| { ui.label("On this PC"); ui.add(egui::DragValue::new(&mut s.auto_thumbs_local).range(0..=1_000_000).speed(50)); ui.label("On the network"); ui.add(egui::DragValue::new(&mut s.auto_thumbs_network).range(0..=1_000_000).speed(10)); });
    ui.separator();
    ui.strong("Columns in the details view");
    for c in [SortBy::Modified, SortBy::Taken, SortBy::Size, SortBy::Type, SortBy::Dimensions] {
        let mut on = s.columns.contains(&c);
        if ui.checkbox(&mut on, sort_name(c)).changed() { if on { s.columns.push(c); s.columns.sort() } else { s.columns.retain(|x| *x != c) } }
    }
}
fn about(ui: &mut Ui) {
    ui.heading("Viewper Duper");
    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
    ui.label("A viewer for pictures, animations and video. It never changes your files, never uses the internet, and keeps no history.");
    ui.add_space(8.0);
    ui.label("Copyright 2026 Infinidim Enterprises LLC. Free software under the GNU General Public License, version 3 or later. You may share and change it under its terms. It comes without any warranty.");
    ui.add_space(8.0);
    ui.label("Uses FFmpeg and libheif under the LGPL, and other open source libraries. Their licences are in the program's folder.");
}
