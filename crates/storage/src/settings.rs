use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Theme { #[default] Dark, Light, System }
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum FilesView { #[default] Thumbnails, Filmstrip, Details }
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize, PartialOrd, Ord, Hash)]
pub enum SortBy { #[default] Name, Modified, Taken, Size, Type, Dimensions }
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum OnExit { #[default] Ask, Clear, Keep }
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum FitMode { #[default] Fit, Width, Height, Actual }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Slideshow { pub seconds: f32, pub repeat: bool, pub shuffle: bool, pub fullscreen: bool, pub fade: bool }
impl Default for Slideshow {
    fn default() -> Self { Self { seconds: 4.0, repeat: true, shuffle: false, fullscreen: true, fade: true } }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Window { pub x: f32, pub y: f32, pub width: f32, pub height: f32, pub maximized: bool, pub known: bool }
impl Default for Window {
    fn default() -> Self { Self { x: 0.0, y: 0.0, width: 1400.0, height: 900.0, maximized: false, known: false } }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Program { pub name: String, pub exe: PathBuf }

/// Unknown fields are ignored and missing ones get defaults, so old and new versions can share a file.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub window: Window,
    pub tree_width: f32,
    pub files_height: f32,
    pub info_panel: bool,
    pub overlay_info: bool,
    pub view: FilesView,
    pub thumb_size: f32,
    pub columns: Vec<SortBy>,
    pub sort: SortBy,
    pub descending: bool,
    pub show_all_files: bool,
    pub show_hidden_folders: bool,
    pub fit: FitMode,
    pub enlarge_small: bool,
    pub lock_zoom: bool,
    /// Otherwise the wheel changes the file. Ctrl does the other one.
    pub wheel_zooms: bool,
    pub auto_thumbs_local: usize,
    pub auto_thumbs_network: usize,
    pub cache_limit_mb: u64,
    pub on_exit: OnExit,
    pub muted: bool,
    pub volume: f32,
    pub loop_video: bool,
    pub slideshow: Slideshow,
    pub programs: Vec<Program>,
    /// Command name to key names. Only changed ones are stored.
    pub shortcuts: BTreeMap<String, Vec<String>>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark, window: Window::default(), tree_width: 260.0, files_height: 250.0, info_panel: false, overlay_info: false,
            view: FilesView::Thumbnails, thumb_size: 140.0, columns: vec![SortBy::Name, SortBy::Modified, SortBy::Size, SortBy::Type],
            sort: SortBy::Name, descending: false, show_all_files: false, show_hidden_folders: false,
            fit: FitMode::Fit, enlarge_small: false, lock_zoom: false, wheel_zooms: true,
            auto_thumbs_local: 5000, auto_thumbs_network: 500, cache_limit_mb: 2048, on_exit: OnExit::Ask,
            muted: false, volume: 0.8, loop_video: false, slideshow: Slideshow::default(), programs: Vec::new(), shortcuts: BTreeMap::new(),
        }
    }
}

/// Where browsing stopped. There is only ever one.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Place { pub folder: PathBuf, pub file: Option<PathBuf>, pub scroll: f32, pub subfolders: bool }
