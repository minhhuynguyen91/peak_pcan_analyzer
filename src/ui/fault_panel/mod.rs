//! Fault & Error Injection popup window.
//!
//! Provides a dedicated, high-visibility disturber panel:
//! * master arm/bypass, emergency stop and telemetry counters,
//! * a rule builder with a TX Generator quick-pick and clickable hex byte
//!   selector,
//! * an active rules table with arm toggles, burst counters and
//!   Trigger Now / Duplicate / Delete actions,
//! * a live clean-vs-corrupted hex diff preview strip.

mod builder;
mod table;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use tokio::sync::mpsc;

use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::dbc::DbcDatabase;
use crate::state::{ConsoleLogEntry, ConsoleLogKind, SharedStats, WorkerCommand};
use crate::tx_generator::fault::{
    apply_fault_rules, channel_label, format_hex_bytes, FaultAction, FaultKind, FaultRule,
    FaultStore, InjectionDuration, OutboundCanFrame,
};

/// Selectable fault kinds, in the same order as the builder applies them.
pub(super) const KIND_OPTIONS: [&str; 7] = [
    "Corrupt CRC",
    "Freeze Counter",
    "Skip Counter",
    "DLC Mismatch",
    "Bit-Flip Mask",
    "Frame Drop / Mute",
    "Dual-Channel Bit Collision",
];

/// Counter bit-mask presets for Freeze / Skip rules.
pub(super) const BIT_MASK_OPTIONS: [(u8, &str); 3] = [
    (0x0F, "Low 4-bit 0x0F"),
    (0xF0, "High 4-bit 0xF0"),
    (0xFF, "Full Byte 0xFF"),
];

/// Hard safety cap for dual-channel bit-collision bursts to avoid accidentally
/// driving both transceivers into permanent Bus-Off.
pub(super) const MAX_COLLISION_SHOTS: u32 = 10;

/// Snapshot of one CAN Interactive Generator frame used by the target picker,
/// the clickable byte selector and the live preview.
#[derive(Clone, Debug)]
pub struct TxTarget {
    pub channel: u8,
    pub entry_index: usize,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub data: Vec<u8>,
    pub label: String,
    pub dbc_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetChoice {
    TxEntry { channel: u8, entry_index: usize },
    Manual,
}

#[derive(Clone, Debug)]
pub struct FaultDraft {
    pub target: TargetChoice,
    pub channel: u8,
    pub can_id_input: String,
    pub is_extended: bool,
    pub is_fd: bool,
    pub name: String,
    pub kind_index: usize,
    pub byte_index: usize,
    pub xor_mask_input: String,
    pub bit_mask_index: usize,
    pub counter_step: u8,
    pub forced_dlc: u8,
    pub mask_input: String,
    pub disturb_channel: u8,
    pub duration_index: usize,
    pub shot_count: u32,
    pub duration_ms: u64,
    pub error: String,
}

impl Default for FaultDraft {
    fn default() -> Self {
        Self {
            target: TargetChoice::Manual,
            channel: 1,
            can_id_input: "0x100".to_string(),
            is_extended: false,
            is_fd: true,
            name: String::new(),
            kind_index: 0,
            byte_index: 7,
            xor_mask_input: "FF".to_string(),
            bit_mask_index: 0,
            counter_step: 1,
            forced_dlc: 4,
            mask_input: "FF".to_string(),
            disturb_channel: 2,
            // Safe default: a short burst instead of a continuous fault.
            duration_index: 1,
            shot_count: 3,
            duration_ms: 500,
            error: String::new(),
        }
    }
}

/// `ViewportId` hash key for the Fault & Error Injection popup window.
pub const FAULT_VIEWPORT_ID: &str = "popup_fault_injector";

/// Request to open the Fault Injector window and pre-select a specific TX row
/// or CAN frame in the Rule Builder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaultTargetRequest {
    pub channel: u8,
    pub entry_index: Option<usize>,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
}

#[derive(Clone, Debug)]
pub struct FaultPanelUiState {
    pub draft: FaultDraft,
    pub selected_rule: Option<u64>,
}

