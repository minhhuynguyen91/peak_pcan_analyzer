use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub mod runtime;

pub use runtime::PanelRuntimeState;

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

/// Metadata describing an environment variable's valid range and defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvVarMetadata {
    pub min: f64,
    pub max: f64,
    pub initial: EnvVarType,
    pub unit: String,
}

/// A single environment variable with its current value and metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvVar {
    pub value: EnvVarType,
    pub metadata: EnvVarMetadata,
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
    EnvVar { name: String },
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
        send_on_change: bool,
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
        min: f64,
        max: f64,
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
}

/// A placed widget on a panel canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelWidget {
    pub id: u64,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub binding: DataBinding,
    pub kind: WidgetKind,
}

/// A single drag-and-drop HMI panel definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelDefinition {
    pub id: u64,
    pub title: String,
    pub canvas_size: [f32; 2],
    pub grid_size: f32,
    pub widgets: Vec<PanelWidget>,
}
