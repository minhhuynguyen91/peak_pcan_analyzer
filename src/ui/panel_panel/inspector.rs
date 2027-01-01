use crate::panel::editor::widget_size_presets;
use crate::panel::{ChannelId, DataBinding, PanelWidget, WidgetKind};
use crate::ui::panel_panel::InspectorTab;
use eframe::egui;

fn optional_range_field(ui: &mut egui::Ui, label: &str, value: &mut Option<f64>) -> bool {
    let mut changed = false;
    ui.label(label);
    let mut automatic = value.is_none();
    if ui.checkbox(&mut automatic, "Auto").changed() {
        *value = if automatic { None } else { Some(0.0) };
        changed = true;
    }
    if let Some(value) = value {
        if ui.add(egui::DragValue::new(value).speed(0.1)).changed() {
            changed = true;
        }
    }
    changed
}

fn lookup_message_signals(
    dbc: &crate::dbc::DbcDatabase,
    message_id: u32,
) -> Option<(bool, String, Vec<crate::dbc::EditableDbcSignal>)> {
    if let Some((name, sigs)) = dbc.editable_message(message_id, false) {
        Some((false, name, sigs))
    } else {
        dbc.editable_message(message_id, true)
            .map(|(name, sigs)| (true, name, sigs))
    }
}

