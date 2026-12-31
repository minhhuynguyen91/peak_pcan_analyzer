use crate::dbc::{DbcDatabase, EditableDbcSignal, pack_signal_bits};
use crate::panel::{
    ChannelId, DataBinding, EnvVar, EnvVarMetadata, EnvVarStore, EnvVarType, PanelDefinition,
    PanelWidget,
};
use crate::state::WorkerCommand;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::sync::mpsc;

/// Latest decoded physical values for bound DBC signals.
///
/// Keyed by `(channel, message_id)` and then by `signal_name`.
type SignalValueCache = HashMap<(ChannelId, u32), HashMap<String, f64>>;

/// Shadow 64-byte payload buffer for a transmitable CAN message.
///
/// Keyed by `(channel, message_id)`. Preserves unmodified signals when one
/// signal in a multi-signal frame is rewritten before transmission.
type TxShadowPayloads = HashMap<(ChannelId, u32), [u8; 64]>;

/**
 * Runtime state for the panel subsystem.
 *
 * Holds the live cache of decoded DBC signal values (populated on RX/TX
 * frame ingestion) and the shadow payload buffers used to encode and
 * transmit bound DBC signals without disturbing sibling signals in the
 * same frame.
 */
pub struct PanelRuntimeState {
    dbc_signal_values: Mutex<SignalValueCache>,
    tx_shadow_payloads: Mutex<TxShadowPayloads>,
    /// Per-panel active DBC bindings and cross-panel reference counts so
    /// closed panels / removed bindings stop causing frame decoding.
    panel_bindings: Mutex<HashMap<u64, HashSet<BindingKey>>>,
    binding_refcounts: Mutex<HashMap<BindingKey, usize>>,
    /// Incremented whenever a bound signal's decoded value actually changes.
    /// Lets the UI detect whether a repaint is needed without diffing caches.
    revision: AtomicU64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BindingKey {
    channel: ChannelId,
    message_id: u32,
    signal_name: String,
}

/// One-pass snapshot of the values displayed by a panel's widgets. Built with
/// a single value-cache lock instead of locking per widget per repaint.
#[derive(Clone, Debug, Default)]
pub struct PanelValueSnapshot {
    numeric: HashMap<u64, f64>,
    text: HashMap<u64, String>,
}

impl PanelValueSnapshot {
    pub fn numeric(&self, widget_id: u64) -> f64 {
        self.numeric.get(&widget_id).copied().unwrap_or(0.0)
    }

    pub fn text(&self, widget_id: u64) -> &str {
        self.text.get(&widget_id).map(String::as_str).unwrap_or("")
    }
}

impl Default for PanelRuntimeState {
    fn default() -> Self {
        Self {
            dbc_signal_values: Mutex::new(HashMap::new()),
            tx_shadow_payloads: Mutex::new(HashMap::new()),
            panel_bindings: Mutex::new(HashMap::new()),
            binding_refcounts: Mutex::new(HashMap::new()),
            revision: AtomicU64::new(0),
        }
    }
}

impl std::fmt::Debug for PanelRuntimeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanelRuntimeState")
            .field("dbc_signal_values", &self.dbc_signal_values.lock().unwrap())
            .field("tx_shadow_payloads", &self.tx_shadow_payloads.lock().unwrap())
            .field("revision", &self.revision.load(Ordering::Relaxed))
            .finish()
    }
}

impl PanelRuntimeState {
    /// Reads the current value for a `DataBinding` as an `f64`.
    ///
    /// - `DataBinding::EnvVar` resolves from `env_vars`.
    /// - `DataBinding::DbcSignal` resolves from the latest cached decoded
    ///   physical value (updated on frame ingestion).
    pub fn read_binding_value(
        &self,
        binding: &DataBinding,
        env_vars: &EnvVarStore,
    ) -> Option<f64> {
        match binding {
            DataBinding::None => None,
            DataBinding::EnvVar { name } => env_vars.get(name).and_then(|var| match &var.value {
                EnvVarType::Float(v) => Some(*v),
                EnvVarType::Int(v) => Some(*v as f64),
                EnvVarType::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
                EnvVarType::String(_) => None,
            }),
            DataBinding::DbcSignal {
                channel,
                message_id,
                signal_name,
            } => self
                .dbc_signal_values
                .lock()
                .ok()
                .and_then(|cache| {
                    cache
                        .get(&(*channel, *message_id))
                        .and_then(|values| values.get(signal_name).copied())
                }),
        }
    }

