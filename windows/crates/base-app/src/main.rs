//! Maben Base for Windows. The window comes in wave 2 (App shell); for now it opens one empty window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--version") {
        println!("Maben Base {}", base_core::VERSION);
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_title("Maben Base").with_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_ui_native("Maben Base", options, |ui, _frame| {
        eframe::egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Maben Base");
        });
    })
}
