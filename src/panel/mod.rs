use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

pub mod editor;
pub mod runtime;

pub use runtime::PanelRuntimeState;

/// Portable export envelope for a single panel layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelExportFile {
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    pub panel: PanelDefinition,
    #[serde(default)]
    pub referenced_env_vars: HashMap<String, EnvVar>,
}

fn default_format_version() -> u32 {
    1
}

impl PanelExportFile {
    pub fn from_panel(panel: &PanelDefinition, env_store: &EnvVarStore) -> Self {
        let mut referenced_env_vars = HashMap::new();
        for w in &panel.widgets {
            if let DataBinding::EnvVar { name } = &w.binding {
                if let Some(ev) = env_store.get(name) {
                    referenced_env_vars.insert(name.clone(), ev.clone());
                }
            }
        }
        Self {
            format_version: 1,
            panel: panel.clone(),
            referenced_env_vars,
        }
    }

    pub fn into_workspace(
        self,
        existing_panels: &mut Vec<Arc<Mutex<PanelDefinition>>>,
        env_store: &mut EnvVarStore,
    ) -> u64 {
        let mut panel = self.panel;
        let max_id = existing_panels
            .iter()
            .map(|p| p.lock().unwrap().id)
            .max()
            .unwrap_or(0);
        panel.id = max_id + 1;
        let mut next_wid = existing_panels
            .iter()
            .flat_map(|p| {
                let guard = p.lock().unwrap();
                guard
                    .widgets
                    .iter()
                    .map(|w| w.id)
                    .collect::<Vec<_>>()
                    .into_iter()
            })
            .max()
            .unwrap_or(0)
            + 1;
        for w in &mut panel.widgets {
            w.id = next_wid;
            next_wid += 1;
        }
        if existing_panels
            .iter()
            .any(|p| p.lock().unwrap().title == panel.title)
        {
            panel.title = format!("{} (Imported)", panel.title);
        }
        for (name, ev) in self.referenced_env_vars {
            if !env_store.contains_key(&name) {
                env_store.insert(name, ev);
            }
        }
        let new_id = panel.id;
        existing_panels.push(Arc::new(Mutex::new(panel)));
        new_id
    }
}

/// Portable export envelope for the workspace environment variables.
///
/// Uses a `BTreeMap` so exported files list variables in alphabetical order
/// and serialize deterministically. Each value uses the same `EnvVar` JSON
/// shape as `referenced_env_vars` in [`PanelExportFile`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvVarsExportFile {
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    pub env_vars: BTreeMap<String, EnvVar>,
}

impl EnvVarsExportFile {
    /// Snapshot every variable in the workspace store, sorted by name.
    pub fn from_store(env_store: &EnvVarStore) -> Self {
        Self {
            format_version: 1,
            env_vars: env_store
                .iter()
                .map(|(name, var)| (name.clone(), var.clone()))
                .collect(),
        }
    }

