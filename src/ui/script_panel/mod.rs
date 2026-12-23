mod editor;
mod sidebar;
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
    let any_running = app.script.any_running();
    let active_running = app
        .script
        .active_script()
        .is_some_and(|s| s.is_running.load(Ordering::Relaxed));
    let dark_mode = app.dark_mode;

    let mut open = app.script.show_window;
    let mut trigger_start = false;
    let mut trigger_stop = false;

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_script_sequencer"),
        egui::ViewportBuilder::default()
            .with_title("Python Script Sequencer")
            .with_inner_size([760.0, 500.0]),
        |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if any_running {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                open = false;
            }

            toolbar::render_toolbar(
                &mut app.script,
                hw_running,
                active_running,
                &mut trigger_start,
                &mut trigger_stop,
                popup_ctx,
            );
            toolbar::render_help_window(&mut app.script, popup_ctx);
            sidebar::render_script_list(&mut app.script, popup_ctx);

            if let Some(active) = app.script.active_script_mut() {
                editor::render_code_editor(&mut active.code, popup_ctx);
            }
        },
    );

    app.script.show_window = open;
    if !open {
        app.script.show_help_window = false;
    }
    if trigger_start {
        if let Some(active) = app.script.active_script() {
            active.start(app.cmd_tx.clone(), app.stats.clone());
        }
    }
    if trigger_stop {
        if let Some(active) = app.script.active_script() {
            active.stop();
        }
    }
}
