//! CAN Fault & Error Injection primitives.
//!
//! This module is deliberately free of UI and hardware dependencies so the
//! mutation engine can be unit-tested deterministically and reused by the
//! hardware worker, the virtual bus backend and the HTTP Control API.
//!
//! The pipeline is:
//! 1. The TX generator (or a standalone rule) produces an [`OutboundCanFrame`].
//! 2. [`FaultStore::apply`] runs [`apply_fault_rules`] on that frame right
//!    before it is handed to `PCANBasic` / the virtual bus.
//! 3. The caller transmits the (possibly mutated) frame, drops it, or sends an
//!    opposing collision frame on the secondary channel.
//!
//! Source TX generator entries are never modified: only the outbound clone is.

use std::sync::OnceLock;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Maximum payload length for CAN FD frames.
pub const CAN_FD_MAX_LEN: usize = 64;
/// Maximum payload length for Classic CAN frames.
pub const CLASSIC_CAN_MAX_LEN: usize = 8;

/// A single outbound CAN frame, cloned from the TX generator right before
/// transmission so fault rules can mutate it without touching user config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundCanFrame {
    /// 1 = Channel A, 2 = Channel B.
    pub channel: u8,
    pub can_id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub brs: bool,
    pub data: Vec<u8>,
}

impl OutboundCanFrame {
    pub fn new(
        channel: u8,
        can_id: u32,
        is_extended: bool,
        is_fd: bool,
        data: Vec<u8>,
    ) -> Self {
        Self {
            channel,
            can_id,
            is_extended,
            is_fd,
            brs: is_fd,
            data,
        }
    }

    pub fn with_brs(mut self, brs: bool) -> Self {
        self.brs = brs;
        self
    }

    /// Largest payload allowed for this frame's CAN flavour.
    pub fn max_payload_len(&self) -> usize {
        if self.is_fd {
            CAN_FD_MAX_LEN
        } else {
            CLASSIC_CAN_MAX_LEN
        }
    }

    pub fn data_hex(&self) -> String {
        format_hex_bytes(&self.data)
    }
}

/// Formats a byte slice as space-separated upper-case hex.
pub fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Process-wide monotonic millisecond clock used for `TimedMs` bursts.
pub fn now_ms() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FaultKind {
    /// Invert or XOR specific checksum byte(s) after normal CRC calculation.
    CorruptCrc { byte_index: usize, xor_mask: u8 },
    /// Hold a 4-bit or 8-bit alive/rolling counter at its last transmitted value.
    FreezeCounter { byte_index: usize, bit_mask: u8 },
    /// Jump the rolling counter forward by +N instead of +1.
    SkipCounter {
        byte_index: usize,
        bit_mask: u8,
        step: u8,
    },
    /// Override DLC / payload length (e.g., send 3 bytes instead of 8).
    DlcMismatch { forced_dlc: u8 },
    /// Apply a custom XOR bitmask across specific payload offsets.
    PayloadXorMask { offset: usize, mask: Vec<u8> },
    /// Suppress transmission completely to simulate ECU node loss / timeout.
    DropFrame,
    /// Transmit an opposing payload simultaneously on the secondary channel to
    /// force a real CAN Bit Error on the wire.
    DualChannelBitCollision { disturb_channel: u8 },
}
impl FaultKind {
    /// Human-readable fault description used in the rules table.
    pub fn describe(&self) -> String {
        match self {
            FaultKind::CorruptCrc {
                byte_index,
                xor_mask,
            } => format!("CRC XOR 0x{xor_mask:02X} @ Byte {byte_index}"),
            FaultKind::FreezeCounter {
                byte_index,
                bit_mask,
            } => format!("Freeze Counter (mask 0x{bit_mask:02X}) @ Byte {byte_index}"),
            FaultKind::SkipCounter {
                byte_index,
                bit_mask,
                step,
            } => format!("Skip Counter +{step} (mask 0x{bit_mask:02X}) @ Byte {byte_index}"),
            FaultKind::DlcMismatch { forced_dlc } => {
                format!("DLC Mismatch -> {forced_dlc} byte(s)")
            }
            FaultKind::PayloadXorMask { offset, mask } => {
                format!("Payload XOR @ Byte {offset}: {}", format_hex_bytes(mask))
            }
            FaultKind::DropFrame => "Frame Drop / Mute".to_string(),
            FaultKind::DualChannelBitCollision { disturb_channel } => format!(
                "Dual-Channel Bit Collision (disturb Ch {})",
                channel_label(*disturb_channel)
            ),
        }
    }

