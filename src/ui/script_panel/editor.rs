use eframe::egui::{self, Color32};

use crate::script_engine::{ScriptEntry, ScriptStatus};
use crate::ui::theme::AppColors;

/// Translucent red background used to highlight the failing line.
fn error_line_background() -> Color32 {
    Color32::from_rgba_unmultiplied(220, 50, 50, 45)
}

pub(super) fn render_code_editor(
    entry: &mut ScriptEntry,
    jump_line: Option<usize>,
    dark_mode: bool,
    ctx: &egui::Context,
) {
    let error = match entry.state.lock().ok().map(|state| state.clone()) {
        Some(ScriptStatus::Failed(error)) => Some(error),
        _ => None,
    };
    let error_signature = error
        .as_ref()
        .map(|error| format!("{}|{}", error.exc_type, error.line.unwrap_or(0)));

    // The error line highlight is dropped as soon as the buffer is edited, and
    // restored whenever a new failure is reported for this script.
    let track_id = egui::Id::new(("script_editor_error_tracking", entry.name.clone()));
    let (stored_signature, edited_since_error) = ctx
        .data(|data| data.get_temp::<(Option<String>, bool)>(track_id))
        .unwrap_or((None, false));
    let edited_since_error = if stored_signature == error_signature {
        edited_since_error
    } else {
        false
    };

    let error_line = error
        .as_ref()
        .and_then(|error| error.line)
        .filter(|_| !edited_since_error);
    let error_range = error_line.and_then(|line| line_byte_range(&entry.code, line));
    let line_starts = line_char_starts(&entry.code);
    let line_count = line_starts.len().max(1);
    let editor_id = egui::Id::new(("script_editor", entry.name.clone()));

    egui::CentralPanel::default().show(ctx, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("script_editor_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let font_id = egui::TextStyle::Monospace.resolve(ui.style());
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                let char_width = ui.fonts(|fonts| fonts.glyph_width(&font_id, '0'));
                let digits = line_count.to_string().len().max(2);
                let gutter_width = char_width * digits as f32 + 12.0;
                let muted = AppColors::text_muted(dark_mode);
                let highlight = AppColors::stop_coral(dark_mode);
                let line_background = error_line_background();

                // Clicking the `Line X` badge places the cursor on that line.
                if let Some(line) = jump_line {
                    if let Some(char_start) = line_starts.get(line.saturating_sub(1)).copied() {
                        let cursor = egui::text::CCursor::new(char_start);
                        let mut state =
                            egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                        egui::TextEdit::store_state(ui.ctx(), editor_id, state);
                        ui.ctx()
                            .memory_mut(|memory| memory.request_focus(editor_id));
                    }
                }

                let mut layouter = |ui: &egui::Ui, string: &str, wrap_width: f32| {
                    let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
                    let mut layout_job = egui_extras::syntax_highlighting::highlight(
                        ui.ctx(),
                        ui.style(),
                        &theme,
                        string,
                        "py",
                    );
                    layout_job.wrap.max_width = wrap_width;
                    if let Some((start, end)) = error_range {
                        apply_line_background(&mut layout_job, start, end, line_background);
                    }
                    ui.fonts(|fonts| fonts.layout_job(layout_job))
                };

                ui.horizontal_top(|ui| {
                    let gutter_height = row_height * line_count as f32;
                    let (gutter_rect, _) = ui.allocate_exact_size(
                        egui::vec2(gutter_width, gutter_height),
                        egui::Sense::hover(),
                    );

                    let editor_size = egui::vec2(
                        ui.available_width(),
                        ui.available_height().max(gutter_height),
                    );
                    let output = ui
                        .allocate_ui_with_layout(
                            editor_size,
                            egui::Layout::centered_and_justified(egui::Direction::TopDown),
                            |ui| {
                                egui::TextEdit::multiline(&mut entry.code)
                                    .id(editor_id)
                                    .font(egui::TextStyle::Monospace)
                                    .code_editor()
                                    .layouter(&mut layouter)
                                    .show(ui)
                            },
                        )
                        .inner;

                    // Synced read-only line number gutter.
                    let painter = ui
                        .painter()
                        .with_clip_rect(gutter_rect.intersect(ui.clip_rect()));
                    for (index, char_start) in line_starts.iter().enumerate() {
                        let local = output
                            .galley
                            .pos_from_ccursor(egui::text::CCursor::new(*char_start));
                        let y = output.galley_pos.y + local.center().y;
                        let color = if error_line == Some(index + 1) {
                            highlight
                        } else {
                            muted
                        };
                        painter.text(
                            egui::pos2(gutter_rect.right() - 4.0, y),
                            egui::Align2::RIGHT_CENTER,
                            (index + 1).to_string(),
                            font_id.clone(),
                            color,
                        );
                    }

                    if output.response.changed() {
                        ctx.data_mut(|data| {
                            data.insert_temp(track_id, (error_signature.clone(), true))
                        });
                    }

                    if let Some(line) = jump_line {
                        if let Some(char_start) = line_starts.get(line.saturating_sub(1)).copied() {
                            let cursor = egui::text::CCursor::new(char_start);
                            let local = output.galley.pos_from_ccursor(cursor);
                            let rect = egui::Rect::from_min_size(
                                output.galley_pos + local.min.to_vec2(),
                                egui::vec2(1.0, local.height().max(row_height)),
                            );
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                    }
                });
            });
    });
}