impl Default for FaultPanelUiState {
    fn default() -> Self {
        Self {
            draft: FaultDraft::default(),
            selected_rule: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PreviewPayload {
    pub label: String,
    pub clean: Vec<u8>,
    pub corrupted: Vec<u8>,
    pub action_tag: String,
    pub dropped: bool,
}
pub(super) fn parse_hex_u8(input: &str) -> Result<u8, String> {
    let trimmed = input.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u8::from_str_radix(hex, 16).map_err(|_| format!("Invalid hex byte '{input}' (expected 00..FF)"))
}

pub(super) fn parse_hex_bytes_input(input: &str) -> Result<Vec<u8>, String> {
    let tokens: Vec<&str> = input.split_whitespace().filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return Err("Bit-flip mask cannot be empty (expected hex bytes, e.g. 'FF 01')".to_string());
    }
    tokens.into_iter().map(parse_hex_u8).collect()
}

fn parse_can_id_input(input: &str) -> Result<u32, String> {
    let trimmed = input.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let id = u32::from_str_radix(hex, 16)
        .map_err(|_| format!("Invalid CAN ID '{input}' (expected hex, e.g. 0x123)"))?;
    if id > 0x1FFF_FFFF {
        return Err("CAN ID must fit in 29 bits (maximum 0x1FFFFFFF)".to_string());
    }
    Ok(id)
}

pub(super) fn format_can_id(id: u32, is_extended: bool) -> String {
    if is_extended {
        format!("0x{id:08X}")
    } else {
        format!("0x{id:03X}")
    }
}

impl FaultDraft {
    pub(super) fn bit_mask(&self) -> u8 {
        BIT_MASK_OPTIONS
            .get(self.bit_mask_index)
            .map(|(mask, _)| *mask)
            .unwrap_or(0x0F)
    }

    pub(super) fn is_collision_kind(&self) -> bool {
        self.kind_index == 6
    }

    pub(super) fn sync_from_target(&mut self, target: &TxTarget) {
        self.target = TargetChoice::TxEntry {
            channel: target.channel,
            entry_index: target.entry_index,
        };
        self.channel = target.channel;
        self.can_id_input = format_can_id(target.id, target.is_extended);
        self.is_extended = target.is_extended;
        self.is_fd = target.is_fd;
        self.disturb_channel = if target.channel == 1 { 2 } else { 1 };
        let max_index = if target.data.is_empty() {
            if target.is_fd { 63 } else { 7 }
        } else {
            target.data.len().saturating_sub(1)
        };
        if self.byte_index > max_index {
            self.byte_index = max_index;
        }
        if self.name.trim().is_empty() {
            self.name = match &target.dbc_name {
                Some(name) => format!("{} ({name})", KIND_OPTIONS[self.kind_index.min(6)]),
                None => format!("{} {}", KIND_OPTIONS[self.kind_index.min(6)], target.label),
            };
        }
    }

    pub(super) fn apply_target_request(
        &mut self,
        request: &FaultTargetRequest,
        targets: &[TxTarget],
    ) {
        self.name.clear();
        self.error.clear();
        if let Some(entry_index) = request.entry_index {
            if let Some(target) = targets
                .iter()
                .find(|t| t.channel == request.channel && t.entry_index == entry_index)
            {
                self.sync_from_target(target);
                return;
            }
        }
        if let Some(target) = targets.iter().find(|t| {
            t.channel == request.channel
                && t.id == request.id
                && t.is_extended == request.is_extended
        }) {
            self.sync_from_target(target);
            return;
        }
        self.target = TargetChoice::Manual;
        self.channel = request.channel;
        self.can_id_input = format_can_id(request.id, request.is_extended);
        self.is_extended = request.is_extended;
        self.is_fd = request.is_fd;
        self.disturb_channel = if request.channel == 1 { 2 } else { 1 };
        let max_index = if request.is_fd { 63 } else { 7 };
        if self.byte_index > max_index {
            self.byte_index = max_index;
        }
    }

    pub(super) fn resolved_target<'a>(&self, targets: &'a [TxTarget]) -> Option<&'a TxTarget> {
        match &self.target {
            TargetChoice::TxEntry {
                channel,
                entry_index,
            } => targets
                .iter()
                .find(|t| t.channel == *channel && t.entry_index == *entry_index),
            TargetChoice::Manual => {
                let id = parse_can_id_input(&self.can_id_input).ok()?;
                targets.iter().find(|t| {
                    t.channel == self.channel && t.id == id && t.is_extended == self.is_extended
                })
            }
        }
    }

