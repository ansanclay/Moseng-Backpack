//! Moseng Backpack (Rust) — an Explorer host with dockable extensions,
//! sharing its library data with the Python app.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod event;
mod explorer;
mod ext;
mod extension;
mod host;
mod quick_open;
mod theme;
mod thumbs;
mod util;
mod widgets;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let settings = backpack_core::settings::AppSettings::load();
    let size = [settings.window_width.max(800) as f32, settings.window_height.max(500) as f32];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Moseng Backpack")
            .with_inner_size(size)
            .with_min_inner_size([720.0, 420.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("Moseng Backpack", options, Box::new(|cc| Ok(Box::new(app::BackpackApp::new(cc)))))
}