    pub fn short_name(&self) -> &'static str {
        match self {
            FaultKind::CorruptCrc { .. } => "Corrupt CRC",
            FaultKind::FreezeCounter { .. } => "Freeze Counter",
            FaultKind::SkipCounter { .. } => "Skip Counter",
            FaultKind::DlcMismatch { .. } => "DLC Mismatch",
            FaultKind::PayloadXorMask { .. } => "Bit-Flip Mask",
            FaultKind::DropFrame => "Frame Drop",
            FaultKind::DualChannelBitCollision { .. } => "Bit Collision",
        }
    }

    /// Byte index targeted by payload mutations (used by the UI's clickable
    /// hex byte picker).
    pub fn byte_target(&self) -> Option<usize> {
        match self {
            FaultKind::CorruptCrc { byte_index, .. }
            | FaultKind::FreezeCounter { byte_index, .. }
            | FaultKind::SkipCounter { byte_index, .. } => Some(*byte_index),
            FaultKind::PayloadXorMask { offset, .. } => Some(*offset),
            _ => None,
        }
    }

    pub fn set_byte_target(&mut self, index: usize) {
        match self {
            FaultKind::CorruptCrc { byte_index, .. }
            | FaultKind::FreezeCounter { byte_index, .. }
            | FaultKind::SkipCounter { byte_index, .. } => *byte_index = index,
            FaultKind::PayloadXorMask { offset, mask } => {
                *offset = index;
                if mask.is_empty() {
                    mask.push(0xFF);
                }
            }
            _ => {}
        }
    }

    /// Clamps payload offsets/lengths into a safe range for the given frame.
    pub fn clamp_for_frame(&mut self, frame: &OutboundCanFrame) {
        let max_len = frame.max_payload_len();
        match self {
            FaultKind::DlcMismatch { forced_dlc } => {
                *forced_dlc = (*forced_dlc as usize).min(max_len) as u8;
            }
            FaultKind::PayloadXorMask { offset, mask } => {
                if mask.len() > max_len {
                    mask.truncate(max_len);
                }
                let max_offset = max_len.saturating_sub(mask.len());
                if *offset > max_offset {
                    *offset = max_offset;
                }
            }
            _ => {}
        }
    }
}

pub fn channel_label(channel: u8) -> &'static str {
    match channel {
        1 => "A",
        2 => "B",
        _ => "?",
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum InjectionDuration {
    /// Apply continuously while armed.
    Continuous,
    /// Apply to the next N matching frames, then auto-disarm.
    ShotCount { remaining: u32, total: u32 },
    /// Apply for X milliseconds, then auto-disarm.
    TimedMs { duration_ms: u64 },
}

impl InjectionDuration {
    pub fn shot(count: u32) -> Self {
        let count = count.max(1);
        InjectionDuration::ShotCount {
            remaining: count,
            total: count,
        }
    }

    pub fn label(&self) -> String {
        match self {
            InjectionDuration::Continuous => "Continuous".to_string(),
            InjectionDuration::ShotCount { remaining, total } => {
                format!("{remaining} / {total} shots")
            }
            InjectionDuration::TimedMs { duration_ms } => format!("Timed {duration_ms} ms"),
        }
    }
}

/// Non-persisted runtime state for a rule (captured counter value, burst start).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FaultRuleRuntime {
    /// Value captured when `FreezeCounter` first matched, so the nibble/byte is
    /// held at its armed value across all following frames.
    pub last_counter_byte: Option<u8>,
    /// Millisecond timestamp of the first match, used by `TimedMs` bursts.
    pub armed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaultRule {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    /// 1 = Channel A, 2 = Channel B.
    pub channel: u8,
    /// Matches the TX Generator frame ID.
    pub target_can_id: u32,
    pub is_extended: bool,
    pub kind: FaultKind,
    pub duration: InjectionDuration,
    /// Telemetry counter shown in the UI.
    pub injected_count: u64,
    #[serde(skip)]
    pub runtime: FaultRuleRuntime,
}

impl FaultRule {
    pub fn new(
        id: u64,
        name: impl Into<String>,
        channel: u8,
        target_can_id: u32,
        is_extended: bool,
        kind: FaultKind,
        duration: InjectionDuration,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            enabled: false,
            channel,
            target_can_id,
            is_extended,
            kind,
            duration,
            injected_count: 0,
            runtime: FaultRuleRuntime::default(),
        }
    }

    /// Arms the rule and resets captured runtime state (freeze value, burst
    /// start, remaining shots) so every arm starts from a clean slate.
    pub fn arm(&mut self) {
        self.enabled = true;
        self.runtime = FaultRuleRuntime::default();
        self.injected_count = 0;
        if let InjectionDuration::ShotCount { remaining, total } = &mut self.duration {
            *remaining = *total;
        }
    }

    pub fn disarm(&mut self) {
        self.enabled = false;
        self.runtime = FaultRuleRuntime::default();
    }

    pub fn matches(&self, frame: &OutboundCanFrame) -> bool {
        self.channel == frame.channel
            && self.target_can_id == frame.can_id
            && self.is_extended == frame.is_extended
    }

    /// `Ch A · 0x123` target label shown in the active rules table.
    pub fn target_label(&self) -> String {
        let id_text = if self.is_extended {
            format!("0x{:08X}", self.target_can_id)
        } else {
            format!("0x{:03X}", self.target_can_id)
        };
        format!("Ch {} · {}", channel_label(self.channel), id_text)
    }

    pub fn duration_label(&self) -> String {
        self.duration.label()
    }
}

