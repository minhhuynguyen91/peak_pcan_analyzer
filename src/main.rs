#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code, unused_imports)]

// ============================================================================
// 1. LIVE HARDWARE & BUS PROTOCOLS
// ============================================================================
mod isotp;
#[allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    dead_code,
    unused_parens
)]
mod pcan_basic;
mod plin;
mod worker;

// ============================================================================
// 2. OFFLINE ANALYSIS, DECODING & REPLAY
// ============================================================================
mod arxml;
mod cdd;
mod dbc;
mod export;
mod filter;
mod ldf;
mod lin;
mod panel;
mod replay;
mod session;
mod sim;
mod state;
mod uds_dtc;

// ============================================================================
// 3. SIMULATION, AUTOMATION & VIRTUAL API
// ============================================================================
mod control_api;
pub mod ecu_responder;
mod lin_generator;
mod script_engine;
mod stats;
mod tx_generator;
mod uds_security;
// ============================================================================
// 4. DESKTOP UI
// ============================================================================
mod ui;

use std::error::Error;
use std::sync::{Arc, Mutex};

use eframe::egui;
use tokio::sync::mpsc;

use control_api::{ApiBusContext, ControlApiState, SharedScriptController};
use script_engine::ScriptController;
use state::SharedStats;
use ui::PcanProFdApp;

// ============================================================================
// 5. ENTRY POINT (OFFLINE/VIRTUAL MODE vs. LIVE HARDWARE GUI MODE)
// ============================================================================
fn main() -> Result<(), Box<dyn Error>> {
    let args = parse_args().map_err(std::io::Error::other)?;
    let scripts: SharedScriptController = Arc::new(Mutex::new(ScriptController::default()));

    // --- Mode A: Offline / Headless Virtual Backend ---
    if args.headless {
        let port = args.control_port.expect("validated control port");
        let listener = control_api::bind_loopback(port)?;
        let (token, generated) = resolve_control_token(args.control_token)?;
        log_control_server(port, &token, generated);
        let stats = Arc::new(SharedStats::default());
        let backend = ApiBusContext::headless(Arc::clone(&stats));
        control_api::serve_blocking(
            listener,
            ControlApiState {
                scripts,
                backend,
                env_vars: Arc::default(),
            },
            token,
        )?;
        return Ok(());
    }

    // --- Mode B: Live Hardware + GUI Mode ---
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let stats = Arc::new(SharedStats::default());

    worker::spawn_can_worker(cmd_rx, Arc::clone(&stats));
    let mut control_bus_for_app: Option<Arc<ApiBusContext>> = None;

    if let Some(port) = args.control_port {
        let listener = control_api::bind_loopback(port)?;
        let (token, generated) = resolve_control_token(args.control_token)?;
        log_control_server(port, &token, generated);
        let control_bus = ApiBusContext::gui(Arc::clone(&stats));
        control_bus_for_app = Some(Arc::clone(&control_bus));
        let backend = Arc::clone(&control_bus) as Arc<dyn control_api::SimulationBackend>;
        control_api::spawn_server(
            listener,
            ControlApiState {
                scripts: Arc::clone(&scripts),
                backend,
                env_vars: Arc::clone(&stats.env_vars),
            },
            token,
        );
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([1040.0, 640.0])
            .with_title("In-House CANoe-Style Analysis (PEAK PCAN-USB Pro FD)"),
        ..Default::default()
    };

    eframe::run_native(
        "PCAN-USB Pro FD Analysis",
        native_options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            if fonts.font_data.contains_key("Hack") {
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .push("Hack".to_owned());
            }
            fonts.font_data.insert(
                "noto_emoji_full".to_owned(),
                egui::FontData::from_static(include_bytes!(
                    "../assets/Noto_Emoji/static/NotoEmoji-Regular.ttf"
                ))
                .into(),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push("noto_emoji_full".to_owned());

            cc.egui_ctx.set_fonts(fonts);

            Ok(Box::new(PcanProFdApp::new_with_control_bus(
                cmd_tx,
                stats,
                scripts,
                control_bus_for_app,
            )))
        }),
    )?;
    Ok(())
}

// ============================================================================
// 6. VIRTUAL CONTROL API HELPERS
// ============================================================================
fn resolve_control_token(token: Option<String>) -> Result<(String, bool), rand::Error> {
    match token {
        Some(token) => Ok((token, false)),
        None => Ok((control_api::generate_token()?, true)),
    }
}

fn log_control_server(port: u16, token: &str, generated: bool) {
    println!("Control API listening at http://127.0.0.1:{port}");
    if generated {
        println!("Control API bearer token: {token}");
    } else {
        println!("Control API bearer token was supplied via --control-token.");
    }
    println!("Remote CAN commands are isolated to the software-only virtual backend.");
}

// ============================================================================
// 7. CLI ARGUMENTS PARSING
// ============================================================================
struct CliArgs {
    control_port: Option<u16>,
    control_token: Option<String>,
    headless: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(args: impl IntoIterator<Item = String>) -> Result<CliArgs, String> {
    let mut args = args.into_iter();
    let mut parsed = CliArgs {
        control_port: None,
        control_token: None,
        headless: false,
    };
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--control-port" => {
                let port = args
                    .next()
                    .ok_or_else(|| "--control-port requires a port number".to_string())?
                    .parse::<u16>()
                    .map_err(|_| "--control-port must be between 1 and 65535".to_string())?;
                if port == 0 {
                    return Err("--control-port must be between 1 and 65535".to_string());
                }
                parsed.control_port = Some(port);
            }
            "--control-token" => {
                let token = args
                    .next()
                    .ok_or_else(|| "--control-token requires a value".to_string())?;
                if token.is_empty() {
                    return Err("--control-token must not be empty".to_string());
                }
                parsed.control_token = Some(token);
            }
            "--headless" => parsed.headless = true,
            "--help" | "-h" => {
                println!(
                    "Usage: pcan_pro_fd_analysis [--control-port PORT] [--control-token TOKEN] [--headless]"
                );
                std::process::exit(0);
            }
            _ => return Err(format!("unknown argument: {argument}")),
        }
    }
    if parsed.headless && parsed.control_port.is_none() {
        return Err("--headless requires --control-port".to_string());
    }
    if parsed.control_token.is_some() && parsed.control_port.is_none() {
        return Err("--control-token requires --control-port".to_string());
    }
    Ok(parsed)
}

// ============================================================================
// 8. UNIT TESTS
// ============================================================================
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_api_is_disabled_without_flags() {
        let args = parse_args_from(Vec::<String>::new()).unwrap();
        assert_eq!(args.control_port, None);
        assert_eq!(args.control_token, None);
        assert!(!args.headless);
    }

    #[test]
    fn headless_requires_control_port() {
        assert!(parse_args_from(vec!["--headless".to_string()]).is_err());
    }

    #[test]
    fn token_requires_control_port() {
        assert!(
            parse_args_from(vec!["--control-token".to_string(), "secret".to_string()]).is_err()
        );
    }
}
