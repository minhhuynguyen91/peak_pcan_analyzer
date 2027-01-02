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

use super::simulation::SimulationGeneratorHandle;
use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::dbc::{pack_signal_bits, DbcDatabase, DbcMessage, DbcMessageSignal};
use crate::state::{ConsoleLogEntry, ConsoleLogKind, SharedStats, WorkerCommand};
use crate::tx_generator::fault::{
    apply_fault_rules, channel_label, format_hex_bytes, FaultAction, FaultKind, FaultRule,
    FaultStore, InjectionDuration, OutboundCanFrame,
};
use crate::tx_generator::TxMessageEntry;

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

/// Origin of a selectable target in the Fault Injector Rule Builder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetSource {
    TxGenerator { tx_index: usize },
    DbcDatabase { db_name: String },
}

/// Unified target entry from either the CAN Interactive Generator or a loaded
/// DBC / ARXML database.
#[derive(Clone, Debug)]
pub struct FaultTargetOption {
    pub source: TargetSource,
    pub channel: u8,
    pub can_id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub dlc: u8,
    pub message_name: String,
    pub label: String,
    pub sample_payload: Vec<u8>,
    pub detected_crc_byte: Option<usize>,
    pub detected_counter: Option<(usize, u8)>,
    pub byte_signals: Vec<Vec<String>>,
    pub cycle_time_ms: Option<u64>,
}