pub fn render_inspector(
    ui: &mut egui::Ui,
    widget: &mut PanelWidget,
    _dark_mode: bool,
    dbc_can1: &crate::dbc::DbcDatabase,
    dbc_can2: &crate::dbc::DbcDatabase,
    env_var_names: &[String],
    signal_search_query: &mut String,
    delete_requested: &mut bool,
    active_tab: &mut InspectorTab,
) -> bool {
    let mut changed = false;

    ui.heading("Property Inspector");
    ui.horizontal(|ui| {
        ui.selectable_value(active_tab, InspectorTab::Widget, "Widget");
        ui.selectable_value(active_tab, InspectorTab::Binding, "Binding");
        ui.selectable_value(active_tab, InspectorTab::Visibility, "Visibility");
    });
    ui.separator();

    egui::ScrollArea::vertical()
        .id_salt(("panel_inspector_inner_scroll", widget.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if *active_tab == InspectorTab::Widget {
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
            let mut preset_size: Option<[f32; 2]> = None;
            ui.horizontal_wrapped(|ui| {
                ui.label("Presets:");
                for &(label, size) in widget_size_presets(&widget.kind) {
                    if ui.small_button(label).clicked() {
                        preset_size = Some(size);
                    }
                }
            });
            if let Some(size) = preset_size {
                if widget.size != size {
                    widget.size = size;
                    changed = true;
                }
            }

            ui.add_space(4.0);
            if ui.button("Delete Widget").clicked() {
                *delete_requested = true;
            }
            }

            if *active_tab == InspectorTab::Binding {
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
                    if ui
                        .selectable_value(&mut binding_kind, 1, "DBC Signal")
                        .clicked()
                    {
                        widget.binding = DataBinding::DbcSignal {
                            channel: ChannelId(1),
                            message_id: 0,
                            signal_name: String::new(),
                        };
                        changed = true;
                    }
                    if ui
                        .selectable_value(&mut binding_kind, 2, "Environment Variable")
                        .clicked()
                    {
                        widget.binding = DataBinding::EnvVar {
                            name: env_var_names.first().cloned().unwrap_or_default(),
                        };
                        changed = true;
                    }
                });

            let picker_open_id = ui.make_persistent_id("dbc_signal_picker_open");

            if let DataBinding::DbcSignal {
                channel,
                message_id,
                signal_name,
            } = &mut widget.binding
            {
                let mut ch = channel.0;
                let mut mid = *message_id;
                let mut sname = signal_name.clone();

                let mut picker_open = ui.data_mut(|d| {
                    d.get_temp::<bool>(picker_open_id)
                        .unwrap_or_else(|| sname.is_empty())
                });

                egui::ComboBox::from_label("Channel")
                    .selected_text(format!("CAN {}", ch))
                    .show_ui(ui, |ui| {
                        if ui.selectable_value(&mut ch, 1, "CAN 1").clicked() {
                            mid = 0;
                            sname.clear();
                            picker_open = true;
                            changed = true;
                        }
                        if ui.selectable_value(&mut ch, 2, "CAN 2").clicked() {
                            mid = 0;
                            sname.clear();
                            picker_open = true;
                            changed = true;
                        }
                    });

                let dbc = if ch == 1 { dbc_can1 } else { dbc_can2 };
                let mut catalog = dbc.signal_catalog();
                catalog.sort_by(|a, b| {
                    a.signal_name
                        .to_ascii_lowercase()
                        .cmp(&b.signal_name.to_ascii_lowercase())
                        .then_with(|| a.id.cmp(&b.id))
                });

                if !sname.is_empty() {
                    if let Some(bound) = catalog
                        .iter()
                        .find(|item| item.id == mid && item.signal_name == sname)
                    {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("Signal: {}", bound.signal_name))
                                    .strong(),
                            )
                            .truncate(),
                        );
                        let unit_str = if bound.unit.is_empty() {
                            "-"
                        } else {
                            bound.unit.as_str()
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "Msg: 0x{:X} ({}) | Unit: {}",
                                    bound.id, bound.message_name, unit_str
                                ))
                                .small()
                                .weak(),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.strong(format!("Signal: {}", sname));
                        ui.label(
                            egui::RichText::new(format!("Msg: 0x{:X} (not in loaded DBC)", mid))
                                .small()
                                .weak(),
                        );
                    }
                } else {
                    ui.label(egui::RichText::new("Signal: <None selected>").weak());
                }

                ui.horizontal(|ui| {
                    let toggle_label = if picker_open {
                        "▼ Hide Signal List"
                    } else {
                        "▶ Browse / Change Signal"
                    };
                    if ui.button(toggle_label).clicked() {
                        picker_open = !picker_open;
                    }

                    if !sname.is_empty() && ui.small_button("Clear").clicked() {
                        mid = 0;
                        sname.clear();
                        picker_open = true;
                        changed = true;
                    }
                });

                if picker_open {
                    if catalog.is_empty() {
                        ui.label(
                            egui::RichText::new("No DBC loaded on this channel")
                                .italics()
                                .weak(),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(signal_search_query)
                                    .hint_text("Search signal name or 0xID...")
                                    .desired_width((ui.available_width() - 28.0).max(80.0)),
                            );
                            if ui.small_button("×").clicked() {
                                signal_search_query.clear();
                            }
                        });

                        let query = signal_search_query.trim().to_ascii_lowercase();
                        let filtered: Vec<&crate::dbc::DbcSignalInfo> = catalog
                            .iter()
                            .filter(|item| {
                                query.is_empty()
                                    || item.signal_name.to_ascii_lowercase().contains(&query)
                                    || item.message_name.to_ascii_lowercase().contains(&query)
                                    || format!("0x{:x}", item.id).contains(&query)
                            })
                            .collect();

                        let row_height = 20.0;
                        egui::Frame::group(ui.style())
                            .inner_margin(egui::Margin::same(4))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt(("panel_signal_search_scroll", widget.id))
                                    .max_height(180.0)
                                    .show_rows(ui, row_height, filtered.len(), |ui, row_range| {
                                        let row_width = ui.available_width();
                                        for item in &filtered[row_range] {
                                            let is_selected =
                                                mid == item.id && sname == item.signal_name;
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(row_width, row_height),
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.shrink_clip_rect(ui.max_rect());
                                                    if ui
                                                        .add(
                                                            egui::Button::new(&item.signal_name)
                                                                .selected(is_selected)
                                                                .frame(false)
                                                                .truncate(),
                                                        )
                                                        .clicked()
                                                    {
                                                        mid = item.id;
                                                        sname = item.signal_name.clone();
                                                        picker_open = false;
                                                        changed = true;
                                                    }
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(format!(
                                                                "0x{:X} · {}",
                                                                item.id, item.message_name
                                                            ))
                                                            .small()
                                                            .weak(),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                        }
                                    });
                            });
                    }
                }

                ui.data_mut(|d| d.insert_temp(picker_open_id, picker_open));

                channel.0 = ch;
                *message_id = mid;
                *signal_name = sname;
            }

            if let DataBinding::EnvVar { name } = &mut widget.binding {
                egui::ComboBox::from_label("Variable")
                    .selected_text(if name.is_empty() {
                        "(none)"
                    } else {
                        name.as_str()
                    })
                    .show_ui(ui, |ui| {
                        for n in env_var_names {
                            if ui.selectable_value(name, n.clone(), n).clicked() {
                                changed = true;
                            }
                        }
                    });
            }

            ui.separator();
            ui.label("Write access");
            if widget.kind.is_display_only() {
                let mut always_read_only = true;
                ui.add_enabled(
                    false,
                    egui::Checkbox::new(&mut always_read_only, "Read-only binding"),
                )
                .on_hover_text("Display widgets show live values and never write to their binding");
                ui.label(
                    egui::RichText::new(
                        "This widget only displays values, so its binding is always read-only.",
                    )
                    .small()
                    .weak(),
                );
            } else if ui
                .checkbox(&mut widget.read_only, "Read-only binding")
                .on_hover_text(
                    "Show live bound values but ignore clicks/drags so the widget cannot write to its binding",
                )
                .changed()
            {
                changed = true;
            }
            }

            if *active_tab == InspectorTab::Visibility {
                if ui.checkbox(&mut widget.hidden, "Hide widget in Preview").changed() {
                    changed = true;
                }
                ui.label(
                    egui::RichText::new(
                        "Hidden widgets are omitted from Preview Mode and shown as a faint ghost outline in Design Mode. Bindings and properties are preserved.",
                    )
                    .small()
                    .weak(),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "Use the tabs above to hide the binding editor or widget properties while designing.",
                    )
                    .small()
                    .weak(),
                );
            }

            ui.separator();
            if *active_tab == InspectorTab::Widget {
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
                        if ui
                            .add(egui::DragValue::new(decimals).range(0..=6))
                            .changed()
                        {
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
                        if ui
                            .add(egui::DragValue::new(decimals).range(0..=6))
                            .changed()
                        {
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
                    if ui
                        .checkbox(send_on_change, "Send on change")
                        .on_hover_text("On: transmit every edit. Off: commit on Enter, focus loss, or pointer release.")
                        .changed()
                    {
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
                        changed |= optional_range_field(ui, "Min", min);
                        changed |= optional_range_field(ui, "Max", max);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Orientation");
                        egui::ComboBox::from_id_salt("slider_orientation")
                            .selected_text(match orientation {
                                crate::panel::Orientation::Horizontal => "Horizontal",
                                crate::panel::Orientation::Vertical => "Vertical",
                            })
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        matches!(
                                            orientation,
                                            crate::panel::Orientation::Horizontal
                                        ),
                                        "Horizontal",
                                    )
                                    .clicked()
                                {
                                    *orientation = crate::panel::Orientation::Horizontal;
                                    changed = true;
                                }
                                if ui
                                    .selectable_label(
                                        matches!(orientation, crate::panel::Orientation::Vertical),
                                        "Vertical",
                                    )
                                    .clicked()
                                {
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
                        if ui
                            .add(egui::DragValue::new(press_value).speed(0.1))
                            .changed()
                        {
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
                WidgetKind::Gauge {
                    min,
                    max,
                    warn_threshold,
                    danger_threshold,
                    major_ticks,
                    unit,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        changed |= optional_range_field(ui, "Min", min);
                        changed |= optional_range_field(ui, "Max", max);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Warn threshold");
                        let mut has = warn_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *warn_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(w) = warn_threshold {
                            if ui.add(egui::DragValue::new(w).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Danger threshold");
                        let mut has = danger_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *danger_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(d) = danger_threshold {
                            if ui.add(egui::DragValue::new(d).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Major ticks");
                        if ui
                            .add(egui::DragValue::new(major_ticks).range(1..=20))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.label("Unit");
                        if ui.text_edit_singleline(unit).changed() {
                            changed = true;
                        }
                    });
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
                        egui::ComboBox::from_id_salt("progress_bar_orientation")
                            .selected_text(match orientation {
                                crate::panel::Orientation::Horizontal => "Horizontal",
                                crate::panel::Orientation::Vertical => "Vertical",
                            })
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        matches!(
                                            orientation,
                                            crate::panel::Orientation::Horizontal
                                        ),
                                        "Horizontal",
                                    )
                                    .clicked()
                                {
                                    *orientation = crate::panel::Orientation::Horizontal;
                                    changed = true;
                                }
                                if ui
                                    .selectable_label(
                                        matches!(orientation, crate::panel::Orientation::Vertical),
                                        "Vertical",
                                    )
                                    .clicked()
                                {
                                    *orientation = crate::panel::Orientation::Vertical;
                                    changed = true;
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Fill color");
                        let mut c = egui::Color32::from_rgba_unmultiplied(
                            fill_color[0],
                            fill_color[1],
                            fill_color[2],
                            fill_color[3],
                        );
                        if ui.color_edit_button_srgba(&mut c).changed() {
                            fill_color[0] = c.r();
                            fill_color[1] = c.g();
                            fill_color[2] = c.b();
                            fill_color[3] = c.a();
                            changed = true;
                        }
                        ui.label("Warn color");
                        let mut has = warn_color.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *warn_color = if has { Some([255, 165, 0, 255]) } else { None };
                            changed = true;
                        }
                        if let Some(wc) = warn_color {
                            let mut c =
                                egui::Color32::from_rgba_unmultiplied(wc[0], wc[1], wc[2], wc[3]);
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                wc[0] = c.r();
                                wc[1] = c.g();
                                wc[2] = c.b();
                                wc[3] = c.a();
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Warn threshold");
                        let mut has = warn_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *warn_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(w) = warn_threshold {
                            if ui.add(egui::DragValue::new(w).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                        if ui.checkbox(show_percentage, "Show percentage").changed() {
                            changed = true;
                        }
                        ui.label("Unit");
                        if ui.text_edit_singleline(unit).changed() {
                            changed = true;
                        }
                    });
                }
                WidgetKind::EnumComboBox {
                    options,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    if let DataBinding::DbcSignal {
                        channel,
                        message_id,
                        ..
                    } = &widget.binding
                    {
                        let dbc = if channel.0 == 1 { dbc_can1 } else { dbc_can2 };
                        if ui.button("Import from Bound DBC Signal").clicked() {
                            if let DataBinding::DbcSignal { signal_name, .. } = &widget.binding {
                                if let Some((is_ext, _, signals)) =
                                    lookup_message_signals(dbc, *message_id)
                                {
                                    if let Some(sig) =
                                        signals.iter().find(|s| s.name == *signal_name)
                                    {
                                        let descs = dbc.signal_value_descriptions(
                                            *message_id,
                                            is_ext,
                                            &sig.name,
                                        );
                                        options.clear();
                                        for (v, lbl) in descs {
                                            options.push(crate::panel::EnumOption {
                                                value: v as i64,
                                                label: lbl.clone(),
                                            });
                                        }
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }

                    let mut to_remove: Option<usize> = None;
                    for (i, opt) in options.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.add(egui::DragValue::new(&mut opt.value)).changed() {
                                changed = true;
                            }
                            if ui.text_edit_singleline(&mut opt.label).changed() {
                                changed = true;
                            }
                            if ui.button("Remove").clicked() {
                                to_remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = to_remove {
                        options.remove(i);
                        changed = true;
                    }
                    if ui.button("+ Add Option").clicked() {
                        options.push(crate::panel::EnumOption {
                            value: 0,
                            label: "New".to_string(),
                        });
                        changed = true;
                    }
                }
                WidgetKind::HexDisplay {
                    byte_width,
                    uppercase,
                    show_prefix,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Byte width");
                        egui::ComboBox::from_id_salt("hex_display_byte_width")
                            .selected_text(format!("{}", byte_width))
                            .show_ui(ui, |ui| {
                                for w in [1u8, 2, 4, 8] {
                                    if ui
                                        .selectable_label(*byte_width == w, format!("{}", w))
                                        .clicked()
                                    {
                                        *byte_width = w;
                                        changed = true;
                                    }
                                }
                            });
                        if ui.checkbox(uppercase, "Uppercase").changed() {
                            changed = true;
                        }
                        if ui.checkbox(show_prefix, "Show prefix").changed() {
                            changed = true;
                        }
                    });
                }
                WidgetKind::MultiStateLed {
                    states,
                    default_color,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.label("Default color");
                    let mut c = egui::Color32::from_rgba_unmultiplied(
                        default_color[0],
                        default_color[1],
                        default_color[2],
                        default_color[3],
                    );
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        default_color[0] = c.r();
                        default_color[1] = c.g();
                        default_color[2] = c.b();
                        default_color[3] = c.a();
                        changed = true;
                    }

                    if let DataBinding::DbcSignal {
                        channel,
                        message_id,
                        signal_name,
                    } = &widget.binding
                    {
                        if ui.button("Import from Bound DBC Signal").clicked() {
                            let dbc = if channel.0 == 1 { dbc_can1 } else { dbc_can2 };
                            if let Some((is_ext, _, signals)) =
                                lookup_message_signals(dbc, *message_id)
                            {
                                if let Some(sig) = signals.iter().find(|s| s.name == *signal_name) {
                                    let descs = dbc.signal_value_descriptions(
                                        *message_id,
                                        is_ext,
                                        &sig.name,
                                    );
                                    states.clear();
                                    for (v, lbl) in descs {
                                        states.push(crate::panel::LedStateRule {
                                            value: v as i64,
                                            color: [0, 122, 255, 255],
                                            label: lbl.clone(),
                                        });
                                    }
                                    changed = true;
                                }
                            }
                        }
                    }

                    let mut to_remove: Option<usize> = None;
                    for (i, st) in states.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.add(egui::DragValue::new(&mut st.value)).changed() {
                                changed = true;
                            }
                            let mut c = egui::Color32::from_rgba_unmultiplied(
                                st.color[0],
                                st.color[1],
                                st.color[2],
                                st.color[3],
                            );
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                st.color[0] = c.r();
                                st.color[1] = c.g();
                                st.color[2] = c.b();
                                st.color[3] = c.a();
                                changed = true;
                            }
                            if ui.text_edit_singleline(&mut st.label).changed() {
                                changed = true;
                            }
                            if ui.button("Remove").clicked() {
                                to_remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = to_remove {
                        states.remove(i);
                        changed = true;
                    }
                    if ui.button("+ Add State").clicked() {
                        states.push(crate::panel::LedStateRule {
                            value: 0,
                            color: [0, 122, 255, 255],
                            label: "New".to_string(),
                        });
                        changed = true;
                    }
                }
                WidgetKind::GroupBox {
                    title,
                    border_color,
                } => {
                    ui.label("Title");
                    if ui.text_edit_singleline(title).changed() {
                        changed = true;
                    }
                    ui.label("Border color");
                    let mut c = egui::Color32::from_rgba_unmultiplied(
                        border_color[0],
                        border_color[1],
                        border_color[2],
                        border_color[3],
                    );
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        border_color[0] = c.r();
                        border_color[1] = c.g();
                        border_color[2] = c.b();
                        border_color[3] = c.a();
                        changed = true;
                    }
                }
                WidgetKind::Checkbox {
                    on_value,
                    off_value,
                    label,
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
                WidgetKind::RadioGroup {
                    options,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    if let DataBinding::DbcSignal {
                        channel,
                        message_id,
                        ..
                    } = &widget.binding
                    {
                        let dbc = if channel.0 == 1 { dbc_can1 } else { dbc_can2 };
                        if ui.button("Import from Bound DBC Signal").clicked() {
                            if let DataBinding::DbcSignal { signal_name, .. } = &widget.binding {
                                if let Some((is_ext, _, signals)) =
                                    lookup_message_signals(dbc, *message_id)
                                {
                                    if let Some(sig) = signals.iter().find(|s| s.name == *signal_name)
                                    {
                                        let descs = dbc.signal_value_descriptions(
                                            *message_id,
                                            is_ext,
                                            &sig.name,
                                        );
                                        options.clear();
                                        for (v, lbl) in descs {
                                            options.push(crate::panel::EnumOption {
                                                value: v as i64,
                                                label: lbl.clone(),
                                            });
                                        }
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }

                    let mut to_remove: Option<usize> = None;
                    for (i, opt) in options.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.add(egui::DragValue::new(&mut opt.value)).changed() {
                                changed = true;
                            }
                            if ui.text_edit_singleline(&mut opt.label).changed() {
                                changed = true;
                            }
                            if ui.button("Remove").clicked() {
                                to_remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = to_remove {
                        options.remove(i);
                        changed = true;
                    }
                    if ui.button("+ Add Option").clicked() {
                        options.push(crate::panel::EnumOption {
                            value: 0,
                            label: "New".to_string(),
                        });
                        changed = true;
                    }
                }
                WidgetKind::Dial {
                    min,
                    max,
                    unit,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        changed |= optional_range_field(ui, "Min", min);
                        changed |= optional_range_field(ui, "Max", max);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Unit");
                        if ui.text_edit_singleline(unit).changed() {
                            changed = true;
                        }
                    });
                }
                WidgetKind::Thermometer {
                    min,
                    max,
                    warn_threshold,
                    danger_threshold,
                    unit,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        changed |= optional_range_field(ui, "Min", min);
                        changed |= optional_range_field(ui, "Max", max);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Warn threshold");
                        let mut has = warn_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *warn_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(w) = warn_threshold {
                            if ui.add(egui::DragValue::new(w).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Danger threshold");
                        let mut has = danger_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *danger_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(d) = danger_threshold {
                            if ui.add(egui::DragValue::new(d).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Unit");
                        if ui.text_edit_singleline(unit).changed() {
                            changed = true;
                        }
                    });
                }
                WidgetKind::TankLevel {
                    min,
                    max,
                    fill_color,
                    show_percentage,
                    unit,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        changed |= optional_range_field(ui, "Min", min);
                        changed |= optional_range_field(ui, "Max", max);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Fill color");
                        let mut c = egui::Color32::from_rgba_unmultiplied(
                            fill_color[0],
                            fill_color[1],
                            fill_color[2],
                            fill_color[3],
                        );
                        if ui.color_edit_button_srgba(&mut c).changed() {
                            fill_color[0] = c.r();
                            fill_color[1] = c.g();
                            fill_color[2] = c.b();
                            fill_color[3] = c.a();
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.checkbox(show_percentage, "Show percentage").changed() {
                            changed = true;
                        }
                        ui.label("Unit");
                        if ui.text_edit_singleline(unit).changed() {
                            changed = true;
                        }
                    });
                }
                WidgetKind::SignalTower {
                    warn_threshold,
                    danger_threshold,
                    label,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Warn threshold");
                        let mut has = warn_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *warn_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(w) = warn_threshold {
                            if ui.add(egui::DragValue::new(w).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Danger threshold");
                        let mut has = danger_threshold.is_some();
                        if ui.checkbox(&mut has, "Enable").changed() {
                            *danger_threshold = if has { Some(0.0) } else { None };
                            changed = true;
                        }
                        if let Some(d) = danger_threshold {
                            if ui.add(egui::DragValue::new(d).speed(0.1)).changed() {
                                changed = true;
                            }
                        }
                    });
                }
                WidgetKind::TextInput {
                    placeholder,
                    label,
                    send_on_enter,
                    max_len,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.label("Placeholder");
                    if ui.text_edit_singleline(placeholder).changed() {
                        changed = true;
                    }
                    if ui.checkbox(send_on_enter, "Send on Enter").changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Max len");
                        if ui
                            .add(egui::DragValue::new(max_len).range(0..=4096))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                }
                WidgetKind::TextOutput {
                    prefix,
                    suffix,
                    label,
                    monospace,
                } => {
                    ui.label("Label");
                    if ui.text_edit_singleline(label).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Prefix");
                        if ui.text_edit_singleline(prefix).changed() {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Suffix");
                        if ui.text_edit_singleline(suffix).changed() {
                            changed = true;
                        }
                    });
                    if ui.checkbox(monospace, "Monospace").changed() {
                        changed = true;
                    }
                }
            }
            }
        });

    changed
}