/// Character offsets (into the `TextEdit` buffer) of the start of every line.
fn line_char_starts(code: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    let mut char_index = 0usize;
    for ch in code.chars() {
        char_index += 1;
        if ch == '\n' {
            starts.push(char_index);
        }
    }
    starts
}

/// Byte range of a 1-based line inside `code`, excluding the trailing newline.
fn line_byte_range(code: &str, line: usize) -> Option<(usize, usize)> {
    if line == 0 {
        return None;
    }
    let start = if line == 1 {
        0
    } else {
        let mut current = 1usize;
        let mut found = None;
        for (index, ch) in code.char_indices() {
            if ch == '\n' {
                current += 1;
                if current == line {
                    found = Some(index + 1);
                    break;
                }
            }
        }
        found?
    };
    if start > code.len() {
        return None;
    }
    let end = code[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(code.len());
    Some((start, end))
}

/// Paint a background color behind the `start..end` byte range of a layout job.
fn apply_line_background(
    job: &mut egui::text::LayoutJob,
    start: usize,
    end: usize,
    color: Color32,
) {
    let mut sections = Vec::with_capacity(job.sections.len() + 2);
    for section in std::mem::take(&mut job.sections) {
        let range = section.byte_range.clone();
        if end <= range.start || start >= range.end {
            sections.push(section);
            continue;
        }
        if range.start < start {
            let mut before = section.clone();
            before.byte_range = range.start..start;
            sections.push(before);
        }
        let inside_start = range.start.max(start);
        let inside_end = range.end.min(end);
        let mut inside = section.clone();
        inside.byte_range = inside_start..inside_end;
        inside.format.background = color;
        sections.push(inside);
        if range.end > end {
            let mut after = section;
            after.byte_range = end..range.end;
            sections.push(after);
        }
    }
    job.sections = sections;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_helpers_map_one_based_lines_to_ranges() {
        let code = "a = 1\nb = 2\n\nc = 3";
        assert_eq!(line_char_starts(code), vec![0, 6, 12, 13]);
        assert_eq!(line_byte_range(code, 1), Some((0, 5)));
        assert_eq!(line_byte_range(code, 2), Some((6, 11)));
        assert_eq!(line_byte_range(code, 3), Some((12, 12)));
        assert_eq!(line_byte_range(code, 4), Some((13, 18)));
        assert_eq!(line_byte_range(code, 5), None);
        assert_eq!(line_byte_range(code, 0), None);
    }

    #[test]
    fn line_char_starts_track_unicode_widths() {
        let code = "x = 'é'\ny = 2";
        let starts = line_char_starts(code);
        // "x = 'é'\n" is 8 characters even though it is 9 bytes.
        assert_eq!(starts, vec![0, 8]);
    }
}
