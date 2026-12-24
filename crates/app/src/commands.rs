//! Everything a key can do.
use eframe::egui::{self, Event, Key, Modifiers};
use std::collections::{BTreeMap, HashMap};

macro_rules! commands {
    ($($name:ident $text:literal [$($key:literal),*];)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Command { $($name),* }
        impl Command {
            pub const ALL: &[Command] = &[$(Command::$name),*];
            pub fn id(self) -> &'static str { match self { $(Command::$name => stringify!($name)),* } }
            pub fn text(self) -> &'static str { match self { $(Command::$name => $text),* } }
            pub fn default_keys(self) -> &'static [&'static str] { match self { $(Command::$name => &[$($key),*]),* } }
        }
    };
}
commands! {
    Next "Next file" ["Right"];
    Previous "Previous file" ["Left"];
    Down "Row down in files, next file in the viewer" ["Down"];
    Up "Row up in files, previous file in the viewer" ["Up"];
    PageDown "Page down in files, next file in the viewer" ["PageDown"];
    PageUp "Page up in files, previous file in the viewer" ["PageUp"];
    First "First file" ["Home"];
    Last "Last file" ["End"];
    ZoomIn "Zoom in" ["Plus", "Equals"];
    ZoomOut "Zoom out" ["Minus"];
    Actual "Actual size" ["*", "Ctrl+1"];
    Fit "Fit in the window" ["Slash", "Ctrl+0"];
    FitWidth "Fit width" ["Ctrl+2"];
    FitHeight "Fit height" ["Ctrl+3"];
    LockZoom "Keep zoom between files" ["L"];
    RotateRight "Rotate view right, or seek 5 s forward" ["Shift+Right"];
    RotateLeft "Rotate view left, or seek 5 s back" ["Shift+Left"];
    FlipSideways "Flip view left to right" ["Shift+H"];
    FlipOver "Flip view top to bottom" ["Shift+V"];
    PlayPause "Play or pause" ["Space"];
    FrameForward "Next frame" ["Period"];
    FrameBack "Previous frame" ["Comma"];
    Faster "Play faster" ["CloseBracket"];
    Slower "Play slower" ["OpenBracket"];
    Mute "Mute" ["M"];
    VolumeUp "Louder" ["Ctrl+Up"];
    VolumeDown "Quieter" ["Ctrl+Down"];
    Repeat "Repeat the video" ["R"];
    NextPage "Next page of the picture" ["Ctrl+PageDown"];
    PreviousPage "Previous page of the picture" ["Ctrl+PageUp"];
    Develop "Develop a camera RAW file" ["D"];
    ViewerOnly "Viewer only, or the normal layout" ["Enter"];
    FullScreen "Full screen" ["F11", "F"];
    Leave "Leave full screen or cancel" ["Escape"];
    Info "File information over the picture" ["I"];
    InfoPanel "Information panel" ["Ctrl+I"];
    Pixels "Pixel values" ["P"];
    Histogram "Histogram" ["H"];
    Clipping "Show lost shadows and highlights" ["C"];
    Slideshow "Slideshow" ["Ctrl+L"];
    Compare "Compare marked pictures" ["Ctrl+M"];
    Mark "Mark for comparing" ["Insert"];
    CopyImage "Copy the picture" ["Ctrl+C"];
    CopyPath "Copy the file path" ["Ctrl+Shift+C"];
    ShowInExplorer "Show in Explorer" ["Ctrl+E"];
    Filter "Filter files" ["Ctrl+F"];
    Refresh "Refresh" ["F5"];
    Parent "Parent folder" ["Backspace"];
    Back "Previous folder" ["Alt+Left", "BrowserBack"];
    Forward "Next folder" ["Alt+Right", "BrowserForward"];
    Address "Type a folder" ["Ctrl+G"];
    Settings "Settings" ["Ctrl+Comma"];
    Quit "Close" ["Ctrl+Q"];
}
impl Command {
    /// Commands that make sense many times while a key is held down.
    fn repeats(self) -> bool {
        use Command::*;
        matches!(self, Next | Previous | Down | Up | PageDown | PageUp | ZoomIn | ZoomOut | RotateRight | RotateLeft | FrameForward | FrameBack | VolumeUp | VolumeDown)
    }
}

