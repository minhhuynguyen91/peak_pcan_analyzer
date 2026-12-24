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