/// Outcome of the mutation pipeline for one outbound frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaultAction {
    PassUnmodified,
    SendMutated,
    Drop,
    SendWithCollision { collision_frame: OutboundCanFrame },
}

impl FaultAction {
    /// True when the frame must be treated as fault-injected (trace badge,
    /// counters, `[FAULT]` console logging).
    pub fn is_injected(&self) -> bool {
        !matches!(self, FaultAction::PassUnmodified)
    }

    pub fn tag(&self) -> &'static str {
        match self {
            FaultAction::PassUnmodified => "CLEAN",
            FaultAction::SendMutated => "MUTATED",
            FaultAction::Drop => "DROP",
            FaultAction::SendWithCollision { .. } => "COLLISION",
        }
    }
}
enum MutationResult {
    Mutated,
    Dropped,
    Collision(u8),
    Unchanged,
}

fn apply_kind(
    kind: &FaultKind,
    frame: &mut OutboundCanFrame,
    runtime: &mut FaultRuleRuntime,
) -> MutationResult {
    match kind {
        FaultKind::CorruptCrc {
            byte_index,
            xor_mask,
        } => match frame.data.get_mut(*byte_index) {
            Some(byte) => {
                *byte ^= *xor_mask;
                MutationResult::Mutated
            }
            None => MutationResult::Unchanged,
        },
        FaultKind::FreezeCounter {
            byte_index,
            bit_mask,
        } => {
            let Some(byte) = frame.data.get(*byte_index).copied() else {
                return MutationResult::Unchanged;
            };
            let frozen = *runtime.last_counter_byte.get_or_insert(byte);
            frame.data[*byte_index] = (byte & !*bit_mask) | (frozen & *bit_mask);
            MutationResult::Mutated
        }
        FaultKind::SkipCounter {
            byte_index,
            bit_mask,
            step,
        } => {
            if *bit_mask == 0 {
                return MutationResult::Unchanged;
            }
            let Some(byte) = frame.data.get(*byte_index).copied() else {
                return MutationResult::Unchanged;
            };
            let shift = bit_mask.trailing_zeros();
            let width_mask = u16::from(*bit_mask >> shift);
            let value = u16::from((byte & *bit_mask) >> shift);
            let next = (value + u16::from(*step)) & width_mask;
            frame.data[*byte_index] = (byte & !*bit_mask) | ((next as u8) << shift);
            MutationResult::Mutated
        }
        FaultKind::DlcMismatch { forced_dlc } => {
            let max_len = frame.max_payload_len();
            let target_len = (*forced_dlc as usize).min(max_len);
            frame.data.truncate(target_len);
            frame.data.resize(target_len, 0x00);
            MutationResult::Mutated
        }
        FaultKind::PayloadXorMask { offset, mask } => {
            let mut applied = false;
            for (index, xor_mask) in mask.iter().enumerate() {
                if let Some(byte) = frame.data.get_mut(offset.saturating_add(index)) {
                    *byte ^= *xor_mask;
                    applied = true;
                }
            }
            if applied {
                MutationResult::Mutated
            } else {
                MutationResult::Unchanged
            }
        }
        FaultKind::DropFrame => MutationResult::Dropped,
        FaultKind::DualChannelBitCollision { disturb_channel } => {
            if *disturb_channel == frame.channel || frame.data.is_empty() {
                MutationResult::Unchanged
            } else {
                MutationResult::Collision(*disturb_channel)
            }
        }
    }
}
/// Pure, deterministic frame-mutation pipeline.
///
/// Rules are applied in slice order to the outbound clone only. Each rule that
/// fires increments its `injected_count` and consumes its duration budget
/// (`ShotCount` remaining shots or `TimedMs` expiry), auto-disarming itself
/// when the budget is exhausted. Out-of-range byte targets are treated as a
/// no-op and do not consume shots.
pub fn apply_fault_rules(
    frame: &mut OutboundCanFrame,
    rules: &mut [FaultRule],
    now_ms: u64,
) -> FaultAction {
    let mut mutated = false;
    let mut dropped = false;
    let mut collision_channel: Option<u8> = None;

    for rule in rules.iter_mut() {
        if !rule.enabled || !rule.matches(frame) {
            continue;
        }

        // Duration gate before mutating: expire timed bursts / empty shots.
        let allowed = match &mut rule.duration {
            InjectionDuration::Continuous => true,
            InjectionDuration::ShotCount { remaining, total } => {
                let capped = (*remaining).min(*total);
                capped > 0
            }
            InjectionDuration::TimedMs { duration_ms } => {
                let started = *rule.runtime.armed_at_ms.get_or_insert(now_ms);
                now_ms < started.saturating_add(*duration_ms)
            }
        };
        if !allowed {
            rule.disarm();
            continue;
        }

        let result = {
            let FaultRule { kind, runtime, .. } = &mut *rule;
            apply_kind(kind, frame, runtime)
        };

        let fired = match result {
            MutationResult::Unchanged => false,
            MutationResult::Mutated => {
                mutated = true;
                true
            }
            MutationResult::Dropped => {
                dropped = true;
                true
            }
            MutationResult::Collision(channel) => {
                collision_channel = Some(channel);
                true
            }
        };
        if !fired {
            continue;
        }

        rule.injected_count = rule.injected_count.saturating_add(1);

        // Consume duration budget for the rule that just fired.
        let mut disarm = false;
        match &mut rule.duration {
            InjectionDuration::Continuous => {}
            InjectionDuration::ShotCount { remaining, .. } => {
                *remaining = remaining.saturating_sub(1);
                disarm = *remaining == 0;
            }
            InjectionDuration::TimedMs { duration_ms } => {
                if let Some(started) = rule.runtime.armed_at_ms {
                    disarm = now_ms >= started.saturating_add(*duration_ms);
                }
            }
        }
        if disarm {
            rule.disarm();
        }
    }

    if dropped {
        return FaultAction::Drop;
    }
    if let Some(disturb_channel) = collision_channel {
        let mut collision_frame = frame.clone();
        collision_frame.channel = disturb_channel;
        collision_frame.data = frame.data.iter().map(|byte| !byte).collect();
        return FaultAction::SendWithCollision { collision_frame };
    }
    if mutated {
        return FaultAction::SendMutated;
    }
    FaultAction::PassUnmodified
}
fn default_true() -> bool {
    true
}