    /// Reads the current value for a `DataBinding` as a `String`.
    pub fn read_binding_text(&self, binding: &DataBinding, env_vars: &EnvVarStore) -> String {
        match binding {
            DataBinding::None => String::new(),
            DataBinding::EnvVar { name } => env_vars
                .get(name)
                .map(|var| match &var.value {
                    EnvVarType::String(s) => s.clone(),
                    EnvVarType::Float(v) => v.to_string(),
                    EnvVarType::Int(v) => v.to_string(),
                    EnvVarType::Bool(b) => b.to_string(),
                })
                .unwrap_or_default(),
            DataBinding::DbcSignal {
                channel,
                message_id,
                signal_name,
            } => self
                .dbc_signal_values
                .lock()
                .ok()
                .and_then(|cache| {
                    cache
                        .get(&(*channel, *message_id))
                        .and_then(|values| values.get(signal_name).copied())
                })
                .map(|v| v.to_string())
                .unwrap_or_default(),
        }
    }

    /// Writes `text` to a `DataBinding` (updating or inserting into `env_vars`).
    pub fn write_binding_text(
        &self,
        binding: &DataBinding,
        text: String,
        env_vars: &mut EnvVarStore,
    ) {
        if let DataBinding::EnvVar { name } = binding {
            if name.is_empty() {
                return;
            }
            if let Some(var) = env_vars.get_mut(name) {
                match &var.value {
                    EnvVarType::Float(_) => {
                        if let Ok(v) = text.trim().parse::<f64>() {
                            var.value = EnvVarType::Float(v);
                        }
                    }
                    EnvVarType::Int(_) => {
                        if let Ok(v) = text.trim().parse::<i64>() {
                            var.value = EnvVarType::Int(v);
                        }
                    }
                    EnvVarType::Bool(_) => {
                        var.value = EnvVarType::Bool(matches!(
                            text.trim().to_ascii_lowercase().as_str(),
                            "1" | "true" | "yes" | "on"
                        ));
                    }
                    EnvVarType::String(_) => {
                        var.value = EnvVarType::String(text);
                    }
                }
            } else {
                env_vars.insert(
                    name.clone(),
                    EnvVar {
                        value: EnvVarType::String(text.clone()),
                        metadata: EnvVarMetadata {
                            initial: EnvVarType::String(text),
                            ..Default::default()
                        },
                    },
                );
            }
        }
    }

    /// Writes `value` to a `DataBinding`.
    ///
    /// - `DataBinding::EnvVar` updates the variable in `env_vars`.
    /// - `DataBinding::DbcSignal` encodes the physical value into the raw
    ///   bit-layout of the message's shadow payload buffer and dispatches a
    ///   single-shot CAN frame via `tx_sender` when the widget's
    ///   `send_on_change` semantics apply.
    pub fn write_binding_value(
        &self,
        binding: &DataBinding,
        value: f64,
        env_vars: &mut EnvVarStore,
        dbc_databases: &[(ChannelId, &DbcDatabase)],
        tx_sender: &mpsc::UnboundedSender<WorkerCommand>,
    ) {
        match binding {
            DataBinding::None => {}
            DataBinding::EnvVar { name } => {
                if let Some(var) = env_vars.get_mut(name) {
                    var.value = match &var.value {
                        EnvVarType::Float(_) => EnvVarType::Float(value),
                        EnvVarType::Int(_) => EnvVarType::Int(value as i64),
                        EnvVarType::Bool(_) => EnvVarType::Bool(value != 0.0),
                        EnvVarType::String(_) => EnvVarType::String(value.to_string()),
                    };
                }
            }
            DataBinding::DbcSignal {
                channel,
                message_id,
                signal_name,
            } => {
                let channel_id = *channel;
                let message_id = *message_id;

                // Resolve the DBC database for the channel and the signal
                // definition, trying standard then extended framing.
                let dbc = dbc_databases
                    .iter()
                    .find(|(c, _)| *c == channel_id)
                    .map(|(_, d)| *d);
                let Some(dbc) = dbc else {
                    return;
                };

                let mut found: Option<(EditableDbcSignal, bool)> = None;
                for is_extended in [false, true] {
                    if let Some((_name, signals)) = dbc.editable_message(message_id, is_extended) {
                        if let Some(sig) = signals.iter().find(|s| s.name == *signal_name) {
                            found = Some((sig.clone(), is_extended));
                            break;
                        }
                    }
                }

                let Some((sig, is_extended)) = found else {
                    return;
                };

                // Encode the physical value into raw DBC bits.
                let raw = ((value - sig.offset) / sig.factor).round() as i64;
                let raw_u64 = raw_to_u64(raw, sig.length);

                // Trim the frame to the message's declared payload length and use
                // CAN FD framing when the DBC message is larger than 8 bytes.
                let message_len = dbc
                    .message_size(message_id, is_extended)
                    .unwrap_or(8)
                    .clamp(1, 64);
                let is_fd = message_len > 8;

                // Read-modify-write the shadow payload so sibling signals
                // in the same frame are preserved.
                let mut payloads = self.tx_shadow_payloads.lock().unwrap();
                let payload = payloads
                    .entry((channel_id, message_id))
                    .or_insert([0u8; 64]);
                pack_signal_bits(payload, sig.start_bit, sig.length, sig.is_big_endian, raw_u64);
                let frame_data = payload[..message_len].to_vec();
                drop(payloads);

                let _ = tx_sender.send(WorkerCommand::SendCustomFrame {
                    channel: channel_id.0,
                    id: message_id,
                    is_extended,
                    is_fd,
                    brs: is_fd,
                    data: frame_data,
                });
            }
        }
    }

