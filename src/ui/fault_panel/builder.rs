use eframe::egui::{self, Color32, RichText};

use super::{
    add_target_to_tx_gen, channel_label, filter_targets, FaultDraft, FaultPanelUiState, FaultStore,
    FaultTargetOption, TargetChoice, TargetSource, BIT_MASK_OPTIONS, KIND_OPTIONS,
    MAX_COLLISION_SHOTS,
};
use crate::state::SharedStats;
use crate::ui::theme::AppColors;

fn on_kind_changed(draft: &mut FaultDraft, resolved: Option<&FaultTargetOption>) {
    match draft.kind_index {
        0..=2 => {
            if let Some(target) = resolved {
                draft.apply_detected_offsets(target);
            }
        }
        3 => {
            let max_len = if draft.is_fd { 64 } else { 8 };
            draft.forced_dlc = draft.forced_dlc.clamp(1, max_len);
        }
        6 => {
            draft.disturb_channel = if draft.channel == 1 { 2 } else { 1 };
            draft.duration_index = 1;
            draft.shot_count = draft.shot_count.clamp(1, MAX_COLLISION_SHOTS);
        }
        _ => {}
    }
    draft.error.clear();
}

/// Clickable hex preview: clicking a byte selects it as the fault byte target.
fn hex_byte_picker(
    ui: &mut egui::Ui,
    data: &[u8],
    byte_signals: &[Vec<String>],
    selected: usize,
    dark_mode: bool,
    on_pick: &mut dyn FnMut(usize),
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Payload:")
                .monospace()
                .small()
                .color(AppColors::text_muted(dark_mode)),
        );
        if data.is_empty() {
            ui.label(
                RichText::new("(no frame selected — pick a TX Gen or DBC target above)")
                    .small()
                    .italics()
                    .color(AppColors::text_muted(dark_mode)),
            );
            return;
        }
        for (index, byte) in data.iter().enumerate() {
            let is_selected = index == selected;
            let mut label = RichText::new(format!("{byte:02X}")).monospace();
            if is_selected {
                label = label.strong().color(Color32::from_rgb(24, 26, 31));
            }
            let fill = if is_selected {
                Color32::from_rgb(255, 183, 77)
            } else {
                AppColors::bg_elevated(dark_mode)
            };
            let button = egui::Button::new(label)
                .fill(fill)
                .corner_radius(egui::CornerRadius::same(3));
            let hover = match byte_signals.get(index) {
                Some(sigs) if !sigs.is_empty() => format!(
                    "Byte {index} = 0x{byte:02X} ({byte}) — click to target\nSignals: {}",
                    sigs.join(", ")
                ),
                _ => format!("Byte {index} = 0x{byte:02X} ({byte}) — click to target"),
            };
            if ui.add(button).on_hover_text(hover).clicked() {
                on_pick(index);
            }
        }
    });
}

