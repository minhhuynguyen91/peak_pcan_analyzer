//! Pure panel editing helpers: undo/redo history, cross-panel clipboard,
//! binding copy, alignment, and z-order operations.
//!
//! These types do not depend on egui so the editing model can be unit tested
//! independently of the Panel Designer UI.

use super::{DataBinding, Guide, GuideAxis, Orientation, PanelDefinition, PanelWidget, WidgetKind};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Maximum number of undo entries kept per panel.
pub const HISTORY_LIMIT: usize = 100;
/// Consecutive edits with the same coalescing key within this window are
/// merged into a single undo step (e.g. typing in a text field or arrow-key
/// nudges).
const COALESCE_WINDOW: Duration = Duration::from_millis(750);

/// Cloneable snapshot of the editable parts of a panel definition.
///
/// The editor uses this for transaction boundaries and one-off diffs. The
/// undo/redo stacks themselves store compact [`PanelDelta`] entries instead of
/// full snapshots so unchanged widgets are never deep-cloned into history.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelSnapshot {
    pub title: String,
    pub canvas_size: [f32; 2],
    pub grid_size: f32,
    pub widgets: Vec<PanelWidget>,
    pub guides: Vec<super::Guide>,
}

impl PanelSnapshot {
    pub fn capture(panel: &PanelDefinition) -> Self {
        Self {
            title: panel.title.clone(),
            canvas_size: panel.canvas_size,
            grid_size: panel.grid_size,
            widgets: panel.widgets.clone(),
            guides: panel.guides.clone(),
        }
    }

    pub fn restore(&self, panel: &mut PanelDefinition) {
        panel.title = self.title.clone();
        panel.canvas_size = self.canvas_size;
        panel.grid_size = self.grid_size;
        panel.widgets = self.widgets.clone();
        panel.guides = self.guides.clone();
    }
}

/// Small non-widget part of a panel, stored in deltas without deep-cloning
/// widgets.
#[derive(Clone, Debug, PartialEq)]
struct PanelMeta {
    title: String,
    canvas_size: [f32; 2],
    grid_size: f32,
    guides: Vec<Guide>,
}

impl PanelMeta {
    fn from_panel(panel: &PanelDefinition) -> Self {
        Self {
            title: panel.title.clone(),
            canvas_size: panel.canvas_size,
            grid_size: panel.grid_size,
            guides: panel.guides.clone(),
        }
    }

    fn from_snapshot(snapshot: &PanelSnapshot) -> Self {
        Self {
            title: snapshot.title.clone(),
            canvas_size: snapshot.canvas_size,
            grid_size: snapshot.grid_size,
            guides: snapshot.guides.clone(),
        }
    }

    fn apply_to(&self, panel: &mut PanelDefinition) {
        panel.title = self.title.clone();
        panel.canvas_size = self.canvas_size;
        panel.grid_size = self.grid_size;
        panel.guides = self.guides.clone();
    }
}

/// Compact reversible edit stored in history. Only widgets whose contents
/// actually changed are cloned; order arrays are cheap `u64` vectors.
#[derive(Clone, Debug)]
struct PanelDelta {
    meta_before: PanelMeta,
    meta_after: PanelMeta,
    order_before: Vec<u64>,
    order_after: Vec<u64>,
    /// `before` values for every removed or modified widget ID.
    old_widgets: Vec<PanelWidget>,
    /// `after` values for every added or modified widget ID.
    new_widgets: Vec<PanelWidget>,
}

fn find_widget(widgets: &[PanelWidget], id: u64) -> Option<&PanelWidget> {
    widgets.iter().find(|w| w.id == id)
}

impl PanelDelta {
    fn from_parts(
        meta_before: PanelMeta,
        before_widgets: &[PanelWidget],
        meta_after: PanelMeta,
        after_widgets: &[PanelWidget],
    ) -> Self {
        let before_by_id: HashMap<u64, &PanelWidget> =
            before_widgets.iter().map(|w| (w.id, w)).collect();
        let after_by_id: HashMap<u64, &PanelWidget> =
            after_widgets.iter().map(|w| (w.id, w)).collect();
        let mut old_widgets = Vec::new();
        let mut new_widgets = Vec::new();
        for w in before_widgets {
            match after_by_id.get(&w.id) {
                Some(after) if *after == w => {}
                _ => old_widgets.push(w.clone()),
            }
        }
        for w in after_widgets {
            match before_by_id.get(&w.id) {
                Some(before) if *before == w => {}
                _ => new_widgets.push(w.clone()),
            }
        }
        Self {
            meta_before,
            meta_after,
            order_before: before_widgets.iter().map(|w| w.id).collect(),
            order_after: after_widgets.iter().map(|w| w.id).collect(),
            old_widgets,
            new_widgets,
        }
    }

    fn from_snapshots(before: &PanelSnapshot, after: &PanelSnapshot) -> Self {
        Self::from_parts(
            PanelMeta::from_snapshot(before),
            &before.widgets,
            PanelMeta::from_snapshot(after),
            &after.widgets,
        )
    }

    fn from_snapshot_to_panel(before: &PanelSnapshot, after: &PanelDefinition) -> Self {
        Self::from_parts(
            PanelMeta::from_snapshot(before),
            &before.widgets,
            PanelMeta::from_panel(after),
            &after.widgets,
        )
    }

    fn apply_to(&self, panel: &mut PanelDefinition, forward: bool) {
        let meta = if forward {
            &self.meta_after
        } else {
            &self.meta_before
        };
        let order = if forward {
            &self.order_after
        } else {
            &self.order_before
        };
        let changed_values = if forward {
            &self.new_widgets
        } else {
            &self.old_widgets
        };
        meta.apply_to(panel);

        // Move existing widgets out (no deep clone), overlay the few widgets
        // stored in the delta, then rebuild in the target z-order.
        let mut by_id: HashMap<u64, PanelWidget> =
            panel.widgets.drain(..).map(|w| (w.id, w)).collect();
        for widget in changed_values {
            by_id.insert(widget.id, widget.clone());
        }
        let mut rebuilt = Vec::with_capacity(order.len());
        for id in order {
            if let Some(widget) = by_id.remove(id) {
                rebuilt.push(widget);
            }
        }
        panel.widgets = rebuilt;
    }

    /// Compose two consecutive deltas (A -> B and B -> C) into one A -> C
    /// delta. Used when coalescing quick consecutive edits.
    fn compose(first: &PanelDelta, second: &PanelDelta) -> PanelDelta {
        let mut touched: HashSet<u64> = HashSet::new();
        for w in first
            .old_widgets
            .iter()
            .chain(first.new_widgets.iter())
            .chain(second.old_widgets.iter())
            .chain(second.new_widgets.iter())
        {
            touched.insert(w.id);
        }
        let mut old_widgets = Vec::new();
        let mut new_widgets = Vec::new();
        for id in touched {
            let first_touched = find_widget(&first.old_widgets, id).is_some()
                || find_widget(&first.new_widgets, id).is_some();
            let second_touched = find_widget(&second.old_widgets, id).is_some()
                || find_widget(&second.new_widgets, id).is_some();
            let old_value = if first_touched {
                find_widget(&first.old_widgets, id)
            } else if second_touched {
                find_widget(&second.old_widgets, id)
            } else {
                None
            };
            let new_value = if second_touched {
                find_widget(&second.new_widgets, id)
            } else if first_touched {
                find_widget(&first.new_widgets, id)
            } else {
                None
            };
            if old_value != new_value {
                if let Some(w) = old_value {
                    old_widgets.push(w.clone());
                }
                if let Some(w) = new_value {
                    new_widgets.push(w.clone());
                }
            }
        }
        PanelDelta {
            meta_before: first.meta_before.clone(),
            meta_after: second.meta_after.clone(),
            order_before: first.order_before.clone(),
            order_after: second.order_after.clone(),
            old_widgets,
            new_widgets,
        }
    }
}

