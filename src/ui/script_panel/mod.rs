mod editor;
mod error_banner;
mod sidebar;
mod toolbar;

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;

use super::theme;
use super::PcanProFdApp;

pub fn render_script_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    let Ok(mut script) = app.script.lock() else {
        return;
    };
    if !script.show_window {
        return;
    }

    let hw_running = app.stats.is_running.load(Ordering::Relaxed);
    let is_simulation = app.is_simulation_mode();
    let any_running = script.any_running();
    let active_running = script
        .active_script()
        .is_some_and(|s| s.is_running.load(Ordering::Relaxed));
    let dark_mode = app.dark_mode;

    let mut open = script.show_window;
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
                &mut script,
                hw_running,
                is_simulation,
                active_running,
                &mut trigger_start,
                &mut trigger_stop,
                dark_mode,
                popup_ctx,
            );
            toolbar::render_help_window(&mut script, popup_ctx);
            sidebar::render_script_list(
                &mut script,
                dark_mode,
                hw_running,
                is_simulation,
                popup_ctx,
            );

            // Diagnostics card for the active tab, rendered as a bottom panel
            // so the editor above it shrinks instead of overlapping.
            let jump_line = error_banner::render_error_banner(&mut script, dark_mode, popup_ctx);
            if let Some(active) = script.active_script_mut() {
                editor::render_code_editor(active, jump_line, dark_mode, popup_ctx);
            }
        },
    );

    script.show_window = open;
    if !open {
        script.show_help_window = false;
    }
    if trigger_start {
        if let Some(active) = script.active_script() {
            if is_simulation {
                if let Err(err) = app.start_script_in_simulation(active) {
                    app.stats.set_error(Some(err.clone()));
                    if let Ok(mut status) = active.last_status.lock() {
                        *status = err;
                    }
                }
            } else {
                active.start(app.cmd_tx.clone(), app.stats.clone(), app.script.clone());
            }
        }
    }
    if trigger_stop {
        if let Some(active) = script.active_script() {
            active.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_engine::{ScriptController, ScriptError, ScriptErrorKind, ScriptStatus};

    fn failed_controller() -> ScriptController {
        let mut controller = ScriptController::default();
        let active = controller
            .active_script_mut()
            .expect("controller always has a script");
        active.code = "x = 1\nraise ValueError('bad payload')\n".to_string();
        *active.state.lock().unwrap() = ScriptStatus::Failed(ScriptError {
            kind: ScriptErrorKind::RuntimeError,
            exc_type: "ValueError".to_string(),
            message: "bad payload".to_string(),
            line: Some(2),
            column: Some(1),
            traceback: "  File \"gateway_test.py\", line 2\nValueError: bad payload".to_string(),
        });
        controller
    }

    #[test]
    fn error_banner_and_editor_render_a_failed_script() {
        let ctx = egui::Context::default();
        let mut controller = failed_controller();

        for jump in [None, Some(2)] {
            let _ = ctx.run(Default::default(), |ctx| {
                let pending_jump = error_banner::render_error_banner(&mut controller, true, ctx);
                assert_eq!(pending_jump, None, "no badge click was simulated");
                let active = controller
                    .active_script_mut()
                    .expect("controller always has a script");
                editor::render_code_editor(active, jump, true, ctx);
            });
        }

        // The failure itself is never cleared by rendering.
        assert!(matches!(
            controller.active_script().unwrap().status(),
            ScriptStatus::Failed(_)
        ));
    }

    #[test]
    fn dismissing_the_banner_resets_the_status_to_idle() {
        let controller = failed_controller();
        controller.active_script().unwrap().clear_error();
        assert!(matches!(
            controller.active_script().unwrap().status(),
            ScriptStatus::Idle
        ));
    }
}
