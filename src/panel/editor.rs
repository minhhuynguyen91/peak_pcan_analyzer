//! Pure panel editing helpers: undo/redo history, cross-panel clipboard,
//! binding copy, alignment, and z-order operations.
//!
//! These types do not depend on egui so the editing model can be unit tested
//! independently of the Panel Designer UI.

use super::{DataBinding, GuideAxis, PanelDefinition, PanelWidget, WidgetKind};
use std::time::{Duration, Instant};

/// Maximum number of undo entries kept per panel.
pub const HISTORY_LIMIT: usize = 100;
/// Consecutive edits with the same coalescing key within this window are
/// merged into a single undo step (e.g. typing in a text field or arrow-key
/// nudges).
const COALESCE_WINDOW: Duration = Duration::from_millis(750);

/// Cloneable snapshot of the editable parts of a panel definition.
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

#[derive(Clone)]
struct HistoryEntry {
    before: PanelSnapshot,
    after: PanelSnapshot,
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

/// Per-panel snapshot history. Panel definitions are small enough that
/// snapshotting avoids the complexity of invertible per-field commands.
#[derive(Clone, Default)]
pub struct PanelHistory {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    transaction: Option<Transaction>,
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

    fn push_entry(&mut self, entry: HistoryEntry) {
        // Coalesce consecutive edits with the same key while they happen in
        // quick succession. The first `before` snapshot is preserved so one
        // undo reverts the whole run of edits.
        if let Some(key) = entry.key.as_deref() {
            if let Some(last) = self.undo.last_mut() {
                if last.key.as_deref() == Some(key)
                    && entry.at.duration_since(last.at) <= COALESCE_WINDOW
                    && last.after == entry.before
                {
                    last.after = entry.after;
                    last.selection_after = entry.selection_after;
                    last.at = entry.at;
                    self.redo.clear();
                    return;
                }
            }
        }
        self.undo.push(entry);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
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
        self.push_entry(HistoryEntry {
            before,
            after,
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
        let selection_before = selection.clone();
        let result = f(panel, selection);
        let after = PanelSnapshot::capture(panel);
        self.record_change(before, after, selection_before, selection.clone(), key);
        result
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
        let after = PanelSnapshot::capture(panel);
        if txn.before == after {
            return false;
        }
        self.push_entry(HistoryEntry {
            before: txn.before,
            after,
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
        entry.before.restore(panel);
        *selection = entry.selection_before.clone();
        normalize_selection(selection, panel);
        self.redo.push(entry);
        true
    }

    pub fn redo(&mut self, panel: &mut PanelDefinition, selection: &mut Vec<u64>) -> bool {
        self.transaction = None;
        let Some(entry) = self.redo.pop() else {
            return false;
        };
        entry.after.restore(panel);
        *selection = entry.selection_after.clone();
        normalize_selection(selection, panel);
        self.undo.push(entry);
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