    /// Current runtime revision, bumped only when a bound signal value changes.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    /// Returns the bound signal names for this CAN message in one cache lock.
    /// `None` means no panel currently displays a signal from the message, so
    /// callers can skip locking the DBC database entirely on the common path.
    pub fn bound_signal_names(&self, channel: u8, id: u32) -> Option<Vec<String>> {
        let cache = match self.dbc_signal_values.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let values = cache.get(&(ChannelId(channel), id))?;
        if values.is_empty() {
            return None;
        }
        Some(values.keys().cloned().collect())
    }

    /// Returns `true` when at least one panel widget is bound to a signal of
    /// this CAN message. Lets callers skip locking the DBC for ignored frames.
    pub fn has_bound_signals(&self, channel: u8, id: u32) -> bool {
        self.bound_signal_names(channel, id).is_some()
    }

    /// Called on every ingested CAN frame (RX or TX) to refresh the cached
    /// physical values for any bound DBC signals carried by the frame.
    ///
    /// Frames for messages with no bound signals are ignored before any DBC
    /// decoding happens. For messages with bindings, only the bound signals
    /// are decoded and the cache is written only when the decoded value
    /// actually changed.
    pub fn update_from_frame(
        &self,
        channel: u8,
        id: u32,
        is_extended: bool,
        data: &[u8],
        dbc: &DbcDatabase,
    ) {
        let Some(bound_names) = self.bound_signal_names(channel, id) else {
            return;
        };
        self.update_from_frame_with_names(channel, id, is_extended, data, dbc, &bound_names);
    }

