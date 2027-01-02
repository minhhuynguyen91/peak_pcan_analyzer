use eframe::egui;

use crate::state::ChannelDiagnosticsState;
use crate::ui::theme::AppColors;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HelpTab {
    All,
    QuickStart,
    RunModes,
    SecurityAccess,
    Sequences,
    Troubleshooting,
}

impl HelpTab {
    const ALL: [Self; 6] = [
        Self::All,
        Self::QuickStart,
        Self::RunModes,
        Self::SecurityAccess,
        Self::Sequences,
        Self::Troubleshooting,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All Topics",
            Self::QuickStart => "1. Quick Start",
            Self::RunModes => "2. Run Modes",
            Self::SecurityAccess => "3. Security (0x27)",
            Self::Sequences => "4. Sequences",
            Self::Troubleshooting => "5. Troubleshooting",
        }
    }
}

pub(super) fn render(diag: &mut ChannelDiagnosticsState, ui: &egui::Ui) {
    if !diag.test_suite_show_help {
        return;
    }

    let mut open = diag.test_suite_show_help;
    let tab_id = ui.id().with("uds_help_active_tab");
    let search_id = ui.id().with("uds_help_search_query");

    let mut active_tab = ui
        .ctx()
        .data_mut(|d| d.get_temp::<HelpTab>(tab_id).unwrap_or(HelpTab::All));
    let mut search = ui
        .ctx()
        .data_mut(|d| d.get_temp::<String>(search_id).unwrap_or_default());

    egui::Window::new("UDS Test Suite — Help & Execution Guide")
        .open(&mut open)
        .default_width(740.0)
        .default_height(560.0)
        .min_width(540.0)
        .min_height(380.0)
        .resizable(true)
        .collapsible(false)
        .show(ui.ctx(), |ui| {
            // --- Top Navigation & Search Bar ---
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Search:").strong());
                let response = ui.add(
                    egui::TextEdit::singleline(&mut search)
                        .hint_text("Filter guide (e.g., 0x27, DLL, NRC, Seq)...")
                        .desired_width(260.0),
                );
                if !search.is_empty() && ui.button("✕").on_hover_text("Clear search").clicked() {
                    search.clear();
                    response.request_focus();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new("ISO 14229-1 / CANdelaStudio Workflow")
                            .size(11.0)
                            .color(AppColors::TEXT_MUTED),
                    );
                });
            });

            ui.add_space(6.0);

            // --- Topic Tabs ---
            ui.horizontal_wrapped(|ui| {
                for tab in HelpTab::ALL {
                    let is_selected = active_tab == tab && search.is_empty();
                    if ui.selectable_label(is_selected, tab.label()).clicked() {
                        active_tab = tab;
                        search.clear();
                    }
                }
            });

            ui.separator();
            ui.add_space(4.0);

            let query = search.trim().to_lowercase();
            let show_all = !query.is_empty() || active_tab == HelpTab::All;

            // --- Main Scrollable Content ---
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut any_matched = false;

                    if (show_all || active_tab == HelpTab::QuickStart)
                        && matches_query(&query, &[
                            "quick start", "connect", "can-fd", "req id", "resp id", "func id",
                            "cdd", "test suite", "queue", "expect", "pr", "nrc", "seq",
                            "run mode", "run all enabled", "run selected", "export html report",
                        ])
                    {
                        any_matched = true;
                        section_card(ui, "1. Quick Start — Executing a Test Suite", |ui| {
                            step_grid(ui, "qs_steps", &[
                                ("1", "Connect the CAN / CAN-FD channel in the main toolbar (or start simulation) and verify Req ID, Resp ID, Func ID, Addressing (Physical/Functional), CAN FD, and BRS in the Diagnostics Console."),
                                ("2", "Load a .cdd database (optional) or add custom UDS services. Switch the Diagnostics View dropdown to 'Test Suite'."),
                                ("3", "In the left 'CD&D Services' panel, click '+' to add individual services to the Test Queue, or 'Add All' to queue everything."),
                                ("4", "For each queued row, optionally edit the Request payload (hex), choose what it expects ('PR 0x..', 'Any NRC', or a specific 'NRC 0x..'), and click 'Seq' if the service needs preconditions (Session, Security Access, etc.)."),
                                ("5", "Pick a Run Mode in the toolbar ('PR + Possible NRCs', 'PR Only', 'Possible NRCs Only', or 'Queue Only')."),
                                ("6", "Click 'Run All Enabled' (or select a starting row with '☆' → '★' and click 'Run Selected'). Monitor live progress in the queue and the 'PR / NRC Execution Results' table below."),
                                ("7", "Click 'Export HTML Report' to save a self-contained HTML report with summary metrics, decoded parameters, NRC details, and raw ISO-TP frames."),
                            ]);
                        });
                        ui.add_space(8.0);
                    }

                    if (show_all || active_tab == HelpTab::RunModes)
                        && matches_query(&query, &[
                            "run modes", "candelastudio", "pr + possible nrcs", "pr only",
                            "possible nrcs only", "queue only", "0x40", "0x13", "0x12", "0x31",
                            "0x24", "0x35", "iso 14229", "negative", "positive",
                        ])
                    {
                        any_matched = true;
                        section_card(ui, "2. Run Modes (CANdelaStudio-Style PR & NRC Matrix)", |ui| {
                            kv_grid(ui, "run_modes_grid", &[
                                ("PR + Possible NRCs", "Default. For each enabled step with PR expectation, runs the Positive Response check (SID + 0x40) followed by every ISO 14229-1 possible NRC for that SID (e.g., 0x13 invalid length via truncated/overlong PDU, 0x12 unsupported sub-function, 0x31 out-of-range DID/RID, 0x24 sequence error, 0x35 invalid key, plus session/security NRCs)."),
                                ("PR Only", "Runs only the Positive Response check (plus any custom precondition sequence defined on the step)."),
                                ("Possible NRCs Only", "Runs only the ISO 14229-1 negative-response test cases for each enabled service."),
                                ("Queue Only", "Runs each enabled row once using its exact 'Expect' column setting ('PR', 'Any NRC', or a specific 'NRC 0x..')."),
                            ]);
                            ui.add_space(6.0);
                            callout_box(
                                ui,
                                "Note",
                                "Any row whose 'Expect' column is already set to an NRC is always executed as configured and is not expanded into PR + NRC variants.",
                                AppColors::TEXT_MUTED,
                            );
                        });
                        ui.add_space(8.0);
                    }

                    if (show_all || active_tab == HelpTab::SecurityAccess)
                        && matches_query(&query, &[
                            "security access", "0x27", "seedkey", "dll", "vector", "generatekeyex",
                            "generatekeyexopt", "python", "generate_key", "requestseed", "sendkey",
                            "0x78", "responsepending", "64-bit", "x86_64", "variant", "level",
                        ])
                    {
                        any_matched = true;
                        section_card(ui, "3. Security Access (0x27) — SeedKey DLL & Python Usage", |ui| {
                            kv_grid(ui, "sec_access_grid", &[
                                ("Configuration", "Expand 'Security Access (0x27) — UDS Service 0x27' at the top of the Diagnostics Console."),
                                ("Vector SeedKey DLL", "Select 'Vector DLL', browse to your 64-bit SeedKey .dll (exporting GenerateKeyEx / GenerateKeyExOpt), set 'Variant' (auto-populated from CDD if available, e.g., CommonDiagnostics), optional 'Options', and 'Security level' (odd byte such as 0x01, 0x03, 0x11)."),
                                ("Python Callback", "Select 'Python Script' to compute keys via generate_key(seed, level, variant) in the active Python script tab."),
                                ("Negative 0x27 Tests", "Negative tests on 0x27 (e.g., NRC 0x12, 0x13, 0x24, 0x35) send the raw PDU directly without calling the SeedKey provider."),
                            ]);

                            ui.add_space(6.0);
                            ui.label(egui::RichText::new("Automatic 2-Step Exchange Flow (during 'start_run'):").strong());
                            ui.add_space(2.0);
                            step_grid(ui, "sec_flow_steps", &[
                                ("Step A", "Sends RequestSeed (27 <level>) for any positive-expectation step with SID 0x27 and an odd sub-function (0x01, 0x03, ...), automatically retrying on NRC 0x78 (ResponsePending)."),
                                ("Step B", "If the returned seed is all 0x00 bytes, treats the ECU as already unlocked and marks PASS immediately."),
                                ("Step C", "Otherwise invokes your Vector DLL or Python provider, sends SendKey (27 <level + 1> <key>), and verifies 67 <level + 1>."),
                            ]);

                            ui.add_space(6.0);
                            callout_box(
                                ui,
                                "Architecture Tip",
                                "On Windows, this application runs as 64-bit (x86_64), so your Vector SeedKey DLL must also be compiled for 64-bit.",
                                AppColors::PASS_GREEN,
                            );
                        });
                        ui.add_space(8.0);
                    }

                    if (show_all || active_tab == HelpTab::Sequences)
                        && matches_query(&query, &[
                            "sequence", "seq", "precondition", "0x31", "0x2e", "0x2f", "0x34",
                            "0x36", "0x37", "auto template", "fill auto", "apply to all", "session",
                        ])
                    {
                        any_matched = true;
                        section_card(ui, "4. Custom Precondition Sequences (Seq) & Templates", |ui| {
                            kv_grid(ui, "seq_grid", &[
                                ("Why use Seq", "Protected services like RoutineControl (0x31), WriteDID (0x2E), IOControl (0x2F), or download chains (0x34 → 0x36 → 0x37) often require a specific diagnostic session and security unlock first."),
                                ("Open Editor", "Click 'Seq' (or 'Seq(N)') on any row in the Test Queue."),
                                ("Add Steps", "Use '+ Step' to type a raw hex PDU, '+ 0x27 <lvl> (Security)' to insert the CDD panel's Security Access unlock and sync the Auto Template, or click '→Seq' next to any service in the left 'CD&D Services' panel."),
                                ("Auto Template", "Edit the semicolon-separated 'Auto Template' (e.g., '10 03; 27 01' or '10 02; 27 03; 34 00 44 ...') and click 'Fill Auto' to populate the sequence."),
                                ("Reuse Across Tests", "Click 'Apply to All' to copy the current custom sequence to every enabled row in the queue. Custom sequences are saved automatically with your session."),
                            ]);
                        });
                        ui.add_space(8.0);
                    }

                    if (show_all || active_tab == HelpTab::Troubleshooting)
                        && matches_query(&query, &[
                            "results", "troubleshooting", "pass", "nrc", "timeout", "error",
                            "latency", "no response", "seedkey error", "no seedkey provider",
                        ])
                    {
                        any_matched = true;
                        section_card(ui, "5. Reading Results & Troubleshooting", |ui| {
                            kv_grid(ui, "trouble_grid", &[
                                ("Queue Status", "Displays 'PASS', 'NRC 0x..', 'TIMEOUT', or 'ERROR' for single runs, or 'passed/total PASS' (e.g., '5/6 PASS') when expanded into PR + NRCs."),
                                ("Results Table", "Lists every executed precondition, PR, and NRC step with its expected outcome, TX/RX hex PDUs, latency (ms), and pass/fail status."),
                                ("Timeout / No Response", "Verify the CAN channel is connected/running, Req/Resp CAN IDs match the ECU, and CAN-FD / BRS settings match your physical bus."),
                                ("SeedKey Error", "If 'No SeedKey provider configured' appears on a 0x27 step, expand 'Security Access (0x27)' above and select a valid 64-bit Vector DLL or Python script."),
                            ]);
                        });
                    }

                    if !any_matched {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(format!("No help topics matched \"{}\".", search))
                                    .color(AppColors::TEXT_MUTED),
                            );
                            if ui.button("Reset Filter").clicked() {
                                search.clear();
                            }
                        });
                    }
                });
        });

    ui.ctx().data_mut(|d| {
        d.insert_temp(tab_id, active_tab);
        d.insert_temp(search_id, search);
    });

    diag.test_suite_show_help = open;
}

