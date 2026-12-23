use eframe::egui::{self, RichText};

use crate::cdd::{CddDatabase, CddTransportConfig};
use crate::state::{ChannelProtocol, DiagnosticsState, SharedStats, UdsServiceEntry};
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
        ui.horizontal(|ui| {
            let load_label = if diag.cdd_file_name.is_some() {
                "📂 Replace .cdd"
            } else {
                "📂 Load .cdd"
            };
            if ui
                .button(load_label)
                .on_hover_text("One CDD per channel; loading another replaces this channel's CDD.")
                .clicked()
            {
                load_cdd_with_dialog(diag, stats);
            }

            render_loaded_cdd_status(diag, ui);

            ui.separator();

            render_channel_selector(diag, can1_protocol, can2_protocol, ui);

            ui.separator();

            render_can_id_inputs(diag, ui);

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
        ui.add_space(4.0);
    });
}

fn render_loaded_cdd_status(diag: &mut DiagnosticsState, ui: &mut egui::Ui) {
    if let Some(name) = diag.cdd_file_name.clone() {
        ui.label(RichText::new(format!("📄 {name}")).color(AppColors::DBC_NAME));
        if ui
            .small_button("✕")
            .on_hover_text("Unload CDD and clear services")
            .clicked()
        {
            unload_cdd(diag);
        }
    } else {
        ui.label(
            RichText::new("No .cdd loaded")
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
    ui.label("Req ID:");
    if ui
        .add(egui::TextEdit::singleline(&mut diag.req_id_input).desired_width(68.0))
        .changed()
    {
        diag.sync_ids_from_inputs();
    }

    ui.label("Resp ID:");
    if ui
        .add(egui::TextEdit::singleline(&mut diag.resp_id_input).desired_width(68.0))
        .changed()
    {
        diag.sync_ids_from_inputs();
    }
}

fn load_cdd_with_dialog(diag: &mut DiagnosticsState, stats: &SharedStats) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Vector CANdelaStudio CDD", &["cdd", "xml"])
        .pick_file()
    else {
        return;
    };

    match CddDatabase::load_from_path(&path) {
        Ok(db) => apply_loaded_cdd(diag, db),
        Err(err) => stats.set_error(Some(format!("CDD load failed: {err}"))),
    }
}

fn apply_loaded_cdd(diag: &mut DiagnosticsState, db: CddDatabase) {
    diag.transport = db.transport.clone();
    diag.transport.channel = diag.channel;
    diag.req_id = db.transport.req_can_id;
    diag.resp_id = db.transport.res_can_id;
    diag.req_id_input = format!("0x{:03X}", diag.req_id);
    diag.resp_id_input = format!("0x{:03X}", diag.resp_id);
    diag.is_fd = db.transport.use_can_fd;
    diag.sync_ids_from_inputs();

    let custom_services: Vec<UdsServiceEntry> =
        diag.services.drain(..).filter(|s| s.is_custom).collect();

    diag.services = db
        .services
        .iter()
        .map(|s| UdsServiceEntry {
            category: s.category.clone(),
            name: if s.shortcut_name.is_empty() {
                s.name.clone()
            } else {
                format!("{} [{}]", s.name, s.shortcut_name)
            },
            request_hex: s.pdu_hex(),
            description: s.description.clone(),
            status: None,
            is_custom: false,
        })
        .collect();
    diag.services.extend(custom_services);

    diag.selected_idx = 0;
    diag.custom_pdu_input = diag
        .services
        .first()
        .map(|first| first.request_hex.clone())
        .unwrap_or_default();

    diag.cdd_file_name = db.loaded_file_name;
    diag.cdd_file_path = db.loaded_file_path;
    diag.active_req_sid = None;
    diag.active_service_idx = None;
    diag.last_feedback = None;
}

fn unload_cdd(diag: &mut DiagnosticsState) {
    let channel = diag.channel;
    diag.cdd_file_name = None;
    diag.cdd_file_path = None;
    diag.services.retain(|s| s.is_custom);
    diag.selected_idx = 0;
    diag.search_query.clear();
    diag.custom_pdu_input = diag
        .services
        .first()
        .map(|first| first.request_hex.clone())
        .unwrap_or_default();
    diag.transport = CddTransportConfig::default();
    diag.transport.channel = channel;
    diag.transport.use_can_fd = diag.is_fd;
    diag.active_req_sid = None;
    diag.active_service_idx = None;
    diag.last_feedback = None;
}
