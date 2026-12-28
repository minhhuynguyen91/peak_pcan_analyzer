use eframe::egui::{self, RichText};

use crate::cdd::CddDatabase;
use crate::state::{
    ChannelProtocol, DiagnosticsState, SharedStats, TesterPresentSubfunction, UdsAddressing,
};
use crate::ui::theme::AppColors;

pub(super) fn render_top_bar(
    diag: &mut DiagnosticsState,
    stats: &SharedStats,
    can1_protocol: ChannelProtocol,
    can2_protocol: ChannelProtocol,
    ctx: &egui::Context,
) {
    let channel_protocol = if diag.channel == 1 {
        can1_protocol
    } else {
        can2_protocol
    };
    let is_can_channel = channel_protocol == ChannelProtocol::Can;

    egui::TopBottomPanel::top("diag_top_bar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.columns(3, |columns| {
            columns[0].vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_sized(
                            [28.0, ui.spacing().interact_size.y],
                            egui::Button::new("📂"),
                        )
                        .on_hover_text(
                            "Load or replace this channel's CDD. Loading another CDD replaces the current one.",
                        )
                        .clicked()
                    {
                        load_cdd_with_dialog(diag, stats);
                    }
                    render_loaded_cdd_status(diag, ui);
                });

                ui.add_space(4.0);
                render_can_id_inputs(diag, ui);
                ui.add_space(4.0);
                if ui.button("❔ Security Help").clicked() {
                    diag.show_security_help = true;
                }
            });

            columns[1].vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    render_channel_selector(diag, can1_protocol, can2_protocol, ui);
                    ui.add_enabled_ui(is_can_channel, |ui| {
                        if ui.checkbox(&mut diag.is_fd, "CAN FD").changed() {
                            diag.transport.use_can_fd = diag.is_fd;
                        }
                    });
                    if !is_can_channel {
                        ui.label(
                            RichText::new("LIN monitor-only — UDS unavailable")
                                .color(AppColors::TEXT_MUTED),
                        );
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("UDS request:");
                    ui.radio_value(
                        &mut diag.uds_addressing,
                        UdsAddressing::Physical,
                        "Physical",
                    );
                    ui.radio_value(
                        &mut diag.uds_addressing,
                        UdsAddressing::Functional,
                        "Functional",
                    )
                    .on_hover_text(format!(
                        "Send using the CDD functional request ID 0x{:X}",
                        diag.transport.func_can_id
                    ));
                    ui.label(format!("ID: 0x{:X}", diag.outgoing_request_target().0));
                });
            });

            columns[2].group(|ui| {
                ui.label(RichText::new("Tester Present").strong());
                ui.add_enabled_ui(is_can_channel, |ui| {
                    ui.checkbox(&mut diag.tester_present.enabled, "Send cyclic")
                        .on_hover_text(
                            "When ticked, send the selected Tester Present request periodically while CAN measurement is running.",
                        );
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(
                            &mut diag.tester_present.subfunction,
                            TesterPresentSubfunction::Standard,
                            "3E 00",
                        );
                        ui.radio_value(
                            &mut diag.tester_present.subfunction,
                            TesterPresentSubfunction::SuppressPositiveResponse,
                            "3E 80",
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(
                            &mut diag.tester_present.addressing,
                            UdsAddressing::Physical,
                            "Physical",
                        );
                        ui.radio_value(
                            &mut diag.tester_present.addressing,
                            UdsAddressing::Functional,
                            "Functional",
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Interval:");
                        ui.add(
                            egui::DragValue::new(&mut diag.tester_present.interval_ms)
                                .range(1..=60_000)
                                .suffix(" ms"),
                        );
                    });
                });
            });
        });
        ui.add_space(4.0);
    });

    if diag.show_security_help {
        let mut open = diag.show_security_help;
        egui::Window::new("📖 UDS Security Access (0x27) Help")
            .open(&mut open)
            .resizable(true)
            .default_width(680.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                let is_dark = ui.visuals().dark_mode;
                let sig_color = if is_dark {
                    egui::Color32::from_rgb(130, 190, 255)
                } else {
                    egui::Color32::from_rgb(15, 85, 180)
                };
                let code_bg = if is_dark {
                    egui::Color32::from_gray(24)
                } else {
                    egui::Color32::from_gray(242)
                };
                let code_stroke = ui.visuals().widgets.noninteractive.bg_stroke;

                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        // =========================================================
                        // PART 1: MANUAL GUI WORKFLOW + INPUT FIELDS
                        // =========================================================
                        ui.heading("1. Manual GUI (CDD / UDS Panel)");
                        ui.add_space(4.0);
                        egui::Frame::group(ui.style())
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.label("Open the \"Security Access (0x27)\" section in the CDD/UDS view:");
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("• Configure the fields below, then click");
                                    ui.label(egui::RichText::new("Unlock ECU").strong());
                                    ui.label(".");
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("• Status line reports:");
                                    ui.label(egui::RichText::new("Unlocked").color(egui::Color32::from_rgb(80, 200, 120)));
                                    ui.label("/");
                                    ui.label(egui::RichText::new("Already unlocked").weak());
                                    ui.label("/");
                                    ui.label(egui::RichText::new("Failed").color(egui::Color32::from_rgb(235, 87, 87)));
                                    ui.label(".");
                                });

                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new("Panel Input Fields").strong());
                                ui.add_space(4.0);

                                let name_width = 120.0;
                                let desc_width = (ui.available_width() - name_width - 16.0).max(200.0);
                                egui::Grid::new("cdd_security_fields")
                                    .num_columns(2)
                                    .spacing([16.0, 8.0])
                                    .min_col_width(name_width)
                                    .max_col_width(desc_width)
                                    .striped(true)
                                    .show(ui, |ui| {
                                        let fields = [
                                            (
                                                "Provider",
                                                "VectorDll: use a Windows SeedKey DLL.\nPythonScript: use the active script's generate_key(seed, level, variant).",
                                            ),
                                            (
                                                "DLL path",
                                                "Path to the Vector SeedKey DLL (Windows only). Leave empty when using PythonScript.",
                                            ),
                                            (
                                                "Options",
                                                "Optional DLL options string passed to the provider (e.g. extra flags).",
                                            ),
                                            (
                                                "Variant",
                                                "ECU variant name passed to the provider (e.g. \"CommonDiagnostics\"). Defaults to empty.",
                                            ),
                                            (
                                                "Security level",
                                                "UDS 0x27 seed level (odd, 0x01..0x7D). Defined by the OEM/ECU, not fixed. CDD levels shown as hints.",
                                            ),
                                        ];

                                        for (field, desc) in fields {
                                            ui.label(egui::RichText::new(field).strong().monospace());
                                            ui.add(egui::Label::new(desc).wrap());
                                            ui.end_row();
                                        }
                                    });
                            });

                        ui.add_space(16.0);

                        // =========================================================
                        // PART 2: PYTHON SCRIPTING GLOBALS
                        // =========================================================
                        ui.heading("2. Python Scripting Globals");
                        ui.label(
                            egui::RichText::new("Available to Python scripts (including those run via the Control API):")
                                .weak(),
                        );
                        ui.add_space(4.0);
                        egui::Frame::group(ui.style())
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                let col_width = (ui.available_width() * 0.48).max(200.0);
                                egui::Grid::new("cdd_security_help")
                                    .num_columns(2)
                                    .spacing([16.0, 10.0])
                                    .min_col_width(col_width)
                                    .max_col_width(col_width)
                                    .striped(true)
                                    .show(ui, |ui| {
                                        let globals = [
                                            (
                                                "uds_security_unlock1(level, dll_path=None, variant=\"\")",
                                                "Full 0x27 exchange on Ch 1; returns the computed key as bytes.",
                                            ),
                                            (
                                                "uds_security_unlock2(level, dll_path=None, variant=\"\")",
                                                "Full 0x27 exchange on Ch 2; returns the computed key as bytes.",
                                            ),
                                            (
                                                "unlock_security(channel, level, dll_path=None, variant=\"\")",
                                                "Full 0x27 exchange on the given channel (1 or 2).",
                                            ),
                                            (
                                                "compute_seed_key_dll(dll_path, seed, level, variant=\"\", options=None)",
                                                "Compute a key from a seed using a Vector SeedKey DLL (Windows only).",
                                            ),
                                        ];

                                        for (sig, desc) in globals {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(sig)
                                                        .monospace()
                                                        .color(sig_color),
                                                )
                                                .wrap(),
                                            );
                                            ui.add(egui::Label::new(desc).wrap());
                                            ui.end_row();
                                        }
                                    });
                            });

                        ui.add_space(16.0);

                        // =========================================================
                        // PART 3: PYTHON EXAMPLES
                        // =========================================================
                        ui.heading("3. Script Examples");
                        ui.add_space(4.0);

                        let examples = [
                            (
                                "Vector DLL provider",
                                "key = unlock_security(1, 0x01, \"C:/path/to/SeedKey.dll\", \"CommonDiagnostics\")\nprint(\"unlocked, key =\", key.hex())",
                            ),
                            (
                                "Python script provider (active tab defines generate_key)",
                                "def generate_key(seed, level, variant):\n    mask = level & 0xFF\n    return bytes([b ^ mask for b in seed])\n\nkey = uds_security_unlock2(0x03, variant=\"CommonDiagnostics\")\nprint(\"unlocked, key =\", key.hex())",
                            ),
                            (
                                "Manual key computation",
                                "seed = [0x11, 0x22, 0x33]\nkey = compute_seed_key_dll(\"C:/path/to/SeedKey.dll\", seed, 0x01, \"CommonDiagnostics\")\nprint(\"key =\", key.hex())",
                            ),
                        ];

                        for (title, code) in examples {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(title).strong());
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("📋 Copy").clicked() {
                                        ui.ctx().copy_text(code.to_owned());
                                    }
                                });
                            });

                            egui::Frame::NONE
                                .fill(code_bg)
                                .stroke(code_stroke)
                                .corner_radius(6.0)
                                .inner_margin(10.0)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(code).monospace(),
                                        )
                                        .selectable(true),
                                    );
                                });
                        }
                        ui.add_space(8.0);
                    });
            });
        diag.show_security_help = open;
    }
}

