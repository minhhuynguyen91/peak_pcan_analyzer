//! Pure panel editing helpers: undo/redo history, cross-panel clipboard,
//! style/binding copy, alignment, and z-order operations.
//!
//! These types do not depend on egui so the editing model can be unit tested
//! independently of the Panel Designer UI.

use super::{DataBinding, PanelDefinition, PanelWidget, WidgetKind};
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
}

impl PanelSnapshot {
    pub fn capture(panel: &PanelDefinition) -> Self {
        Self {
            title: panel.title.clone(),
            canvas_size: panel.canvas_size,
            grid_size: panel.grid_size,
            widgets: panel.widgets.clone(),
        }
    }

    pub fn restore(&self, panel: &mut PanelDefinition) {
        panel.title = self.title.clone();
        panel.canvas_size = self.canvas_size;
        panel.grid_size = self.grid_size;
        panel.widgets = self.widgets.clone();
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

/// Shared clipboard for panel widgets, widget styles, and data bindings.
/// Owned by the application so it works across all open panel windows.
#[derive(Clone, Debug, Default)]
pub struct PanelClipboard {
    widgets: Vec<PanelWidget>,
    paste_serial: u32,
    pub style: Option<WidgetKind>,
    pub binding: Option<DataBinding>,
}

impl PanelClipboard {
    pub fn has_widgets(&self) -> bool {
        !self.widgets.is_empty()
    }

    pub fn has_style(&self) -> bool {
        self.style.is_some()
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

    pub fn copy_kind(&mut self, panel: &PanelDefinition, id: u64) -> bool {
        if let Some(w) = panel.widgets.iter().find(|w| w.id == id) {
            self.style = Some(w.kind.clone());
            true
        } else {
            false
        }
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

pub fn same_widget_variant(a: &WidgetKind, b: &WidgetKind) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// Apply the copied widget style to matching selected widgets. Returns
/// `(applied, skipped)` counts. Only widgets of the same type are restyled.
pub fn paste_style_to_selection(
    clipboard: &PanelClipboard,
    panel: &mut PanelDefinition,
    ids: &[u64],
) -> (usize, usize) {
    let Some(style) = clipboard.style.as_ref() else {
        return (0, 0);
    };
    let mut applied = 0;
    let mut skipped = 0;
    for w in &mut panel.widgets {
        if !ids.contains(&w.id) {
            continue;
        }
        if same_widget_variant(&w.kind, style) {
            w.kind = style.clone();
            applied += 1;
        } else {
            skipped += 1;
        }
    }
    (applied, skipped)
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
        let mut sel = vec![1];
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
    fn style_copy_only_restyles_same_variant() {
        let mut p = panel(vec![
            widget(1, [0.0, 0.0], switch("Styled")),
            widget(
                2,
                [0.0, 0.0],
                WidgetKind::Led {
                    on_value: 1.0,
                    off_value: 0.0,
                    on_color: [0, 255, 0, 255],
                    off_color: [0, 0, 0, 255],
                    label: "L".to_string(),
                },
            ),
            widget(3, [0.0, 0.0], switch("Target")),
        ]);
        let mut clip = PanelClipboard::default();
        assert!(clip.copy_kind(&p, 1));
        let (applied, skipped) = paste_style_to_selection(&clip, &mut p, &[2, 3]);
        assert_eq!((applied, skipped), (1, 1));
        assert_eq!(p.widgets[2].kind, switch("Styled"));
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
