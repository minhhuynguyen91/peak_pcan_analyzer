mod editor;
mod toolbar;

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;

use super::theme;
use super::PcanProFdApp;

pub fn render_script_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    if !app.script.show_window {
        return;
    }

    let hw_running = app.stats.is_running.load(Ordering::Relaxed);
    let script_running = app.script.is_running.load(Ordering::Relaxed);
    let dark_mode = app.dark_mode;

    let mut open = app.script.show_window;
    let mut trigger_start = false;
    let mut trigger_stop = false;

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_script_sequencer"),
        egui::ViewportBuilder::default()
            .with_title("Test Script Sequencer (CAPL-Style Automation)")
            .with_inner_size([640.0, 480.0]),
        |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if script_running {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                open = false;
            }

            toolbar::render_toolbar(
                &mut app.script,
                hw_running,
                script_running,
                &mut trigger_start,
                &mut trigger_stop,
                popup_ctx,
            );
            editor::render_code_editor(&mut app.script.code, popup_ctx);
        },
    );

    app.script.show_window = open;
    if trigger_start {
        app.script.start(app.cmd_tx.clone());
    }
    if trigger_stop {
        app.script.stop();
    }
}