fn render_loaded_cdd_status(diag: &mut DiagnosticsState, ui: &mut egui::Ui) {
    if let Some(name) = diag.cdd_file_name.clone() {
        ui.add_sized(
            [140.0, ui.spacing().interact_size.y],
            egui::Label::new(RichText::new(format!("📄 {name}")).color(AppColors::DBC_NAME))
                .truncate(),
        )
        .on_hover_text(&name);
        if ui
            .small_button("✕")
            .on_hover_text("Unload CDD and clear services")
            .clicked()
        {
            unload_cdd(diag);
        }
    } else {
        ui.label(
            RichText::new("No CDD")
                .color(AppColors::TEXT_MUTED)
                .italics(),
        );
    }
}

fn render_channel_selector(
    diag: &mut DiagnosticsState,
    can1_protocol: ChannelProtocol,
    can2_protocol: ChannelProtocol,
    ui: &mut egui::Ui,
) {
    ui.label("Channel:");
    egui::ComboBox::from_id_salt("diag_channel_combo")
        .selected_text(channel_label(
            diag.channel,
            if diag.channel == 1 {
                can1_protocol
            } else {
                can2_protocol
            },
        ))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut diag.channel, 1, channel_label(1, can1_protocol));
            ui.selectable_value(&mut diag.channel, 2, channel_label(2, can2_protocol));
        });
}