/// FNV-1a helper used for cheap change fingerprints (no allocations).
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }
    fn u8(&mut self, value: u8) {
        self.bytes(&[value]);
    }
    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }
    fn f32(&mut self, value: f32) {
        self.bytes(&value.to_bits().to_le_bytes());
    }
    fn f64(&mut self, value: f64) {
        self.bytes(&value.to_bits().to_le_bytes());
    }
    fn opt_f64(&mut self, value: Option<f64>) {
        match value {
            Some(v) => {
                self.u8(1);
                self.f64(v);
            }
            None => self.u8(0),
        }
    }
    fn opt_f32(&mut self, value: Option<f32>) {
        match value {
            Some(v) => {
                self.u8(1);
                self.f32(v);
            }
            None => self.u8(0),
        }
    }
    fn opt_u8(&mut self, value: Option<u8>) {
        match value {
            Some(v) => {
                self.u8(1);
                self.u8(v);
            }
            None => self.u8(0),
        }
    }
    fn color(&mut self, color: [u8; 4]) {
        self.bytes(&color);
    }
    fn opt_color(&mut self, color: Option<[u8; 4]>) {
        match color {
            Some(c) => {
                self.u8(1);
                self.color(c);
            }
            None => self.u8(0),
        }
    }
    fn orientation(&mut self, orientation: Orientation) {
        self.u8(match orientation {
            Orientation::Horizontal => 0,
            Orientation::Vertical => 1,
        });
    }
    fn binding(&mut self, binding: &DataBinding) {
        match binding {
            DataBinding::None => self.u8(0),
            DataBinding::DbcSignal {
                channel,
                message_id,
                signal_name,
            } => {
                self.u8(1);
                self.u8(channel.0);
                self.u64(u64::from(*message_id));
                self.bytes(signal_name.as_bytes());
            }
            DataBinding::EnvVar { name } => {
                self.u8(2);
                self.bytes(name.as_bytes());
            }
        }
    }
    fn widget(&mut self, widget: &PanelWidget) {
        self.u64(widget.id);
        self.f32(widget.pos[0]);
        self.f32(widget.pos[1]);
        self.f32(widget.size[0]);
        self.f32(widget.size[1]);
        self.binding(&widget.binding);
        self.bool(widget.hidden);
        self.bool(widget.read_only);
        match &widget.kind {
            WidgetKind::Led {
                on_value,
                off_value,
                on_color,
                off_color,
                label,
            } => {
                self.u8(0);
                self.f64(*on_value);
                self.f64(*off_value);
                self.color(*on_color);
                self.color(*off_color);
                self.bytes(label.as_bytes());
            }
            WidgetKind::Switch {
                on_value,
                off_value,
                label,
            } => {
                self.u8(1);
                self.f64(*on_value);
                self.f64(*off_value);
                self.bytes(label.as_bytes());
            }
            WidgetKind::Odometer {
                digits,
                decimals,
                unit,
                label,
            } => {
                self.u8(2);
                self.u8(*digits);
                self.u8(*decimals);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::NumericDisplay {
                decimals,
                unit,
                label,
            } => {
                self.u8(3);
                self.u8(*decimals);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::NumericInput {
                min,
                max,
                step,
                unit,
                label,
                send_on_change,
            } => {
                self.u8(4);
                self.f64(*min);
                self.f64(*max);
                self.f64(*step);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
                self.bool(*send_on_change);
            }
            WidgetKind::Slider {
                min,
                max,
                orientation,
                label,
            } => {
                self.u8(5);
                self.opt_f64(*min);
                self.opt_f64(*max);
                self.orientation(*orientation);
                self.bytes(label.as_bytes());
            }
            WidgetKind::Button {
                press_value,
                release_value,
                label,
            } => {
                self.u8(6);
                self.f64(*press_value);
                self.opt_f64(*release_value);
                self.bytes(label.as_bytes());
            }
            WidgetKind::TextLabel { text, font_size } => {
                self.u8(7);
                self.bytes(text.as_bytes());
                self.f32(*font_size);
            }
            WidgetKind::Gauge {
                min,
                max,
                warn_threshold,
                danger_threshold,
                major_ticks,
                unit,
                label,
            } => {
                self.u8(8);
                self.opt_f64(*min);
                self.opt_f64(*max);
                self.opt_f64(*warn_threshold);
                self.opt_f64(*danger_threshold);
                self.u8(*major_ticks);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::ProgressBar {
                min,
                max,
                orientation,
                fill_color,
                warn_color,
                warn_threshold,
                show_percentage,
                unit,
                label,
            } => {
                self.u8(9);
                self.f64(*min);
                self.f64(*max);
                self.orientation(*orientation);
                self.color(*fill_color);
                self.opt_color(*warn_color);
                self.opt_f64(*warn_threshold);
                self.bool(*show_percentage);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::EnumComboBox { options, label } => {
                self.u8(10);
                self.bytes(label.as_bytes());
                self.u64(options.len() as u64);
                for option in options {
                    self.u64(option.value as u64);
                    self.bytes(option.label.as_bytes());
                }
            }
            WidgetKind::HexDisplay {
                byte_width,
                uppercase,
                show_prefix,
                label,
            } => {
                self.u8(11);
                self.u8(*byte_width);
                self.bool(*uppercase);
                self.bool(*show_prefix);
                self.bytes(label.as_bytes());
            }
            WidgetKind::MultiStateLed {
                states,
                default_color,
                label,
            } => {
                self.u8(12);
                self.color(*default_color);
                self.bytes(label.as_bytes());
                self.u64(states.len() as u64);
                for state in states {
                    self.u64(state.value as u64);
                    self.color(state.color);
                    self.bytes(state.label.as_bytes());
                }
            }
            WidgetKind::GroupBox {
                title,
                border_color,
            } => {
                self.u8(13);
                self.bytes(title.as_bytes());
                self.color(*border_color);
            }
            WidgetKind::TextInput {
                placeholder,
                label,
                send_on_enter,
                max_len,
            } => {
                self.u8(14);
                self.bytes(placeholder.as_bytes());
                self.bytes(label.as_bytes());
                self.bool(*send_on_enter);
                self.u64(*max_len as u64);
            }
            WidgetKind::TextOutput {
                prefix,
                suffix,
                label,
                monospace,
            } => {
                self.u8(15);
                self.bytes(prefix.as_bytes());
                self.bytes(suffix.as_bytes());
                self.bytes(label.as_bytes());
                self.bool(*monospace);
            }
            WidgetKind::Checkbox {
                on_value,
                off_value,
                label,
            } => {
                self.u8(16);
                self.f64(*on_value);
                self.f64(*off_value);
                self.bytes(label.as_bytes());
            }
            WidgetKind::RadioGroup { options, label } => {
                self.u8(17);
                self.bytes(label.as_bytes());
                self.u64(options.len() as u64);
                for option in options {
                    self.u64(option.value as u64);
                    self.bytes(option.label.as_bytes());
                }
            }
            WidgetKind::Dial {
                min,
                max,
                unit,
                label,
            } => {
                self.u8(18);
                self.opt_f64(*min);
                self.opt_f64(*max);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::Thermometer {
                min,
                max,
                warn_threshold,
                danger_threshold,
                unit,
                label,
            } => {
                self.u8(19);
                self.opt_f64(*min);
                self.opt_f64(*max);
                self.opt_f64(*warn_threshold);
                self.opt_f64(*danger_threshold);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::TankLevel {
                min,
                max,
                fill_color,
                show_percentage,
                unit,
                label,
            } => {
                self.u8(20);
                self.opt_f64(*min);
                self.opt_f64(*max);
                self.color(*fill_color);
                self.bool(*show_percentage);
                self.bytes(unit.as_bytes());
                self.bytes(label.as_bytes());
            }
            WidgetKind::SignalTower {
                warn_threshold,
                danger_threshold,
                label,
            } => {
                self.u8(21);
                self.opt_f64(*warn_threshold);
                self.opt_f64(*danger_threshold);
                self.bytes(label.as_bytes());
            }
        }
    }
    fn meta(&mut self, meta: &PanelMeta) {
        self.bytes(meta.title.as_bytes());
        self.f32(meta.canvas_size[0]);
        self.f32(meta.canvas_size[1]);
        self.f32(meta.grid_size);
        self.u64(meta.guides.len() as u64);
        for guide in &meta.guides {
            self.u8(match guide.axis {
                GuideAxis::Vertical => 0,
                GuideAxis::Horizontal => 1,
            });
            self.f32(guide.position);
        }
    }
    fn finish(self) -> u64 {
        self.0
    }
}

fn panel_fingerprint(meta: &PanelMeta, widgets: &[PanelWidget]) -> u64 {
    let mut hasher = Fnv::new();
    hasher.meta(meta);
    hasher.u64(widgets.len() as u64);
    for widget in widgets {
        hasher.widget(widget);
    }
    hasher.finish()
}

fn snapshot_fingerprint(snapshot: &PanelSnapshot) -> u64 {
    panel_fingerprint(&PanelMeta::from_snapshot(snapshot), &snapshot.widgets)
}

/// Fingerprint a panel as if one widget had the given replacement value.
/// Used to compute the pre-edit fingerprint for single-widget inspector edits
/// without cloning the whole panel.
fn panel_fingerprint_with_replacement(
    meta: &PanelMeta,
    widgets: &[PanelWidget],
    replacement: &PanelWidget,
) -> u64 {
    let mut hasher = Fnv::new();
    hasher.meta(meta);
    hasher.u64(widgets.len() as u64);
    for widget in widgets {
        if widget.id == replacement.id {
            hasher.widget(replacement);
        } else {
            hasher.widget(widget);
        }
    }
    hasher.finish()
}

#[derive(Clone)]
struct HistoryEntry {
    delta: PanelDelta,
    before_fingerprint: u64,
    after_fingerprint: u64,
    selection_before: Vec<u64>,
    selection_after: Vec<u64>,
    key: Option<String>,
    at: Instant,
}

#[derive(Clone)]
struct Transaction {
    before: PanelSnapshot,
    selection_before: Vec<u64>,
    started: Instant,
}

/// Per-panel history. Entries store deltas (only changed widgets) instead of
/// two full panel snapshots so undo memory and restore work scale with the
/// size of the edit rather than the whole panel.
#[derive(Clone, Default)]
pub struct PanelHistory {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    transaction: Option<Transaction>,
    /// Monotonic token bumped on every state change (including undo/redo) so
    /// callers can cheaply detect unsaved edits.
    state_token: u64,
    saved_token: u64,
}

impl PanelHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.transaction = None;
    }

    /// Monotonic state change token used for dirty tracking.
    pub fn state_token(&self) -> u64 {
        self.state_token
    }

    pub fn mark_saved(&mut self) {
        self.saved_token = self.state_token;
    }

    pub fn is_dirty(&self) -> bool {
        self.state_token != self.saved_token
    }

    fn bump_state(&mut self) {
        self.state_token = self.state_token.wrapping_add(1).max(1);
    }

    fn push_entry(&mut self, entry: HistoryEntry) {
        // Coalesce consecutive edits with the same key while they happen in
        // quick succession. The first `before` delta state is preserved so
        // one undo reverts the whole run of edits.
        if let Some(key) = entry.key.as_deref() {
            if let Some(last) = self.undo.last_mut() {
                if last.key.as_deref() == Some(key)
                    && entry.at.duration_since(last.at) <= COALESCE_WINDOW
                    && last.after_fingerprint == entry.before_fingerprint
                {
                    last.delta = PanelDelta::compose(&last.delta, &entry.delta);
                    last.after_fingerprint = entry.after_fingerprint;
                    last.selection_after = entry.selection_after;
                    last.at = entry.at;
                    self.redo.clear();
                    self.bump_state();
                    return;
                }
            }
        }
        self.undo.push(entry);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.bump_state();
    }

    /// Record an already-applied change. Returns true when a history entry was
    /// added or merged.
    pub fn record_change(
        &mut self,
        before: PanelSnapshot,
        after: PanelSnapshot,
        selection_before: Vec<u64>,
        selection_after: Vec<u64>,
        key: Option<&str>,
    ) -> bool {
        if before == after {
            return false;
        }
        let before_fingerprint = snapshot_fingerprint(&before);
        let after_fingerprint = snapshot_fingerprint(&after);
        let delta = PanelDelta::from_snapshots(&before, &after);
        self.push_entry(HistoryEntry {
            delta,
            before_fingerprint,
            after_fingerprint,
            selection_before,
            selection_after,
            key: key.map(str::to_owned),
            at: Instant::now(),
        });
        true
    }

    /// Snapshot before, run `f`, and record the change if the panel changed.
    pub fn record_mutation<R>(
        &mut self,
        panel: &mut PanelDefinition,
        selection: &mut Vec<u64>,
        key: Option<&str>,
        f: impl FnOnce(&mut PanelDefinition, &mut Vec<u64>) -> R,
    ) -> R {
        let before = PanelSnapshot::capture(panel);
        let before_fingerprint = panel_fingerprint(&PanelMeta::from_panel(panel), &panel.widgets);
        let selection_before = selection.clone();
        let result = f(panel, selection);
        let meta_after = PanelMeta::from_panel(panel);
        let after_fingerprint = panel_fingerprint(&meta_after, &panel.widgets);
        if before_fingerprint != after_fingerprint {
            let delta = PanelDelta::from_snapshot_to_panel(&before, panel);
            self.push_entry(HistoryEntry {
                delta,
                before_fingerprint,
                after_fingerprint,
                selection_before,
                selection_after: selection.clone(),
                key: key.map(str::to_owned),
                at: Instant::now(),
            });
        }
        result
    }

    /// Record an edit that changed only one existing widget (inspector field
    /// edit). Unlike `record_change`, this clones only the edited widget
    /// instead of every widget in the panel.
    pub fn record_widget_change(
        &mut self,
        panel: &PanelDefinition,
        before_widget: &PanelWidget,
        selection_before: Vec<u64>,
        selection_after: Vec<u64>,
        key: Option<&str>,
    ) -> bool {
        let Some(after_widget) = panel.widgets.iter().find(|w| w.id == before_widget.id) else {
            return false;
        };
        if before_widget == after_widget {
            return false;
        }
        let meta = PanelMeta::from_panel(panel);
        let before_fingerprint =
            panel_fingerprint_with_replacement(&meta, &panel.widgets, before_widget);
        let after_fingerprint = panel_fingerprint(&meta, &panel.widgets);
        let order: Vec<u64> = panel.widgets.iter().map(|w| w.id).collect();
        let delta = PanelDelta {
            meta_before: meta.clone(),
            meta_after: meta,
            order_before: order.clone(),
            order_after: order,
            old_widgets: vec![before_widget.clone()],
            new_widgets: vec![after_widget.clone()],
        };
        self.push_entry(HistoryEntry {
            delta,
            before_fingerprint,
            after_fingerprint,
            selection_before,
            selection_after,
            key: key.map(str::to_owned),
            at: Instant::now(),
        });
        true
    }

    /// Begin a continuous interaction (drag/resize). The history entry is
    /// only committed on `commit_transaction` if the panel actually changed.
    pub fn begin_transaction(&mut self, panel: &PanelDefinition, selection: &[u64]) {
        self.transaction = Some(Transaction {
            before: PanelSnapshot::capture(panel),
            selection_before: selection.to_vec(),
            started: Instant::now(),
        });
    }

    pub fn has_transaction(&self) -> bool {
        self.transaction.is_some()
    }

    pub fn commit_transaction(&mut self, panel: &PanelDefinition, selection: &[u64]) -> bool {
        let Some(txn) = self.transaction.take() else {
            return false;
        };
        let before_fingerprint =
            panel_fingerprint(&PanelMeta::from_snapshot(&txn.before), &txn.before.widgets);
        let meta_after = PanelMeta::from_panel(panel);
        let after_fingerprint = panel_fingerprint(&meta_after, &panel.widgets);
        if before_fingerprint == after_fingerprint {
            return false;
        }
        let delta = PanelDelta::from_snapshot_to_panel(&txn.before, panel);
        self.push_entry(HistoryEntry {
            delta,
            before_fingerprint,
            after_fingerprint,
            selection_before: txn.selection_before,
            selection_after: selection.to_vec(),
            key: None,
            at: Instant::now(),
        });
        true
    }

    pub fn cancel_transaction(&mut self) {
        self.transaction = None;
    }

    pub fn undo(&mut self, panel: &mut PanelDefinition, selection: &mut Vec<u64>) -> bool {
        // An open drag transaction is not undoable until committed; cancel it
        // so undo always acts on completed history entries.
        self.transaction = None;
        let Some(entry) = self.undo.pop() else {
            return false;
        };
        entry.delta.apply_to(panel, false);
        *selection = entry.selection_before.clone();
        normalize_selection(selection, panel);
        self.redo.push(entry);
        self.bump_state();
        true
    }

    pub fn redo(&mut self, panel: &mut PanelDefinition, selection: &mut Vec<u64>) -> bool {
        self.transaction = None;
        let Some(entry) = self.redo.pop() else {
            return false;
        };
        entry.delta.apply_to(panel, true);
        *selection = entry.selection_after.clone();
        normalize_selection(selection, panel);
        self.undo.push(entry);
        self.bump_state();
        true
    }
}

/// Remove selection IDs that no longer exist and deduplicate the list while
/// preserving order (the last entry is the primary selection).
pub fn normalize_selection(selection: &mut Vec<u64>, panel: &PanelDefinition) {
    let existing: std::collections::HashSet<u64> = panel.widgets.iter().map(|w| w.id).collect();
    let mut seen = std::collections::HashSet::new();
    selection.retain(|id| existing.contains(id) && seen.insert(*id));
}

/// Shared clipboard for panel widgets and data bindings.
/// Owned by the application so it works across all open panel windows.
#[derive(Clone, Debug, Default)]
pub struct PanelClipboard {
    widgets: Vec<PanelWidget>,
    paste_serial: u32,
    pub binding: Option<DataBinding>,
}

impl PanelClipboard {
    pub fn has_widgets(&self) -> bool {
        !self.widgets.is_empty()
    }

    pub fn has_binding(&self) -> bool {
        self.binding.is_some()
    }

    /// Copy the selected widgets in panel z-order. Positions are preserved;
    /// widget IDs are regenerated on paste.
    pub fn copy_widgets(&mut self, panel: &PanelDefinition, ids: &[u64]) -> bool {
        self.widgets = panel
            .widgets
            .iter()
            .filter(|w| ids.contains(&w.id))
            .cloned()
            .collect();
        self.paste_serial = 0;
        !self.widgets.is_empty()
    }

    pub fn copy_binding(&mut self, panel: &PanelDefinition, id: u64) -> bool {
        if let Some(w) = panel.widgets.iter().find(|w| w.id == id) {
            self.binding = Some(w.binding.clone());
            true
        } else {
            false
        }
    }

    /// Paste copied widgets into `panel` with fresh IDs and a cascading
    /// offset. Returns the new widget IDs in panel z-order.
    pub fn paste_widgets(&mut self, panel: &mut PanelDefinition, grid_size: f32) -> Vec<u64> {
        if self.widgets.is_empty() {
            return Vec::new();
        }
        self.paste_serial = self.paste_serial.saturating_add(1);
        let step = grid_size.max(16.0);
        let offset = step * self.paste_serial as f32;
        let mut next_id = panel.widgets.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        let mut pasted_ids = Vec::with_capacity(self.widgets.len());
        for template in &self.widgets {
            let mut w = template.clone();
            w.id = next_id;
            next_id += 1;
            w.pos[0] = (w.pos[0] + offset).max(0.0);
            w.pos[1] = (w.pos[1] + offset).max(0.0);
            pasted_ids.push(w.id);
            panel.widgets.push(w);
        }
        pasted_ids
    }

    /// Duplicate selected widgets locally without disturbing the clipboard.
    pub fn duplicate_widgets(panel: &mut PanelDefinition, ids: &[u64], grid_size: f32) -> Vec<u64> {
        let offset = grid_size.max(16.0);
        let mut next_id = panel.widgets.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        let sources: Vec<PanelWidget> = panel
            .widgets
            .iter()
            .filter(|w| ids.contains(&w.id))
            .cloned()
            .collect();
        let mut new_ids = Vec::with_capacity(sources.len());
        for mut src in sources {
            src.id = next_id;
            next_id += 1;
            src.pos[0] += offset;
            src.pos[1] += offset;
            new_ids.push(src.id);
            panel.widgets.push(src);
        }
        new_ids
    }
}

fn widget_accepts_binding(widget: &PanelWidget, binding: &DataBinding) -> bool {
    match &widget.kind {
        WidgetKind::TextLabel { .. } => false,
        WidgetKind::TextInput { .. } | WidgetKind::TextOutput { .. } => {
            matches!(binding, DataBinding::EnvVar { .. })
        }
        _ => true,
    }
}

/// Apply the copied binding to every selected widget that accepts it.
/// Returns `(applied, skipped)`.
pub fn paste_binding_to_selection(
    clipboard: &PanelClipboard,
    panel: &mut PanelDefinition,
    ids: &[u64],
) -> (usize, usize) {
    let Some(binding) = clipboard.binding.as_ref() else {
        return (0, 0);
    };
    let mut applied = 0;
    let mut skipped = 0;
    for w in &mut panel.widgets {
        if !ids.contains(&w.id) {
            continue;
        }
        if widget_accepts_binding(w, binding) {
            w.binding = binding.clone();
            applied += 1;
        } else {
            skipped += 1;
        }
    }
    (applied, skipped)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignOp {
    Left,
    Right,
    Top,
    Bottom,
    CenterHorizontal,
    CenterVertical,
}

/// Align selected widgets relative to the selection bounding box.
pub fn align_selection(panel: &mut PanelDefinition, ids: &[u64], op: AlignOp) -> bool {
    let selected: Vec<usize> = panel
        .widgets
        .iter()
        .enumerate()
        .filter(|(_, w)| ids.contains(&w.id))
        .map(|(i, _)| i)
        .collect();
    if selected.len() < 2 {
        return false;
    }
    let min_x = selected
        .iter()
        .map(|&i| panel.widgets[i].pos[0])
        .fold(f32::INFINITY, f32::min);
    let min_y = selected
        .iter()
        .map(|&i| panel.widgets[i].pos[1])
        .fold(f32::INFINITY, f32::min);
    let max_right = selected
        .iter()
        .map(|&i| panel.widgets[i].pos[0] + panel.widgets[i].size[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let max_bottom = selected
        .iter()
        .map(|&i| panel.widgets[i].pos[1] + panel.widgets[i].size[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let center_x = (min_x + max_right) / 2.0;
    let center_y = (min_y + max_bottom) / 2.0;

    let before: Vec<[f32; 2]> = selected.iter().map(|&i| panel.widgets[i].pos).collect();
    for &i in &selected {
        let w = &mut panel.widgets[i];
        match op {
            AlignOp::Left => w.pos[0] = min_x,
            AlignOp::Right => w.pos[0] = max_right - w.size[0],
            AlignOp::Top => w.pos[1] = min_y,
            AlignOp::Bottom => w.pos[1] = max_bottom - w.size[1],
            AlignOp::CenterHorizontal => w.pos[0] = center_x - w.size[0] / 2.0,
            AlignOp::CenterVertical => w.pos[1] = center_y - w.size[1] / 2.0,
        }
        w.pos[0] = w.pos[0].max(0.0);
        w.pos[1] = w.pos[1].max(0.0);
    }
    selected
        .iter()
        .zip(before)
        .any(|(&i, old)| panel.widgets[i].pos != old)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZOrderOp {
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
}

fn reorder_selection(panel: &mut PanelDefinition, ids: &[u64], op: ZOrderOp) -> bool {
    let is_selected = |w: &PanelWidget| ids.contains(&w.id);
    let before: Vec<u64> = panel.widgets.iter().map(|w| w.id).collect();
    match op {
        ZOrderOp::BringToFront => {
            let mut selected: Vec<PanelWidget> = panel
                .widgets
                .iter()
                .filter(|w| is_selected(w))
                .cloned()
                .collect();
            panel.widgets.retain(|w| !is_selected(w));
            panel.widgets.append(&mut selected);
        }
        ZOrderOp::SendToBack => {
            let mut selected: Vec<PanelWidget> = panel
                .widgets
                .iter()
                .filter(|w| is_selected(w))
                .cloned()
                .collect();
            panel.widgets.retain(|w| !is_selected(w));
            selected.append(&mut panel.widgets);
            panel.widgets = selected;
        }
        ZOrderOp::BringForward => {
            for i in (0..panel.widgets.len().saturating_sub(1)).rev() {
                if is_selected(&panel.widgets[i]) && !is_selected(&panel.widgets[i + 1]) {
                    panel.widgets.swap(i, i + 1);
                }
            }
        }
        ZOrderOp::SendBackward => {
            for i in 1..panel.widgets.len() {
                if is_selected(&panel.widgets[i]) && !is_selected(&panel.widgets[i - 1]) {
                    panel.widgets.swap(i, i - 1);
                }
            }
        }
    }
    before != panel.widgets.iter().map(|w| w.id).collect::<Vec<_>>()
}

pub fn reorder_selection_in_panel(panel: &mut PanelDefinition, ids: &[u64], op: ZOrderOp) -> bool {
    if ids.is_empty() {
        return false;
    }
    reorder_selection(panel, ids, op)
}

/// Return widget IDs whose rectangles intersect the given canvas-space rect.
pub fn widgets_intersecting_rect(
    panel: &PanelDefinition,
    min: [f32; 2],
    max: [f32; 2],
) -> Vec<u64> {
    let x0 = min[0].min(max[0]);
    let y0 = min[1].min(max[1]);
    let x1 = min[0].max(max[0]);
    let y1 = min[1].max(max[1]);
    panel
        .widgets
        .iter()
        .filter(|w| {
            let wx0 = w.pos[0];
            let wy0 = w.pos[1];
            let wx1 = w.pos[0] + w.size[0];
            let wy1 = w.pos[1] + w.size[1];
            wx0 <= x1 && wx1 >= x0 && wy0 <= y1 && wy1 >= y0
        })
        .map(|w| w.id)
        .collect()
}

/// Arrangement modes offered by the multi-selection auto-layout helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoLayoutKind {
    Row,
    Column,
    Grid,
    Stack,
    Form,
}

/// Arrange the selected widgets into rows, columns, a grid, a stack, or a
/// label/field form. Returns true when any position changed.
pub fn apply_auto_layout(panel: &mut PanelDefinition, ids: &[u64], kind: AutoLayoutKind) -> bool {
    let selected: Vec<usize> = panel
        .widgets
        .iter()
        .enumerate()
        .filter(|(_, w)| ids.contains(&w.id))
        .map(|(i, _)| i)
        .collect();
    if selected.len() < 2 {
        return false;
    }
    let gap = panel.grid_size.max(8.0);
    let start_x = selected
        .iter()
        .map(|&i| panel.widgets[i].pos[0])
        .fold(f32::INFINITY, f32::min);
    let start_y = selected
        .iter()
        .map(|&i| panel.widgets[i].pos[1])
        .fold(f32::INFINITY, f32::min);
    let before: Vec<[f32; 2]> = selected.iter().map(|&i| panel.widgets[i].pos).collect();

    match kind {
        AutoLayoutKind::Row => {
            let mut x = start_x;
            for &i in &selected {
                panel.widgets[i].pos = [x, start_y];
                x += panel.widgets[i].size[0] + gap;
            }
        }
        AutoLayoutKind::Column => {
            let mut y = start_y;
            for &i in &selected {
                panel.widgets[i].pos = [start_x, y];
                y += panel.widgets[i].size[1] + gap;
            }
        }
        AutoLayoutKind::Grid => {
            let cols = (selected.len() as f32).sqrt().ceil().max(1.0) as usize;
            let cell_w = selected
                .iter()
                .map(|&i| panel.widgets[i].size[0])
                .fold(0.0_f32, f32::max);
            let cell_h = selected
                .iter()
                .map(|&i| panel.widgets[i].size[1])
                .fold(0.0_f32, f32::max);
            for (slot, &i) in selected.iter().enumerate() {
                let col = slot % cols;
                let row = slot / cols;
                panel.widgets[i].pos = [
                    start_x + col as f32 * (cell_w + gap),
                    start_y + row as f32 * (cell_h + gap),
                ];
            }
        }
        AutoLayoutKind::Stack => {
            for &i in &selected {
                panel.widgets[i].pos = [start_x, start_y];
            }
        }
        AutoLayoutKind::Form => {
            let left_width = selected
                .iter()
                .step_by(2)
                .map(|&i| panel.widgets[i].size[0])
                .fold(0.0_f32, f32::max);
            let mut y = start_y;
            for pair in selected.chunks(2) {
                let left = pair[0];
                let left_h = panel.widgets[left].size[1];
                panel.widgets[left].pos = [start_x, y];
                if let Some(&right) = pair.get(1) {
                    let right_h = panel.widgets[right].size[1];
                    panel.widgets[right].pos = [start_x + left_width + gap, y];
                    y += left_h.max(right_h) + gap;
                } else {
                    y += left_h + gap;
                }
            }
        }
    }

    for &i in &selected {
        panel.widgets[i].pos[0] = panel.widgets[i].pos[0].max(0.0);
        panel.widgets[i].pos[1] = panel.widgets[i].pos[1].max(0.0);
    }
    selected
        .iter()
        .zip(before)
        .any(|(&i, old)| panel.widgets[i].pos != old)
}

/// Resize every selected widget to match the primary (last) selected widget.
pub fn match_selection_size(panel: &mut PanelDefinition, ids: &[u64]) -> bool {
    let source = ids
        .last()
        .copied()
        .and_then(|id| panel.widgets.iter().find(|w| w.id == id))
        .or_else(|| panel.widgets.iter().rev().find(|w| ids.contains(&w.id)));
    let Some(source_size) = source.map(|w| w.size) else {
        return false;
    };
    let mut changed = false;
    for w in &mut panel.widgets {
        if ids.contains(&w.id) && w.size != source_size {
            w.size = source_size;
            changed = true;
        }
    }
    changed
}

/// Suggested size presets for the widget's type.
pub fn widget_size_presets(kind: &WidgetKind) -> &'static [(&'static str, [f32; 2])] {
    const SMALL_CONTROL: &[(&str, [f32; 2])] = &[
        ("Compact", [72.0, 28.0]),
        ("Default", [100.0, 40.0]),
        ("Wide", [160.0, 44.0]),
    ];
    const FORM_CONTROL: &[(&str, [f32; 2])] = &[
        ("Compact", [120.0, 32.0]),
        ("Default", [140.0, 44.0]),
        ("Wide", [220.0, 44.0]),
    ];
    const SQUARE_GAUGE: &[(&str, [f32; 2])] = &[
        ("Small", [100.0, 100.0]),
        ("Default", [140.0, 140.0]),
        ("Large", [200.0, 200.0]),
    ];
    const TALL_INDICATOR: &[(&str, [f32; 2])] = &[
        ("Small", [56.0, 120.0]),
        ("Default", [90.0, 150.0]),
        ("Large", [120.0, 200.0]),
    ];
    const LABEL: &[(&str, [f32; 2])] = &[
        ("Small", [80.0, 24.0]),
        ("Default", [140.0, 32.0]),
        ("Wide", [240.0, 48.0]),
    ];
    const GROUP: &[(&str, [f32; 2])] = &[
        ("Small", [160.0, 120.0]),
        ("Default", [240.0, 160.0]),
        ("Large", [320.0, 240.0]),
    ];
    const RADIO: &[(&str, [f32; 2])] = &[
        ("Compact", [100.0, 64.0]),
        ("Default", [140.0, 80.0]),
        ("Wide", [200.0, 100.0]),
    ];
    const READOUT: &[(&str, [f32; 2])] = &[
        ("Compact", [100.0, 36.0]),
        ("Default", [120.0, 44.0]),
        ("Wide", [180.0, 50.0]),
    ];

    match kind {
        WidgetKind::Led { .. }
        | WidgetKind::Switch { .. }
        | WidgetKind::Checkbox { .. }
        | WidgetKind::Button { .. } => SMALL_CONTROL,
        WidgetKind::NumericInput { .. }
        | WidgetKind::Slider { .. }
        | WidgetKind::EnumComboBox { .. }
        | WidgetKind::HexDisplay { .. }
        | WidgetKind::ProgressBar { .. }
        | WidgetKind::TextInput { .. }
        | WidgetKind::TextOutput { .. } => FORM_CONTROL,
        WidgetKind::Gauge { .. } | WidgetKind::Dial { .. } => SQUARE_GAUGE,
        WidgetKind::Thermometer { .. }
        | WidgetKind::TankLevel { .. }
        | WidgetKind::SignalTower { .. } => TALL_INDICATOR,
        WidgetKind::TextLabel { .. } => LABEL,
        WidgetKind::GroupBox { .. } => GROUP,
        WidgetKind::RadioGroup { .. } | WidgetKind::MultiStateLed { .. } => RADIO,
        WidgetKind::Odometer { .. } | WidgetKind::NumericDisplay { .. } => READOUT,
    }
}

/// Result of smart edge/center/guide snapping for a drag.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SmartSnap {
    pub delta: [f32; 2],
    pub guide_x: Option<f32>,
    pub guide_y: Option<f32>,
}

/// Result of smart edge/guide snapping for a resize.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResizeSnap {
    pub size: [f32; 2],
    pub guide_x: Option<f32>,
    pub guide_y: Option<f32>,
}

fn snap_axis(anchors: &[f32], targets: &[f32], threshold: f32) -> Option<(f32, f32)> {
    let mut best: Option<(f32, f32)> = None;
    for &anchor in anchors {
        for &target in targets {
            let correction = target - anchor;
            if correction.abs() <= threshold
                && best.map_or(true, |(current, _)| correction.abs() < current.abs())
            {
                best = Some((correction, target));
            }
        }
    }
    best
}

fn collect_snap_targets(panel: &PanelDefinition, excluded: &[u64]) -> (Vec<f32>, Vec<f32>) {
    let mut xs = vec![0.0, panel.canvas_size[0] / 2.0, panel.canvas_size[0]];
    let mut ys = vec![0.0, panel.canvas_size[1] / 2.0, panel.canvas_size[1]];
    for w in &panel.widgets {
        if excluded.contains(&w.id) {
            continue;
        }
        xs.push(w.pos[0]);
        xs.push(w.pos[0] + w.size[0] / 2.0);
        xs.push(w.pos[0] + w.size[0]);
        ys.push(w.pos[1]);
        ys.push(w.pos[1] + w.size[1] / 2.0);
        ys.push(w.pos[1] + w.size[1]);
    }
    for guide in &panel.guides {
        match guide.axis {
            GuideAxis::Vertical => xs.push(guide.position),
            GuideAxis::Horizontal => ys.push(guide.position),
        }
    }
    (xs, ys)
}

fn grid_snap_correction(value: f32, grid_size: f32) -> f32 {
    if grid_size > 0.0 {
        (value / grid_size).round() * grid_size - value
    } else {
        0.0
    }
}

/// Compute the final movement delta for dragging the selection, applying smart
/// edge/center/guide snapping when close to a target and falling back to grid
/// snapping on axes with no smart match.
#[allow(clippy::too_many_arguments)]
pub fn smart_snap_drag(
    panel: &PanelDefinition,
    ids: &[u64],
    origins: &[(u64, [f32; 2])],
    raw_delta: [f32; 2],
    grid_size: f32,
    snap_to_grid: bool,
    smart_guides: bool,
    threshold: f32,
) -> SmartSnap {
    if origins.is_empty() {
        return SmartSnap {
            delta: raw_delta,
            ..SmartSnap::default()
        };
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(id, origin) in origins {
        if !ids.contains(&id) {
            continue;
        }
        let size = panel
            .widgets
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.size)
            .unwrap_or([0.0, 0.0]);
        let x = origin[0] + raw_delta[0];
        let y = origin[1] + raw_delta[1];
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + size[0]);
        max_y = max_y.max(y + size[1]);
    }
    if !min_x.is_finite() {
        return SmartSnap {
            delta: raw_delta,
            ..SmartSnap::default()
        };
    }
    let (targets_x, targets_y) = collect_snap_targets(panel, ids);
    let x_anchors = [min_x, (min_x + max_x) / 2.0, max_x];
    let y_anchors = [min_y, (min_y + max_y) / 2.0, max_y];

    let (dx, guide_x) = if smart_guides {
        if let Some((correction, target)) = snap_axis(&x_anchors, &targets_x, threshold) {
            (correction, Some(target))
        } else if snap_to_grid {
            (grid_snap_correction(min_x, grid_size), None)
        } else {
            (0.0, None)
        }
    } else if snap_to_grid {
        (grid_snap_correction(min_x, grid_size), None)
    } else {
        (0.0, None)
    };
    let (dy, guide_y) = if smart_guides {
        if let Some((correction, target)) = snap_axis(&y_anchors, &targets_y, threshold) {
            (correction, Some(target))
        } else if snap_to_grid {
            (grid_snap_correction(min_y, grid_size), None)
        } else {
            (0.0, None)
        }
    } else if snap_to_grid {
        (grid_snap_correction(min_y, grid_size), None)
    } else {
        (0.0, None)
    };
    SmartSnap {
        delta: [raw_delta[0] + dx, raw_delta[1] + dy],
        guide_x,
        guide_y,
    }
}

/// Compute a snapped widget size while resizing its bottom-right corner.
#[allow(clippy::too_many_arguments)]
pub fn smart_snap_resize(
    panel: &PanelDefinition,
    widget_id: u64,
    pos: [f32; 2],
    origin_size: [f32; 2],
    raw_delta: [f32; 2],
    grid_size: f32,
    snap_to_grid: bool,
    smart_guides: bool,
    threshold: f32,
) -> ResizeSnap {
    let raw_w = (origin_size[0] + raw_delta[0]).max(24.0);
    let raw_h = (origin_size[1] + raw_delta[1]).max(24.0);
    let (targets_x, targets_y) = collect_snap_targets(panel, &[widget_id]);
    let right = pos[0] + raw_w;
    let bottom = pos[1] + raw_h;

    let (w, guide_x) = if smart_guides {
        if let Some((correction, target)) = snap_axis(&[right], &targets_x, threshold) {
            ((right + correction - pos[0]).max(24.0), Some(target))
        } else if snap_to_grid {
            (
                if grid_size > 0.0 {
                    (raw_w / grid_size).round() * grid_size
                } else {
                    raw_w
                }
                .max(24.0),
                None,
            )
        } else {
            (raw_w, None)
        }
    } else if snap_to_grid {
        (
            if grid_size > 0.0 {
                (raw_w / grid_size).round() * grid_size
            } else {
                raw_w
            }
            .max(24.0),
            None,
        )
    } else {
        (raw_w, None)
    };
    let (h, guide_y) = if smart_guides {
        if let Some((correction, target)) = snap_axis(&[bottom], &targets_y, threshold) {
            ((bottom + correction - pos[1]).max(24.0), Some(target))
        } else if snap_to_grid {
            (
                if grid_size > 0.0 {
                    (raw_h / grid_size).round() * grid_size
                } else {
                    raw_h
                }
                .max(24.0),
                None,
            )
        } else {
            (raw_h, None)
        }
    } else if snap_to_grid {
        (
            if grid_size > 0.0 {
                (raw_h / grid_size).round() * grid_size
            } else {
                raw_h
            }
            .max(24.0),
            None,
        )
    } else {
        (raw_h, None)
    };
    ResizeSnap {
        size: [w.max(24.0), h.max(24.0)],
        guide_x,
        guide_y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::{DataBinding, Orientation};

    fn widget(id: u64, pos: [f32; 2], kind: WidgetKind) -> PanelWidget {
        PanelWidget {
            id,
            pos,
            size: [100.0, 40.0],
            binding: DataBinding::None,
            kind,
            hidden: false,
            read_only: false,
        }
    }

    fn panel(widgets: Vec<PanelWidget>) -> PanelDefinition {
        PanelDefinition {
            id: 1,
            title: "P".to_string(),
            canvas_size: [800.0, 600.0],
            grid_size: 16.0,
            guides: Vec::new(),
            widgets,
        }
    }

    fn switch(label: &str) -> WidgetKind {
        WidgetKind::Switch {
            on_value: 1.0,
            off_value: 0.0,
            label: label.to_string(),
        }
    }

    #[test]
    fn undo_redo_restores_panels_and_selection() {
        let mut p = panel(vec![widget(1, [0.0, 0.0], switch("A"))]);
        let mut sel = vec![1];
        let mut h = PanelHistory::new();
        h.record_mutation(&mut p, &mut sel, Some("move:1"), |p, _| {
            p.widgets[0].pos = [32.0, 16.0];
        });
        assert!(h.can_undo());
        assert!(h.undo(&mut p, &mut sel));
        assert_eq!(p.widgets[0].pos, [0.0, 0.0]);
        assert_eq!(sel, vec![1]);
        assert!(h.can_redo());
        assert!(h.redo(&mut p, &mut sel));
        assert_eq!(p.widgets[0].pos, [32.0, 16.0]);
    }

    #[test]
    fn coalesces_nearby_edits_with_same_key_and_clears_redo() {
        let mut p = panel(vec![widget(1, [0.0, 0.0], switch("A"))]);
        let mut sel = vec![1];
        let mut h = PanelHistory::new();
        h.record_mutation(&mut p, &mut sel, Some("nudge"), |p, _| {
            p.widgets[0].pos[0] = 16.0;
        });
        h.record_mutation(&mut p, &mut sel, Some("nudge"), |p, _| {
            p.widgets[0].pos[0] = 32.0;
        });
        assert_eq!(h.undo.len(), 1);
        assert!(h.undo(&mut p, &mut sel));
        assert_eq!(p.widgets[0].pos[0], 0.0);
        h.record_mutation(&mut p, &mut sel, Some("other"), |p, _| {
            p.widgets[0].pos[0] = 48.0;
        });
        assert!(!h.can_redo());
    }

    #[test]
    fn history_is_limited() {
        let mut p = panel(vec![widget(1, [0.0, 0.0], switch("A"))]);
        let mut sel = vec![1];
        let mut h = PanelHistory::new();
        for i in 0..(HISTORY_LIMIT + 10) {
            h.record_mutation(&mut p, &mut sel, Some(&format!("k{i}")), |p, _| {
                p.widgets[0].pos[0] = i as f32;
            });
        }
        assert_eq!(h.undo.len(), HISTORY_LIMIT);
    }

    #[test]
    fn widget_change_delta_records_and_restores_single_widget_edit() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("A")),
            widget(2, [10.0, 10.0], switch("B")),
        ]);
        let before_widget = p.widgets[0].clone();
        p.widgets[0].pos = [48.0, 32.0];
        let mut h = PanelHistory::new();
        assert!(h.record_widget_change(&p, &before_widget, vec![1], vec![1], Some("inspector:1"),));
        assert_eq!(h.undo.len(), 1);
        assert_eq!(h.undo[0].delta.old_widgets.len(), 1);
        assert_eq!(h.undo[0].delta.new_widgets.len(), 1);
        let mut sel = vec![1];
        assert!(h.undo(&mut p, &mut sel));
        assert_eq!(p.widgets[0].pos, [0.0, 0.0]);
        assert_eq!(p.widgets[1].pos, [10.0, 10.0]);
        assert!(h.redo(&mut p, &mut sel));
        assert_eq!(p.widgets[0].pos, [48.0, 32.0]);
    }

    #[test]
    fn dirty_tracking_marks_saved_and_detects_further_edits() {
        let mut p = panel(vec![widget(1, [0.0, 0.0], switch("A"))]);
        let mut sel = vec![1];
        let mut h = PanelHistory::new();
        assert!(!h.is_dirty());
        h.record_mutation(&mut p, &mut sel, Some("move"), |p, _| {
            p.widgets[0].pos[0] = 16.0;
        });
        assert!(h.is_dirty());
        h.mark_saved();
        assert!(!h.is_dirty());
        h.record_mutation(&mut p, &mut sel, Some("move2"), |p, _| {
            p.widgets[0].pos[0] = 32.0;
        });
        assert!(h.is_dirty());
        assert!(h.undo(&mut p, &mut sel));
        assert!(h.is_dirty());
        assert!(h.redo(&mut p, &mut sel));
        assert!(h.is_dirty());
    }

    #[test]
    fn transaction_records_only_real_changes() {
        let mut p = panel(vec![widget(1, [0.0, 0.0], switch("A"))]);
        let sel = vec![1];
        let mut h = PanelHistory::new();
        h.begin_transaction(&p, &sel);
        assert!(!h.commit_transaction(&p, &sel));
        h.begin_transaction(&p, &sel);
        p.widgets[0].size = [120.0, 40.0];
        assert!(h.commit_transaction(&p, &sel));
        assert!(h.can_undo());
    }

    #[test]
    fn clipboard_pastes_fresh_ids_offsets_and_cascades() {
        let src = panel(vec![
            widget(1, [10.0, 10.0], switch("A")),
            widget(2, [50.0, 50.0], switch("B")),
        ]);
        let mut clip = PanelClipboard::default();
        assert!(clip.copy_widgets(&src, &[1, 2]));
        let mut dst = panel(vec![widget(10, [0.0, 0.0], switch("C"))]);
        let first = clip.paste_widgets(&mut dst, 16.0);
        assert_eq!(first, vec![11, 12]);
        assert_eq!(dst.widgets[1].pos, [26.0, 26.0]);
        let second = clip.paste_widgets(&mut dst, 16.0);
        assert_eq!(second, vec![13, 14]);
        assert_eq!(dst.widgets[3].pos, [42.0, 42.0]);
    }

    #[test]
    fn duplicate_preserves_positions_with_offset() {
        let mut p = panel(vec![widget(1, [40.0, 20.0], switch("A"))]);
        let ids = PanelClipboard::duplicate_widgets(&mut p, &[1], 16.0);
        assert_eq!(ids, vec![2]);
        assert_eq!(p.widgets[1].pos, [56.0, 36.0]);
    }

    #[test]
    fn binding_copy_skips_incompatible_text_widgets() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("A")),
            widget(
                2,
                [0.0, 0.0],
                WidgetKind::TextLabel {
                    text: "x".to_string(),
                    font_size: 14.0,
                },
            ),
            widget(3, [0.0, 0.0], switch("B")),
        ]);
        p.widgets[0].binding = DataBinding::DbcSignal {
            channel: crate::panel::ChannelId(1),
            message_id: 0x100,
            signal_name: "Sig".to_string(),
        };
        let mut clip = PanelClipboard::default();
        assert!(clip.copy_binding(&p, 1));
        let (applied, skipped) = paste_binding_to_selection(&clip, &mut p, &[2, 3]);
        assert_eq!((applied, skipped), (1, 1));
        assert_eq!(p.widgets[2].binding, p.widgets[0].binding);
    }

    #[test]
    fn align_and_z_order_work() {
        let mut p = panel(vec![
            widget(1, [10.0, 10.0], switch("A")),
            widget(2, [60.0, 40.0], switch("B")),
        ]);
        p.widgets[1].size = [20.0, 40.0];
        assert!(align_selection(&mut p, &[1, 2], AlignOp::Left));
        assert_eq!(p.widgets[1].pos[0], 10.0);
        assert!(align_selection(&mut p, &[1, 2], AlignOp::Right));
        assert_eq!(p.widgets[1].pos[0], 90.0);
        assert!(reorder_selection_in_panel(
            &mut p,
            &[1],
            ZOrderOp::BringToFront
        ));
        assert_eq!(p.widgets.last().unwrap().id, 1);
        assert!(reorder_selection_in_panel(
            &mut p,
            &[1],
            ZOrderOp::SendToBack
        ));
        assert_eq!(p.widgets.first().unwrap().id, 1);
    }

    #[test]
    fn marquee_intersection_finds_touching_widgets() {
        let p = panel(vec![
            widget(1, [10.0, 10.0], switch("A")),
            widget(2, [200.0, 200.0], switch("B")),
        ]);
        assert_eq!(
            widgets_intersecting_rect(&p, [0.0, 0.0], [50.0, 50.0]),
            vec![1]
        );
    }

    #[test]
    fn auto_layout_helpers_arrange_selected_widgets() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("A")),
            widget(2, [0.0, 0.0], switch("B")),
            widget(3, [0.0, 0.0], switch("C")),
        ]);
        // All test widgets are 100x40; gap is grid_size = 16.
        assert!(apply_auto_layout(&mut p, &[1, 2, 3], AutoLayoutKind::Row));
        assert_eq!(p.widgets[0].pos, [0.0, 0.0]);
        assert_eq!(p.widgets[1].pos, [116.0, 0.0]);
        assert_eq!(p.widgets[2].pos, [232.0, 0.0]);

        assert!(apply_auto_layout(
            &mut p,
            &[1, 2, 3],
            AutoLayoutKind::Column
        ));
        assert_eq!(p.widgets[0].pos, [0.0, 0.0]);
        assert_eq!(p.widgets[1].pos, [0.0, 56.0]);
        assert_eq!(p.widgets[2].pos, [0.0, 112.0]);

        assert!(apply_auto_layout(&mut p, &[1, 2, 3], AutoLayoutKind::Grid));
        assert_eq!(p.widgets[0].pos, [0.0, 0.0]);
        assert_eq!(p.widgets[1].pos, [116.0, 0.0]);
        assert_eq!(p.widgets[2].pos, [0.0, 56.0]);

        assert!(apply_auto_layout(&mut p, &[1, 2, 3], AutoLayoutKind::Stack));
        assert!(p.widgets.iter().all(|w| w.pos == [0.0, 0.0]));

        assert!(apply_auto_layout(&mut p, &[1, 2, 3], AutoLayoutKind::Form));
        assert_eq!(p.widgets[0].pos, [0.0, 0.0]);
        assert_eq!(p.widgets[1].pos, [116.0, 0.0]);
        assert_eq!(p.widgets[2].pos, [0.0, 56.0]);
    }

    #[test]
    fn match_selection_size_uses_primary_selection() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("A")),
            widget(2, [0.0, 0.0], switch("B")),
        ]);
        p.widgets[0].size = [80.0, 30.0];
        p.widgets[1].size = [200.0, 70.0];
        assert!(match_selection_size(&mut p, &[1, 2]));
        assert_eq!(p.widgets[0].size, [200.0, 70.0]);
        assert_eq!(p.widgets[1].size, [200.0, 70.0]);
    }

    #[test]
    fn size_presets_are_available_for_every_widget_kind() {
        for p in [
            widget_size_presets(&switch("A")),
            widget_size_presets(&WidgetKind::TextLabel {
                text: "x".into(),
                font_size: 14.0,
            }),
            widget_size_presets(&WidgetKind::group_box("G", [1, 2, 3, 4])),
        ] {
            assert!(p.len() >= 3);
            assert!(p
                .iter()
                .all(|(name, size)| { !name.is_empty() && size[0] >= 24.0 && size[1] >= 24.0 }));
        }
    }

    #[test]
    fn smart_snap_drag_snaps_edges_centers_and_guides() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("Moving")),
            widget(2, [200.0, 100.0], switch("Fixed")),
        ]);
        // Moving widget bbox right edge at 100 + raw 95 = 195; fixed left edge
        // is 200, within threshold 6 -> snap delta to 100.
        let snap = smart_snap_drag(
            &p,
            &[1],
            &[(1, [0.0, 0.0])],
            [95.0, 0.0],
            16.0,
            true,
            true,
            6.0,
        );
        assert_eq!(snap.delta[0], 100.0);
        assert_eq!(snap.guide_x, Some(200.0));

        // Guide snap wins over grid when within threshold.
        p.guides.push(super::super::Guide {
            axis: GuideAxis::Vertical,
            position: 43.0,
        });
        let snap = smart_snap_drag(
            &p,
            &[1],
            &[(1, [0.0, 0.0])],
            [40.0, 0.0],
            16.0,
            true,
            true,
            6.0,
        );
        assert_eq!(snap.delta[0], 43.0);
        assert_eq!(snap.guide_x, Some(43.0));

        // With no smart target, grid snapping still applies.
        let snap = smart_snap_drag(
            &p,
            &[1],
            &[(1, [0.0, 0.0])],
            [10.0, 10.0],
            16.0,
            true,
            false,
            6.0,
        );
        assert_eq!(snap.delta, [16.0, 16.0]);
    }

    #[test]
    fn smart_snap_drag_snaps_widget_centers() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("Moving")),
            widget(2, [230.0, 100.0], switch("Fixed")),
        ]);
        p.widgets[0].size = [100.0, 40.0];
        p.widgets[1].size = [60.0, 40.0];
        let snap = smart_snap_drag(
            &p,
            &[1],
            &[(1, [0.0, 0.0])],
            [205.0, 0.0],
            16.0,
            true,
            true,
            6.0,
        );
        assert_eq!(snap.delta[0], 210.0);
        assert_eq!(snap.guide_x, Some(260.0));
    }

    #[test]
    fn smart_snap_resize_snaps_right_and_bottom_edges() {
        let p = panel(vec![
            widget(1, [0.0, 0.0], switch("Resize")),
            widget(2, [200.0, 120.0], switch("Fixed")),
        ]);
        let snap = smart_snap_resize(
            &p,
            1,
            [0.0, 0.0],
            [100.0, 40.0],
            [95.0, 75.0],
            16.0,
            true,
            true,
            6.0,
        );
        assert_eq!(snap.size, [200.0, 120.0]);
        assert_eq!(snap.guide_x, Some(200.0));
        assert_eq!(snap.guide_y, Some(120.0));
    }

    #[test]
    fn guides_default_empty_and_round_trip() {
        let legacy: PanelDefinition = serde_json::from_str(
            r#"{"id":1,"title":"P","canvas_size":[800.0,600.0],"grid_size":16.0,"widgets":[]}"#,
        )
        .unwrap();
        assert!(legacy.guides.is_empty());
        let mut p = legacy;
        p.guides.push(super::super::Guide {
            axis: GuideAxis::Horizontal,
            position: 64.0,
        });
        let json = serde_json::to_string(&p).unwrap();
        let loaded: PanelDefinition = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, p);
    }

    #[test]
    fn hidden_widgets_survive_serialization_default_false() {
        let raw = r#"{
            "id": 1, "pos": [0.0, 0.0], "size": [100.0, 40.0],
            "binding": "None",
            "kind": { "Switch": { "on_value": 1.0, "off_value": 0.0, "label": "S", "send_on_change": true } }
        }"#;
        let w: PanelWidget = serde_json::from_str(raw).unwrap();
        assert!(!w.hidden);
        let _ = Orientation::Horizontal;
    }
}
