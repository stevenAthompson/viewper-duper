//! Lets a test script use the real app like a person would. Only in builds with the `drive` feature.
#[cfg(not(feature = "drive"))]
pub fn mark(_name: &str, _rect: eframe::egui::Rect) {}
#[cfg(feature = "drive")]
pub use on::*;

#[cfg(feature = "drive")]
mod on {
    use eframe::egui::{self, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, TouchPhase, pos2, vec2};
    use parking_lot::Mutex;
    use std::{collections::HashMap, sync::LazyLock, time::{Duration, Instant}};

    static MARKS: LazyLock<Mutex<HashMap<String, Rect>>> = LazyLock::new(Default::default);
    /// Remembers where something was drawn, so a script can click it by name.
    pub fn mark(name: &str, rect: Rect) { MARKS.lock().insert(name.into(), rect); }

    pub enum Ask { Size(f32, f32), Maximize, State, Shot(String), Quit }
    /// Reads commands from the file named by `VIEWPER_SCRIPT`, one per line.
    pub struct Driver { lines: Vec<String>, at: usize, wait: Option<Instant>, idle: Option<usize>, until: Option<(String, Instant)>, queue: Vec<Vec<Event>>, mods: Modifiers, pub frames: Vec<f32>, pub asks: Vec<Ask>, begun: Instant }