    /// Insert every exported variable into `env_store`, overwriting any
    /// existing variable with the same name. Current values are clamped to
    /// the imported bounds. Returns the imported names (sorted) so callers
    /// can emit change notifications.
    pub fn into_store_overwriting(self, env_store: &mut EnvVarStore) -> Vec<String> {
        let mut names = Vec::with_capacity(self.env_vars.len());
        for (name, mut var) in self.env_vars {
            var.value = var.clamp_typed_value(var.value.clone());
            env_store.insert(name.clone(), var);
            names.push(name);
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json;

    #[test]
    fn session_round_trip_all_16_widget_types() {
        let widgets: Vec<PanelWidget> = vec![
            PanelWidget {
                id: 1,
                pos: [0.0, 0.0],
                size: [100.0, 60.0],
                binding: DataBinding::None,
                kind: WidgetKind::Led {
                    on_value: 1.0,
                    off_value: 0.0,
                    on_color: [0, 255, 0, 255],
                    off_color: [80, 80, 80, 255],
                    label: "LED".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 2,
                pos: [10.0, 10.0],
                size: [100.0, 40.0],
                binding: DataBinding::None,
                kind: WidgetKind::Switch {
                    on_value: 1.0,
                    off_value: 0.0,
                    label: "Switch".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 3,
                pos: [20.0, 20.0],
                size: [120.0, 40.0],
                binding: DataBinding::None,
                kind: WidgetKind::Odometer {
                    digits: 6,
                    decimals: 2,
                    unit: "km".to_string(),
                    label: "Odo".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 4,
                pos: [30.0, 30.0],
                size: [100.0, 40.0],
                binding: DataBinding::None,
                kind: WidgetKind::NumericDisplay {
                    decimals: 2,
                    unit: "V".to_string(),
                    label: "Voltage".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 5,
                pos: [40.0, 40.0],
                size: [100.0, 40.0],
                binding: DataBinding::None,
                kind: WidgetKind::NumericInput {
                    min: 0.0,
                    max: 100.0,
                    step: 1.0,
                    unit: "A".to_string(),
                    label: "Current".to_string(),
                    send_on_change: true,
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 6,
                pos: [50.0, 50.0],
                size: [120.0, 30.0],
                binding: DataBinding::None,
                kind: WidgetKind::Slider {
                    min: None,
                    max: None,
                    orientation: Orientation::Horizontal,
                    label: "Slider".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 7,
                pos: [60.0, 60.0],
                size: [80.0, 30.0],
                binding: DataBinding::None,
                kind: WidgetKind::Button {
                    press_value: 1.0,
                    release_value: Some(0.0),
                    label: "Btn".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 8,
                pos: [70.0, 70.0],
                size: [100.0, 20.0],
                binding: DataBinding::None,
                kind: WidgetKind::TextLabel {
                    text: "Hello".to_string(),
                    font_size: 14.0,
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 9,
                pos: [80.0, 80.0],
                size: [140.0, 140.0],
                binding: DataBinding::None,
                kind: WidgetKind::Gauge {
                    min: None,
                    max: None,
                    warn_threshold: Some(70.0),
                    danger_threshold: Some(90.0),
                    major_ticks: 5,
                    unit: "rpm".to_string(),
                    label: "RPM".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 10,
                pos: [90.0, 90.0],
                size: [120.0, 30.0],
                binding: DataBinding::None,
                kind: WidgetKind::ProgressBar {
                    min: 0.0,
                    max: 100.0,
                    orientation: Orientation::Horizontal,
                    fill_color: [0, 122, 255, 255],
                    warn_color: Some([255, 165, 0, 255]),
                    warn_threshold: Some(80.0),
                    show_percentage: true,
                    unit: "%".to_string(),
                    label: "Progress".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 11,
                pos: [100.0, 100.0],
                size: [160.0, 36.0],
                binding: DataBinding::None,
                kind: WidgetKind::EnumComboBox {
                    options: vec![
                        EnumOption {
                            value: 0,
                            label: "Off".to_string(),
                        },
                        EnumOption {
                            value: 1,
                            label: "On".to_string(),
                        },
                    ],
                    label: "Mode".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 12,
                pos: [110.0, 110.0],
                size: [80.0, 30.0],
                binding: DataBinding::None,
                kind: WidgetKind::HexDisplay {
                    byte_width: 2,
                    uppercase: true,
                    show_prefix: true,
                    label: "Hex".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 13,
                pos: [120.0, 120.0],
                size: [60.0, 60.0],
                binding: DataBinding::None,
                kind: WidgetKind::MultiStateLed {
                    states: vec![LedStateRule {
                        value: 0,
                        color: [0, 255, 0, 255],
                        label: "OK".to_string(),
                    }],
                    default_color: [128, 128, 128, 255],
                    label: "State".to_string(),
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 14,
                pos: [130.0, 130.0],
                size: [260.0, 180.0],
                binding: DataBinding::None,
                kind: WidgetKind::GroupBox {
                    title: "Group".to_string(),
                    border_color: [100, 100, 100, 255],
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 15,
                pos: [140.0, 140.0],
                size: [180.0, 48.0],
                binding: DataBinding::EnvVar {
                    name: "text_input".to_string(),
                },
                kind: WidgetKind::TextInput {
                    placeholder: "Enter text...".to_string(),
                    label: "Input".to_string(),
                    send_on_enter: true,
                    max_len: 128,
                },
                hidden: false,
                read_only: false,
            },
            PanelWidget {
                id: 16,
                pos: [150.0, 150.0],
                size: [180.0, 48.0],
                binding: DataBinding::EnvVar {
                    name: "text_output".to_string(),
                },
                kind: WidgetKind::TextOutput {
                    prefix: "> ".to_string(),
                    suffix: " <".to_string(),
                    label: "Output".to_string(),
                    monospace: true,
                },
                hidden: false,
                read_only: false,
            },
        ];

        let panel = PanelDefinition {
            id: 1,
            title: "Test Panel".to_string(),
            canvas_size: [800.0, 600.0],
            grid_size: 16.0,
            guides: Vec::new(),
            widgets,
        };

        let json = serde_json::to_string_pretty(&panel).unwrap();
        let deserialized: PanelDefinition = serde_json::from_str(&json).unwrap();
        assert_eq!(panel, deserialized);
    }

    #[test]
    fn read_only_binding_defaults_false_and_controls_write_checks() {
        let legacy = r#"{
            "id": 1,
            "pos": [0.0, 0.0],
            "size": [80.0, 40.0],
            "binding": "None",
            "kind": {
                "Switch": {
                    "on_value": 1.0,
                    "off_value": 0.0,
                    "label": "SW"
                }
            }
        }"#;
        let parsed: PanelWidget = serde_json::from_str(legacy).unwrap();
        assert!(!parsed.read_only);

        let mut interactive = PanelWidget {
            id: 1,
            pos: [0.0, 0.0],
            size: [80.0, 40.0],
            binding: DataBinding::None,
            kind: WidgetKind::Switch {
                on_value: 1.0,
                off_value: 0.0,
                label: "SW".to_string(),
            },
            hidden: false,
            read_only: false,
        };
        assert!(interactive.can_write_binding(false));
        assert!(!interactive.can_write_binding(true));
        interactive.read_only = true;
        assert!(interactive.is_binding_read_only());
        assert!(!interactive.can_write_binding(false));

        let display_only = PanelWidget {
            id: 2,
            pos: [0.0, 0.0],
            size: [80.0, 40.0],
            binding: DataBinding::None,
            kind: WidgetKind::Led {
                on_value: 1.0,
                off_value: 0.0,
                on_color: [0, 255, 0, 255],
                off_color: [80, 80, 80, 255],
                label: "LED".to_string(),
            },
            hidden: false,
            read_only: false,
        };
        assert!(display_only.kind.is_display_only());
        assert!(display_only.is_binding_read_only());
        assert!(!display_only.can_write_binding(false));
    }

    mod export_tests {
        use super::*;
        use std::sync::{Arc, Mutex};

        fn env_var(value: EnvVarType) -> EnvVar {
            EnvVar::new(value)
        }

        fn widget(id: u64, binding: DataBinding) -> PanelWidget {
            PanelWidget {
                id,
                pos: [0.0, 0.0],
                size: [80.0, 40.0],
                binding,
                kind: WidgetKind::default(),
                hidden: false,
                read_only: false,
            }
        }

        #[test]
        fn export_file_only_includes_referenced_env_vars() {
            let mut env_store = EnvVarStore::new();
            env_store.insert("used".into(), env_var(EnvVarType::Float(5.0)));
            env_store.insert("unused".into(), env_var(EnvVarType::Int(3)));
            let panel = PanelDefinition {
                id: 2,
                title: "Panel".to_string(),
                canvas_size: [800.0, 600.0],
                grid_size: 16.0,
                guides: Vec::new(),
                widgets: vec![
                    widget(
                        1,
                        DataBinding::EnvVar {
                            name: "used".to_string(),
                        },
                    ),
                    widget(2, DataBinding::None),
                ],
            };

            let export = PanelExportFile::from_panel(&panel, &env_store);
            assert_eq!(export.format_version, 1);
            assert_eq!(export.panel, panel);
            assert_eq!(export.referenced_env_vars.len(), 1);
            assert_eq!(
                export.referenced_env_vars["used"].value,
                EnvVarType::Float(5.0)
            );
            assert!(!export.referenced_env_vars.contains_key("unused"));

            let json = serde_json::to_string(&export).unwrap();
            let parsed: PanelExportFile = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, export);
        }

        #[test]
        fn import_remaps_ids_suffixes_titles_and_merges_env_vars() {
            let existing = PanelDefinition {
                id: 5,
                title: "Demo".to_string(),
                canvas_size: [800.0, 600.0],
                grid_size: 16.0,
                guides: Vec::new(),
                widgets: vec![widget(10, DataBinding::None)],
            };
            let mut existing_panels = vec![Arc::new(Mutex::new(existing))];
            let mut existing_env = EnvVarStore::new();
            existing_env.insert("used".into(), env_var(EnvVarType::Float(1.0)));

            let mut export_env = EnvVarStore::new();
            export_env.insert("used".into(), env_var(EnvVarType::Float(2.0)));
            export_env.insert(
                "fresh".into(),
                env_var(EnvVarType::String("hi".to_string())),
            );
            let exported = PanelDefinition {
                id: 99,
                title: "Demo".to_string(),
                canvas_size: [640.0, 480.0],
                grid_size: 8.0,
                guides: Vec::new(),
                widgets: vec![
                    widget(
                        1,
                        DataBinding::EnvVar {
                            name: "used".to_string(),
                        },
                    ),
                    widget(
                        2,
                        DataBinding::EnvVar {
                            name: "fresh".to_string(),
                        },
                    ),
                ],
            };
            let export = PanelExportFile::from_panel(&exported, &export_env);
            assert_eq!(export.referenced_env_vars.len(), 2);

            let new_id = export.into_workspace(&mut existing_panels, &mut existing_env);
            assert_eq!(new_id, 6);
            assert_eq!(existing_panels.len(), 2);

            // Existing env var is not overwritten; missing ones are imported.
            assert_eq!(existing_env["used"].value, EnvVarType::Float(1.0));
            assert_eq!(
                existing_env["fresh"].value,
                EnvVarType::String("hi".to_string())
            );

            let imported = existing_panels[1].lock().unwrap();
            assert_eq!(imported.id, 6);
            assert_eq!(imported.title, "Demo (Imported)");
            assert_eq!(imported.canvas_size, [640.0, 480.0]);
            assert_eq!(imported.grid_size, 8.0);
            assert_eq!(imported.widgets[0].id, 11);
            assert_eq!(imported.widgets[1].id, 12);
            assert_eq!(
                imported.widgets[0].binding,
                DataBinding::EnvVar {
                    name: "used".to_string(),
                }
            );
            assert_eq!(
                imported.widgets[1].binding,
                DataBinding::EnvVar {
                    name: "fresh".to_string(),
                }
            );
        }

        #[test]
        fn import_uses_max_existing_widget_id_across_all_panels() {
            let first = PanelDefinition {
                id: 1,
                title: "A".to_string(),
                canvas_size: [800.0, 600.0],
                grid_size: 16.0,
                guides: Vec::new(),
                widgets: vec![widget(7, DataBinding::None)],
            };
            let second = PanelDefinition {
                id: 4,
                title: "B".to_string(),
                canvas_size: [800.0, 600.0],
                grid_size: 16.0,
                guides: Vec::new(),
                widgets: vec![widget(20, DataBinding::None)],
            };
            let mut existing_panels =
                vec![Arc::new(Mutex::new(first)), Arc::new(Mutex::new(second))];
            let mut existing_env = EnvVarStore::new();
            let exported = PanelDefinition {
                id: 50,
                title: "Fresh".to_string(),
                canvas_size: [800.0, 600.0],
                grid_size: 16.0,
                guides: Vec::new(),
                widgets: vec![widget(1, DataBinding::None)],
            };
            let export = PanelExportFile::from_panel(&exported, &EnvVarStore::new());

            let new_id = export.into_workspace(&mut existing_panels, &mut existing_env);
            assert_eq!(new_id, 5);
            let imported = existing_panels[2].lock().unwrap();
            assert_eq!(imported.title, "Fresh");
            assert_eq!(imported.widgets[0].id, 21);
        }

        #[test]
        fn documented_example_panel_file_deserializes() {
            let raw = include_str!("../../docs/examples/demo_panel.panel.json");
            let export: PanelExportFile =
                serde_json::from_str(raw).expect("example panel JSON parses");
            assert_eq!(export.format_version, 1);
            assert_eq!(export.panel.title, "Engine Demo");
            assert_eq!(export.panel.widgets.len(), 5);
            assert!(export.panel.widgets.iter().any(|w| matches!(
                &w.binding,
                DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 256,
                    ..
                }
            )));
            let mut env_names: Vec<&str> = export
                .referenced_env_vars
                .keys()
                .map(String::as_str)
                .collect();
            env_names.sort_unstable();
            assert_eq!(env_names, vec!["ignition", "status", "target_speed"]);
        }

        #[test]
        fn env_vars_export_round_trips_and_sorts_names() {
            let mut store = EnvVarStore::new();
            let mut bounded = EnvVar::new(EnvVarType::Float(50.0));
            bounded.min_value = Some(EnvVarBound::Float(0.0));
            bounded.max_value = Some(EnvVarBound::Float(100.0));
            bounded.initial_value = EnvVarType::Float(10.0);
            bounded.reset_on_restart = false;
            store.insert("zeta".to_string(), bounded);
            store.insert("alpha".to_string(), EnvVar::new(EnvVarType::Bool(true)));
            store.insert(
                "mid".to_string(),
                EnvVar::new(EnvVarType::String("hi".to_string())),
            );

            let export = EnvVarsExportFile::from_store(&store);
            assert_eq!(export.format_version, 1);
            let names: Vec<&str> = export.env_vars.keys().map(String::as_str).collect();
            assert_eq!(names, vec!["alpha", "mid", "zeta"]);
            assert_eq!(
                export.env_vars["zeta"].max_value,
                Some(EnvVarBound::Float(100.0))
            );
            assert!(!export.env_vars["zeta"].reset_on_restart);

            let json = serde_json::to_string_pretty(&export).unwrap();
            let parsed: EnvVarsExportFile = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, export);
        }

        #[test]
        fn env_vars_import_overwrites_existing_and_clamps_to_bounds() {
            let mut store = EnvVarStore::new();
            store.insert("keep".to_string(), EnvVar::new(EnvVarType::Int(1)));
            store.insert("replaced".to_string(), EnvVar::new(EnvVarType::Float(9.0)));

            let mut export_store = EnvVarStore::new();
            let mut bounded = EnvVar::new(EnvVarType::Float(200.0));
            bounded.min_value = Some(EnvVarBound::Float(0.0));
            bounded.max_value = Some(EnvVarBound::Float(100.0));
            export_store.insert("replaced".to_string(), bounded);
            export_store.insert("new".to_string(), EnvVar::new(EnvVarType::Bool(false)));

            let export = EnvVarsExportFile::from_store(&export_store);
            let json = serde_json::to_string(&export).unwrap();
            let parsed: EnvVarsExportFile = serde_json::from_str(&json).unwrap();

            let names = parsed.into_store_overwriting(&mut store);
            assert_eq!(names, vec!["new".to_string(), "replaced".to_string()]);
            assert_eq!(store.len(), 3);
            assert_eq!(store["keep"].value, EnvVarType::Int(1));
            // Overwritten, and the out-of-bounds current value was clamped.
            assert_eq!(store["replaced"].value, EnvVarType::Float(100.0));
            assert_eq!(store["replaced"].max_value, Some(EnvVarBound::Float(100.0)));
            assert_eq!(store["new"].value, EnvVarType::Bool(false));
        }

        #[test]
        fn env_vars_import_accepts_legacy_bare_map() {
            let raw = r#"{
                "ignition": {
                    "value": { "Bool": true },
                    "initial_value": { "Bool": false },
                    "min_value": null,
                    "max_value": null,
                    "reset_on_restart": true,
                    "metadata": { "min": 0.0, "max": 1.0, "initial": { "Bool": false }, "unit": "" }
                }
            }"#;
            let parsed: BTreeMap<String, EnvVar> =
                serde_json::from_str(raw).expect("bare env var map parses");
            assert_eq!(parsed["ignition"].value, EnvVarType::Bool(true));

            let mut store = EnvVarStore::new();
            store.insert("ignition".to_string(), EnvVar::new(EnvVarType::Bool(false)));
            let export = EnvVarsExportFile {
                format_version: 1,
                env_vars: parsed,
            };
            let names = export.into_store_overwriting(&mut store);
            assert_eq!(names, vec!["ignition".to_string()]);
            assert_eq!(store["ignition"].value, EnvVarType::Bool(true));
            assert_eq!(store["ignition"].initial_value, EnvVarType::Bool(false));
        }
    }
}

/// Identifier for a CAN/LIN channel (1-based, matching the rest of the codebase).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChannelId(pub u8);

impl Default for ChannelId {
    fn default() -> Self {
        Self(1)
    }
}

/// Orientation of a slider widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

impl Default for Orientation {
    fn default() -> Self {
        Orientation::Horizontal
    }
}

/// Value of an environment variable (SysVar).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EnvVarType {
    Float(f64),
    Int(i64),
    Bool(bool),
    String(String),
}

impl Default for EnvVarType {
    fn default() -> Self {
        EnvVarType::Float(0.0)
    }
}

/// One option in an enum-based widget (e.g. a combo box).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumOption {
    pub value: i64,
    pub label: String,
}

/// A rule mapping an integer value to a color/label for a multi-state LED.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedStateRule {
    pub value: i64,
    pub color: [u8; 4],
    pub label: String,
}

/// Metadata describing an environment variable's valid range and defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvVarMetadata {
    pub min: f64,
    pub max: f64,
    pub initial: EnvVarType,
    pub unit: String,
}

/// A single environment variable with its current value and metadata.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EnvVar {
    pub value: EnvVarType,
    pub metadata: EnvVarMetadata,
    #[serde(default)]
    pub initial_value: EnvVarType,
    #[serde(default)]
    pub min_value: Option<EnvVarBound>,
    #[serde(default)]
    pub max_value: Option<EnvVarBound>,
    #[serde(default = "default_reset_on_restart")]
    pub reset_on_restart: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EnvVarBound {
    Float(f64),
    Int(i64),
}

#[derive(Deserialize)]
struct EnvVarSerde {
    value: EnvVarType,
    #[serde(default)]
    metadata: Option<EnvVarMetadata>,
    #[serde(default)]
    initial_value: Option<EnvVarType>,
    #[serde(default)]
    min_value: Option<EnvVarBound>,
    #[serde(default)]
    max_value: Option<EnvVarBound>,
    #[serde(default = "default_reset_on_restart")]
    reset_on_restart: bool,
}

impl<'de> Deserialize<'de> for EnvVar {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = EnvVarSerde::deserialize(deserializer)?;
        let metadata = raw.metadata.unwrap_or_default();
        let initial_value = raw.initial_value.unwrap_or_else(|| {
            if env_var_types_match(&raw.value, &metadata.initial) {
                metadata.initial.clone()
            } else {
                raw.value.clone()
            }
        });
        let (legacy_min, legacy_max) = match &raw.value {
            EnvVarType::Float(_) if metadata.min != 0.0 || metadata.max != 0.0 => (
                Some(EnvVarBound::Float(metadata.min)),
                Some(EnvVarBound::Float(metadata.max)),
            ),
            EnvVarType::Int(_) if metadata.min != 0.0 || metadata.max != 0.0 => (
                Some(EnvVarBound::Int(metadata.min as i64)),
                Some(EnvVarBound::Int(metadata.max as i64)),
            ),
            _ => (None, None),
        };
        Ok(Self {
            value: raw.value,
            metadata,
            initial_value,
            min_value: raw.min_value.or(legacy_min),
            max_value: raw.max_value.or(legacy_max),
            reset_on_restart: raw.reset_on_restart,
        })
    }
}

fn env_var_types_match(left: &EnvVarType, right: &EnvVarType) -> bool {
    matches!(
        (left, right),
        (EnvVarType::Float(_), EnvVarType::Float(_))
            | (EnvVarType::Int(_), EnvVarType::Int(_))
            | (EnvVarType::Bool(_), EnvVarType::Bool(_))
            | (EnvVarType::String(_), EnvVarType::String(_))
    )
}

fn default_reset_on_restart() -> bool {
    true
}

fn clamp_bounds(value: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    match (min, max) {
        (Some(min), Some(max)) if min.is_finite() && max.is_finite() && min <= max => {
            value.clamp(min, max)
        }
        (Some(min), _) if min.is_finite() => value.max(min),
        (_, Some(max)) if max.is_finite() => value.min(max),
        _ => value,
    }
}

impl EnvVar {
    pub fn new(value: EnvVarType) -> Self {
        Self {
            value: value.clone(),
            metadata: EnvVarMetadata {
                initial: value.clone(),
                ..Default::default()
            },
            initial_value: value,
            min_value: None,
            max_value: None,
            reset_on_restart: true,
        }
    }

    pub fn clamp_value(&self, value: f64) -> f64 {
        let min = match (&self.value, &self.min_value) {
            (EnvVarType::Float(_), Some(EnvVarBound::Float(v))) => Some(*v),
            (EnvVarType::Int(_), Some(EnvVarBound::Int(v))) => Some(*v as f64),
            _ => None,
        };
        let max = match (&self.value, &self.max_value) {
            (EnvVarType::Float(_), Some(EnvVarBound::Float(v))) => Some(*v),
            (EnvVarType::Int(_), Some(EnvVarBound::Int(v))) => Some(*v as f64),
            _ => None,
        };
        clamp_bounds(value, min, max)
    }

    pub fn clamp_typed_value(&self, value: EnvVarType) -> EnvVarType {
        match value {
            EnvVarType::Float(v) => {
                let min = match &self.min_value {
                    Some(EnvVarBound::Float(bound)) => Some(*bound),
                    _ => None,
                };
                let max = match &self.max_value {
                    Some(EnvVarBound::Float(bound)) => Some(*bound),
                    _ => None,
                };
                EnvVarType::Float(clamp_bounds(v, min, max))
            }
            EnvVarType::Int(v) => {
                let min = match &self.min_value {
                    Some(EnvVarBound::Int(bound)) => Some(*bound as f64),
                    _ => None,
                };
                let max = match &self.max_value {
                    Some(EnvVarBound::Int(bound)) => Some(*bound as f64),
                    _ => None,
                };
                EnvVarType::Int(clamp_bounds(v as f64, min, max) as i64)
            }
            other => other,
        }
    }

    pub fn set_numeric_value(&mut self, value: f64) {
        let clamped = self.clamp_value(value);
        self.value = match self.value {
            EnvVarType::Float(_) => EnvVarType::Float(clamped),
            EnvVarType::Int(_) => EnvVarType::Int(clamped as i64),
            EnvVarType::Bool(_) => EnvVarType::Bool(clamped != 0.0),
            EnvVarType::String(_) => EnvVarType::String(clamped.to_string()),
        };
    }

    pub fn set_value_preserving_type(&mut self, value: EnvVarType) -> bool {
        let previous = self.value.clone();
        match (&self.value, value) {
            (EnvVarType::Float(_), EnvVarType::Float(value)) => self.set_numeric_value(value),
            (EnvVarType::Float(_), EnvVarType::Int(value)) => self.set_numeric_value(value as f64),
            (EnvVarType::Float(_), EnvVarType::Bool(value)) => {
                self.set_numeric_value(if value { 1.0 } else { 0.0 })
            }
            (EnvVarType::Int(_), EnvVarType::Float(value)) => self.set_numeric_value(value),
            (EnvVarType::Int(_), EnvVarType::Int(value)) => self.set_numeric_value(value as f64),
            (EnvVarType::Int(_), EnvVarType::Bool(value)) => {
                self.set_numeric_value(if value { 1.0 } else { 0.0 })
            }
            (EnvVarType::Bool(_), EnvVarType::Bool(value)) => self.value = EnvVarType::Bool(value),
            (EnvVarType::Bool(_), EnvVarType::Float(value)) => {
                self.value = EnvVarType::Bool(value != 0.0)
            }
            (EnvVarType::Bool(_), EnvVarType::Int(value)) => {
                self.value = EnvVarType::Bool(value != 0)
            }
            (EnvVarType::String(_), EnvVarType::String(value)) => {
                self.value = EnvVarType::String(value)
            }
            (EnvVarType::String(_), other) => {
                self.value = EnvVarType::String(match other {
                    EnvVarType::Float(value) => value.to_string(),
                    EnvVarType::Int(value) => value.to_string(),
                    EnvVarType::Bool(value) => value.to_string(),
                    EnvVarType::String(value) => value,
                })
            }
            (EnvVarType::Bool(_), EnvVarType::String(value)) => {
                self.value = EnvVarType::Bool(matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                ))
            }
            (EnvVarType::Float(_), EnvVarType::String(value)) => {
                if let Ok(value) = value.trim().parse::<f64>() {
                    self.set_numeric_value(value);
                }
            }
            (EnvVarType::Int(_), EnvVarType::String(value)) => {
                if let Ok(value) = value.trim().parse::<i64>() {
                    self.set_numeric_value(value as f64);
                }
            }
        }
        self.value != previous
    }

    pub fn has_valid_bounds(&self) -> bool {
        match &self.initial_value {
            EnvVarType::Float(initial) => {
                initial.is_finite()
                    && self.min_value.as_ref().is_none_or(|bound| match bound {
                        EnvVarBound::Float(min) => min.is_finite() && min <= initial,
                        _ => false,
                    })
                    && self.max_value.as_ref().is_none_or(|bound| match bound {
                        EnvVarBound::Float(max) => max.is_finite() && initial <= max,
                        _ => false,
                    })
            }
            EnvVarType::Int(initial) => {
                self.min_value.as_ref().is_none_or(|bound| match bound {
                    EnvVarBound::Int(min) => min <= initial,
                    _ => false,
                }) && self.max_value.as_ref().is_none_or(|bound| match bound {
                    EnvVarBound::Int(max) => initial <= max,
                    _ => false,
                })
            }
            EnvVarType::Bool(_) | EnvVarType::String(_) => {
                self.min_value.is_none() && self.max_value.is_none()
            }
        }
    }

    pub fn reset_if_enabled(&mut self) -> bool {
        if !self.reset_on_restart || self.value == self.initial_value {
            return false;
        }
        self.value = self.initial_value.clone();
        true
    }
}

#[cfg(test)]
mod env_var_tests {
    use super::*;

    #[test]
    fn clamps_typed_numeric_values_and_resets_only_when_enabled() {
        let mut float = EnvVar::new(EnvVarType::Float(2.0));
        float.initial_value = EnvVarType::Float(2.0);
        float.min_value = Some(EnvVarBound::Float(0.0));
        float.max_value = Some(EnvVarBound::Float(5.0));
        assert_eq!(float.clamp_value(-1.0), 0.0);
        assert_eq!(
            float.clamp_typed_value(EnvVarType::Float(8.0)),
            EnvVarType::Float(5.0)
        );
        float.value = EnvVarType::Float(4.0);
        assert!(float.reset_if_enabled());
        assert_eq!(float.value, EnvVarType::Float(2.0));
        assert!(!float.reset_if_enabled());

        let mut int = EnvVar::new(EnvVarType::Int(1));
        int.min_value = Some(EnvVarBound::Int(-2));
        int.max_value = Some(EnvVarBound::Int(3));
        assert_eq!(
            int.clamp_typed_value(EnvVarType::Int(9)),
            EnvVarType::Int(3)
        );
        assert!(int.has_valid_bounds());
        int.initial_value = EnvVarType::Int(4);
        assert!(!int.has_valid_bounds());
        int.value = EnvVarType::Int(2);
        int.reset_on_restart = false;
        assert!(!int.reset_if_enabled());
        assert_eq!(int.value, EnvVarType::Int(2));
    }

    #[test]
    fn legacy_env_var_json_migrates_initial_value_and_bounds() {
        let legacy = r#"{
            "value": {"Int": 25},
            "metadata": {
                "min": 0.0,
                "max": 100.0,
                "initial": {"Int": 10},
                "unit": "rpm"
            }
        }"#;
        let var: EnvVar = serde_json::from_str(legacy).unwrap();
        assert_eq!(var.initial_value, EnvVarType::Int(10));
        assert_eq!(var.min_value, Some(EnvVarBound::Int(0)));
        assert_eq!(var.max_value, Some(EnvVarBound::Int(100)));
        assert!(var.reset_on_restart);

        let serialized = serde_json::to_value(&var).unwrap();
        assert_eq!(serialized["initial_value"]["Int"], 10);
        assert_eq!(serialized["min_value"]["Int"], 0);
        assert_eq!(serialized["max_value"]["Int"], 100);
        assert_eq!(serialized["reset_on_restart"], true);
    }
}

/// Thread-safe-or-state-held store of environment variables keyed by name.
pub type EnvVarStore = HashMap<String, EnvVar>;

/// Binding of a widget property to a data source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DataBinding {
    None,
    DbcSignal {
        channel: ChannelId,
        message_id: u32,
        signal_name: String,
    },
    EnvVar {
        name: String,
    },
}

/// Visual and interactive properties of a single widget.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WidgetKind {
    Led {
        on_value: f64,
        off_value: f64,
        on_color: [u8; 4],
        off_color: [u8; 4],
        label: String,
    },
    Switch {
        on_value: f64,
        off_value: f64,
        label: String,
    },
    Odometer {
        digits: u8,
        decimals: u8,
        unit: String,
        label: String,
    },
    NumericDisplay {
        decimals: u8,
        unit: String,
        label: String,
    },
    NumericInput {
        min: f64,
        max: f64,
        step: f64,
        unit: String,
        label: String,
        send_on_change: bool,
    },
    Slider {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        orientation: Orientation,
        label: String,
    },
    Button {
        press_value: f64,
        release_value: Option<f64>,
        label: String,
    },
    TextLabel {
        text: String,
        font_size: f32,
    },
    Gauge {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        warn_threshold: Option<f64>,
        danger_threshold: Option<f64>,
        major_ticks: u8,
        unit: String,
        label: String,
    },
    ProgressBar {
        min: f64,
        max: f64,
        orientation: Orientation,
        fill_color: [u8; 4],
        warn_color: Option<[u8; 4]>,
        warn_threshold: Option<f64>,
        show_percentage: bool,
        unit: String,
        label: String,
    },
    EnumComboBox {
        options: Vec<EnumOption>,
        label: String,
    },
    HexDisplay {
        byte_width: u8,
        uppercase: bool,
        show_prefix: bool,
        label: String,
    },
    MultiStateLed {
        states: Vec<LedStateRule>,
        default_color: [u8; 4],
        label: String,
    },
    GroupBox {
        title: String,
        border_color: [u8; 4],
    },
    TextInput {
        placeholder: String,
        label: String,
        send_on_enter: bool,
        max_len: usize,
    },
    TextOutput {
        prefix: String,
        suffix: String,
        label: String,
        monospace: bool,
    },
    Checkbox {
        on_value: f64,
        off_value: f64,
        label: String,
    },
    RadioGroup {
        options: Vec<EnumOption>,
        label: String,
    },
    Dial {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        unit: String,
        label: String,
    },
    Thermometer {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        warn_threshold: Option<f64>,
        danger_threshold: Option<f64>,
        unit: String,
        label: String,
    },
    TankLevel {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        fill_color: [u8; 4],
        show_percentage: bool,
        unit: String,
        label: String,
    },
    SignalTower {
        #[serde(default)]
        warn_threshold: Option<f64>,
        #[serde(default)]
        danger_threshold: Option<f64>,
        label: String,
    },
}

impl Default for WidgetKind {
    fn default() -> Self {
        WidgetKind::TextLabel {
            text: String::new(),
            font_size: 14.0,
        }
    }
}

impl WidgetKind {
    /// Construct a gauge widget with sensible defaults.
    pub fn gauge(min: f64, max: f64, unit: impl Into<String>, label: impl Into<String>) -> Self {
        WidgetKind::Gauge {
            min: Some(min),
            max: Some(max),
            warn_threshold: None,
            danger_threshold: None,
            major_ticks: 5,
            unit: unit.into(),
            label: label.into(),
        }
    }

    /// Construct a progress bar widget with sensible defaults.
    pub fn progress_bar(min: f64, max: f64, label: impl Into<String>) -> Self {
        WidgetKind::ProgressBar {
            min,
            max,
            orientation: Orientation::default(),
            fill_color: [0, 122, 255, 255],
            warn_color: None,
            warn_threshold: None,
            show_percentage: true,
            unit: String::new(),
            label: label.into(),
        }
    }

    /// Construct an enum combo box widget with sensible defaults.
    pub fn enum_combo_box(label: impl Into<String>) -> Self {
        WidgetKind::EnumComboBox {
            options: Vec::new(),
            label: label.into(),
        }
    }

    /// Construct a hex display widget with sensible defaults.
    pub fn hex_display(byte_width: u8, label: impl Into<String>) -> Self {
        WidgetKind::HexDisplay {
            byte_width,
            uppercase: true,
            show_prefix: true,
            label: label.into(),
        }
    }

    /// Construct a multi-state LED widget with sensible defaults.
    pub fn multi_state_led(default_color: [u8; 4], label: impl Into<String>) -> Self {
        WidgetKind::MultiStateLed {
            states: Vec::new(),
            default_color,
            label: label.into(),
        }
    }

    /// Construct a group box widget with sensible defaults.
    pub fn group_box(title: impl Into<String>, border_color: [u8; 4]) -> Self {
        WidgetKind::GroupBox {
            title: title.into(),
            border_color,
        }
    }

    /// True for widget kinds that only display values and never write to a
    /// binding. Their bindings are implicitly read-only.
    pub fn is_display_only(&self) -> bool {
        matches!(
            self,
            WidgetKind::Led { .. }
                | WidgetKind::Odometer { .. }
                | WidgetKind::NumericDisplay { .. }
                | WidgetKind::TextLabel { .. }
                | WidgetKind::Gauge { .. }
                | WidgetKind::ProgressBar { .. }
                | WidgetKind::HexDisplay { .. }
                | WidgetKind::MultiStateLed { .. }
                | WidgetKind::GroupBox { .. }
                | WidgetKind::TextOutput { .. }
                | WidgetKind::Thermometer { .. }
                | WidgetKind::TankLevel { .. }
                | WidgetKind::SignalTower { .. }
        )
    }
}

impl PanelWidget {
    /// Effective read-only state for binding writes.
    pub fn is_binding_read_only(&self) -> bool {
        self.read_only || self.kind.is_display_only()
    }

    /// Whether this widget may write to its binding in the current mode.
    pub fn can_write_binding(&self, design_mode: bool) -> bool {
        !design_mode && !self.is_binding_read_only()
    }
}

/// A placed widget on a panel canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelWidget {
    pub id: u64,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub binding: DataBinding,
    pub kind: WidgetKind,
    /// Hidden widgets are omitted from Preview Mode and render as a faint
    /// ghost outline in Design Mode.
    #[serde(default)]
    pub hidden: bool,
    /// When true the widget still displays live bound values but never writes
    /// back to its DataBinding. Display-only widget kinds are always treated
    /// as read-only as well.
    #[serde(default)]
    pub read_only: bool,
}

/// Orientation of a canvas guide line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuideAxis {
    /// Vertical line at `Guide::position` (canvas X coordinate).
    Vertical,
    /// Horizontal line at `Guide::position` (canvas Y coordinate).
    Horizontal,
}

/// A non-printing layout guide drawn on the design canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub axis: GuideAxis,
    pub position: f32,
}

/// A single drag-and-drop HMI panel definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelDefinition {
    pub id: u64,
    pub title: String,
    pub canvas_size: [f32; 2],
    pub grid_size: f32,
    pub widgets: Vec<PanelWidget>,
    #[serde(default)]
    pub guides: Vec<Guide>,
}

/// Per-panel popup window persistence: whether the panel's popup window is open
/// and whether it is showing in Design or Run/Preview mode.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelWindowState {
    pub panel_id: u64,
    #[serde(default)]
    pub is_open: bool,
    #[serde(default)]
    pub design_mode: bool,
}

impl PanelWindowState {
    pub fn new(panel_id: u64) -> Self {
        Self {
            panel_id,
            is_open: false,
            design_mode: false,
        }
    }
}
