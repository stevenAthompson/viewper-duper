#![cfg_attr(not(feature = "drive"), windows_subsystem = "windows")]
//! Viewper Duper: a fast viewer that only views. See SPEC.md.
mod anim;
mod app;
mod commands;
mod drive;
mod listing;
mod load;
mod movie;
mod options;
mod pane;
mod scroll;
mod shared;
mod tex;
mod theme;
mod thumbs;
mod tree;
mod viewer;
mod win;

use eframe::{egui, egui_wgpu, wgpu};
use std::sync::Arc;

fn main() -> eframe::Result {
    // Used by the installer.
    match std::env::args_os().nth(1).and_then(|a| a.into_string().ok()).as_deref() {
        Some("--register") => { if let Ok(e) = std::env::current_exe() { let _ = storage::associations::register(&e, options::EXTENSIONS); } return Ok(()) }
        Some("--unregister") => { let _ = storage::associations::unregister(options::EXTENSIONS); return Ok(()) }
        _ => {}
    }
    let started = std::time::Instant::now();
    // Without a console, an error would otherwise just close the window.
    std::panic::set_hook(Box::new(|p| {
        let main = std::thread::current().name() == Some("main");
        #[cfg(feature = "drive")]
        eprintln!("{p}\n{}", std::backtrace::Backtrace::force_capture());
        if main && !cfg!(feature = "drive") { win::message(&format!("Viewper Duper has to close because of an error.\n\n{p}")) }
    }));
    let drivers = render::warm_up();
    // Decoders split large pictures between threads. Leave room for the interface and for video.
    let _ = rayon::ThreadPoolBuilder::new().num_threads(shared::worker_count()).build_global();
    let storage = storage::Storage::open();
    let settings = storage.settings();
    let arg = std::env::args_os().nth(1).map(std::path::PathBuf::from);

    let mut instance = wgpu::InstanceDescriptor::new_without_display_handle();
    instance.backends = wgpu::Backends::DX12;
    let setup = egui_wgpu::WgpuSetupCreateNew {
        instance_descriptor: instance, display_handle: None, power_preference: wgpu::PowerPreference::HighPerformance, native_adapter_selector: None,
        device_descriptor: Arc::new(|a| wgpu::DeviceDescriptor { label: None, required_features: a.features() & render::VIDEO_FEATURES, required_limits: wgpu::Limits { max_texture_dimension_2d: a.limits().max_texture_dimension_2d, max_buffer_size: a.limits().max_buffer_size, ..Default::default() }, ..Default::default() }),
    };
    let w = &settings.window;
    let mut viewport = egui::ViewportBuilder::default().with_title("Viewper Duper").with_app_id("ViewperDuper").with_inner_size([w.width.max(500.0), w.height.max(350.0)]).with_min_inner_size([480.0, 320.0]).with_maximized(w.maximized);
    if w.known { viewport = viewport.with_position([w.x, w.y]) }
    // An empty icon stops eframe from setting its own. `win::use_program_icon` sets the right one.
    viewport = viewport.with_icon(egui::IconData::default());
    let options = eframe::NativeOptions {
        viewport, dithering: false, persist_window: false,
        // Two pictures ahead. With one, each is handed over just as Windows starts to compose the screen, and sometimes that comes too late.
        wgpu_options: egui_wgpu::WgpuConfiguration { surface: egui_wgpu::SurfaceConfig { present_mode: wgpu::PresentMode::AutoVsync, desired_maximum_frame_latency: Some(2) }, wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup), ..Default::default() },
        ..Default::default()
    };
    let r = eframe::run_native("Viewper Duper", options, Box::new(move |cc| { let a = app::App::new(cc, storage, settings, arg, started); drop(drivers); Ok(Box::new(a)) }));
    if let Err(e) = &r { win::message(&format!("Viewper Duper cannot start. It needs a graphics card with DirectX 12 and a current driver.\n\n{e}")) }
    r
}