    pub(super) fn build_kind(&self) -> Result<FaultKind, String> {
        match self.kind_index {
            0 => Ok(FaultKind::CorruptCrc {
                byte_index: self.byte_index,
                xor_mask: parse_hex_u8(&self.xor_mask_input)?,
            }),
            1 => Ok(FaultKind::FreezeCounter {
                byte_index: self.byte_index,
                bit_mask: self.bit_mask(),
            }),
            2 => Ok(FaultKind::SkipCounter {
                byte_index: self.byte_index,
                bit_mask: self.bit_mask(),
                step: self.counter_step.max(1),
            }),
            3 => Ok(FaultKind::DlcMismatch {
                forced_dlc: self.forced_dlc,
            }),
            4 => Ok(FaultKind::PayloadXorMask {
                offset: self.byte_index,
                mask: parse_hex_bytes_input(&self.mask_input)?,
            }),
            5 => Ok(FaultKind::DropFrame),
            6 => Ok(FaultKind::DualChannelBitCollision {
                disturb_channel: if self.disturb_channel == 1 { 1 } else { 2 },
            }),
            _ => Err("Unknown fault type".to_string()),
        }
    }
    pub(super) fn build_duration(&self) -> InjectionDuration {
        if self.is_collision_kind() {
            let count = self.shot_count.clamp(1, MAX_COLLISION_SHOTS.max(1));
            return InjectionDuration::shot(count);
        }
        match self.duration_index {
            1 => InjectionDuration::shot(self.shot_count.clamp(1, 1_000)),
            2 => InjectionDuration::TimedMs {
                duration_ms: self.duration_ms.max(50),
            },
            _ => InjectionDuration::Continuous,
        }
    }

    pub(super) fn build_rule(&self, id: u64, targets: &[TxTarget]) -> Result<FaultRule, String> {
        let can_id = parse_can_id_input(&self.can_id_input)?;
        let mut kind = self.build_kind()?;
        let (max_len, frame) = match self.resolved_target(targets) {
            Some(target) => (
                if target.is_fd { 64usize } else { 8usize },
                OutboundCanFrame::new(
                    target.channel,
                    target.id,
                    target.is_extended,
                    target.is_fd,
                    target.data.clone(),
                ),
            ),
            None => (
                if self.is_fd { 64usize } else { 8usize },
                OutboundCanFrame::new(
                    self.channel,
                    can_id,
                    self.is_extended,
                    self.is_fd,
                    Vec::new(),
                ),
            ),
        };
        kind.clamp_for_frame(&frame);
        let kind = match kind {
            FaultKind::DlcMismatch { forced_dlc } => FaultKind::DlcMismatch {
                forced_dlc: forced_dlc.min(max_len as u8),
            },
            FaultKind::CorruptCrc {
                byte_index,
                xor_mask,
            } => FaultKind::CorruptCrc {
                byte_index: byte_index.min(max_len.saturating_sub(1)),
                xor_mask,
            },
            FaultKind::FreezeCounter {
                byte_index,
                bit_mask,
            } => FaultKind::FreezeCounter {
                byte_index: byte_index.min(max_len.saturating_sub(1)),
                bit_mask,
            },
            FaultKind::SkipCounter {
                byte_index,
                bit_mask,
                step,
            } => FaultKind::SkipCounter {
                byte_index: byte_index.min(max_len.saturating_sub(1)),
                bit_mask,
                step,
            },
            other => other,
        };
        let name = if self.name.trim().is_empty() {
            format!(
                "{} @ {}",
                kind.short_name(),
                format_can_id(can_id, self.is_extended)
            )
        } else {
            self.name.trim().to_string()
        };
        Ok(FaultRule::new(
            id,
            name,
            self.channel,
            can_id,
            self.is_extended,
            kind,
            self.build_duration(),
        ))
    }
}