/// Result of scanning a DBC/ARXML message's signals for CRC, rolling counter,
/// per-byte signal names, and default payload bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectedDbcSignals {
    pub detected_crc_byte: Option<usize>,
    pub detected_counter: Option<(usize, u8)>,
    pub sample_payload: Vec<u8>,
    pub byte_signals: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetChoice {
    TxEntry {
        channel: u8,
        entry_index: usize,
    },
    DbcMessage {
        channel: u8,
        can_id: u32,
        is_extended: bool,
    },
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
    pub preview_payload: Vec<u8>,
    pub target_search: String,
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
            preview_payload: Vec::new(),
            target_search: String::new(),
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

    pub(super) fn set_bit_mask(&mut self, mask: u8) {
        self.bit_mask_index = match mask {
            0xF0 => 1,
            0xFF => 2,
            _ if mask > 0x0F && mask != 0xFF => 1,
            _ => 0,
        };
    }

    pub(super) fn is_collision_kind(&self) -> bool {
        self.kind_index == 6
    }

    /// Switches the active channel and keeps the Rule Builder consistent:
    /// clears the target search and resets a previously selected target that
    /// belongs to the other channel back to Manual, so the Target label can
    /// never show a stale `Ch B · …` prefix while Ch A is selected.
    pub(super) fn set_channel(&mut self, channel: u8) {
        let channel = if channel == 2 { 2 } else { 1 };
        if self.channel == channel {
            return;
        }
        self.channel = channel;
        self.target_search.clear();
        let target_channel = match &self.target {
            TargetChoice::TxEntry { channel, .. } | TargetChoice::DbcMessage { channel, .. } => {
                Some(*channel)
            }
            TargetChoice::Manual => None,
        };
        if target_channel.is_some_and(|previous| previous != channel) {
            self.target = TargetChoice::Manual;
        }
        // The sample payload came from a target on the previous channel; drop
        // it so the preview strip never shows stale bytes from the other bus.
        self.preview_payload.clear();
        if self.is_collision_kind() {
            self.disturb_channel = if channel == 1 { 2 } else { 1 };
        }
    }

    /// Channel-scoped label shown on the Target picker button, e.g.
    /// `0x599 (CHM_Status)` or `Manual · 0x599`.
    pub(super) fn target_button_label(&self, targets: &[FaultTargetOption]) -> String {
        match self.resolved_target(targets) {
            Some(target) if target.channel == self.channel => {
                let id_text = format_can_id(target.can_id, target.is_extended);
                if target.message_name.is_empty() {
                    id_text
                } else {
                    format!("{id_text} ({})", target.message_name)
                }
            }
            _ => format!("Manual · {}", self.can_id_input),
        }
    }

    pub(super) fn apply_detected_offsets(&mut self, target: &FaultTargetOption) {
        match self.kind_index {
            0 => {
                if let Some(crc_byte) = target.detected_crc_byte {
                    self.byte_index = crc_byte;
                }
            }
            1 | 2 => {
                if let Some((cnt_byte, mask)) = target.detected_counter {
                    self.byte_index = cnt_byte;
                    self.set_bit_mask(mask);
                }
            }
            _ => {}
        }
    }

    pub(super) fn sync_from_target(&mut self, target: &FaultTargetOption) {
        self.target = match &target.source {
            TargetSource::TxGenerator { tx_index } => TargetChoice::TxEntry {
                channel: target.channel,
                entry_index: *tx_index,
            },
            TargetSource::DbcDatabase { .. } => TargetChoice::DbcMessage {
                channel: target.channel,
                can_id: target.can_id,
                is_extended: target.is_extended,
            },
        };
        self.channel = target.channel;
        self.can_id_input = format_can_id(target.can_id, target.is_extended);
        self.is_extended = target.is_extended;
        self.is_fd = target.is_fd;
        self.disturb_channel = if target.channel == 1 { 2 } else { 1 };
        self.preview_payload = target.sample_payload.clone();
        let max_index = if target.sample_payload.is_empty() {
            if target.is_fd {
                63
            } else {
                7
            }
        } else {
            target.sample_payload.len().saturating_sub(1)
        };
        if self.byte_index > max_index {
            self.byte_index = max_index;
        }
        self.apply_detected_offsets(target);
        if self.byte_index > max_index {
            self.byte_index = max_index;
        }
        if self.name.trim().is_empty() {
            self.name = if !target.message_name.is_empty() {
                format!(
                    "{} ({})",
                    KIND_OPTIONS[self.kind_index.min(6)],
                    target.message_name
                )
            } else {
                format!("{} {}", KIND_OPTIONS[self.kind_index.min(6)], target.label)
            };
        }
    }

    pub(super) fn apply_target_request(
        &mut self,
        request: &FaultTargetRequest,
        targets: &[FaultTargetOption],
    ) {
        self.name.clear();
        self.error.clear();
        if let Some(entry_index) = request.entry_index {
            if let Some(target) = targets.iter().find(|t| {
                t.channel == request.channel
                    && matches!(t.source, TargetSource::TxGenerator { tx_index } if tx_index == entry_index)
            }) {
                self.sync_from_target(target);
                return;
            }
        }
        if let Some(target) = targets.iter().find(|t| {
            t.channel == request.channel
                && t.can_id == request.id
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
        self.preview_payload.clear();
        self.disturb_channel = if request.channel == 1 { 2 } else { 1 };
        let max_index = if request.is_fd { 63 } else { 7 };
        if self.byte_index > max_index {
            self.byte_index = max_index;
        }
    }

    pub(super) fn resolved_target<'a>(
        &self,
        targets: &'a [FaultTargetOption],
    ) -> Option<&'a FaultTargetOption> {
        match &self.target {
            TargetChoice::TxEntry {
                channel,
                entry_index,
            } => targets.iter().find(|t| {
                // A target from the other channel is never considered resolved.
                *channel == self.channel
                    && t.channel == *channel
                    && matches!(t.source, TargetSource::TxGenerator { tx_index } if tx_index == *entry_index)
            }),
            TargetChoice::DbcMessage {
                channel,
                can_id,
                is_extended,
            } => targets.iter().find(|t| {
                *channel == self.channel
                    && t.channel == *channel
                    && t.can_id == *can_id
                    && t.is_extended == *is_extended
                    && matches!(t.source, TargetSource::DbcDatabase { .. })
            }),
            TargetChoice::Manual => {
                let id = parse_can_id_input(&self.can_id_input).ok()?;
                targets.iter().find(|t| {
                    t.channel == self.channel
                        && t.can_id == id
                        && t.is_extended == self.is_extended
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

    pub(super) fn build_rule(
        &self,
        id: u64,
        targets: &[FaultTargetOption],
    ) -> Result<FaultRule, String> {
        let can_id = parse_can_id_input(&self.can_id_input)?;
        let mut kind = self.build_kind()?;
        let (max_len, frame) = match self.resolved_target(targets) {
            Some(target) => (
                if target.is_fd { 64usize } else { 8usize },
                OutboundCanFrame::new(
                    target.channel,
                    target.can_id,
                    target.is_extended,
                    target.is_fd,
                    target.sample_payload.clone(),
                ),
            ),
            None => (
                if self.is_fd { 64usize } else { 8usize },
                OutboundCanFrame::new(
                    self.channel,
                    can_id,
                    self.is_extended,
                    self.is_fd,
                    self.preview_payload.clone(),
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

fn fd_padded_len(dlc_bytes: usize, is_fd: bool) -> usize {
    if !is_fd {
        return dlc_bytes.min(8);
    }
    match dlc_bytes {
        0..=8 => dlc_bytes,
        9..=12 => 12,
        13..=16 => 16,
        17..=20 => 20,
        21..=24 => 24,
        25..=32 => 32,
        33..=48 => 48,
        _ => 64,
    }
}

fn len_to_dlc(len: usize, is_fd: bool) -> u8 {
    if !is_fd {
        return len.min(8) as u8;
    }
    match len {
        0..=8 => len as u8,
        9..=12 => 9,
        13..=16 => 10,
        17..=20 => 11,
        21..=24 => 12,
        25..=32 => 13,
        33..=48 => 14,
        _ => 15,
    }
}

fn raw_to_u64(raw: i64, size: u64) -> u64 {
    if size >= 64 {
        raw as u64
    } else if size == 0 {
        0
    } else {
        (raw as u64) & ((1u64 << size) - 1)
    }
}

fn signal_bit_positions(sig: &DbcMessageSignal, payload_len: usize) -> Vec<(usize, u8)> {
    let total_bits = (payload_len as u64) * 8;
    let mut positions = Vec::with_capacity(sig.bit_length.min(64) as usize);
    if !sig.is_big_endian {
        for bit_offset in 0..sig.bit_length {
            let bit_pos = sig.start_bit + bit_offset;
            if bit_pos >= total_bits {
                break;
            }
            positions.push(((bit_pos / 8) as usize, (bit_pos % 8) as u8));
        }
    } else {
        let mut bit_pos = sig.start_bit;
        for _ in 0..sig.bit_length {
            if bit_pos >= total_bits {
                break;
            }
            positions.push(((bit_pos / 8) as usize, (bit_pos % 8) as u8));
            bit_pos = if bit_pos % 8 == 0 {
                bit_pos + 15
            } else {
                bit_pos - 1
            };
        }
    }
    positions
}

fn is_crc_signal_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("crc") || lower.contains("checksum") || lower.ends_with("_cs")
}

fn is_counter_signal_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("alive")
        || lower.contains("counter")
        || lower.contains("arc")
        || lower.contains("sqc")
        || lower.contains("rolling")
        || lower.ends_with("_bz")
        || lower.starts_with("bz_")
}

/// Inspects a DBC/ARXML message's signals to auto-detect CRC and rolling
/// counter byte/mask offsets, build a per-byte signal map, and synthesize a
/// realistic default payload.
pub(crate) fn inspect_dbc_message_signals(msg: &DbcMessage) -> InspectedDbcSignals {
    let payload_len = fd_padded_len(msg.dlc, msg.is_fd);
    let mut sample_payload = vec![0u8; payload_len];
    let mut byte_signals: Vec<Vec<String>> = vec![Vec::new(); payload_len];
    let mut detected_crc_byte: Option<usize> = None;
    let mut detected_counter: Option<(usize, u8)> = None;

    for sig in &msg.signals {
        let positions = signal_bit_positions(sig, payload_len);
        for &(byte_idx, _) in &positions {
            if !byte_signals[byte_idx].contains(&sig.name) {
                byte_signals[byte_idx].push(sig.name.clone());
            }
        }

        let primary_byte = (sig.start_bit / 8) as usize;
        if primary_byte < payload_len {
            if detected_crc_byte.is_none() && is_crc_signal_name(&sig.name) {
                detected_crc_byte = Some(primary_byte);
            }
            if detected_counter.is_none() && is_counter_signal_name(&sig.name) {
                let mut mask = 0u8;
                for &(byte_idx, bit_in_byte) in &positions {
                    if byte_idx == primary_byte {
                        mask |= 1u8 << bit_in_byte;
                    }
                }
                if mask == 0 {
                    mask = 0xFF;
                }
                detected_counter = Some((primary_byte, mask));
            }
        }

        let raw_u64 = if let Some(init_raw) = sig.init_raw_value {
            raw_to_u64(init_raw.round() as i64, sig.bit_length)
        } else if sig.min == 0.0 && sig.max == 0.0 {
            0
        } else {
            let phys = if 0.0 < sig.min {
                sig.min
            } else if 0.0 > sig.max {
                sig.max
            } else {
                0.0
            };
            let raw_i64 = if sig.factor.abs() > f64::EPSILON {
                ((phys - sig.offset) / sig.factor).round() as i64
            } else {
                0
            };
            raw_to_u64(raw_i64, sig.bit_length)
        };

        pack_signal_bits(
            &mut sample_payload,
            sig.start_bit,
            sig.bit_length,
            sig.is_big_endian,
            raw_u64,
        );
    }

    InspectedDbcSignals {
        detected_crc_byte,
        detected_counter,
        sample_payload,
        byte_signals,
    }
}

/// Snapshots the CAN Interactive Generator frames and loaded DBC/ARXML
/// databases for the target picker.
pub fn collect_targets(
    stats: &SharedStats,
    trace_ui: &std::sync::Mutex<TraceUiState>,
) -> Vec<FaultTargetOption> {
    let Ok(tx_list) = stats.tx_list.lock() else {
        return Vec::new();
    };
    let ui_guard = trace_ui.lock().ok();
    let mut targets = Vec::new();

    for (channel, entries) in [(1u8, &tx_list.can1_entries), (2u8, &tx_list.can2_entries)] {
        let dbc_opt = ui_guard.as_ref().map(|guard| {
            if channel == 1 {
                &guard.dbc_can1
            } else {
                &guard.dbc_can2
            }
        });
        let dbc_msgs: Vec<DbcMessage> = dbc_opt.map(|db| db.messages()).unwrap_or_default();

        for (entry_index, entry) in entries.iter().enumerate() {
            let matched_dbc = dbc_msgs
                .iter()
                .find(|m| m.id == entry.id && m.is_extended == entry.is_extended);
            let message_name = matched_dbc
                .map(|m| m.name.clone())
                .unwrap_or_else(|| entry.comment.clone());
            let inspected = matched_dbc.map(inspect_dbc_message_signals);
            let id_text = format_can_id(entry.id, entry.is_extended);
            let label = if !message_name.is_empty() {
                format!(
                    "Ch {} · {} ({message_name})",
                    channel_label(channel),
                    id_text
                )
            } else {
                format!("Ch {} · {}", channel_label(channel), id_text)
            };
            let sample_payload = entry.payload_for_tx();
            targets.push(FaultTargetOption {
                source: TargetSource::TxGenerator {
                    tx_index: entry_index,
                },
                channel,
                can_id: entry.id,
                is_extended: entry.is_extended,
                is_fd: entry.is_fd,
                dlc: entry.dlc,
                message_name,
                label,
                sample_payload,
                detected_crc_byte: inspected.as_ref().and_then(|i| i.detected_crc_byte),
                detected_counter: inspected.as_ref().and_then(|i| i.detected_counter),
                byte_signals: inspected.map(|i| i.byte_signals).unwrap_or_default(),
                cycle_time_ms: Some(entry.cycle_ms),
            });
        }
    }

    if let Some(guard) = ui_guard.as_ref() {
        for (channel, dbc, arxml) in [
            (1u8, &guard.dbc_can1, &guard.arxml_can1),
            (2u8, &guard.dbc_can2, &guard.arxml_can2),
        ] {
            let db_name = dbc
                .loaded_file_name
                .clone()
                .unwrap_or_else(|| format!("DBC Ch {}", channel_label(channel)));
            for msg in dbc.messages() {
                let inspected = inspect_dbc_message_signals(&msg);
                let byte_len = inspected.sample_payload.len();
                let id_text = format_can_id(msg.id, msg.is_extended);
                targets.push(FaultTargetOption {
                    source: TargetSource::DbcDatabase {
                        db_name: db_name.clone(),
                    },
                    channel,
                    can_id: msg.id,
                    is_extended: msg.is_extended,
                    is_fd: msg.is_fd,
                    dlc: len_to_dlc(byte_len, msg.is_fd),
                    message_name: msg.name.clone(),
                    label: format!("[{id_text}] {} ({byte_len}B)", msg.name),
                    sample_payload: inspected.sample_payload,
                    detected_crc_byte: inspected.detected_crc_byte,
                    detected_counter: inspected.detected_counter,
                    byte_signals: inspected.byte_signals,
                    cycle_time_ms: msg.cycle_time_ms,
                });
            }

            let arxml_name = arxml
                .loaded_file_name
                .clone()
                .unwrap_or_else(|| format!("ARXML Ch {}", channel_label(channel)));
            for msg in arxml.messages() {
                // Skip if a DBC already provided the exact same ID on this channel.
                if dbc.lookup_name(msg.id, msg.is_extended).is_some() {
                    continue;
                }
                let inspected = inspect_dbc_message_signals(&msg);
                let byte_len = inspected.sample_payload.len();
                let id_text = format_can_id(msg.id, msg.is_extended);
                targets.push(FaultTargetOption {
                    source: TargetSource::DbcDatabase {
                        db_name: arxml_name.clone(),
                    },
                    channel,
                    can_id: msg.id,
                    is_extended: msg.is_extended,
                    is_fd: msg.is_fd,
                    dlc: len_to_dlc(byte_len, msg.is_fd),
                    message_name: msg.name.clone(),
                    label: format!("[{id_text}] {} ({byte_len}B)", msg.name),
                    sample_payload: inspected.sample_payload,
                    detected_crc_byte: inspected.detected_crc_byte,
                    detected_counter: inspected.detected_counter,
                    byte_signals: inspected.byte_signals,
                    cycle_time_ms: msg.cycle_time_ms,
                });
            }
        }
    }

    targets
}

/// Filters Rule Builder targets for the active channel:
/// * strictly `target.channel == active_channel` (never leaks the other channel)
/// * optional case-insensitive search over message name, label, and hex or
///   decimal CAN ID (an optional `0x` prefix is accepted, e.g. `0x599`, `599`)
/// * sorting: TX Generator frames first (in configured order), then DBC/ARXML
///   messages ordered by ascending CAN ID
pub(super) fn filter_targets<'a>(
    targets: &'a [FaultTargetOption],
    active_channel: u8,
    query: &str,
) -> Vec<&'a FaultTargetOption> {
    let trimmed = query.trim().to_ascii_lowercase();
    let id_hex_query = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(&trimmed);

    let matches_query = |target: &FaultTargetOption| -> bool {
        if trimmed.is_empty() {
            return true;
        }
        let name_match = !target.message_name.is_empty()
            && target.message_name.to_ascii_lowercase().contains(&trimmed);
        let label_match = target.label.to_ascii_lowercase().contains(&trimmed);
        let id_match = !id_hex_query.is_empty()
            && (format!("{:x}", target.can_id).contains(id_hex_query)
                || target.can_id.to_string().contains(&trimmed));
        name_match || label_match || id_match
    };

    let mut filtered: Vec<&FaultTargetOption> = targets
        .iter()
        .filter(|target| target.channel == active_channel && matches_query(target))
        .collect();

    // Stable sort: TX Generator frames keep their configured order first, then
    // DBC/ARXML messages are ordered by CAN ID ascending.
    filtered.sort_by_key(|target| match target.source {
        TargetSource::TxGenerator { .. } => (0u8, 0u32),
        TargetSource::DbcDatabase { .. } => (1u8, target.can_id),
    });
    filtered
}

/// Inserts a DBC/ARXML target into the CAN Interactive Generator for its channel
/// and returns the new `entry_index`.
pub(super) fn add_target_to_tx_gen(
    target: &FaultTargetOption,
    stats: &SharedStats,
) -> Option<usize> {
    let mut tx_list = stats.tx_list.lock().ok()?;
    let entries = tx_list.entries_mut(target.channel);
    if let Some(existing) = entries
        .iter()
        .position(|e| e.id == target.can_id && e.is_extended == target.is_extended)
    {
        return Some(existing);
    }
    let mut entry = TxMessageEntry::new(target.channel, entries.len());
    entry.id = target.can_id;
    entry.id_input = format_can_id(target.can_id, target.is_extended);
    entry.is_extended = target.is_extended;
    entry.is_fd = target.is_fd;
    entry.dlc = target.dlc;
    entry.data = target.sample_payload.clone();
    entry.normalize_data_input();
    entry.cycle_ms = target.cycle_time_ms.unwrap_or(100);
    entry.cyclic_active = false;
    entry.comment = target.message_name.clone();
    entries.push(entry);
    Some(entries.len() - 1)
}

pub(super) fn build_preview(
    rule: &FaultRule,
    targets: &[FaultTargetOption],
) -> Option<PreviewPayload> {
    let target = targets.iter().find(|t| {
        t.channel == rule.channel
            && t.can_id == rule.target_can_id
            && t.is_extended == rule.is_extended
    })?;
    let mut frame = OutboundCanFrame::new(
        target.channel,
        target.can_id,
        target.is_extended,
        target.is_fd,
        target.sample_payload.clone(),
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
    targets: &[FaultTargetOption],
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
    targets: &[FaultTargetOption],
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    store: &mut FaultStore,
    is_simulation: bool,
    sim_gen: Option<&SimulationGeneratorHandle>,
) {
    if is_simulation && sim_gen.is_none() {
        return;
    }
    let Some(rule) = store.find(rule_id).cloned() else {
        return;
    };
    let Some(target) = targets.iter().find(|t| {
        t.channel == rule.channel
            && t.can_id == rule.target_can_id
            && t.is_extended == rule.is_extended
    }) else {
        stats.push_console_log(ConsoleLogEntry {
            timestamp_sec: stats.elapsed_sec(),
            kind: ConsoleLogKind::FaultInjection,
            source: "[FAULT] Trigger Now".to_string(),
            message: format!(
                "Trigger Now skipped: target {} is not in the CAN Interactive Generator or loaded DBC.",
                rule.target_label()
            ),
        });
        return;
    };
    let mut frame = OutboundCanFrame::new(
        target.channel,
        target.can_id,
        target.is_extended,
        target.is_fd,
        target.sample_payload.clone(),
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
        if is_simulation {
            if let Some(sim) = sim_gen {
                let _ = sim.send_raw(tx);
            }
        } else {
            let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
                channel: tx.channel,
                id: tx.can_id,
                is_extended: tx.is_extended,
                is_fd: tx.is_fd,
                brs: tx.brs,
                data: tx.data.clone(),
            });
        }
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
    let is_simulation = app.is_simulation_mode();
    let sim_gen = app.sim_session.as_ref().map(|s| s.generator_handle());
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

            let controls_locked = is_simulation && !stats.is_running.load(Ordering::Relaxed);
            egui::TopBottomPanel::top("fault_master_bar").show(popup_ctx, |ui| {
                render_master_bar(ui, &mut store, &stats, controls_locked, dark_mode);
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
                                &stats,
                                dark_mode,
                                is_simulation,
                            );
                            table::render_rules_table(
                                &mut cols[1],
                                &mut ui_state,
                                &targets,
                                &mut store,
                                &cmd_tx,
                                &stats,
                                is_simulation,
                                controls_locked,
                                sim_gen.as_ref(),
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
    controls_locked: bool,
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
            .add_enabled(
                !controls_locked,
                egui::Button::new(master_label).selected(master),
            )
            .on_hover_text("Bypass every fault rule without disarming them")
            .on_disabled_hover_text("Start simulation measurement to arm or bypass faults")
            .clicked()
            && !controls_locked
        {
            master = !master;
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
                .add_enabled(!controls_locked && active > 0, stop_btn)
                .on_hover_text("Disarm every fault rule immediately")
                .on_disabled_hover_text(if controls_locked {
                    "Start simulation measurement to manage faults"
                } else {
                    "No active fault rules to disarm"
                })
                .clicked()
                && !controls_locked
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

    fn sample_target() -> FaultTargetOption {
        FaultTargetOption {
            source: TargetSource::TxGenerator { tx_index: 0 },
            channel: 1,
            can_id: 0x123,
            is_extended: false,
            is_fd: false,
            dlc: 8,
            message_name: "EngineData".to_string(),
            label: "Ch A · 0x123".to_string(),
            sample_payload: vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0xC0],
            detected_crc_byte: Some(7),
            detected_counter: Some((6, 0x0F)),
            byte_signals: Vec::new(),
            cycle_time_ms: Some(100),
        }
    }

    #[test]
    fn inspect_dbc_message_signals_detects_crc_and_arc_and_builds_payload() {
        let msg = DbcMessage {
            id: 0x1A7CC015,
            is_extended: true,
            is_fd: false,
            dlc: 8,
            name: "NfcExt01_Status_NVM".to_string(),
            cycle_time_ms: Some(100),
            signals: vec![
                DbcMessageSignal {
                    name: "NfcExt01_ARC".to_string(),
                    start_bit: 48,
                    bit_length: 4,
                    factor: 1.0,
                    offset: 0.0,
                    min: 0.0,
                    max: 15.0,
                    init_raw_value: None,
                    is_big_endian: false,
                    is_signed: false,
                },
                DbcMessageSignal {
                    name: "NfcExt01_CRC".to_string(),
                    start_bit: 56,
                    bit_length: 8,
                    factor: 1.0,
                    offset: 0.0,
                    min: 0.0,
                    max: 255.0,
                    init_raw_value: None,
                    is_big_endian: false,
                    is_signed: false,
                },
            ],
        };

        let inspected = inspect_dbc_message_signals(&msg);
        assert_eq!(inspected.detected_crc_byte, Some(7));
        assert_eq!(inspected.detected_counter, Some((6, 0x0F)));
        assert_eq!(inspected.sample_payload.len(), 8);
        assert_eq!(inspected.byte_signals[6], vec!["NfcExt01_ARC".to_string()]);
        assert_eq!(inspected.byte_signals[7], vec!["NfcExt01_CRC".to_string()]);
    }

    #[test]
    fn selecting_dbc_target_populates_preview_payload_and_live_diff() {
        let msg = DbcMessage {
            id: 0x1A7CC015,
            is_extended: true,
            is_fd: true,
            dlc: 12,
            name: "NfcExt01_Status_NVM".to_string(),
            cycle_time_ms: Some(50),
            signals: vec![
                DbcMessageSignal {
                    name: "NfcExt01_ARC".to_string(),
                    start_bit: 48,
                    bit_length: 4,
                    factor: 1.0,
                    offset: 0.0,
                    min: 0.0,
                    max: 15.0,
                    init_raw_value: None,
                    is_big_endian: false,
                    is_signed: false,
                },
                DbcMessageSignal {
                    name: "NfcExt01_CRC".to_string(),
                    start_bit: 88,
                    bit_length: 8,
                    factor: 1.0,
                    offset: 0.0,
                    min: 0.0,
                    max: 255.0,
                    init_raw_value: Some(0xAA as f64),
                    is_big_endian: false,
                    is_signed: false,
                },
            ],
        };
        let inspected = inspect_dbc_message_signals(&msg);
        let dbc_target = FaultTargetOption {
            source: TargetSource::DbcDatabase {
                db_name: "GM_DK_CAN_CHM_NFC.dbc".to_string(),
            },
            channel: 2,
            can_id: msg.id,
            is_extended: msg.is_extended,
            is_fd: msg.is_fd,
            dlc: len_to_dlc(inspected.sample_payload.len(), msg.is_fd),
            message_name: msg.name.clone(),
            label: "[0x1A7CC015] NfcExt01_Status_NVM (12B)".to_string(),
            sample_payload: inspected.sample_payload,
            detected_crc_byte: inspected.detected_crc_byte,
            detected_counter: inspected.detected_counter,
            byte_signals: inspected.byte_signals,
            cycle_time_ms: msg.cycle_time_ms,
        };
        let targets = vec![dbc_target];

        let mut draft = FaultDraft::default();
        draft.sync_from_target(&targets[0]);
        assert_eq!(draft.channel, 2);
        assert!(draft.is_extended);
        assert!(draft.is_fd);
        assert_eq!(draft.byte_index, 11);
        assert_eq!(draft.preview_payload.len(), 12);
        assert_eq!(draft.preview_payload[11], 0xAA);

        let rule = draft.build_rule(10, &targets).unwrap();
        let preview = build_preview(&rule, &targets).unwrap();
        assert_eq!(preview.clean.len(), 12);
        assert_eq!(preview.corrupted[11], 0xAA ^ 0xFF);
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
        assert_eq!(
            rule.kind,
            FaultKind::CorruptCrc {
                byte_index: 7,
                xor_mask: 0xFF
            }
        );
        assert_eq!(rule.duration, InjectionDuration::shot(3));
        assert!(!rule.enabled, "builder drafts start disarmed");

        let preview = build_preview(&rule, &targets).unwrap();
        assert_eq!(preview.action_tag, "MUTATED");
        assert_eq!(
            preview.clean,
            vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0xC0]
        );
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

    fn target_option(
        channel: u8,
        can_id: u32,
        message_name: &str,
        source: TargetSource,
    ) -> FaultTargetOption {
        let id_text = format_can_id(can_id, false);
        FaultTargetOption {
            source,
            channel,
            can_id,
            is_extended: false,
            is_fd: false,
            dlc: 8,
            message_name: message_name.to_string(),
            label: format!("Ch {} · {id_text} ({message_name})", channel_label(channel)),
            sample_payload: vec![0u8; 8],
            detected_crc_byte: None,
            detected_counter: None,
            byte_signals: Vec::new(),
            cycle_time_ms: None,
        }
    }

    fn two_channel_targets() -> Vec<FaultTargetOption> {
        vec![
            target_option(
                1,
                0x100,
                "EngineStatus",
                TargetSource::TxGenerator { tx_index: 0 },
            ),
            target_option(
                2,
                0x599,
                "CHM_Status",
                TargetSource::DbcDatabase {
                    db_name: "GM_CHM.dbc".to_string(),
                },
            ),
        ]
    }

    #[test]
    fn filter_targets_is_strictly_channel_scoped() {
        let targets = two_channel_targets();

        let ch_a = filter_targets(&targets, 1, "");
        assert_eq!(ch_a.len(), 1);
        assert_eq!(ch_a[0].can_id, 0x100);
        assert_eq!(ch_a[0].message_name, "EngineStatus");
        assert!(ch_a.iter().all(|t| t.channel == 1));
        assert!(ch_a.iter().all(|t| t.can_id != 0x599));

        let ch_b = filter_targets(&targets, 2, "");
        assert_eq!(ch_b.len(), 1);
        assert_eq!(ch_b[0].can_id, 0x599);
        assert_eq!(ch_b[0].message_name, "CHM_Status");
        assert!(ch_b.iter().all(|t| t.channel == 2));
    }

    #[test]
    fn filter_targets_matches_message_name_and_hex_or_decimal_id() {
        let targets = two_channel_targets();
        for query in [
            "chm",
            "CHM",
            "  chm_status ",
            "0x599",
            "0X599",
            "599",
            "1433", // 0x599 in decimal
        ] {
            let hits = filter_targets(&targets, 2, query);
            assert_eq!(
                hits.iter().map(|t| t.can_id).collect::<Vec<_>>(),
                vec![0x599],
                "query {query:?} should match 0x599 CHM_Status on Ch B"
            );
        }
        // Search never leaks across channels.
        assert!(filter_targets(&targets, 1, "chm").is_empty());
        assert!(filter_targets(&targets, 2, "enginestatus").is_empty());
        // Non-matching query yields an empty list (drives the empty-state label).
        assert!(filter_targets(&targets, 2, "zzz-no-such-message").is_empty());
    }
    #[test]
    fn filter_targets_orders_tx_first_then_dbc_by_ascending_id() {
        let targets = vec![
            target_option(
                1,
                0x300,
                "DbcHigh",
                TargetSource::DbcDatabase {
                    db_name: "a.dbc".to_string(),
                },
            ),
            target_option(
                1,
                0x100,
                "DbcLow",
                TargetSource::DbcDatabase {
                    db_name: "a.dbc".to_string(),
                },
            ),
            target_option(
                1,
                0x200,
                "TxFrame",
                TargetSource::TxGenerator { tx_index: 0 },
            ),
            target_option(
                2,
                0x050,
                "OtherChannel",
                TargetSource::DbcDatabase {
                    db_name: "a.dbc".to_string(),
                },
            ),
        ];
        let ordered: Vec<u32> = filter_targets(&targets, 1, "")
            .iter()
            .map(|t| t.can_id)
            .collect();
        assert_eq!(ordered, vec![0x200, 0x100, 0x300]);
    }

    #[test]
    fn channel_switch_resets_other_channel_target_to_manual() {
        let targets = two_channel_targets();
        let mut draft = FaultDraft::default();
        draft.target_search = "chm".to_string();
        draft.sync_from_target(&targets[1]);
        draft.name = "My CHM rule".to_string();
        assert_eq!(draft.channel, 2);
        assert_eq!(
            draft.target,
            TargetChoice::DbcMessage {
                channel: 2,
                can_id: 0x599,
                is_extended: false,
            }
        );
        assert_eq!(draft.target_button_label(&targets), "0x599 (CHM_Status)");

        // Switching to Ch A must reset the Ch B target and clear the search.
        draft.set_channel(1);
        assert_eq!(draft.channel, 1);
        assert_eq!(draft.target, TargetChoice::Manual);
        assert!(draft.target_search.is_empty());
        assert_eq!(draft.can_id_input, "0x599");
        assert!(draft.resolved_target(&targets).is_none());
        let label = draft.target_button_label(&targets);
        assert_eq!(label, "Manual · 0x599");
        assert!(!label.contains("Ch B"));
        assert!(
            filter_targets(&targets, draft.channel, &draft.target_search)
                .iter()
                .all(|t| t.channel == 1)
        );

        // Selecting a Ch A target afterwards resolves normally.
        draft.sync_from_target(&targets[0]);
        assert_eq!(draft.target_button_label(&targets), "0x100 (EngineStatus)");
        // The rule name the user typed is preserved across the channel switch.
        assert_eq!(draft.name, "My CHM rule");
    }
}