type Combo = (Modifiers, String);
/// Reads `Ctrl+Shift+C`. Names are egui's key names, or a single typed character.
fn parse(s: &str) -> Option<Combo> {
    let mut m = Modifiers::NONE;
    let mut parts: Vec<&str> = s.split('+').collect();
    let key = parts.pop()?;
    for p in parts { match p { "Ctrl" => m.ctrl = true, "Shift" => m.shift = true, "Alt" => m.alt = true, _ => return None } }
    if key.is_empty() { return None }
    Some((m, Key::from_name(key).map(|k| k.name().to_string()).unwrap_or_else(|| key.into())))
}
fn plain(m: Modifiers) -> Modifiers { Modifiers { alt: m.alt, ctrl: m.ctrl, shift: m.shift, mac_cmd: false, command: false } }
pub fn combo_text(m: Modifiers, key: &str) -> String { format!("{}{}{}{key}", if m.ctrl { "Ctrl+" } else { "" }, if m.alt { "Alt+" } else { "" }, if m.shift { "Shift+" } else { "" }) }

pub struct Keys { map: HashMap<Combo, Command> }
impl Keys {
    pub fn new(changed: &BTreeMap<String, Vec<String>>) -> Self {
        let mut map = HashMap::new();
        for c in Command::ALL {
            let keys: Vec<String> = changed.get(c.id()).cloned().unwrap_or_else(|| c.default_keys().iter().map(|k| k.to_string()).collect());
            for k in keys.iter().filter_map(|k| parse(k)) { map.entry(k).or_insert(*c); }
        }
        Self { map }
    }
    fn find(&self, m: Modifiers, key: &str) -> Option<Command> {
        let m = plain(m);
        self.map.get(&(m, key.to_string())).or_else(|| {
            // Signs such as + need Shift on some keyboards and not on others.
            let sign = matches!(key, "Plus" | "+" | "*" | "Slash" | "/" | "Equals" | "Minus" | "Questionmark");
            (sign && m.shift).then(|| self.map.get(&(Modifiers { shift: false, ..m }, key.to_string()))).flatten()
        }).copied()
    }
    /// The commands for this frame's key presses.
    pub fn pressed(&self, ctx: &egui::Context) -> Vec<Command> {
        ctx.input(|i| {
            let mut out: Vec<Command> = Vec::new();
            for e in &i.events {
                let (c, repeat) = match e {
                    Event::Key { key, pressed: true, modifiers, repeat, .. } => (self.find(*modifiers, key.name()), *repeat),
                    // egui turns these three key presses into events of their own.
                    Event::Copy => (self.find(Modifiers { ctrl: true, ..i.modifiers }, "C"), false),
                    Event::Cut => (self.find(Modifiers { ctrl: true, ..i.modifiers }, "X"), false),
                    Event::Paste(_) => (self.find(Modifiers { ctrl: true, ..i.modifiers }, "V"), false),
                    // There is no key name for this one.
                    Event::Text(t) if t == "*" => (self.find(Modifiers::NONE, "*"), false),
                    _ => continue,
                };
                if let Some(c) = c && (!repeat || c.repeats()) { out.push(c) }
            }
            out
        })
    }
    /// The keys of a command, for menus and hints.
    pub fn hint(&self, changed: &BTreeMap<String, Vec<String>>, c: Command) -> String {
        let first = changed.get(c.id()).map(|v| v.first().cloned()).unwrap_or_else(|| c.default_keys().first().map(|k| k.to_string()));
        first.map(|k| nice(&k)).unwrap_or_default()
    }
}
pub fn nice(k: &str) -> String {
    let (front, key) = k.rsplit_once('+').map(|(a, b)| (format!("{a}+"), b)).unwrap_or((String::new(), k));
    let key = match key { "Plus" => "+", "Equals" => "=", "Minus" => "-", "Slash" => "/", "Period" => ".", "Comma" => ",", "OpenBracket" => "[", "CloseBracket" => "]", "PageUp" => "Page Up", "PageDown" => "Page Down", "Escape" => "Esc", "BrowserBack" => "Browser back", "BrowserForward" => "Browser forward", k => k };
    front + key
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_keys_are_valid_and_unique() {
        let mut seen: HashMap<Combo, Command> = HashMap::new();
        for c in Command::ALL { for k in c.default_keys() {
            let p = parse(k).unwrap_or_else(|| panic!("{k}"));
            assert!(p.1 == "*" || Key::from_name(&p.1).is_some(), "{k} is not a key");
            if let Some(o) = seen.insert(p, *c) { panic!("{k} is used by {o:?} and {c:?}") }
        } }
    }
    #[test]
    fn changed_keys_replace_the_defaults() {
        let k = Keys::new(&BTreeMap::from([("Next".into(), vec!["N".into(), "Ctrl+Right".into()])]));
        assert_eq!(k.find(Modifiers::NONE, "N"), Some(Command::Next));
        assert_eq!(k.find(Modifiers::CTRL, Key::ArrowRight.name()), Some(Command::Next));
        assert_eq!(k.find(Modifiers::NONE, Key::ArrowRight.name()), None);
        assert_eq!(k.find(Modifiers::SHIFT, "Plus"), Some(Command::ZoomIn));
    }
}
