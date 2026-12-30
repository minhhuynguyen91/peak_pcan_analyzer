use crate::panel::{ChannelId, DataBinding, PanelWidget, WidgetKind};
use eframe::egui;

/// Renders the Property Inspector for the selected widget.
///
/// Returns `true` if the widget's binding or properties changed.
pub fn render_inspector(
    ui: &mut egui::Ui,
    widget: &mut PanelWidget,
    dark_mode: bool,
    dbc_can1: &crate::dbc::DbcDatabase,
    dbc_can2: &crate::dbc::DbcDatabase,
    env_var_names: &[String],
) -> bool {
    let mut changed = false;
    ui.heading("Property Inspector");
    ui.separator();

    // Position / size.
    ui.label("Position");
    ui.horizontal(|ui| {
        ui.label("X");
        if ui.add(egui::DragValue::new(&mut widget.pos[0])).changed() {
            changed = true;
        }
        ui.label("Y");
        if ui.add(egui::DragValue::new(&mut widget.pos[1])).changed() {
            changed = true;
        }
    });
    ui.label("Size");
    ui.horizontal(|ui| {
        ui.label("W");
        if ui.add(egui::DragValue::new(&mut widget.size[0])).changed() {
            changed = true;
        }
        ui.label("H");
        if ui.add(egui::DragValue::new(&mut widget.size[1])).changed() {
            changed = true;
        }
    });

    ui.separator();
    ui.label("Data Binding");
    let mut binding_kind = match &widget.binding {
        DataBinding::None => 0,
        DataBinding::DbcSignal { .. } => 1,
        DataBinding::EnvVar { .. } => 2,
    };
    egui::ComboBox::from_label("Source")
        .selected_text(match binding_kind {
            0 => "None",
            1 => "DBC Signal",
            2 => "Environment Variable",
            _ => "None",
        })
        .show_ui(ui, |ui| {
            if ui.selectable_value(&mut binding_kind, 0, "None").clicked() {
                widget.binding = DataBinding::None;
                changed = true;
            }
            if ui.selectable_value(&mut binding_kind, 1, "DBC Signal").clicked() {
                widget.binding = DataBinding::DbcSignal {
                    channel: crate::panel::ChannelId(1),
                    message_id: 0,
                    signal_name: String::new(),
                };
                changed = true;
            }
            if ui.selectable_value(&mut binding_kind, 2, "Environment Variable").clicked() {
                widget.binding = DataBinding::EnvVar {
                    name: env_var_names.first().cloned().unwrap_or_default(),
                };
                changed = true;
            }
        });

    // DBC Signal sub-editors.
    if let DataBinding::DbcSignal {
        channel,
        message_id,
        signal_name,
    } = &mut widget.binding
    {
        // Work on locals to avoid &mut reference borrow conflicts across combo boxes.
        let mut ch = channel.0;
        let mut mid = *message_id;
        let mut sname = signal_name.clone();

        egui::ComboBox::from_label("Channel")
            .selected_text(format!("CAN {}", ch))
            .show_ui(ui, |ui| {
                if ui.selectable_value(&mut ch, 1, "CAN 1").clicked() {
                    mid = 0;
                    sname.clear();
                    changed = true;
                }
                if ui.selectable_value(&mut ch, 2, "CAN 2").clicked() {
                    mid = 0;
                    sname.clear();
                    changed = true;
                }
            });

        let dbc = if ch == 1 { dbc_can1 } else { dbc_can2 };
        let messages: Vec<(u32, String)> = dbc
            .message_names
            .iter()
            .map(|((id, _), name)| (*id, name.clone()))
            .collect();
        // Message selector.
        egui::ComboBox::from_label("Message")
            .selected_text(format!("0x{:X}", mid))
            .show_ui(ui, |ui| {
                for (id, name) in &messages {
                    if ui.selectable_value(&mut mid, *id, format!("{} (0x{:X})", name, id)).clicked() {
                        sname.clear();
                        changed = true;
                    }
                }
            });

        // Signal selector.
        if let Some((_, signals)) = dbc.editable_message(mid, false) {
            egui::ComboBox::from_label("Signal")
                .selected_text(if sname.is_empty() { "(none)" } else { sname.as_str() })
                .show_ui(ui, |ui| {
                    for sig in &signals {
                        if ui.selectable_value(&mut sname, sig.name.clone(), &sig.name).clicked() {
                            changed = true;
                        }
                    }
                });
        }

        channel.0 = ch;
        *message_id = mid;
        *signal_name = sname;
    }

    if let DataBinding::EnvVar { name } = &mut widget.binding {
        egui::ComboBox::from_label("Variable")
            .selected_text(if name.is_empty() { "(none)" } else { name.as_str() })
            .show_ui(ui, |ui| {
                for n in env_var_names {
                    if ui.selectable_value(name, n.clone(), n).clicked() {
                        changed = true;
                    }
                }
            });
    }

    // Widget-specific properties.
    ui.separator();
    match &mut widget.kind {
        WidgetKind::Led {
            on_value,
            off_value,
            label,
            ..
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("On value");
                if ui.add(egui::DragValue::new(on_value).speed(0.1)).changed() {
                    changed = true;
                }
                ui.label("Off value");
                if ui.add(egui::DragValue::new(off_value).speed(0.1)).changed() {
                    changed = true;
                }
            });
        }
        WidgetKind::Switch {
            on_value,
            off_value,
            label,
            send_on_change,
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("On value");
                if ui.add(egui::DragValue::new(on_value).speed(0.1)).changed() {
                    changed = true;
                }
                ui.label("Off value");
                if ui.add(egui::DragValue::new(off_value).speed(0.1)).changed() {
                    changed = true;
                }
            });
            if ui.checkbox(send_on_change, "Send on change").changed() {
                changed = true;
            }
        }
        WidgetKind::Odometer {
            digits,
            decimals,
            unit,
            label,
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Digits");
                if ui.add(egui::DragValue::new(digits).range(1..=10)).changed() {
                    changed = true;
                }
                ui.label("Decimals");
                if ui.add(egui::DragValue::new(decimals).range(0..=6)).changed() {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Unit");
                if ui.text_edit_singleline(unit).changed() {
                    changed = true;
                }
            });
        }
        WidgetKind::NumericDisplay {
            decimals,
            unit,
            label,
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Decimals");
                if ui.add(egui::DragValue::new(decimals).range(0..=6)).changed() {
                    changed = true;
                }
                ui.label("Unit");
                if ui.text_edit_singleline(unit).changed() {
                    changed = true;
                }
            });
        }
        WidgetKind::NumericInput {
            min,
            max,
            step,
            unit,
            label,
            send_on_change,
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Min");
                if ui.add(egui::DragValue::new(min).speed(0.1)).changed() {
                    changed = true;
                }
                ui.label("Max");
                if ui.add(egui::DragValue::new(max).speed(0.1)).changed() {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Step");
                if ui.add(egui::DragValue::new(step).speed(0.01)).changed() {
                    changed = true;
                }
                ui.label("Unit");
                if ui.text_edit_singleline(unit).changed() {
                    changed = true;
                }
            });
            if ui.checkbox(send_on_change, "Send on change").changed() {
                changed = true;
            }
        }
        WidgetKind::Slider {
            min,
            max,
            orientation,
            label,
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Min");
                if ui.add(egui::DragValue::new(min).speed(0.1)).changed() {
                    changed = true;
                }
                ui.label("Max");
                if ui.add(egui::DragValue::new(max).speed(0.1)).changed() {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Orientation");
                egui::ComboBox::from_label("")
                    .selected_text(match orientation {
                        crate::panel::Orientation::Horizontal => "Horizontal",
                        crate::panel::Orientation::Vertical => "Vertical",
                    })
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(matches!(orientation, crate::panel::Orientation::Horizontal), "Horizontal").clicked() {
                            *orientation = crate::panel::Orientation::Horizontal;
                            changed = true;
                        }
                        if ui.selectable_label(matches!(orientation, crate::panel::Orientation::Vertical), "Vertical").clicked() {
                            *orientation = crate::panel::Orientation::Vertical;
                            changed = true;
                        }
                    });
            });
        }
        WidgetKind::Button {
            press_value,
            release_value,
            label,
        } => {
            ui.label("Label");
            if ui.text_edit_singleline(label).changed() {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Press value");
                if ui.add(egui::DragValue::new(press_value).speed(0.1)).changed() {
                    changed = true;
                }
                ui.label("Release value");
                let mut has_release = release_value.is_some();
                if ui.checkbox(&mut has_release, "Has release").changed() {
                    if has_release {
                        *release_value = Some(0.0);
                    } else {
                        *release_value = None;
                    }
                    changed = true;
                }
                if let Some(rv) = release_value {
                    if ui.add(egui::DragValue::new(rv).speed(0.1)).changed() {
                        changed = true;
                    }
                }
            });
        }
        WidgetKind::TextLabel { text, font_size } => {
            ui.label("Text");
            if ui.text_edit_multiline(text).changed() {
                changed = true;
            }
            ui.label("Font size");
            if ui.add(egui::DragValue::new(font_size).speed(0.5)).changed() {
                changed = true;
            }
        }
    }

    changed
}