    /// Update path used by ingest when the caller already fetched the bound
    /// signal names with `bound_signal_names` (saving one cache lock).
    pub fn update_from_frame_with_names(
        &self,
        channel: u8,
        id: u32,
        is_extended: bool,
        data: &[u8],
        dbc: &DbcDatabase,
        bound_names: &[String],
    ) {
        let channel_id = ChannelId(channel);

        let Some(decoded) =
            dbc.decode_signal_numeric_values_for_names(id, is_extended, data, bound_names)
        else {
            return;
        };

        // Seed the shadow payload with the received frame so later writes from
        // panel widgets preserve sibling signals that came from the bus.
        if let Ok(mut payloads) = self.tx_shadow_payloads.lock() {
            let buffer = payloads.entry((channel_id, id)).or_insert([0u8; 64]);
            buffer.fill(0);
            let copy_len = data.len().min(buffer.len());
            buffer[..copy_len].copy_from_slice(&data[..copy_len]);
        }

        let mut changed = false;
        if let Ok(mut cache) = self.dbc_signal_values.lock() {
            if let Some(values) = cache.get_mut(&(channel_id, id)) {
                for (name, numeric_value) in decoded {
                    if let Some(current) = values.get_mut(name) {
                        if *current != numeric_value {
                            *current = numeric_value;
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Registers a bound DBC signal in the value cache so that subsequent
    /// frame ingestion updates it. Repeated registrations keep the latest
    /// cached value instead of resetting it.
    pub fn bind_dbc_signal(
        &self,
        channel: ChannelId,
        message_id: u32,
        signal_name: String,
    ) {
        self.dbc_signal_values
            .lock()
            .unwrap()
            .entry((channel, message_id))
            .or_default()
            .entry(signal_name)
            .or_insert(0.0);
    }

    /// Synchronizes the active DBC bindings for one panel, registering new
    /// signals and removing cache entries that no open panel references
    /// anymore. Repeated calls with unchanged widgets are a cheap no-op.
    pub fn sync_panel_bindings(&self, panel_id: u64, widgets: &[PanelWidget]) {
        let new_set: HashSet<BindingKey> = widgets
            .iter()
            .filter_map(|widget| match &widget.binding {
                DataBinding::DbcSignal {
                    channel,
                    message_id,
                    signal_name,
                } => Some(BindingKey {
                    channel: *channel,
                    message_id: *message_id,
                    signal_name: signal_name.clone(),
                }),
                _ => None,
            })
            .collect();

        let mut by_panel = match self.panel_bindings.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let old = by_panel.get(&panel_id).cloned().unwrap_or_default();
        if old == new_set {
            return;
        }
        let added: Vec<BindingKey> = new_set.difference(&old).cloned().collect();
        let removed: Vec<BindingKey> = old.difference(&new_set).cloned().collect();
        if new_set.is_empty() {
            by_panel.remove(&panel_id);
        } else {
            by_panel.insert(panel_id, new_set);
        }
        drop(by_panel);

        let mut refcounts = match self.binding_refcounts.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut to_add = Vec::new();
        for key in added {
            let count = refcounts.entry(key.clone()).or_insert(0);
            if *count == 0 {
                to_add.push(key);
            }
            *count += 1;
        }
        let mut to_remove = Vec::new();
        for key in removed {
            if let Some(count) = refcounts.get_mut(&key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    refcounts.remove(&key);
                    to_remove.push(key);
                }
            }
        }
        drop(refcounts);

        if to_add.is_empty() && to_remove.is_empty() {
            return;
        }
        let mut cache = match self.dbc_signal_values.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        for key in to_add {
            cache
                .entry((key.channel, key.message_id))
                .or_default()
                .entry(key.signal_name)
                .or_insert(0.0);
        }
        for key in to_remove {
            if let Some(values) = cache.get_mut(&(key.channel, key.message_id)) {
                values.remove(&key.signal_name);
                if values.is_empty() {
                    cache.remove(&(key.channel, key.message_id));
                }
            }
        }
    }

    /// Drops all DBC bindings owned by a closed or deleted panel.
    pub fn release_panel_bindings(&self, panel_id: u64) {
        self.sync_panel_bindings(panel_id, &[]);
    }

    /// Takes one value-cache lock and resolves the display snapshot for every
    /// widget in `panel`.
    pub fn snapshot_panel(
        &self,
        panel: &PanelDefinition,
        env_vars: &EnvVarStore,
    ) -> PanelValueSnapshot {
        let cache = self.dbc_signal_values.lock().ok();
        let mut snapshot = PanelValueSnapshot::default();
        for widget in &panel.widgets {
            let (numeric, text) = match &widget.binding {
                DataBinding::None => (0.0, String::new()),
                DataBinding::EnvVar { name } => match env_vars.get(name) {
                    Some(var) => {
                        let (numeric, text) = match &var.value {
                            EnvVarType::Float(v) => (*v, v.to_string()),
                            EnvVarType::Int(v) => (*v as f64, v.to_string()),
                            EnvVarType::Bool(v) => {
                                (if *v { 1.0 } else { 0.0 }, v.to_string())
                            }
                            EnvVarType::String(s) => (0.0, s.clone()),
                        };
                        (numeric, text)
                    }
                    None => (0.0, String::new()),
                },
                DataBinding::DbcSignal {
                    channel,
                    message_id,
                    signal_name,
                } => cache
                    .as_ref()
                    .and_then(|cache| {
                        cache
                            .get(&(*channel, *message_id))
                            .and_then(|values| values.get(signal_name).copied())
                    })
                    .map(|value| (value, value.to_string()))
                    .unwrap_or((0.0, String::new())),
            };
            snapshot.numeric.insert(widget.id, numeric);
            snapshot.text.insert(widget.id, text);
        }
        snapshot
    }
}

/// Converts a signed raw value to an unsigned bit-pattern of `length` bits.
fn raw_to_u64(raw: i64, length: u64) -> u64 {
    if length == 0 || length > 64 {
        return 0;
    }
    let mask = (1u64 << length) - 1;
    // Two's complement representation within `length` bits for negatives,
    // masked to the valid bit range for positives.
    (raw as u64) & mask
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::ChannelId;

    const DBC: &str = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 8 Node
  SG_ Speed : 0|8@1+ (0.5,0) [0|255] "km/h" Node
  SG_ Other : 8|8@1+ (1,0) [0|255] "" Node
"#;

    fn test_dbc() -> DbcDatabase {
        DbcDatabase::from_text(DBC).expect("test DBC parses")
    }

    #[test]
    fn read_binding_value_resolves_env_var() {
        let runtime = PanelRuntimeState::default();
        let mut env_vars: EnvVarStore = HashMap::new();
        env_vars.insert(
            "rpm".to_string(),
            crate::panel::EnvVar {
                value: EnvVarType::Float(3000.0),
                metadata: crate::panel::EnvVarMetadata::default(),
            },
        );

        let value = runtime.read_binding_value(
            &DataBinding::EnvVar {
                name: "rpm".to_string(),
            },
            &env_vars,
        );
        assert_eq!(value, Some(3000.0));

        let int_value = runtime.read_binding_value(
            &DataBinding::EnvVar {
                name: "int".to_string(),
            },
            &env_vars,
        );
        assert_eq!(int_value, None);

        // None binding and missing env var yield None.
        assert_eq!(runtime.read_binding_value(&DataBinding::None, &env_vars), None);
        assert_eq!(
            runtime.read_binding_value(
                &DataBinding::EnvVar {
                    name: "missing".to_string()
                },
                &env_vars
            ),
            None
        );
    }

    #[test]
    fn write_binding_value_updates_env_var() {
        let runtime = PanelRuntimeState::default();
        let mut env_vars: EnvVarStore = HashMap::new();
        env_vars.insert(
            "target".to_string(),
            crate::panel::EnvVar {
                value: EnvVarType::Float(0.0),
                metadata: crate::panel::EnvVarMetadata::default(),
            },
        );

        runtime.write_binding_value(
            &DataBinding::EnvVar {
                name: "target".to_string(),
            },
            123.5,
            &mut env_vars,
            &[],
            &mpsc::unbounded_channel().0,
        );

        assert_eq!(env_vars["target"].value, EnvVarType::Float(123.5));
    }

    #[test]
    fn receiving_a_frame_updates_bound_dbc_signal() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        runtime.bind_dbc_signal(ChannelId(1), 291, "Speed".to_string());

        // Little-endian, start bit 0, size 8, factor 0.5: raw 0x40 -> 32.0.
        runtime.update_from_frame(1, 291, false, &[0x40], &dbc);

        let value = runtime.read_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            &HashMap::new(),
        );
        assert_eq!(value, Some(32.0));
    }

    #[test]
    fn writing_a_dbc_signal_encodes_and_sends_a_frame() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        let (tx, mut rx) = mpsc::unbounded_channel::<WorkerCommand>();
        let mut env_vars: EnvVarStore = HashMap::new();

        runtime.write_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            32.0,
            &mut env_vars,
            &[(ChannelId(1), &dbc)],
            &tx,
        );

        let cmd = rx
            .try_recv()
            .expect("a CAN frame should be dispatched");
        let WorkerCommand::SendCustomFrame {
            channel,
            id,
            is_extended,
            data,
            ..
        } = cmd
        else {
            panic!("expected a custom frame");
        };
        assert_eq!(channel, 1);
        assert_eq!(id, 291);

        let decoded = dbc.decode_signal_values(id, is_extended, &data).unwrap();
        let speed = decoded.iter().find(|s| s.name == "Speed").unwrap();
        assert_eq!(speed.numeric_value, 32.0);
    }

    #[test]
    fn writing_one_signal_preserves_sibling_signals() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        let (tx, mut rx) = mpsc::unbounded_channel::<WorkerCommand>();
        let mut env_vars: EnvVarStore = HashMap::new();

        // First write "Other" so its bits land in the shadow buffer.
        runtime.write_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Other".to_string(),
            },
            100.0,
            &mut env_vars,
            &[(ChannelId(1), &dbc)],
            &tx,
        );

        // Then write "Speed"; "Other" must survive in the encoded frame.
        runtime.write_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            32.0,
            &mut env_vars,
            &[(ChannelId(1), &dbc)],
            &tx,
        );

        // Consume the "Other" frame; the next frame carries both signals.
        let first = rx.try_recv().expect("first frame");
        let _ = first;
        let second = rx.try_recv().expect("second frame");
        let WorkerCommand::SendCustomFrame { id, is_extended, data, .. } = second else {
            panic!("expected a custom frame");
        };
        let decoded = dbc.decode_signal_values(id, is_extended, &data).unwrap();
        let other = decoded.iter().find(|s| s.name == "Other").unwrap();
        let speed = decoded.iter().find(|s| s.name == "Speed").unwrap();
        assert_eq!(other.numeric_value, 100.0);
        assert_eq!(speed.numeric_value, 32.0);
    }

    fn env_var(value: EnvVarType) -> EnvVar {
        EnvVar {
            value: value.clone(),
            metadata: EnvVarMetadata {
                initial: value,
                ..Default::default()
            },
        }
    }

    #[test]
    fn read_binding_text_resolves_env_var_types_and_dbc_signals() {
        let runtime = PanelRuntimeState::default();
        let dbc = test_dbc();
        let mut env_vars: EnvVarStore = HashMap::new();
        env_vars.insert("float".to_string(), env_var(EnvVarType::Float(2.5)));
        env_vars.insert("int".to_string(), env_var(EnvVarType::Int(7)));
        env_vars.insert("bool".to_string(), env_var(EnvVarType::Bool(true)));
        env_vars.insert("string".to_string(), env_var(EnvVarType::String("hello".into())));

        let text = |name: &str, env: &EnvVarStore| {
            runtime.read_binding_text(
                &DataBinding::EnvVar {
                    name: name.to_string(),
                },
                env,
            )
        };
        assert_eq!(text("float", &env_vars), "2.5");
        assert_eq!(text("int", &env_vars), "7");
        assert_eq!(text("bool", &env_vars), "true");
        assert_eq!(text("string", &env_vars), "hello");
        assert_eq!(text("missing", &env_vars), "");
        assert_eq!(runtime.read_binding_text(&DataBinding::None, &env_vars), "");

        runtime.bind_dbc_signal(ChannelId(1), 291, "Speed".to_string());
        runtime.update_from_frame(1, 291, false, &[0x40], &dbc);
        assert_eq!(
            runtime.read_binding_text(
                &DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 291,
                    signal_name: "Speed".to_string(),
                },
                &env_vars,
            ),
            "32"
        );
    }

    #[test]
    fn write_binding_text_parses_by_type_and_creates_string_vars() {
        let runtime = PanelRuntimeState::default();
        let mut env_vars: EnvVarStore = HashMap::new();
        env_vars.insert("float".to_string(), env_var(EnvVarType::Float(1.0)));
        env_vars.insert("int".to_string(), env_var(EnvVarType::Int(1)));
        env_vars.insert("bool".to_string(), env_var(EnvVarType::Bool(false)));
        env_vars.insert("string".to_string(), env_var(EnvVarType::String("old".into())));

        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "float".into(),
            },
            "42.5".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "float".into(),
            },
            "not a number".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "int".into(),
            },
            "9".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "int".into(),
            },
            "bad".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "bool".into(),
            },
            "yes".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "string".into(),
            },
            "new".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "fresh".into(),
            },
            "created".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: String::new(),
            },
            "ignored".into(),
            &mut env_vars,
        );
        runtime.write_binding_text(&DataBinding::None, "ignored".into(), &mut env_vars);

        assert_eq!(env_vars["float"].value, EnvVarType::Float(42.5));
        assert_eq!(env_vars["int"].value, EnvVarType::Int(9));
        assert_eq!(env_vars["bool"].value, EnvVarType::Bool(true));
        assert_eq!(env_vars["string"].value, EnvVarType::String("new".into()));
        assert_eq!(env_vars["fresh"].value, EnvVarType::String("created".into()));
        assert_eq!(env_vars.len(), 5);

        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "bool".into(),
            },
            "off".into(),
            &mut env_vars,
        );
        assert_eq!(env_vars["bool"].value, EnvVarType::Bool(false));

        runtime.write_binding_text(
            &DataBinding::EnvVar {
                name: "int".into(),
            },
            "10".into(),
            &mut env_vars,
        );
        assert_eq!(env_vars["int"].value, EnvVarType::Int(10));
    }

    #[test]
    fn write_binding_value_preserves_env_var_types_and_ignores_missing_names() {
        let runtime = PanelRuntimeState::default();
        let mut env_vars: EnvVarStore = HashMap::new();
        env_vars.insert("float".to_string(), env_var(EnvVarType::Float(1.0)));
        env_vars.insert("int".to_string(), env_var(EnvVarType::Int(1)));
        env_vars.insert("bool".to_string(), env_var(EnvVarType::Bool(false)));
        env_vars.insert("string".to_string(), env_var(EnvVarType::String("old".into())));
        let tx = mpsc::unbounded_channel().0;

        for (name, value) in [
            ("float", 3.25),
            ("int", 4.9),
            ("bool", 2.0),
            ("string", 5.0),
            ("missing", 1.0),
        ] {
            runtime.write_binding_value(
                &DataBinding::EnvVar {
                    name: name.to_string(),
                },
                value,
                &mut env_vars,
                &[],
                &tx,
            );
        }

        assert_eq!(env_vars["float"].value, EnvVarType::Float(3.25));
        assert_eq!(env_vars["int"].value, EnvVarType::Int(4));
        assert_eq!(env_vars["bool"].value, EnvVarType::Bool(true));
        assert_eq!(env_vars["string"].value, EnvVarType::String("5".into()));
        assert!(!env_vars.contains_key("missing"));
    }

    #[test]
    fn rebinding_keeps_cached_value_and_unregistered_signals_are_ignored() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        runtime.bind_dbc_signal(ChannelId(1), 291, "Speed".to_string());
        runtime.update_from_frame(1, 291, false, &[0x40, 0x2A], &dbc);

        // Registering the same binding again must not reset the cached value.
        runtime.bind_dbc_signal(ChannelId(1), 291, "Speed".to_string());
        let speed = runtime.read_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            &HashMap::new(),
        );
        assert_eq!(speed, Some(32.0));

        // "Other" was never registered, so frame ingestion does not cache it.
        let other = runtime.read_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Other".to_string(),
            },
            &HashMap::new(),
        );
        assert_eq!(other, None);
    }

    #[test]
    fn update_only_bumps_revision_when_a_bound_value_changes() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        runtime.bind_dbc_signal(ChannelId(1), 291, "Speed".to_string());

        let initial_revision = runtime.revision();
        runtime.update_from_frame(1, 291, false, &[0x40, 0x2A], &dbc);
        assert_eq!(runtime.revision(), initial_revision + 1);

        // Same Speed value while unbound Other changes: no update, no revision.
        runtime.update_from_frame(1, 291, false, &[0x40, 0x99], &dbc);
        assert_eq!(runtime.revision(), initial_revision + 1);

        // Unbound message: ignored without decoding or bumping the revision.
        runtime.update_from_frame(1, 123, false, &[0xFF; 8], &dbc);
        assert_eq!(runtime.revision(), initial_revision + 1);

        // Bound Speed changes: cache and revision update once.
        runtime.update_from_frame(1, 291, false, &[0x41, 0x99], &dbc);
        assert_eq!(runtime.revision(), initial_revision + 2);
        let speed = runtime.read_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            &HashMap::new(),
        );
        assert_eq!(speed, Some(32.5));
    }

    #[test]
    fn writing_a_classic_dbc_signal_sends_a_message_sized_classic_frame() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        let (tx, mut rx) = mpsc::unbounded_channel::<WorkerCommand>();

        runtime.write_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            32.0,
            &mut HashMap::new(),
            &[(ChannelId(1), &dbc)],
            &tx,
        );

        let WorkerCommand::SendCustomFrame { data, is_fd, brs, .. } =
            rx.try_recv().expect("frame queued")
        else {
            panic!("expected a custom frame");
        };
        assert_eq!(data.len(), 8, "classic frame must match the DBC message size");
        assert!(!is_fd);
        assert!(!brs);
    }

    #[test]
    fn writing_a_can_fd_dbc_signal_sends_an_fd_frame_of_declared_size() {
        const FD_DBC: &str = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 256 TestFd: 16 Node
  SG_ Value : 0|16@1+ (0.1,0) [0|1000] "V" Node
"#;
        let dbc = DbcDatabase::from_text(FD_DBC).expect("FD DBC parses");
        let runtime = PanelRuntimeState::default();
        let (tx, mut rx) = mpsc::unbounded_channel::<WorkerCommand>();

        runtime.write_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 256,
                signal_name: "Value".to_string(),
            },
            12.3,
            &mut HashMap::new(),
            &[(ChannelId(1), &dbc)],
            &tx,
        );

        let WorkerCommand::SendCustomFrame { data, is_fd, brs, .. } =
            rx.try_recv().expect("frame queued")
        else {
            panic!("expected a custom frame");
        };
        assert_eq!(data.len(), 16);
        assert!(is_fd);
        assert!(brs);
    }

    #[test]
    fn received_frame_seeds_shadow_so_writes_preserve_bus_sibling_signals() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        runtime.bind_dbc_signal(ChannelId(1), 291, "Speed".to_string());
        runtime.bind_dbc_signal(ChannelId(1), 291, "Other".to_string());

        // Bus frame: Speed raw 0x40 (physical 32.0), Other raw 0x64 (100.0).
        runtime.update_from_frame(1, 291, false, &[0x40, 0x64, 0, 0, 0, 0, 0, 0], &dbc);

        let (tx, mut rx) = mpsc::unbounded_channel::<WorkerCommand>();
        runtime.write_binding_value(
            &DataBinding::DbcSignal {
                channel: ChannelId(1),
                message_id: 291,
                signal_name: "Speed".to_string(),
            },
            64.0,
            &mut HashMap::new(),
            &[(ChannelId(1), &dbc)],
            &tx,
        );

        let WorkerCommand::SendCustomFrame { id, is_extended, data, .. } =
            rx.try_recv().expect("frame queued")
        else {
            panic!("expected a custom frame");
        };
        assert_eq!(data.len(), 8);
        let decoded = dbc.decode_signal_values(id, is_extended, &data).unwrap();
        let speed = decoded.iter().find(|s| s.name == "Speed").unwrap();
        let other = decoded.iter().find(|s| s.name == "Other").unwrap();
        assert_eq!(speed.numeric_value, 64.0);
        assert_eq!(other.numeric_value, 100.0, "sibling signal must survive panel write");
    }

    fn panel_widget(id: u64, binding: DataBinding) -> crate::panel::PanelWidget {
        crate::panel::PanelWidget {
            id,
            pos: [0.0, 0.0],
            size: [80.0, 30.0],
            binding,
            kind: crate::panel::WidgetKind::default(),
        }
    }

    fn panel_definition(id: u64, widgets: Vec<crate::panel::PanelWidget>) -> PanelDefinition {
        PanelDefinition {
            id,
            title: format!("Panel {id}"),
            canvas_size: [800.0, 600.0],
            grid_size: 16.0,
            widgets,
        }
    }

    #[test]
    fn sync_panel_bindings_registers_signals_and_release_cleans_cache() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        let panel = panel_definition(
            1,
            vec![panel_widget(
                1,
                DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 291,
                    signal_name: "Speed".to_string(),
                },
            )],
        );

        runtime.sync_panel_bindings(1, &panel.widgets);
        assert!(runtime.has_bound_signals(1, 291));
        runtime.update_from_frame(1, 291, false, &[0x41, 0], &dbc);
        let env = HashMap::new();
        let snap = runtime.snapshot_panel(&panel, &env);
        assert_eq!(snap.numeric(1), 32.5);
        assert_eq!(snap.text(1), "32.5");

        // Re-synchronizing an unchanged panel must not reset the cached value.
        runtime.sync_panel_bindings(1, &panel.widgets);
        assert_eq!(runtime.snapshot_panel(&panel, &env).numeric(1), 32.5);

        runtime.release_panel_bindings(1);
        assert!(!runtime.has_bound_signals(1, 291));
        assert_eq!(runtime.snapshot_panel(&panel, &env).numeric(1), 0.0);
    }

    #[test]
    fn shared_binding_survives_until_the_last_panel_releases_it() {
        let runtime = PanelRuntimeState::default();
        let dbc = test_dbc();
        let widgets = vec![
            panel_widget(
                1,
                DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 291,
                    signal_name: "Speed".to_string(),
                },
            ),
            panel_widget(
                2,
                DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 291,
                    signal_name: "Other".to_string(),
                },
            ),
        ];
        let panel_a = panel_definition(1, widgets[..1].to_vec());
        let panel_b = panel_definition(2, widgets);

        runtime.sync_panel_bindings(1, &panel_a.widgets);
        runtime.sync_panel_bindings(2, &panel_b.widgets);
        runtime.update_from_frame(1, 291, false, &[0x41, 0x64], &dbc);

        runtime.release_panel_bindings(1);
        assert!(runtime.has_bound_signals(1, 291));
        let env = HashMap::new();
        assert_eq!(runtime.snapshot_panel(&panel_b, &env).numeric(2), 100.0);

        runtime.release_panel_bindings(2);
        assert!(!runtime.has_bound_signals(1, 291));
    }

    #[test]
    fn changing_a_panel_binding_removes_the_stale_signal_from_the_cache() {
        let runtime = PanelRuntimeState::default();
        let mut panel = panel_definition(
            1,
            vec![panel_widget(
                1,
                DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 291,
                    signal_name: "Speed".to_string(),
                },
            )],
        );
        runtime.sync_panel_bindings(1, &panel.widgets);
        assert!(runtime.has_bound_signals(1, 291));
        assert!(!runtime.has_bound_signals(2, 291));

        panel.widgets[0].binding = DataBinding::DbcSignal {
            channel: ChannelId(2),
            message_id: 291,
            signal_name: "Speed".to_string(),
        };
        runtime.sync_panel_bindings(1, &panel.widgets);
        assert!(!runtime.has_bound_signals(1, 291));
        assert!(runtime.has_bound_signals(2, 291));
    }

    #[test]
    fn snapshot_panel_matches_per_widget_readers_for_env_and_dbc_values() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        let mut env_vars: EnvVarStore = HashMap::new();
        env_vars.insert(
            "rpm".to_string(),
            crate::panel::EnvVar {
                value: EnvVarType::Float(3000.0),
                metadata: crate::panel::EnvVarMetadata::default(),
            },
        );
        env_vars.insert(
            "label".to_string(),
            crate::panel::EnvVar {
                value: EnvVarType::String("drive".to_string()),
                metadata: crate::panel::EnvVarMetadata::default(),
            },
        );
        let panel = panel_definition(
            1,
            vec![
                panel_widget(
                    1,
                    DataBinding::DbcSignal {
                        channel: ChannelId(1),
                        message_id: 291,
                        signal_name: "Speed".to_string(),
                    },
                ),
                panel_widget(
                    2,
                    DataBinding::EnvVar {
                        name: "rpm".to_string(),
                    },
                ),
                panel_widget(
                    3,
                    DataBinding::EnvVar {
                        name: "label".to_string(),
                    },
                ),
                panel_widget(4, DataBinding::None),
            ],
        );
        runtime.sync_panel_bindings(1, &panel.widgets);
        runtime.update_from_frame(1, 291, false, &[0x41, 0x64], &dbc);

        let snapshot = runtime.snapshot_panel(&panel, &env_vars);
        for widget in &panel.widgets {
            let expected_num = runtime
                .read_binding_value(&widget.binding, &env_vars)
                .unwrap_or(0.0);
            let expected_text = runtime.read_binding_text(&widget.binding, &env_vars);
            assert_eq!(snapshot.numeric(widget.id), expected_num);
            assert_eq!(snapshot.text(widget.id), expected_text);
        }
    }

    #[test]
    fn ingest_with_prefetched_bound_names_updates_values_and_revision() {
        let dbc = test_dbc();
        let runtime = PanelRuntimeState::default();
        let panel = panel_definition(
            1,
            vec![panel_widget(
                1,
                DataBinding::DbcSignal {
                    channel: ChannelId(1),
                    message_id: 291,
                    signal_name: "Speed".to_string(),
                },
            )],
        );
        runtime.sync_panel_bindings(1, &panel.widgets);
        let names = runtime.bound_signal_names(1, 291).expect("bound names");
        assert_eq!(names, vec!["Speed".to_string()]);
        assert!(runtime.bound_signal_names(1, 123).is_none());

        let revision = runtime.revision();
        runtime.update_from_frame_with_names(1, 291, false, &[0x41], &dbc, &names);
        assert_eq!(runtime.revision(), revision + 1);
        let env = HashMap::new();
        assert_eq!(runtime.snapshot_panel(&panel, &env).numeric(1), 32.5);
    }
}
