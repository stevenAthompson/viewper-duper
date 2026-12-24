Licence files of Rust libraries that do not include one in their crates.io package. `tools/package.py` adds them to the program's `licences` folder.

Each file comes from the library's own project, at the commit the crate was published from:

| Folder | Used for | Project | Commit |
|---|---|---|---|
| accesskit | accesskit, accesskit_consumer, accesskit_windows, accesskit_winit | github.com/AccessKit/accesskit | f3026222559c, 6d0a5fef47a2 (same files) |
| alloc-stdlib | alloc-stdlib | github.com/dropbox/rust-alloc-no-stdlib | ae42d22078b9 |
| clipboard-win | clipboard-win | github.com/DoumanAsh/clipboard-win | a71229f8eab0 |
| dasp_sample | dasp_sample | github.com/rustaudio/sample | 97c3bb9b2363 |
| egui | ecolor, eframe, egui, egui-wgpu, egui-winit, egui_system_font_provider, emath, epaint, epaint_default_fonts | github.com/emilk/egui | 4c9460b644b2 |
| profiling | profiling | github.com/aclysma/profiling | 8271551172eb |
| turbojpeg-sys | turbojpeg-sys | github.com/honzasp/rust-turbojpeg | 05da705c6b61 |
