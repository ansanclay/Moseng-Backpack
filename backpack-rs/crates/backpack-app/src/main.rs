//! Moseng's Backpack (Rust) — an Explorer host with dockable extensions,
//! sharing its library data with the Python app.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod deadline_bot;
mod event;
mod explorer;
mod ext;
mod extension;
mod host;
mod hou;
mod icons;
mod instance;
mod logging;
mod node_overlay;
mod pipe;
mod platform;
mod quick_open;
mod settings_ui;
mod splash;
mod theme;
mod thumbs;
mod update;
mod util;
mod watcher;
mod widgets;
mod wiring;

/// The app icon (the Python app's `icon.ico`, 256 px).
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn main() -> eframe::Result {
    // Files dropped on the app's icon arrive as arguments; when the app is
    // already running it takes them over and this launch ends here.
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // Restarted by an update: wait for the old process to quit first.
    update::take_after_update(&mut args);
    let launch: Vec<std::path::PathBuf> =
        args.into_iter().map(std::path::PathBuf::from).filter(|p| p.exists()).collect();
    if !launch.is_empty() && instance::forward(instance::PORT, &launch) {
        return Ok(());
    }
    let settings = backpack_core::settings::AppSettings::load();
    logging::configure(settings.debug_mode);
    let size = [settings.window_width.max(800) as f32, settings.window_height.max(500) as f32];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Moseng's Backpack")
            // Linux: matches moseng-backpack.desktop (taskbar icon, grouping).
            .with_app_id("moseng-backpack")
            .with_inner_size(size)
            .with_min_inner_size([720.0, 420.0])
            // Custom title bar, as the Python app's frameless window.
            .with_decorations(false)
            .with_drag_and_drop(true)
            .with_icon(eframe::icon_data::from_png_bytes(ICON_PNG).unwrap_or_default()),
        ..Default::default()
    };
    // The app id names eframe's storage folder (app.ron): keep it when the title changes.
    eframe::run_native("Moseng Backpack", options, Box::new(move |cc| Ok(Box::new(app::BackpackApp::new(cc, launch)))))
}