/// Shared fault-injection state: master arm, rule list and telemetry counters.
/// Stored inside `SharedStats::faults` so the UI popup, worker threads, the
/// virtual bus and the HTTP Control API all mutate the same rule set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaultStore {
    /// Master Arm / Bypass toggle. When false, every rule is bypassed without
    /// being disarmed.
    #[serde(default = "default_true")]
    pub master_enabled: bool,
    #[serde(default)]
    pub rules: Vec<FaultRule>,
    #[serde(default)]
    pub total_injected: u64,
    #[serde(default)]
    pub next_rule_id: u64,
}

impl Default for FaultStore {
    fn default() -> Self {
        Self {
            master_enabled: true,
            rules: Vec::new(),
            total_injected: 0,
            next_rule_id: 1,
        }
    }
}

impl FaultStore {
    /// Number of currently armed rules (shown as the launcher badge).
    pub fn active_count(&self) -> usize {
        self.rules.iter().filter(|rule| rule.enabled).count()
    }

    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_rule_id.max(1);
        self.next_rule_id = id.saturating_add(1);
        id
    }

    /// Emergency stop: disarm every rule immediately.
    pub fn stop_all(&mut self) -> usize {
        let mut disarmed = 0;
        for rule in self.rules.iter_mut() {
            if rule.enabled {
                rule.disarm();
                disarmed += 1;
            }
        }
        disarmed
    }

    pub fn clear(&mut self) {
        self.rules.clear();
        self.total_injected = 0;
    }

    pub fn find(&self, id: u64) -> Option<&FaultRule> {
        self.rules.iter().find(|rule| rule.id == id)
    }

    pub fn find_mut(&mut self, id: u64) -> Option<&mut FaultRule> {
        self.rules.iter_mut().find(|rule| rule.id == id)
    }

    /// Runs the mutation pipeline when the master arm is enabled and tracks
    /// the aggregate corrupted-frame counter.
    pub fn apply(&mut self, frame: &mut OutboundCanFrame, now_ms: u64) -> FaultAction {
        if !self.master_enabled {
            return FaultAction::PassUnmodified;
        }
        let before = self.injected_before();
        let action = apply_fault_rules(frame, &mut self.rules, now_ms);
        let after = self.injected_before();
        self.total_injected = self.total_injected.saturating_add(after - before);
        action
    }

    fn injected_before(&self) -> u64 {
        self.rules.iter().map(|rule| rule.injected_count).sum::<u64>()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tx_generator::TxMessageEntry;

    fn base_frame(id: u32, data: Vec<u8>) -> OutboundCanFrame {
        OutboundCanFrame::new(1, id, false, false, data)
    }

    fn armed(mut rule: FaultRule) -> FaultRule {
        rule.arm();
        rule
    }

    #[test]
    fn corrupt_crc_flips_target_byte_without_mutating_source_entry() {
        let entry = TxMessageEntry::new(1, 1);
        let mut frame = OutboundCanFrame::new(
            1,
            entry.id,
            entry.is_extended,
            entry.is_fd,
            entry.payload_for_tx(),
        );
        let original_source_data = entry.data.clone();
        let original_byte_seven = frame.data[7];

        let mut rules = vec![armed(FaultRule::new(
            1,
            "CRC invert",
            1,
            entry.id,
            false,
            FaultKind::CorruptCrc {
                byte_index: 7,
                xor_mask: 0xFF,
            },
            InjectionDuration::Continuous,
        ))];

        let action = apply_fault_rules(&mut frame, &mut rules, 1_000);

        assert_eq!(action, FaultAction::SendMutated);
        assert_eq!(frame.data[7], original_byte_seven ^ 0xFF);
        assert_eq!(&frame.data[..7], &entry.payload_for_tx()[..7]);
        // The configured TX generator entry must be untouched.
        assert_eq!(entry.data, original_source_data);
        assert_eq!(entry.payload_for_tx()[7], original_byte_seven);
        assert_eq!(rules[0].injected_count, 1);
        assert!(rules[0].enabled, "continuous rules stay armed");
    }

    #[test]
    fn freeze_counter_holds_nibble_for_ten_transmissions_and_keeps_sibling_bits() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Alive counter freeze",
            1,
            0x123,
            false,
            FaultKind::FreezeCounter {
                byte_index: 1,
                bit_mask: 0x0F,
            },
            InjectionDuration::Continuous,
        ))];

        for i in 0..10u8 {
            // High nibble stays 0xA; low nibble (alive counter) increments.
            let mut frame = base_frame(0x123, vec![0x00, 0xA0 | i, 0x22]);
            let action = apply_fault_rules(&mut frame, &mut rules, u64::from(i));
            assert_eq!(action, FaultAction::SendMutated);
            assert_eq!(
                frame.data[1], 0xA0,
                "low nibble must stay frozen at its armed value"
            );
            assert_eq!(
                frame.data[1] & 0xF0,
                0xA0,
                "sibling high nibble must be untouched"
            );
            assert_eq!(frame.data[0], 0x00);
            assert_eq!(frame.data[2], 0x22);
        }
        assert_eq!(rules[0].injected_count, 10);
        assert_eq!(rules[0].runtime.last_counter_byte, Some(0xA0));
    }

    #[test]
    fn freeze_counter_byte_mask_holds_full_byte_but_keeps_other_bytes() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Full byte freeze",
            1,
            0x200,
            false,
            FaultKind::FreezeCounter {
                byte_index: 0,
                bit_mask: 0xFF,
            },
            InjectionDuration::Continuous,
        ))];
        for i in 0..4u8 {
            let mut frame = base_frame(0x200, vec![0x10 + i, 0x55, i]);
            apply_fault_rules(&mut frame, &mut rules, u64::from(i));
            assert_eq!(frame.data[0], 0x10);
            assert_eq!(frame.data[1], 0x55);
            assert_eq!(frame.data[2], i);
        }
    }
    #[test]
    fn skip_counter_jumps_nibble_forward_and_preserves_high_nibble() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Skip counter",
            1,
            0x123,
            false,
            FaultKind::SkipCounter {
                byte_index: 0,
                bit_mask: 0x0F,
                step: 3,
            },
            InjectionDuration::Continuous,
        ))];
        let mut frame = base_frame(0x123, vec![0xB5, 0x00]);
        apply_fault_rules(&mut frame, &mut rules, 0);
        // 0xB5 low nibble 5 + 3 = 8 -> 0xB8
        assert_eq!(frame.data[0], 0xB8);

        let mut high_mask_rules = vec![armed(FaultRule::new(
            2,
            "Skip high nibble",
            1,
            0x123,
            false,
            FaultKind::SkipCounter {
                byte_index: 0,
                bit_mask: 0xF0,
                step: 1,
            },
            InjectionDuration::Continuous,
        ))];
        let mut frame = base_frame(0x123, vec![0x35, 0x00]);
        apply_fault_rules(&mut frame, &mut high_mask_rules, 0);
        assert_eq!(frame.data[0], 0x45);
    }

    #[test]
    fn shot_count_mutates_exactly_three_frames_then_auto_disarms() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Three shot burst",
            1,
            0x321,
            false,
            FaultKind::CorruptCrc {
                byte_index: 7,
                xor_mask: 0x01,
            },
            InjectionDuration::ShotCount {
                remaining: 3,
                total: 3,
            },
        ))];

        for shot in 0..3u64 {
            let mut frame = base_frame(0x321, vec![0u8; 8]);
            let action = apply_fault_rules(&mut frame, &mut rules, shot);
            assert_eq!(action, FaultAction::SendMutated, "shot {shot} must mutate");
            assert_eq!(frame.data[7], 0x01);
        }
        assert_eq!(rules[0].injected_count, 3);
        assert!(!rules[0].enabled, "rule must auto-disarm after the burst");
        assert_eq!(
            rules[0].duration,
            InjectionDuration::ShotCount {
                remaining: 0,
                total: 3
            }
        );

        // 4th frame passes through unmodified.
        let mut frame = base_frame(0x321, vec![0u8; 8]);
        let action = apply_fault_rules(&mut frame, &mut rules, 4);
        assert_eq!(action, FaultAction::PassUnmodified);
        assert_eq!(frame.data[7], 0x00);
        assert_eq!(rules[0].injected_count, 3);
    }

    #[test]
    fn timed_burst_expires_and_auto_disarms() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Timed burst",
            1,
            0x400,
            false,
            FaultKind::DropFrame,
            InjectionDuration::TimedMs { duration_ms: 100 },
        ))];

        let mut frame = base_frame(0x400, vec![0; 8]);
        assert_eq!(
            apply_fault_rules(&mut frame, &mut rules, 1_000),
            FaultAction::Drop
        );
        assert!(rules[0].enabled);
        assert_eq!(
            apply_fault_rules(&mut frame, &mut rules, 1_099),
            FaultAction::Drop
        );
        // Expiry: rule disarms and the frame passes through.
        assert_eq!(
            apply_fault_rules(&mut frame, &mut rules, 1_100),
            FaultAction::PassUnmodified
        );
        assert!(!rules[0].enabled);
        assert_eq!(rules[0].injected_count, 2);
    }
    #[test]
    fn dlc_mismatch_truncates_and_pads_classic_and_fd() {
        // Classic CAN: 8 -> 3 bytes, then 3 -> 8 padded with zeros.
        let mut truncate_rule = armed(FaultRule::new(
            1,
            "Short classic",
            1,
            0x100,
            false,
            FaultKind::DlcMismatch { forced_dlc: 3 },
            InjectionDuration::Continuous,
        ));
        let mut classic =
            OutboundCanFrame::new(1, 0x100, false, false, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            apply_fault_rules(&mut classic, std::slice::from_mut(&mut truncate_rule), 0),
            FaultAction::SendMutated
        );
        assert_eq!(classic.data, vec![1, 2, 3]);

        let mut pad_rule = armed(FaultRule::new(
            2,
            "Pad classic",
            1,
            0x100,
            false,
            FaultKind::DlcMismatch { forced_dlc: 8 },
            InjectionDuration::Continuous,
        ));
        assert_eq!(
            apply_fault_rules(&mut classic, std::slice::from_mut(&mut pad_rule), 0),
            FaultAction::SendMutated
        );
        assert_eq!(classic.data, vec![1, 2, 3, 0, 0, 0, 0, 0]);

        // Classical rule must never exceed the 8-byte limit.
        let mut oversized = armed(FaultRule::new(
            3,
            "Oversized classic",
            1,
            0x100,
            false,
            FaultKind::DlcMismatch { forced_dlc: 64 },
            InjectionDuration::Continuous,
        ));
        let mut classic = base_frame(0x100, vec![9; 8]);
        apply_fault_rules(&mut classic, std::slice::from_mut(&mut oversized), 0);
        assert_eq!(classic.data.len(), CLASSIC_CAN_MAX_LEN);

        // CAN FD: 64 -> 16 bytes, and 16 -> 32 padded with zeros.
        let mut fd_rule = armed(FaultRule::new(
            4,
            "Short FD",
            1,
            0x101,
            false,
            FaultKind::DlcMismatch { forced_dlc: 16 },
            InjectionDuration::Continuous,
        ));
        let mut fd = OutboundCanFrame::new(1, 0x101, false, true, vec![0xAA; 64]);
        apply_fault_rules(&mut fd, std::slice::from_mut(&mut fd_rule), 0);
        assert_eq!(fd.data.len(), 16);

        let mut fd_pad = armed(FaultRule::new(
            5,
            "Pad FD",
            1,
            0x101,
            false,
            FaultKind::DlcMismatch { forced_dlc: 32 },
            InjectionDuration::Continuous,
        ));
        apply_fault_rules(&mut fd, std::slice::from_mut(&mut fd_pad), 0);
        assert_eq!(fd.data.len(), 32);
        assert_eq!(&fd.data[..16], &[0xAA; 16]);
        assert_eq!(&fd.data[16..], &[0x00; 16]);
    }

    #[test]
    fn payload_xor_mask_applies_at_offset_and_ignores_out_of_range_bytes() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Bit flip mask",
            1,
            0x500,
            false,
            FaultKind::PayloadXorMask {
                offset: 2,
                mask: vec![0x0F, 0x80],
            },
            InjectionDuration::Continuous,
        ))];
        let mut frame = base_frame(0x500, vec![0x11, 0x22, 0x33, 0x44]);
        assert_eq!(
            apply_fault_rules(&mut frame, &mut rules, 0),
            FaultAction::SendMutated
        );
        assert_eq!(frame.data, vec![0x11, 0x22, 0x3C, 0xC4]);

        // Offset past the payload end is a no-op and does not consume shots.
        let mut far_rules = vec![armed(FaultRule::new(
            2,
            "Far mask",
            1,
            0x500,
            false,
            FaultKind::PayloadXorMask {
                offset: 12,
                mask: vec![0xFF],
            },
            InjectionDuration::ShotCount {
                remaining: 2,
                total: 2,
            },
        ))];
        let mut frame = base_frame(0x500, vec![0x11, 0x22]);
        assert_eq!(
            apply_fault_rules(&mut frame, &mut far_rules, 0),
            FaultAction::PassUnmodified
        );
        assert_eq!(
            far_rules[0].duration,
            InjectionDuration::ShotCount {
                remaining: 2,
                total: 2
            },
            "out-of-range target must not burn shots"
        );
    }
    #[test]
    fn drop_frame_and_non_matching_rules() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Mute engine data",
            1,
            0x123,
            false,
            FaultKind::DropFrame,
            InjectionDuration::ShotCount {
                remaining: 1,
                total: 1,
            },
        ))];
        // Different ID passes through.
        let mut other = base_frame(0x124, vec![1, 2, 3]);
        assert_eq!(
            apply_fault_rules(&mut other, &mut rules, 0),
            FaultAction::PassUnmodified
        );
        assert!(rules[0].enabled);

        let mut target = base_frame(0x123, vec![1, 2, 3]);
        assert_eq!(
            apply_fault_rules(&mut target, &mut rules, 1),
            FaultAction::Drop
        );
        assert!(!rules[0].enabled);
        assert_eq!(target.data, vec![1, 2, 3], "dropped frame payload is intact");
    }

    #[test]
    fn dual_channel_collision_builds_inverted_collision_frame_on_disturb_channel() {
        let mut rules = vec![armed(FaultRule::new(
            1,
            "Bit collision",
            1,
            0x321,
            false,
            FaultKind::DualChannelBitCollision { disturb_channel: 2 },
            InjectionDuration::ShotCount {
                remaining: 2,
                total: 2,
            },
        ))];
        let mut frame = base_frame(0x321, vec![0xF0, 0x0F, 0xAA]);
        let action = apply_fault_rules(&mut frame, &mut rules, 0);
        match action {
            FaultAction::SendWithCollision { collision_frame } => {
                assert_eq!(collision_frame.channel, 2);
                assert_eq!(collision_frame.can_id, 0x321);
                assert_eq!(collision_frame.data, vec![0x0F, 0xF0, 0x55]);
            }
            other => panic!("expected collision, got {other:?}"),
        }
        // The valid frame itself is transmitted unchanged on Channel A.
        assert_eq!(frame.data, vec![0xF0, 0x0F, 0xAA]);

        // Colliding a channel with itself is rejected as a no-op.
        let mut self_rules = vec![armed(FaultRule::new(
            2,
            "Self collision",
            1,
            0x321,
            false,
            FaultKind::DualChannelBitCollision { disturb_channel: 1 },
            InjectionDuration::Continuous,
        ))];
        let mut frame = base_frame(0x321, vec![0x01]);
        assert_eq!(
            apply_fault_rules(&mut frame, &mut self_rules, 0),
            FaultAction::PassUnmodified
        );
    }

    #[test]
    fn master_bypass_skips_all_rules_and_stop_all_disarms() {
        let mut store = FaultStore::default();
        let id = store.allocate_id();
        let mut rule = FaultRule::new(
            id,
            "CRC",
            1,
            0x123,
            false,
            FaultKind::CorruptCrc {
                byte_index: 0,
                xor_mask: 0xFF,
            },
            InjectionDuration::Continuous,
        );
        rule.arm();
        store.rules.push(rule);
        assert_eq!(store.active_count(), 1);

        store.master_enabled = false;
        let mut frame = base_frame(0x123, vec![0x00, 0x00]);
        assert_eq!(store.apply(&mut frame, 0), FaultAction::PassUnmodified);
        assert_eq!(frame.data, vec![0x00, 0x00]);
        assert_eq!(store.total_injected, 0);
        assert_eq!(store.active_count(), 1, "bypass does not disarm rules");

        store.master_enabled = true;
        assert_eq!(store.apply(&mut frame, 1), FaultAction::SendMutated);
        assert_eq!(frame.data, vec![0xFF, 0x00]);
        assert_eq!(store.total_injected, 1);

        assert_eq!(store.stop_all(), 1);
        assert_eq!(store.active_count(), 0);
        let mut frame = base_frame(0x123, vec![0x00, 0x00]);
        assert_eq!(store.apply(&mut frame, 2), FaultAction::PassUnmodified);
    }

    #[test]
    fn fault_rules_round_trip_through_json_with_runtime_state_skipped() {
        let mut rule = FaultRule::new(
            7,
            "JSON",
            2,
            0x1ABCDEF,
            true,
            FaultKind::FreezeCounter {
                byte_index: 3,
                bit_mask: 0x0F,
            },
            InjectionDuration::ShotCount {
                remaining: 2,
                total: 5,
            },
        );
        rule.runtime.last_counter_byte = Some(0x77);
        let json = serde_json::to_string(&rule).unwrap();
        let restored: FaultRule = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.id, 7);
        assert_eq!(restored.channel, 2);
        assert_eq!(restored.target_can_id, 0x1ABCDEF);
        assert!(restored.is_extended);
        assert_eq!(restored.kind, rule.kind);
        assert_eq!(restored.duration, rule.duration);
        assert_eq!(restored.runtime.last_counter_byte, None);
    }

    #[test]
    fn fault_kind_and_duration_serde_tags_match_control_api_docs() {
        let cases = [
            (
                FaultKind::CorruptCrc {
                    byte_index: 7,
                    xor_mask: 0xFF,
                },
                "corrupt_crc",
            ),
            (
                FaultKind::FreezeCounter {
                    byte_index: 1,
                    bit_mask: 0x0F,
                },
                "freeze_counter",
            ),
            (
                FaultKind::SkipCounter {
                    byte_index: 1,
                    bit_mask: 0x0F,
                    step: 2,
                },
                "skip_counter",
            ),
            (FaultKind::DlcMismatch { forced_dlc: 3 }, "dlc_mismatch"),
            (
                FaultKind::PayloadXorMask {
                    offset: 0,
                    mask: vec![0xFF],
                },
                "payload_xor_mask",
            ),
            (FaultKind::DropFrame, "drop_frame"),
            (
                FaultKind::DualChannelBitCollision { disturb_channel: 2 },
                "dual_channel_bit_collision",
            ),
        ];
        for (kind, tag) in cases {
            let value = serde_json::to_value(&kind).unwrap();
            assert_eq!(value["type"], tag, "unexpected serde tag for {kind:?}");
            let round_trip: FaultKind = serde_json::from_value(value).unwrap();
            assert_eq!(round_trip, kind);
        }
        assert_eq!(
            serde_json::to_value(InjectionDuration::Continuous).unwrap()["mode"],
            "continuous"
        );
        assert_eq!(
            serde_json::to_value(InjectionDuration::shot(5)).unwrap()["mode"],
            "shot_count"
        );
        assert_eq!(
            serde_json::to_value(InjectionDuration::TimedMs { duration_ms: 10 }).unwrap()["mode"],
            "timed_ms"
        );
    }
}