/// Snapshots the CAN Interactive Generator frames for the target picker.
pub fn collect_targets(
    stats: &SharedStats,
    trace_ui: &std::sync::Mutex<TraceUiState>,
) -> Vec<TxTarget> {
    let Ok(tx_list) = stats.tx_list.lock() else {
        return Vec::new();
    };
    let ui_guard = trace_ui.lock().ok();
    let mut targets = Vec::new();
    for (channel, entries) in [
        (1u8, &tx_list.can1_entries),
        (2u8, &tx_list.can2_entries),
    ] {
        for (entry_index, entry) in entries.iter().enumerate() {
            let dbc_name = ui_guard.as_ref().and_then(|guard| {
                let dbc: &DbcDatabase = if channel == 1 {
                    &guard.dbc_can1
                } else {
                    &guard.dbc_can2
                };
                dbc.lookup_name(entry.id, entry.is_extended).map(str::to_string)
            });
            let id_text = format_can_id(entry.id, entry.is_extended);
            let label = match &dbc_name {
                Some(name) => format!("Ch {} · {} ({name})", channel_label(channel), id_text),
                None => format!("Ch {} · {}", channel_label(channel), id_text),
            };
            targets.push(TxTarget {
                channel,
                entry_index,
                id: entry.id,
                is_extended: entry.is_extended,
                is_fd: entry.is_fd,
                data: entry.payload_for_tx(),
                label,
                dbc_name,
            });
        }
    }
    targets
}
pub(super) fn build_preview(rule: &FaultRule, targets: &[TxTarget]) -> Option<PreviewPayload> {
    let target = targets.iter().find(|t| {
        t.channel == rule.channel
            && t.id == rule.target_can_id
            && t.is_extended == rule.is_extended
    })?;
    let mut frame = OutboundCanFrame::new(
        target.channel,
        target.id,
        target.is_extended,
        target.is_fd,
        target.data.clone(),
    )
    .with_brs(target.is_fd);
    let clean = frame.data.clone();
    let mut preview_rule = rule.clone();
    preview_rule.enabled = true;
    // Preview uses Continuous so the real rule's burst budget is never touched.
    preview_rule.duration = InjectionDuration::Continuous;
    preview_rule.runtime = Default::default();
    preview_rule.injected_count = 0;
    let action = apply_fault_rules(&mut frame, std::slice::from_mut(&mut preview_rule), 0);
    Some(PreviewPayload {
        label: format!("{} · {}", preview_rule.name, preview_rule.kind.describe()),
        clean,
        corrupted: frame.data.clone(),
        action_tag: action.tag().to_string(),
        dropped: matches!(action, FaultAction::Drop),
    })
}

pub(super) fn current_preview(
    ui_state: &FaultPanelUiState,
    targets: &[TxTarget],
    store: &FaultStore,
) -> Option<PreviewPayload> {
    if let Some(id) = ui_state.selected_rule {
        if let Some(rule) = store.find(id) {
            return build_preview(rule, targets);
        }
    }
    let rule = ui_state.draft.build_rule(0, targets).ok()?;
    build_preview(&rule, targets)
}