pub(super) fn render_builder(
    ui: &mut egui::Ui,
    ui_state: &mut FaultPanelUiState,
    targets: &[FaultTargetOption],
    store: &mut FaultStore,
    stats: &SharedStats,
    dark_mode: bool,
    is_simulation: bool,
) {
    let FaultPanelUiState {
        draft,
        selected_rule,
    } = ui_state;

    ui.add_space(4.0);
    ui.label(
        RichText::new("RULE BUILDER")
            .strong()
            .color(AppColors::text_muted(dark_mode)),
    );
    ui.add_space(4.0);

    // Clear the search auto-focus latch whenever the Target popup closes so the
    // search box grabs keyboard focus the next time the dropdown opens.
    let search_autofocus_id = egui::Id::new("fault_target_search_autofocus");
    let target_combo_id = ui.make_persistent_id("fault_target_combo");
    if !egui::ComboBox::is_open(ui.ctx(), target_combo_id) {
        ui.memory_mut(|memory| memory.data.remove::<bool>(search_autofocus_id));
    }

    // ── Channel selector: drives the channel-scoped Target list below ──────
    ui.horizontal_wrapped(|ui| {
        ui.label("Channel:");
        let mut next_channel = draft.channel;
        ui.selectable_value(&mut next_channel, 1, "Ch A");
        ui.selectable_value(&mut next_channel, 2, "Ch B");
        if next_channel != draft.channel {
            draft.set_channel(next_channel);
            draft.error.clear();
        }
    });

    // ── Target selector (channel-scoped TX Generator + DBC / ARXML) ────────
    ui.horizontal_wrapped(|ui| {
        ui.label("Target:");
        let selected_text = draft.target_button_label(targets);
        egui::ComboBox::from_id_salt("fault_target_combo")
            .selected_text(selected_text)
            .width(290.0)
            .height(340.0)
            .show_ui(ui, |ui| {
                let search_id = ui.make_persistent_id("fault_target_search");
                let autofocus_done = ui.memory(|memory| {
                    memory
                        .data
                        .get_temp::<bool>(search_autofocus_id)
                        .unwrap_or(false)
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("🔍").small());
                    let search_response = ui.add(
                        egui::TextEdit::singleline(&mut draft.target_search)
                            .id(search_id)
                            .hint_text("Search message name or 0xID...")
                            .desired_width(200.0),
                    );
                    if !autofocus_done {
                        search_response.request_focus();
                        ui.memory_mut(|memory| memory.data.insert_temp(search_autofocus_id, true));
                    }
                    if !draft.target_search.is_empty()
                        && ui.small_button("×").on_hover_text("Clear search").clicked()
                    {
                        draft.target_search.clear();
                        search_response.request_focus();
                    }
                });
                ui.separator();

                // Manual hex ID stays pinned at the top of the list.
                if ui
                    .selectable_label(draft.target == TargetChoice::Manual, "Manual hex ID…")
                    .clicked()
                {
                    draft.target = TargetChoice::Manual;
                }

                let channel_char = channel_label(draft.channel);
                let filtered = filter_targets(targets, draft.channel, &draft.target_search);
                let tx_targets: Vec<&FaultTargetOption> = filtered
                    .iter()
                    .copied()
                    .filter(|t| matches!(t.source, TargetSource::TxGenerator { .. }))
                    .collect();
                let dbc_targets: Vec<&FaultTargetOption> = filtered
                    .iter()
                    .copied()
                    .filter(|t| matches!(t.source, TargetSource::DbcDatabase { .. }))
                    .collect();
                if !tx_targets.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("TX GENERATOR (Ch {channel_char})"))
                            .small()
                            .strong()
                            .color(AppColors::text_muted(dark_mode)),
                    );
                    for target in &tx_targets {
                        let TargetSource::TxGenerator { tx_index } = target.source else {
                            continue;
                        };
                        let is_selected = draft.target
                            == TargetChoice::TxEntry {
                                channel: target.channel,
                                entry_index: tx_index,
                            };
                        if ui.selectable_label(is_selected, &target.label).clicked() {
                            draft.name.clear();
                            draft.sync_from_target(target);
                        }
                    }
                }

                if !dbc_targets.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "DBC DATABASE (Ch {channel_char}) ({})",
                            dbc_targets.len()
                        ))
                        .small()
                        .strong()
                        .color(AppColors::text_muted(dark_mode)),
                    );
                    for target in &dbc_targets {
                        let is_selected = draft.target
                            == TargetChoice::DbcMessage {
                                channel: target.channel,
                                can_id: target.can_id,
                                is_extended: target.is_extended,
                            };
                        if ui.selectable_label(is_selected, &target.label).clicked() {
                            draft.name.clear();
                            draft.sync_from_target(target);
                        }
                    }
                }

                if tx_targets.is_empty() && dbc_targets.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("No matching messages on Ch {channel_char}"))
                            .small()
                            .italics()
                            .color(AppColors::text_muted(dark_mode)),
                    );
                }
            });
    });

    // Quick-action banner when targeting a DBC message not yet in TX Generator.
    if let Some(target) = draft.resolved_target(targets) {
        let in_tx_gen = targets.iter().any(|t| {
            matches!(t.source, TargetSource::TxGenerator { .. })
                && t.channel == target.channel
                && t.can_id == target.can_id
                && t.is_extended == target.is_extended
        });
        if !in_tx_gen {
            let target_clone = target.clone();
            egui::Frame::group(ui.style())
                .fill(AppColors::bg_elevated(dark_mode))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(
                                "Message not in TX Generator yet — faults apply when this ID is transmitted.",
                            )
                            .small()
                            .color(AppColors::text_muted(dark_mode)),
                        );
                        if ui
                            .small_button("+ Add to TX Gen")
                            .on_hover_text(
                                "Insert this DBC message into the CAN Interactive Generator with its default payload",
                            )
                            .clicked()
                        {
                            if let Some(new_idx) = add_target_to_tx_gen(&target_clone, stats) {
                                draft.target = TargetChoice::TxEntry {
                                    channel: target_clone.channel,
                                    entry_index: new_idx,
                                };
                            }
                        }
                    });
                });
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("ID:");
        if ui
            .add(
                egui::TextEdit::singleline(&mut draft.can_id_input)
                    .desired_width(88.0)
                    .font(egui::TextStyle::Monospace),
            )
            .changed()
        {
            draft.target = TargetChoice::Manual;
        }
        if ui.checkbox(&mut draft.is_extended, "Ext").changed() {
            draft.target = TargetChoice::Manual;
        }
        if ui.checkbox(&mut draft.is_fd, "CAN FD").changed() {
            draft.target = TargetChoice::Manual;
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Name:");
        ui.add(
            egui::TextEdit::singleline(&mut draft.name)
                .hint_text("Auto: <Fault> @ 0xID")
                .desired_width(240.0),
        );
    });
    ui.separator();
    // ── Fault type selector ─────────────────────────────────────────────────
    ui.horizontal_wrapped(|ui| {
        ui.label("Fault type:");
        let selected = KIND_OPTIONS
            .get(draft.kind_index)
            .copied()
            .unwrap_or(KIND_OPTIONS[0]);
        egui::ComboBox::from_id_salt("fault_kind_combo")
            .selected_text(selected)
            .width(220.0)
            .show_ui(ui, |ui| {
                for (index, label) in KIND_OPTIONS.iter().enumerate() {
                    let hardware_only = is_simulation && index == 6;
                    let response = ui.add_enabled(
                        !hardware_only,
                        egui::SelectableLabel::new(draft.kind_index == index, *label),
                    );
                    if hardware_only {
                        response.clone().on_disabled_hover_text(
                            "Physical/electrical fault injection is hardware-only and not available in simulation",
                        );
                    }
                    if response.clicked() && !hardware_only {
                        draft.kind_index = index;
                        let resolved = draft.resolved_target(targets);
                        on_kind_changed(draft, resolved);
                    }
                }
            });
    });
    ui.add_space(4.0);

    let resolved = draft.resolved_target(targets);
    let frame_data: Vec<u8> = resolved
        .map(|target| target.sample_payload.clone())
        .unwrap_or_else(|| draft.preview_payload.clone());
    let byte_signals: &[Vec<String>] = resolved
        .map(|target| target.byte_signals.as_slice())
        .unwrap_or(&[]);
    let max_len: usize = if draft.is_fd { 64 } else { 8 };
    render_kind_form(ui, draft, &frame_data, byte_signals, max_len, dark_mode);

    ui.separator();
    render_duration_form(ui, draft, dark_mode);

    if !draft.error.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("⚠ {}", draft.error))
                .strong()
                .color(AppColors::stop_coral(dark_mode)),
        );
    }
    ui.add_space(8.0);
    let add_clicked = ui
        .add(
            egui::Button::new(RichText::new("➕ Add Rule").strong())
                .corner_radius(egui::CornerRadius::same(5)),
        )
        .clicked();
    if add_clicked {
        match draft.build_rule(0, targets) {
            Ok(mut rule) => {
                let id = store.allocate_id();
                rule.id = id;
                // New rules always start disarmed; arm them from the table.
                rule.disarm();
                rule.injected_count = 0;
                store.rules.push(rule);
                *selected_rule = Some(id);
                draft.error.clear();
            }
            Err(error) => draft.error = error,
        }
    }
    ui.label(
        RichText::new("New rules start disarmed — arm them in the Active Rules table.")
            .small()
            .color(AppColors::text_muted(dark_mode)),
    );
}