fn channel_label(channel: u8, protocol: ChannelProtocol) -> &'static str {
    match (channel, protocol) {
        (1, ChannelProtocol::Can) => "CAN 1 (Ch A)",
        (1, ChannelProtocol::Lin) => "LIN 1 (Ch A)",
        (2, ChannelProtocol::Can) => "CAN 2 (Ch B)",
        (_, ChannelProtocol::Lin) => "LIN 2 (Ch B)",
        _ => "CAN 2 (Ch B)",
    }
}

fn render_can_id_inputs(diag: &mut DiagnosticsState, ui: &mut egui::Ui) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label("Physical Req ID:");
            if ui
                .add(egui::TextEdit::singleline(&mut diag.req_id_input).desired_width(68.0))
                .changed()
            {
                diag.sync_ids_from_inputs();
            }
        });

        ui.horizontal(|ui| {
            ui.label("Resp ID:");
            if ui
                .add(egui::TextEdit::singleline(&mut diag.resp_id_input).desired_width(68.0))
                .changed()
            {
                diag.sync_ids_from_inputs();
            }
        });

        ui.horizontal(|ui| {
            ui.label("Functional Req ID:");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut diag.functional_req_id_input)
                        .desired_width(68.0),
                )
                .changed()
            {
                diag.sync_ids_from_inputs();
            }
        });
    });
}

fn load_cdd_with_dialog(diag: &mut DiagnosticsState, stats: &SharedStats) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Vector CANdelaStudio CDD", &["cdd", "xml"])
        .pick_file()
    else {
        return;
    };

    match CddDatabase::load_from_path(&path) {
        Ok(db) => diag.apply_cdd_database(db),
        Err(err) => stats.set_error(Some(format!("CDD load failed: {err}"))),
    }
}

fn unload_cdd(diag: &mut DiagnosticsState) {
    diag.clear_loaded_cdd();
}