/// `Trigger Now`: transmits one faulted copy of the rule's target frame
/// immediately without arming the rule.
pub(super) fn trigger_rule_now(
    rule_id: u64,
    targets: &[TxTarget],
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    store: &mut FaultStore,
) {
    let Some(rule) = store.find(rule_id).cloned() else {
        return;
    };
    let Some(target) = targets.iter().find(|t| {
        t.channel == rule.channel
            && t.id == rule.target_can_id
            && t.is_extended == rule.is_extended
    }) else {
        stats.push_console_log(ConsoleLogEntry {
            timestamp_sec: stats.elapsed_sec(),
            kind: ConsoleLogKind::FaultInjection,
            source: "[FAULT] Trigger Now".to_string(),
            message: format!(
                "Trigger Now skipped: target {} is not in the CAN Interactive Generator.",
                rule.target_label()
            ),
        });
        return;
    };
    let mut frame = OutboundCanFrame::new(
        target.channel,
        target.id,
        target.is_extended,
        target.is_fd,
        target.data.clone(),
    )
    .with_brs(target.is_fd);
    let original_hex = frame.data_hex();
    let mut one_shot = rule.clone();
    one_shot.enabled = true;
    one_shot.duration = InjectionDuration::shot(1);
    one_shot.runtime = Default::default();
    one_shot.injected_count = 0;
    let action = apply_fault_rules(
        &mut frame,
        std::slice::from_mut(&mut one_shot),
        crate::tx_generator::fault::now_ms(),
    );
    let injected = action.is_injected();
    let mut frames: Vec<OutboundCanFrame> = Vec::new();
    match &action {
        FaultAction::PassUnmodified | FaultAction::SendMutated => frames.push(frame.clone()),
        FaultAction::Drop => {}
        FaultAction::SendWithCollision { collision_frame } => {
            frames.push(frame.clone());
            frames.push(collision_frame.clone());
        }
    }
    for tx in &frames {
        let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
            channel: tx.channel,
            id: tx.can_id,
            is_extended: tx.is_extended,
            is_fd: tx.is_fd,
            brs: tx.brs,
            data: tx.data.clone(),
        });
    }
    if injected {
        if let Some(stored) = store.find_mut(rule_id) {
            stored.injected_count = stored.injected_count.saturating_add(1);
        }
        store.total_injected = store.total_injected.saturating_add(1);
    }
    stats.push_console_log(ConsoleLogEntry {
        timestamp_sec: stats.elapsed_sec(),
        kind: ConsoleLogKind::FaultInjection,
        source: format!("[FAULT] Trigger Ch {}", channel_label(rule.channel)),
        message: format!(
            "{} · {} · payload {} -> {} · {} frame(s) queued ({})",
            rule.name,
            rule.kind.describe(),
            original_hex,
            frame.data_hex(),
            frames.len(),
            action.tag()
        ),
    });
}
/// Renders the dedicated Fault Injector popup window when open.
pub fn render_fault_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    if !app.show_fault_panel {
        return;
    }
    let stats = Arc::clone(&app.stats);
    let trace_ui = Arc::clone(&app.trace_ui);
    let cmd_tx = app.cmd_tx.clone();
    let dark_mode = app.dark_mode;
    let is_open = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let viewport_is_open = Arc::clone(&is_open);
    let pending_target = Arc::new(std::sync::Mutex::new(app.pending_fault_target.take()));
    let pending_target_cb = Arc::clone(&pending_target);
    let focus_requested = std::mem::take(&mut app.focus_fault_panel);

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(FAULT_VIEWPORT_ID),
        egui::ViewportBuilder::default()
            .with_title("Fault & Error Injection — CAN Protocol / Physical Disturber")
            .with_inner_size([1140.0, 720.0])
            .with_min_inner_size([880.0, 560.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);
            if popup_ctx.input(|i| i.viewport().close_requested()) {
                viewport_is_open.store(false, Ordering::Relaxed);
                return;
            }
            if focus_requested {
                popup_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if stats.is_running.load(Ordering::Relaxed) || stats.fault_active_count() > 0 {
                popup_ctx.request_repaint_after(Duration::from_millis(100));
            }

            let targets = collect_targets(&stats, &trace_ui);
            let state_id = egui::Id::new("fault_panel_ui_state");
            let mut ui_state = popup_ctx
                .data(|d| d.get_temp::<FaultPanelUiState>(state_id))
                .unwrap_or_default();

            if let Ok(mut pending) = pending_target_cb.lock() {
                if let Some(request) = pending.take() {
                    ui_state.draft.apply_target_request(&request, &targets);
                    ui_state.selected_rule = None;
                }
            }

            let Ok(mut store) = stats.faults.lock() else {
                return;
            };

            egui::TopBottomPanel::top("fault_master_bar").show(popup_ctx, |ui| {
                render_master_bar(ui, &mut store, &stats, dark_mode);
            });

            let preview = current_preview(&ui_state, &targets, &store);
            egui::TopBottomPanel::bottom("fault_preview_strip").show(popup_ctx, |ui| {
                table::render_preview_strip(ui, preview.as_ref(), dark_mode);
            });

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("fault_panel_body_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.columns(2, |cols| {
                            builder::render_builder(
                                &mut cols[0],
                                &mut ui_state,
                                &targets,
                                &mut store,
                                dark_mode,
                            );
                            table::render_rules_table(
                                &mut cols[1],
                                &mut ui_state,
                                &targets,
                                &mut store,
                                &cmd_tx,
                                &stats,
                                dark_mode,
                            );
                        });
                    });
            });

            drop(store);
            popup_ctx.data_mut(|d| d.insert_temp(state_id, ui_state));
        },
    );

    app.show_fault_panel = is_open.load(Ordering::Relaxed);
}