fn render_kind_form(
    ui: &mut egui::Ui,
    draft: &mut FaultDraft,
    frame_data: &[u8],
    byte_signals: &[Vec<String>],
    max_len: usize,
    dark_mode: bool,
) {
    let max_index = max_len.saturating_sub(1);
    let muted = AppColors::text_muted(dark_mode);
    match draft.kind_index {
        0 => {
            ui.horizontal_wrapped(|ui| {
                ui.label("CRC byte offset:");
                ui.add(egui::DragValue::new(&mut draft.byte_index).range(0..=max_index));
                ui.label("XOR mask (hex):");
                ui.add(
                    egui::TextEdit::singleline(&mut draft.xor_mask_input)
                        .desired_width(56.0)
                        .font(egui::TextStyle::Monospace),
                );
                if ui.button("Invert (0xFF)").clicked() {
                    draft.xor_mask_input = "FF".to_string();
                }
                if ui.button("Single-Bit Flip (0x01)").clicked() {
                    draft.xor_mask_input = "01".to_string();
                }
            });
            let selected = draft.byte_index;
            hex_byte_picker(
                ui,
                frame_data,
                byte_signals,
                selected,
                dark_mode,
                &mut |index| draft.byte_index = index,
            );
        }
        1 => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Counter byte offset:");
                ui.add(egui::DragValue::new(&mut draft.byte_index).range(0..=max_index));
                render_bit_mask_combo(ui, draft);
            });
            let selected = draft.byte_index;
            hex_byte_picker(
                ui,
                frame_data,
                byte_signals,
                selected,
                dark_mode,
                &mut |index| draft.byte_index = index,
            );
            ui.label(
                RichText::new("Locks the selected nibble/byte to its value at arming time.")
                    .small()
                    .color(muted),
            );
        }
        2 => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Counter byte offset:");
                ui.add(egui::DragValue::new(&mut draft.byte_index).range(0..=max_index));
                render_bit_mask_combo(ui, draft);
                ui.label("Step:");
                let max_step = match draft.bit_mask() {
                    0xFF => 255,
                    _ => 15,
                };
                ui.add(egui::DragValue::new(&mut draft.counter_step).range(1..=max_step));
            });
            let selected = draft.byte_index;
            hex_byte_picker(
                ui,
                frame_data,
                byte_signals,
                selected,
                dark_mode,
                &mut |index| draft.byte_index = index,
            );
            ui.label(
                RichText::new("Adds +Step to the selected counter field instead of +1.")
                    .small()
                    .color(muted),
            );
        }
        3 => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Forced payload length:");
                ui.add(egui::Slider::new(&mut draft.forced_dlc, 0..=max_len as u8).text("bytes"));
            });
            ui.label(
                RichText::new(format!(
                    "Classic CAN is capped at 8 bytes, CAN FD at 64. Current target payload: {} byte(s).",
                    frame_data.len()
                ))
                .small()
                .color(muted),
            );
        }
        4 => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Offset:");
                ui.add(egui::DragValue::new(&mut draft.byte_index).range(0..=max_index));
                ui.label("Mask (hex bytes):");
                ui.add(
                    egui::TextEdit::singleline(&mut draft.mask_input)
                        .hint_text("FF 01")
                        .desired_width(140.0)
                        .font(egui::TextStyle::Monospace),
                );
            });
            let selected = draft.byte_index;
            hex_byte_picker(
                ui,
                frame_data,
                byte_signals,
                selected,
                dark_mode,
                &mut |index| draft.byte_index = index,
            );
        }
        5 => {
            ui.label(
                RichText::new(
                    "Suppresses the frame completely — simulates ECU node loss / message timeout (e.g. DTC U0100, lost communication).",
                )
                .small()
                .color(muted),
            );
        }
        6 => {
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(90, 45, 20))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "⚠ Channel A and Channel B must be wired to the same physical CAN bus. The valid frame goes out on the target channel while an inverted-payload copy is sent on the disturb channel to force a real Bit Error / Bus-Off.",
                        )
                        .small()
                        .color(Color32::WHITE),
                    );
                });
            ui.horizontal_wrapped(|ui| {
                ui.label("Disturb channel:");
                ui.selectable_value(&mut draft.disturb_channel, 1, "Ch A");
                ui.selectable_value(&mut draft.disturb_channel, 2, "Ch B");
            });
        }
        _ => {}
    }
}
fn render_bit_mask_combo(ui: &mut egui::Ui, draft: &mut FaultDraft) {
    ui.label("Bits:");
    let current = BIT_MASK_OPTIONS
        .get(draft.bit_mask_index)
        .map(|(_, label)| *label)
        .unwrap_or(BIT_MASK_OPTIONS[0].1);
    egui::ComboBox::from_id_salt("fault_bitmask_combo")
        .selected_text(current)
        .width(150.0)
        .show_ui(ui, |ui| {
            for (index, (_, label)) in BIT_MASK_OPTIONS.iter().enumerate() {
                ui.selectable_value(&mut draft.bit_mask_index, index, *label);
            }
        });
}