    impl Driver {
        pub fn new() -> Option<Self> {
            let text = String::from_utf8(files::read_all(std::path::Path::new(&std::env::var_os("VIEWPER_SCRIPT")?), 1 << 20).ok()?).ok()?;
            let lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(Into::into).collect();
            Some(Self { lines, at: 0, wait: None, until: None, queue: Vec::new(), mods: Modifiers::NONE, frames: Vec::new(), idle: None, asks: Vec::new(), begun: Instant::now() })
        }
        /// `is` answers whether a named condition holds, for example `loaded`.
        pub fn feed(&mut self, ctx: &egui::Context, raw: &mut RawInput, is: impl Fn(&str) -> bool) {
            // While idling, only the app itself may ask for frames.
            if self.idle.is_none() { ctx.request_repaint() }
            raw.focused = true;
            // The real mouse must not disturb the script.
            raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. } | Event::Key { .. } | Event::MouseWheel { .. } | Event::Text(_) | Event::MouseMoved(_) | Event::WindowFocused(_) | Event::ModifiersChanged(_)));
            if !self.queue.is_empty() { raw.events.push(Event::ModifiersChanged(self.mods)); raw.events.extend(self.queue.remove(0)); return }
            // Any input makes egui draw another frame.
            if self.idle.is_none() { raw.events.push(Event::ModifiersChanged(Modifiers::NONE)) }
            if self.wait.is_some_and(|t| Instant::now() < t) { return }
            self.wait = None;
            if let Some(n) = self.idle.take() { println!("IDLE {} frames", self.frames.len().saturating_sub(n + 1)); ctx.request_repaint(); }
            if let Some((what, limit)) = &self.until { if !is(what) { if Instant::now() < *limit { return } println!("TIMEOUT waiting for {what}") } self.until = None }
            let Some(line) = self.lines.get(self.at).cloned() else { return };
            self.at += 1;
            let w: Vec<&str> = line.split_whitespace().collect();
            let rest = line.split_once(' ').map_or("", |r| r.1).trim();
            let point = |s: &str| -> Option<Pos2> { if let Some((x, y)) = s.split_once(',') && let (Ok(x), Ok(y)) = (x.parse(), y.parse()) { return Some(pos2(x, y)) } let r = MARKS.lock().get(s).copied(); if r.is_none() { println!("NO SUCH PLACE {s}") } r.map(|r| r.center()) };
            let button = |p: Pos2, b, m| vec![vec![Event::PointerMoved(p)], vec![Event::PointerButton { pos: p, button: b, pressed: true, modifiers: m }], vec![Event::PointerButton { pos: p, button: b, pressed: false, modifiers: m }]];
            match w[0] {
                "wait" => self.wait = Some(Instant::now() + Duration::from_millis(w[1].parse().unwrap())),
                "idle" => {
                    let t = Duration::from_millis(w[1].parse().unwrap());
                    (self.wait, self.idle) = (Some(Instant::now() + t), Some(self.frames.len()));
                    let ctx = ctx.clone();
                    std::thread::spawn(move || { std::thread::sleep(t + Duration::from_millis(5)); ctx.request_repaint() });
                }
                "until" => self.until = Some((w[1].into(), Instant::now() + Duration::from_millis(w.get(2).map_or(10_000, |t| t.parse().unwrap())))),
                "key" => for _ in 0..w.get(2).map_or(1, |n| n.parse().unwrap()) {
                    let mut m = Modifiers::NONE;
                    let mut parts: Vec<&str> = w[1].split('+').collect();
                    let k = parts.pop().unwrap();
                    for p in parts { match p { "Ctrl" => { m.ctrl = true; m.command = true } "Shift" => m.shift = true, _ => m.alt = true } }
                    self.mods = m;
                    if k == "*" { self.queue.push(vec![Event::Text("*".into())]); continue }
                    if m.ctrl && k == "C" { self.queue.push(vec![Event::Copy]); continue }
                    let Some(key) = Key::from_name(k) else { println!("NO SUCH KEY {k}"); return };
                    let e = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m };
                    self.queue.push(vec![e(true), e(false)]);
                },
                "type" => self.queue.push(vec![Event::Text(rest.into())]),
                "click" | "dclick" | "rclick" | "cclick" => if let Some(p) = point(rest) {
                    let m = if w[0] == "cclick" { Modifiers { ctrl: true, command: true, ..Modifiers::NONE } } else { Modifiers::NONE };
                    self.mods = m;
                    for _ in 0..if w[0] == "dclick" { 2 } else { 1 } { self.queue.extend(button(p, if w[0] == "rclick" { PointerButton::Secondary } else { PointerButton::Primary }, m)) }
                },
                "move" => if let Some(p) = point(rest) { self.queue.push(vec![Event::PointerMoved(p)]) },
                // drag <from> <dx> <dy>
                "drag" => if let Some(p) = point(w[1]) {
                    let d = vec2(w[2].parse().unwrap(), w[3].parse().unwrap());
                    let mut b = button(p, PointerButton::Primary, Modifiers::NONE);
                    let up = p + d;
                    b[2] = vec![Event::PointerButton { pos: up, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }];
                    let end = b.pop().unwrap();
                    b.extend((1..=10).map(|i| vec![Event::PointerMoved(p + d * (i as f32 / 10.0))]));
                    b.push(end);
                    self.queue.extend(b);
                },
                // wheel <where> <lines> [ctrl]
                "wheel" => if let Some(p) = point(w[1]) {
                    let m = if w.get(3) == Some(&"ctrl") { Modifiers { ctrl: true, command: true, ..Modifiers::NONE } } else { Modifiers::NONE };
                    self.mods = m;
                    self.queue.push(vec![Event::PointerMoved(p)]);
                    self.queue.push(vec![Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, w[2].parse().unwrap()), phase: TouchPhase::Move, source: MouseWheelSource::Wheel, modifiers: m }]);
                },
                "state" => { print!("[{:.2}] {rest} ", self.begun.elapsed().as_secs_f32()); self.asks.push(Ask::State) }
                "shot" => self.asks.push(Ask::Shot(rest.into())),
                "say" => println!("[{:.2}] {rest}", self.begun.elapsed().as_secs_f32()),
                "stats" => {
                    let mut f = std::mem::take(&mut self.frames);
                    f.sort_by(f32::total_cmp);
                    let n = f.len().max(1);
                    if rest != "reset" { println!("STATS {rest}: {} frames, CPU ms: median {:.2}, 99% {:.2}, worst {:.2}, over 16 ms: {}", f.len(), f.get(n / 2).unwrap_or(&0.0), f.get(n * 99 / 100).unwrap_or(&0.0), f.last().unwrap_or(&0.0), f.iter().filter(|t| **t > 16.0).count()) }
                }
                "size" => self.asks.push(Ask::Size(w[1].parse().unwrap(), w[2].parse().unwrap())),
                "maximize" => self.asks.push(Ask::Maximize),
                "quit" => self.asks.push(Ask::Quit),
                o => println!("NO SUCH COMMAND {o}"),
            }
        }
    }
}