fn render_master_bar(
    ui: &mut egui::Ui,
    store: &mut FaultStore,
    stats: &SharedStats,
    dark_mode: bool,
) {
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let mut master = store.master_enabled;
        let master_label = if master {
            RichText::new("⚡ Master Arm: ON")
                .strong()
                .color(Color32::from_rgb(255, 183, 77))
        } else {
            RichText::new("🔇 Master Bypass: OFF").strong()
        };
        if ui
            .toggle_value(&mut master, master_label)
            .on_hover_text("Bypass every fault rule without disarming them")
            .changed()
        {
            store.master_enabled = master;
        }

        let active = store.active_count();
        let active_color = if active > 0 {
            Color32::from_rgb(255, 183, 77)
        } else {
            AppColors::text_muted(dark_mode)
        };
        ui.label(
            RichText::new(format!("⚠ {active} Active"))
                .strong()
                .color(active_color),
        );
        ui.separator();
        ui.label(
            RichText::new(format!("Corrupted TX frames: {}", store.total_injected))
                .monospace()
                .color(AppColors::text_primary(dark_mode)),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let stop_btn = egui::Button::new(
                RichText::new("🛑 Emergency Stop All Faults")
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(AppColors::stop_red(dark_mode))
            .corner_radius(egui::CornerRadius::same(5));
            if ui
                .add_enabled(active > 0, stop_btn)
                .on_hover_text("Disarm every fault rule immediately")
                .clicked()
            {
                let disarmed = store.stop_all();
                stats.push_console_log(ConsoleLogEntry {
                    timestamp_sec: stats.elapsed_sec(),
                    kind: ConsoleLogKind::FaultInjection,
                    source: "[FAULT] Master".to_string(),
                    message: format!("Emergency stop engaged: {disarmed} rule(s) disarmed."),
                });
            }
        });
    });
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_target() -> TxTarget {
        TxTarget {
            channel: 1,
            entry_index: 0,
            id: 0x123,
            is_extended: false,
            is_fd: false,
            data: vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0xC0],
            label: "Ch A · 0x123".to_string(),
            dbc_name: Some("EngineData".to_string()),
        }
    }

    #[test]
    fn draft_builds_clamped_crc_rule_and_preview_highlights_changed_byte() {
        let targets = vec![sample_target()];
        let mut draft = FaultDraft::default();
        draft.sync_from_target(&targets[0]);
        draft.byte_index = 99; // will be clamped to byte 7
        draft.xor_mask_input = "FF".to_string();
        draft.duration_index = 1;
        draft.shot_count = 3;

        let rule = draft.build_rule(5, &targets).unwrap();
        assert_eq!(rule.id, 5);
        assert_eq!(rule.kind, FaultKind::CorruptCrc { byte_index: 7, xor_mask: 0xFF });
        assert_eq!(rule.duration, InjectionDuration::shot(3));
        assert!(!rule.enabled, "builder drafts start disarmed");

        let preview = build_preview(&rule, &targets).unwrap();
        assert_eq!(preview.action_tag, "MUTATED");
        assert_eq!(preview.clean, vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0xC0]);
        assert_eq!(preview.corrupted[7], 0xC0 ^ 0xFF);
        assert_eq!(&preview.corrupted[..7], &preview.clean[..7]);
        assert!(!preview.dropped);
    }

    #[test]
    fn draft_validation_rejects_bad_hex_and_caps_collision_burst() {
        let targets = vec![sample_target()];
        let mut draft = FaultDraft::default();
        draft.sync_from_target(&targets[0]);
        draft.xor_mask_input = "ZZ".to_string();
        assert!(draft.build_rule(1, &targets).is_err());

        draft.xor_mask_input = "01".to_string();
        draft.kind_index = 6;
        draft.disturb_channel = 2;
        draft.shot_count = 500;
        draft.duration_index = 0;
        let rule = draft.build_rule(2, &targets).unwrap();
        assert_eq!(
            rule.kind,
            FaultKind::DualChannelBitCollision { disturb_channel: 2 }
        );
        assert_eq!(rule.duration, InjectionDuration::shot(MAX_COLLISION_SHOTS));

        let preview = build_preview(&rule, &targets).unwrap();
        assert_eq!(preview.action_tag, "COLLISION");
    }

    #[test]
    fn draft_drop_frame_preview_marks_frame_suppressed() {
        let targets = vec![sample_target()];
        let mut draft = FaultDraft::default();
        draft.sync_from_target(&targets[0]);
        draft.kind_index = 5;
        let rule = draft.build_rule(3, &targets).unwrap();
        assert_eq!(rule.kind, FaultKind::DropFrame);
        let preview = build_preview(&rule, &targets).unwrap();
        assert_eq!(preview.action_tag, "DROP");
        assert!(preview.dropped);
    }
}