fn render_duration_form(ui: &mut egui::Ui, draft: &mut FaultDraft, dark_mode: bool) {
    let muted = AppColors::text_muted(dark_mode);
    ui.label(RichText::new("DURATION MODE").strong().small().color(muted));
    if draft.is_collision_kind() {
        ui.horizontal_wrapped(|ui| {
            ui.label("Burst shots (safety capped):");
            ui.add(egui::DragValue::new(&mut draft.shot_count).range(1..=MAX_COLLISION_SHOTS));
        });
        ui.label(
            RichText::new(
                "Dual-channel bit collisions are limited to a short burst so the bus does not go permanently Bus-Off.",
            )
            .small()
            .color(muted),
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut draft.duration_index, 0, "Continuous");
        ui.selectable_value(&mut draft.duration_index, 1, "Next N Frames");
        ui.selectable_value(&mut draft.duration_index, 2, "Timed Burst (ms)");
    });
    match draft.duration_index {
        1 => {
            ui.horizontal(|ui| {
                ui.label("Shots:");
                ui.add(egui::DragValue::new(&mut draft.shot_count).range(1..=1_000));
            });
        }
        2 => {
            ui.horizontal(|ui| {
                ui.label("Duration (ms):");
                ui.add(egui::DragValue::new(&mut draft.duration_ms).range(50..=60_000));
            });
        }
        _ => {
            ui.label(
                RichText::new("Runs until manually disarmed or Emergency Stop.")
                    .small()
                    .color(muted),
            );
        }
    }
}