fn matches_query(query: &str, keywords: &[&str]) -> bool {
    if query.is_empty() {
        return true;
    }
    keywords.iter().any(|kw| kw.contains(query))
}

fn section_card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(12))
        .corner_radius(egui::CornerRadius::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(title).strong().size(14.5));
            ui.separator();
            ui.add_space(4.0);
            body(ui);
        });
}

fn step_grid(ui: &mut egui::Ui, _id: &str, steps: &[(&str, &str)]) {
    let label_col_width = 52.0;
    let spacing = 8.0;

    for (i, (num, text)) in steps.iter().enumerate() {
        if i > 0 {
            ui.add_space(6.0);
        }
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(label_col_width, 0.0),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.label(
                        egui::RichText::new(format!("{num}."))
                            .strong()
                            .color(AppColors::PASS_GREEN),
                    );
                },
            );
            ui.add_space(spacing);

            let text_width = (ui.available_width()).max(100.0);
            ui.allocate_ui_with_layout(
                egui::vec2(text_width, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add(egui::Label::new(*text).wrap());
                },
            );
        });
    }
}

fn kv_grid(ui: &mut egui::Ui, _id: &str, items: &[(&str, &str)]) {
    let label_col_width = 148.0;
    let spacing = 10.0;

    for (i, (key, desc)) in items.iter().enumerate() {
        if i > 0 {
            ui.add_space(6.0);
        }
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(label_col_width, 0.0),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(format!("• {key}")).strong()).wrap(),
                    );
                },
            );
            ui.add_space(spacing);

            let text_width = (ui.available_width()).max(100.0);
            ui.allocate_ui_with_layout(
                egui::vec2(text_width, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add(egui::Label::new(*desc).wrap());
                },
            );
        });
    }
}

fn callout_box(ui: &mut egui::Ui, badge: &str, text: &str, accent: egui::Color32) {
    let fill = ui.visuals().faint_bg_color;
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, accent.gamma_multiply(0.5)))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!("{badge}:"))
                        .strong()
                        .color(accent),
                );
                ui.label(egui::RichText::new(text).size(11.5));
            });
        });
}
