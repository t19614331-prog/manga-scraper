#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cdp;
mod config;
mod descrambler;
mod discord_rpc;
mod scraper;
mod security;
mod ui;

use std::sync::Arc;

fn main() -> eframe::Result<()> {
    if security::evaluate_environment().is_err() {
        std::process::exit(1);
    }

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to initialize Tokio runtime"),
    );

    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("YuriGarden Downloader")
        .with_inner_size([820.0, 560.0])
        .with_min_inner_size([720.0, 480.0]);

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "YuriGarden Downloader",
        options,
        Box::new(move |cc| Ok(Box::new(ui::YuriGardenApp::new(cc, rt)))),
    )
}
