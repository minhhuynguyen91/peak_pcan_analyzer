#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    dead_code,
    unused_parens
)]
mod pcan_basic;

mod cdd;
mod dbc;
mod export;
mod filter;
mod isotp;
#[cfg(target_os = "windows")]
mod plin;
mod script_engine;
mod session;
mod state;
mod tx_generator;
mod ui;
mod worker;

use std::sync::Arc;

use eframe::egui;
use tokio::sync::mpsc;

use state::SharedStats;
use ui::PcanProFdApp;

fn main() -> eframe::Result<()> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let stats = Arc::new(SharedStats::default());

    worker::spawn_can_worker(cmd_rx, Arc::clone(&stats));

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1150.0, 230.0])
            .with_title("In-House CANoe-Style Analysis (PEAK PCAN-USB Pro FD)"),
        ..Default::default()
    };

    eframe::run_native(
        "PCAN-USB Pro FD Analysis",
        native_options,
        Box::new(|_cc| Ok(Box::new(PcanProFdApp::new(cmd_tx, stats)))),
    )
}
