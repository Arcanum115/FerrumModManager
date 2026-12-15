#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod games;
mod setup;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Ferrum Mod Manager")
            .with_inner_size([1380.0, 820.0])
            .with_min_inner_size([900.0, 500.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("Ferrum Mod Manager", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
