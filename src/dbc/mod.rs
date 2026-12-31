use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use can_dbc::{
    ByteOrder, Dbc, MessageId, MultiplexIndicator, Signal, SignalExtendedValueType, ValueType,
};

#[derive(Clone, Debug)]
struct DbcSignal {
    definition: Signal,
    extended_value_type: Option<SignalExtendedValueType>,
    value_descriptions: Vec<(f64, String)>,
}

static NEXT_DBC_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub struct DecodedSignal {
    pub name: String,
    pub value: String,
    pub numeric_value: f64,
    pub raw_value: u64,
    pub value_description: Option<String>,
}

/// Targeted numeric decode result for graph/panel consumers that only need
/// selected signals and formatting metadata (no per-signal String allocation).
#[derive(Clone, Copy, Debug)]
pub struct DecodedSignalScalar<'a> {
    pub name: &'a str,
    pub numeric_value: f64,
    pub value_description: Option<&'a str>,
    pub unit: &'a str,
}

#[derive(Clone, Debug)]
pub struct DbcSignalInfo {
    pub id: u32,
    pub is_extended: bool,
    pub message_name: String,
    pub signal_name: String,
    pub unit: String,
}

/// Signal definition used by the TX Generator interactive editor.
#[derive(Clone, Debug)]
pub struct EditableDbcSignal {
    pub name: String,
    pub start_bit: u64,
    pub length: u64,
    pub factor: f64,
    pub offset: f64,
    pub unit: String,
    pub is_big_endian: bool,
    pub is_signed: bool,
    pub value_descriptions: Vec<(f64, String)>,
}

/// Signal metadata used by the Fault Injector and DBC inspection helpers.
#[derive(Clone, Debug)]
pub struct DbcMessageSignal {
    pub name: String,
    pub start_bit: u64,
    pub bit_length: u64,
    pub factor: f64,
    pub offset: f64,
    pub min: f64,
    pub max: f64,
    pub init_raw_value: Option<f64>,
    pub is_big_endian: bool,
    pub is_signed: bool,
}

/// Message metadata used by the Fault Injector to populate DBC targets.
#[derive(Clone, Debug)]
pub struct DbcMessage {
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub dlc: usize,
    pub name: String,
    pub cycle_time_ms: Option<u64>,
    pub signals: Vec<DbcMessageSignal>,
}

pub struct DbcDatabase {
    pub loaded_file_name: Option<String>,
    pub loaded_file_path: Option<PathBuf>,
    pub loaded_file_paths: Vec<PathBuf>,
    /// Maps (raw_can_id, is_extended) -> Message Name (e.g., "EngineStatus")
    pub message_names: HashMap<(u32, bool), String>,
    message_signals: HashMap<(u32, bool), Vec<DbcSignal>>,
    message_sizes: HashMap<(u32, bool), usize>,
    fd_messages: HashSet<(u32, bool)>,
    sig_start_values: HashMap<(u32, bool, String), f64>,
    message_order: Vec<(u32, bool)>,
    pub cycle_times_ms: HashMap<u32, f64>,
    /// Unique identity bumped whenever message/signal definitions change.
    /// Used by UI caches (catalogs, search indexes) for invalidation.
    generation: u64,
}

impl Default for DbcDatabase {
    fn default() -> Self {
        Self {
            loaded_file_name: None,
            loaded_file_path: None,
            loaded_file_paths: Vec::new(),
            message_names: HashMap::new(),
            message_signals: HashMap::new(),
            message_sizes: HashMap::new(),
            fd_messages: HashSet::new(),
            sig_start_values: HashMap::new(),
            message_order: Vec::new(),
            cycle_times_ms: HashMap::new(),
            generation: NEXT_DBC_GENERATION.fetch_add(1, Ordering::Relaxed),
        }
    }
}

impl DbcDatabase {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn add_from_path(&mut self, path: &Path) -> Result<bool, String> {
        if self.loaded_file_paths.iter().any(|loaded| loaded == path) {
            return Ok(false);
        }

        let bytes = fs::read(path).map_err(|e| format!("Failed to read DBC file: {e}"))?;
        let content = String::from_utf8_lossy(&bytes);

        let dbc =
            Dbc::try_from(content.as_ref()).map_err(|e| format!("DBC syntax error: {e:?}"))?;
        self.load_dbc(dbc, &content);

        self.loaded_file_paths.push(path.to_path_buf());
        self.loaded_file_path
            .get_or_insert_with(|| path.to_path_buf());
        self.loaded_file_name = Some(
            self.loaded_file_paths
                .iter()
                .map(|loaded_path| {
                    loaded_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| loaded_path.to_string_lossy().into_owned())
                })
                .collect::<Vec<_>>()
                .join(", "),
        );

        Ok(true)
    }

    fn load_dbc(&mut self, dbc: Dbc, content: &str) {
        self.cycle_times_ms.extend(extract_dbc_cycle_times(content));
        self.fd_messages.extend(Self::extract_dbc_fd_messages(content));
        self.sig_start_values
            .extend(Self::extract_dbc_sig_start_values(content));
        let mut messages = Vec::new();
        for msg in dbc.messages() {
            let (raw_id, is_ext) = match *msg.id() {
                MessageId::Standard(id) => (id as u32, false),
                MessageId::Extended(id) => (id & 0x1FFF_FFFF, true),
            };
            let signals = msg
                .signals()
                .iter()
                .map(|signal| DbcSignal {
                    definition: signal.clone(),
                    extended_value_type: dbc
                        .extended_value_type_for_signal(*msg.id(), signal.name())
                        .copied(),
                    value_descriptions: dbc
                        .value_descriptions_for_signal(*msg.id(), signal.name())
                        .unwrap_or_default()
                        .iter()
                        .map(|description| (*description.id(), description.description().clone()))
                        .collect(),
                })
                .collect();
            messages.push(((raw_id, is_ext), msg.name().to_string(), *msg.size() as usize, signals));
        }

        for (key, name, size, signals) in messages {
            self.insert_message(key, name, signals);
            self.message_sizes.entry(key).or_insert(size);
        }
    }

    #[cfg(test)]
    pub(crate) fn from_text(content: &str) -> Result<Self, String> {
        let dbc = Dbc::try_from(content).map_err(|e| format!("DBC syntax error: {e:?}"))?;
        let mut database = Self::default();
        database.load_dbc(dbc, content);
        Ok(database)
    }

    fn extract_dbc_cycle_times(content: &str) -> HashMap<u32, f64> {
        let mut send_types: HashMap<u32, u32> = HashMap::new();
        for line in content.lines() {
            let mut tokens = line.split_whitespace();
            if tokens.next() != Some("BA_") {
                continue;
            }
            let Some(name) = tokens.next() else {
                continue;
            };
            if name.trim_matches('"') != "GenMsgSendType" {
                continue;
            }
            if tokens.next() != Some("BO_") {
                continue;
            }
            let Some(id_token) = tokens.next() else {
                continue;
            };
            let Some(value_token) = tokens.next() else {
                continue;
            };
            let value_token = value_token.trim_end_matches(';');
            let Some(id) = Self::parse_dbc_id(id_token) else {
                continue;
            };
            let Some(send_type) = Self::parse_dbc_id(value_token) else {
                continue;
            };
            send_types.insert(id, send_type);
        }

        let mut cycle_times = HashMap::new();
        for line in content.lines() {
            let mut tokens = line.split_whitespace();
            if tokens.next() != Some("BA_") {
                continue;
            }
            let Some(name) = tokens.next() else {
                continue;
            };
            if name.trim_matches('"') != "GenMsgCycleTime" {
                continue;
            }
            if tokens.next() != Some("BO_") {
                continue;
            }
            let Some(id_token) = tokens.next() else {
                continue;
            };
            let Some(value_token) = tokens.next() else {
                continue;
            };
            let value_token = value_token.trim_end_matches(';');
            let Some(id) = Self::parse_dbc_id(id_token) else {
                continue;
            };
            // Only cyclic messages (send type 0, or unspecified) get a nominal cycle time.
            if let Some(send_type) = send_types.get(&id) {
                if *send_type != 0 {
                    continue;
                }
            }
            let Some(value) = Self::parse_dbc_number(value_token) else {
                continue;
            };
            cycle_times.insert(id, value);
        }
        cycle_times
    }

    fn parse_dbc_id(token: &str) -> Option<u32> {
        if let Some(hex) = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
        {
            u32::from_str_radix(hex, 16).ok()
        } else {
            token.parse::<u32>().ok()
        }
    }

    fn parse_dbc_message_key(token: &str) -> Option<(u32, bool)> {
        let raw = Self::parse_dbc_id(token)?;
        let is_ext = (raw & 0x8000_0000) != 0 || raw > 0x7FF;
        Some((raw & 0x1FFF_FFFF, is_ext))
    }

    fn extract_dbc_fd_messages(content: &str) -> HashSet<(u32, bool)> {
        let mut fd = HashSet::new();
        for line in content.lines() {
            let mut tokens = line.split_whitespace();
            if tokens.next() != Some("BA_") {
                continue;
            }
            let Some(name) = tokens.next() else {
                continue;
            };
            if name.trim_matches('"') != "VFrameFormat" {
                continue;
            }
            if tokens.next() != Some("BO_") {
                continue;
            }
            let Some(id_token) = tokens.next() else {
                continue;
            };
            let Some(val_token) = tokens.next() else {
                continue;
            };
            let val_clean = val_token.trim_end_matches(';').trim_matches('"');
            let is_fd = matches!(val_clean, "14" | "15" | "StandardCAN_FD" | "ExtendedCAN_FD");
            if is_fd {
                if let Some(key) = Self::parse_dbc_message_key(id_token) {
                    fd.insert(key);
                }
            }
        }
        fd
    }

    fn extract_dbc_sig_start_values(content: &str) -> HashMap<(u32, bool, String), f64> {
        let mut start_values = HashMap::new();
        for line in content.lines() {
            let mut tokens = line.split_whitespace();
            if tokens.next() != Some("BA_") {
                continue;
            }
            let Some(name) = tokens.next() else {
                continue;
            };
            if name.trim_matches('"') != "GenSigStartValue" {
                continue;
            }
            if tokens.next() != Some("SG_") {
                continue;
            }
            let Some(id_token) = tokens.next() else {
                continue;
            };
            let Some(sig_token) = tokens.next() else {
                continue;
            };
            let Some(val_token) = tokens.next() else {
                continue;
            };
            let val_clean = val_token.trim_end_matches(';');
            let Some((id, is_ext)) = Self::parse_dbc_message_key(id_token) else {
                continue;
            };
            let Some(value) = Self::parse_dbc_number(val_clean) else {
                continue;
            };
            start_values.insert((id, is_ext, sig_token.to_string()), value);
        }
        start_values
    }

    fn parse_dbc_number(token: &str) -> Option<f64> {
        if let Some(hex) = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
        {
            u64::from_str_radix(hex, 16).ok().map(|value| value as f64)
        } else {
            token.parse::<f64>().ok()
        }
    }

    fn insert_message(&mut self, key: (u32, bool), name: String, signals: Vec<DbcSignal>) {
        if !self.message_names.contains_key(&key) {
            self.generation = NEXT_DBC_GENERATION.fetch_add(1, Ordering::Relaxed);
            self.message_order.push(key);
            self.message_names.insert(key, name);
            self.message_signals.insert(key, signals);
        }
    }

    pub fn lookup_name(&self, id: u32, is_extended: bool) -> Option<&str> {
        self.message_names
            .get(&(id, is_extended))
            .map(|s| s.as_str())
    }

    /// Returns the declared payload size in bytes for `(id, is_extended)`, if known.
    pub fn message_size(&self, id: u32, is_extended: bool) -> Option<usize> {
        self.message_sizes.get(&(id, is_extended)).copied()
    }

    /// Returns all loaded messages in DBC order with signal metadata for inspection.
    pub fn messages(&self) -> Vec<DbcMessage> {
        self.message_order
            .iter()
            .filter_map(|key| {
                let name = self.message_names.get(key)?.clone();
                let dlc = self.message_sizes.get(key).copied().unwrap_or(8);
                let is_fd = dlc > 8 || self.fd_messages.contains(key);
                let cycle_time_ms = self
                    .cycle_times_ms
                    .get(&key.0)
                    .map(|ms| (*ms).round().max(1.0) as u64);
                let signals = self
                    .message_signals
                    .get(key)
                    .map(|sigs| {
                        sigs.iter()
                            .map(|sig| {
                                let def = &sig.definition;
                                let sig_name = def.name().clone();
                                let init_raw_value = self
                                    .sig_start_values
                                    .get(&(key.0, key.1, sig_name.clone()))
                                    .copied();
                                DbcMessageSignal {
                                    name: sig_name,
                                    start_bit: def.start_bit,
                                    bit_length: def.size,
                                    factor: def.factor,
                                    offset: def.offset,
                                    min: def.min,
                                    max: def.max,
                                    init_raw_value,
                                    is_big_endian: matches!(def.byte_order(), ByteOrder::BigEndian),
                                    is_signed: matches!(def.value_type(), ValueType::Signed),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(DbcMessage {
                    id: key.0,
                    is_extended: key.1,
                    is_fd,
                    dlc,
                    name,
                    cycle_time_ms,
                    signals,
                })
            })
            .collect()
    }

    /// Returns the message name and editable signal definitions if `(id, is_extended)` exists in this DBC.
    pub fn editable_message(
        &self,
        id: u32,
        is_extended: bool,
    ) -> Option<(String, Vec<EditableDbcSignal>)> {
        let key = (id, is_extended);
        let msg_name = self.message_names.get(&key)?.clone();
        let signals = self.message_signals.get(&key)?;

        let rows = signals
            .iter()
            .map(|sig| {
                let def = &sig.definition;
                EditableDbcSignal {
                    name: def.name().clone(),
                    start_bit: def.start_bit,
                    length: def.size,
                    factor: def.factor,
                    offset: def.offset,
                    unit: def.unit().clone(),
                    is_big_endian: matches!(def.byte_order(), ByteOrder::BigEndian),
                    is_signed: matches!(def.value_type(), ValueType::Signed),
                    value_descriptions: sig.value_descriptions.clone(),
                }
            })
            .collect();

        Some((msg_name, rows))
    }

    /// Number of decodable signals defined for a message, without decoding
    /// or allocating formatted values.
    pub fn message_signal_count(&self, id: u32, is_extended: bool) -> usize {
        self.message_signals
            .get(&(id, is_extended))
            .map(Vec::len)
            .unwrap_or(0)
    }

    pub fn signal_catalog(&self) -> Vec<DbcSignalInfo> {
        self.message_order
            .iter()
            .flat_map(|key| {
                let Some(message_name) = self.message_names.get(key) else {
                    return Vec::new();
                };
                let Some(signals) = self.message_signals.get(key) else {
                    return Vec::new();
                };
                signals
                    .iter()
                    .map(|signal| DbcSignalInfo {
                        id: key.0,
                        is_extended: key.1,
                        message_name: message_name.clone(),
                        signal_name: signal.definition.name().clone(),
                        unit: signal.definition.unit().clone(),
                    })
                    .collect()
            })
            .collect()
    }

    /// Number of signals that `decode_signal_values` would produce for this
    /// frame, computed without formatting values. Used to lay out expanded
    /// trace detail rows without decoding every expanded frame.
    pub fn decodable_signal_count(&self, id: u32, is_extended: bool, data: &[u8]) -> usize {
        let Some(signals) = self.message_signals.get(&(id, is_extended)) else {
            return 0;
        };
        let multiplexer_value = signals
            .iter()
            .find(|signal| {
                matches!(
                    signal.definition.multiplexer_indicator(),
                    MultiplexIndicator::Multiplexor
                )
            })
            .and_then(|signal| decode_raw_value(data, &signal.definition));
        signals
            .iter()
            .filter(|signal| signal_active_for_multiplexer(signal, multiplexer_value))
            .filter(|signal| decode_signal_raw_and_numeric(data, signal).is_some())
            .count()
    }

    pub fn decode_signal_values(
        &self,
        id: u32,
        is_extended: bool,
        data: &[u8],
    ) -> Option<Vec<DecodedSignal>> {
        let signals = self.message_signals.get(&(id, is_extended))?;
        let multiplexer_value = signals
            .iter()
            .find(|signal| {
                matches!(
                    signal.definition.multiplexer_indicator(),
                    MultiplexIndicator::Multiplexor
                )
            })
            .and_then(|signal| decode_raw_value(data, &signal.definition));

        Some(
            signals
                .iter()
                .filter(|signal| signal_active_for_multiplexer(signal, multiplexer_value))
                .filter_map(|signal| decode_signal(data, signal))
                .collect(),
        )
    }

    /// Decodes only the numeric physical values of the named signals.
    ///
    /// Used by the panel runtime to avoid decoding and formatting every signal
    /// in a frame when only a few are bound to HMI widgets.
    pub fn decode_signal_numeric_values_for_names<'a>(
        &'a self,
        id: u32,
        is_extended: bool,
        data: &[u8],
        signal_names: &[String],
    ) -> Option<Vec<(&'a str, f64)>> {
        if signal_names.is_empty() {
            return None;
        }
        let signals = self.message_signals.get(&(id, is_extended))?;
        let multiplexer_value = signals
            .iter()
            .find(|signal| {
                matches!(
                    signal.definition.multiplexer_indicator(),
                    MultiplexIndicator::Multiplexor
                )
            })
            .and_then(|signal| decode_raw_value(data, &signal.definition));

        Some(
            signals
                .iter()
                .filter(|signal| {
                    signal_names
                        .iter()
                        .any(|name| name == signal.definition.name())
                })
                .filter(|signal| signal_active_for_multiplexer(signal, multiplexer_value))
                .filter_map(|signal| {
                    let (_, _, numeric_value) = decode_signal_raw_and_numeric(data, signal)?;
                    Some((signal.definition.name().as_str(), numeric_value))
                })
                .collect(),
        )
    }

    /// Decodes numeric values plus description/unit metadata for only the
    /// selected signal names. Used by the signal graph so frames with many
    /// signals do not decode/format every one of them.
    pub fn decode_signal_numeric_samples_for_names<'a>(
        &'a self,
        id: u32,
        is_extended: bool,
        data: &[u8],
        signal_names: &[String],
    ) -> Option<Vec<DecodedSignalScalar<'a>>> {
        if signal_names.is_empty() {
            return None;
        }
        let signals = self.message_signals.get(&(id, is_extended))?;
        let multiplexer_value = signals
            .iter()
            .find(|signal| {
                matches!(
                    signal.definition.multiplexer_indicator(),
                    MultiplexIndicator::Multiplexor
                )
            })
            .and_then(|signal| decode_raw_value(data, &signal.definition));

        Some(
            signals
                .iter()
                .filter(|signal| {
                    signal_names
                        .iter()
                        .any(|name| name == signal.definition.name())
                })
                .filter(|signal| signal_active_for_multiplexer(signal, multiplexer_value))
                .filter_map(|signal| {
                    let (_, raw_value, numeric_value) =
                        decode_signal_raw_and_numeric(data, signal)?;
                    let value_description = signal
                        .value_descriptions
                        .iter()
                        .find(|(id, _)| *id == raw_value)
                        .map(|(_, description)| description.as_str());
                    Some(DecodedSignalScalar {
                        name: signal.definition.name().as_str(),
                        numeric_value,
                        value_description,
                        unit: signal.definition.unit().as_str(),
                    })
                })
                .collect(),
        )
    }

    pub fn signal_value_descriptions(
        &self,
        id: u32,
        is_extended: bool,
        signal_name: &str,
    ) -> Vec<(f64, String)> {
        self.message_signals
            .get(&(id, is_extended))
            .and_then(|signals| {
                signals
                    .iter()
                    .find(|signal| signal.definition.name() == signal_name)
            })
            .map(|signal| {
                signal
                    .value_descriptions
                    .iter()
                    .map(|(raw_value, description)| {
                        (
                            raw_value * signal.definition.factor + signal.definition.offset,
                            description.clone(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn resolve_id_or_name(&self, query: &str) -> Option<u32> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }

        for &(id, is_extended) in &self.message_order {
            if self
                .message_names
                .get(&(id, is_extended))
                .is_some_and(|name| name.eq_ignore_ascii_case(trimmed))
            {
                return Some(id);
            }
        }

        let hex_str = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        u32::from_str_radix(hex_str, 16).ok()
    }
}

/// Extracts `GenMsgCycleTime` values from raw DBC text.
pub fn extract_dbc_cycle_times(content: &str) -> HashMap<u32, f64> {
    DbcDatabase::extract_dbc_cycle_times(content)
}

/// Extracts raw unsigned bits from `data` using exact DBC Little-Endian / Motorola Big-Endian rules.
pub fn extract_signal_bits(data: &[u8], start_bit: u64, size: u64, is_big_endian: bool) -> u64 {
    if size == 0 || size > 64 {
        return 0;
    }
    let total_bits = (data.len() as u64) * 8;
    let mut raw = 0u64;

    if !is_big_endian {
        for bit_offset in 0..size {
            let bit_position = start_bit + bit_offset;
            if bit_position >= total_bits {
                break;
            }
            let bit = (data[(bit_position / 8) as usize] >> (bit_position % 8)) & 1;
            raw |= u64::from(bit) << bit_offset;
        }
    } else {
        let mut bit_position = start_bit;
        for _ in 0..size {
            if bit_position >= total_bits {
                break;
            }
            let bit = (data[(bit_position / 8) as usize] >> (bit_position % 8)) & 1;
            raw = (raw << 1) | u64::from(bit);
            bit_position = if bit_position % 8 == 0 {
                bit_position + 15
            } else {
                bit_position - 1
            };
        }
    }
    raw
}

/// Packs `raw` bits into `data` using exact DBC Little-Endian / Motorola Big-Endian rules.
pub fn pack_signal_bits(
    data: &mut [u8],
    start_bit: u64,
    size: u64,
    is_big_endian: bool,
    raw: u64,
) {
    if size == 0 || size > 64 {
        return;
    }
    let total_bits = (data.len() as u64) * 8;

    if !is_big_endian {
        for bit_offset in 0..size {
            let bit_position = start_bit + bit_offset;
            if bit_position >= total_bits {
                break;
            }
            let byte_idx = (bit_position / 8) as usize;
            let bit_in_byte = (bit_position % 8) as u8;
            if ((raw >> bit_offset) & 1) == 1 {
                data[byte_idx] |= 1 << bit_in_byte;
            } else {
                data[byte_idx] &= !(1 << bit_in_byte);
            }
        }
    } else {
        let mut bit_position = start_bit;
        for step in 0..size {
            if bit_position >= total_bits {
                break;
            }
            let shift = size - 1 - step;
            let byte_idx = (bit_position / 8) as usize;
            let bit_in_byte = (bit_position % 8) as u8;
            if ((raw >> shift) & 1) == 1 {
                data[byte_idx] |= 1 << bit_in_byte;
            } else {
                data[byte_idx] &= !(1 << bit_in_byte);
            }
            bit_position = if bit_position % 8 == 0 {
                bit_position + 15
            } else {
                bit_position - 1
            };
        }
    }
}

pub fn raw_to_signed(raw: u64, size: u64) -> i64 {
    signed_value(raw, size)
}

fn signal_active_for_multiplexer(signal: &DbcSignal, multiplexer_value: Option<u64>) -> bool {
    match *signal.definition.multiplexer_indicator() {
        MultiplexIndicator::Plain | MultiplexIndicator::Multiplexor => true,
        MultiplexIndicator::MultiplexedSignal(value)
        | MultiplexIndicator::MultiplexorAndMultiplexedSignal(value) => {
            multiplexer_value == Some(value)
        }
    }
}

/// Returns `(raw_bits, raw_value, numeric_value)` for a signal.
fn decode_signal_raw_and_numeric(data: &[u8], signal: &DbcSignal) -> Option<(u64, f64, f64)> {
    let raw = decode_raw_value(data, &signal.definition)?;
    let raw_value = match signal.extended_value_type {
        Some(SignalExtendedValueType::IEEEfloat32Bit) => f32::from_bits(raw as u32) as f64,
        Some(SignalExtendedValueType::IEEEdouble64bit) => f64::from_bits(raw),
        Some(SignalExtendedValueType::SignedOrUnsignedInteger) | None => {
            if matches!(signal.definition.value_type(), ValueType::Signed) {
                signed_value(raw, *signal.definition.size()) as f64
            } else {
                raw as f64
            }
        }
    };
    let numeric_value = raw_value * signal.definition.factor + signal.definition.offset;
    Some((raw, raw_value, numeric_value))
}

fn decode_signal(data: &[u8], signal: &DbcSignal) -> Option<DecodedSignal> {
    let (raw, raw_value, numeric_value) = decode_signal_raw_and_numeric(data, signal)?;
    let value_description = signal
        .value_descriptions
        .iter()
        .find(|(id, _)| *id == raw_value)
        .map(|(_, description)| description.clone());
    let unit = signal.definition.unit();
    let value = if unit.is_empty() {
        format!("{numeric_value}")
    } else {
        format!("{numeric_value} {unit}")
    };

    Some(DecodedSignal {
        name: signal.definition.name().clone(),
        value,
        numeric_value,
        raw_value: raw,
        value_description,
    })
}

fn decode_raw_value(data: &[u8], signal: &Signal) -> Option<u64> {
    let size = signal.size;
    if size == 0 || size > 64 {
        return None;
    }

    let total_bits = (data.len() as u64).checked_mul(8)?;
    let mut raw = 0u64;
    match signal.byte_order() {
        ByteOrder::LittleEndian => {
            let end_bit = signal.start_bit.checked_add(size)?;
            if end_bit > total_bits {
                return None;
            }
            for bit_offset in 0..size {
                let bit_position = signal.start_bit + bit_offset;
                let bit = (data[(bit_position / 8) as usize] >> (bit_position % 8)) & 1;
                raw |= u64::from(bit) << bit_offset;
            }
        }
        ByteOrder::BigEndian => {
            let mut bit_position = signal.start_bit;
            for _ in 0..size {
                if bit_position >= total_bits {
                    return None;
                }
                let bit = (data[(bit_position / 8) as usize] >> (bit_position % 8)) & 1;
                raw = (raw << 1) | u64::from(bit);
                bit_position = if bit_position % 8 == 0 {
                    bit_position.checked_add(15)?
                } else {
                    bit_position - 1
                };
            }
        }
    }
    Some(raw)
}

fn signed_value(raw: u64, size: u64) -> i64 {
    if size == 0 {
        0
    } else if size == 64 {
        raw as i64
    } else if raw & (1 << (size - 1)) != 0 {
        (raw | (!0u64 << size)) as i64
    } else {
        raw as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targeted_numeric_decode_matches_full_decode_metadata() {
        let database = DbcDatabase::from_text(
            r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 2 Node
 SG_ Speed : 0|8@1+ (0.5,1) [0|127.5] "km/h" Node
 SG_ Mode : 8|2@1+ (2,1) [0|7] "" Node
VAL_ 291 Mode 0 "Off" 1 "On";
"#,
        )
        .expect("DBC parses");

        let data = [10u8, 0x01];
        let full = database
            .decode_signal_values(291, false, &data)
            .expect("full decode");
        let names = vec!["Speed".to_string(), "Mode".to_string()];
        let targeted = database
            .decode_signal_numeric_samples_for_names(291, false, &data, &names)
            .expect("targeted decode");

        assert_eq!(targeted.len(), 2);
        for scalar in &targeted {
            let expected = full
                .iter()
                .find(|signal| signal.name == scalar.name)
                .expect("signal present in full decode");
            assert_eq!(scalar.numeric_value, expected.numeric_value);
            assert_eq!(
                scalar.value_description,
                expected.value_description.as_deref()
            );
            assert_eq!(
                scalar.unit,
                if scalar.name == "Speed" { "km/h" } else { "" }
            );
        }
        assert_eq!(targeted[1].numeric_value, 3.0);
        assert_eq!(targeted[1].value_description, Some("On"));

        // Selecting only one signal omits the other.
        let only_speed = database
            .decode_signal_numeric_samples_for_names(
                291,
                false,
                &data,
                &["Speed".to_string()],
            )
            .expect("single signal decode");
        assert_eq!(only_speed.len(), 1);
        assert_eq!(only_speed[0].name, "Speed");
    }

    #[test]
    fn database_generation_changes_on_new_messages_not_duplicates() {
        let mut database = DbcDatabase::default();
        let initial = database.generation();
        database.insert_message((0x100, false), "First".to_string(), Vec::new());
        let after_insert = database.generation();
        assert_ne!(after_insert, initial);

        database.insert_message((0x100, false), "Duplicate".to_string(), Vec::new());
        assert_eq!(database.generation(), after_insert);
    }

    #[test]
    fn keeps_first_definition_for_duplicate_message_ids() {
        let mut database = DbcDatabase::default();
        let message_id = (0x123, false);
        database.insert_message(message_id, "FirstMessage".to_string(), Vec::new());
        database.insert_message(message_id, "LaterMessage".to_string(), Vec::new());

        assert_eq!(database.lookup_name(0x123, false), Some("FirstMessage"));
    }

    #[test]
    fn packs_and_extracts_little_and_big_endian_roundtrip() {
        let mut data = vec![0u8; 8];
        pack_signal_bits(&mut data, 0, 12, false, 0xABC);
        pack_signal_bits(&mut data, 23, 16, true, 0x1234);

        assert_eq!(extract_signal_bits(&data, 0, 12, false), 0xABC);
        assert_eq!(extract_signal_bits(&data, 23, 16, true), 0x1234);
    }

    #[test]
    fn decodes_little_endian_scaled_and_signed_signals() {
        let dbc = Dbc::try_from(
            r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 2 Node
 SG_ Speed : 0|8@1+ (0.5,1) [0|127.5] "km/h" Node
 SG_ Temperature : 8|8@1- (1,0) [-128|127] "C" Node
 SG_ BigEndian : 7|8@0+ (1,0) [0|255] "" Node
"#,
        )
        .unwrap();
        let message = &dbc.messages()[0];
        let decoded: Vec<_> = message
            .signals()
            .iter()
            .map(|signal| {
                decode_signal(
                    &[10, 0xFF],
                    &DbcSignal {
                        definition: signal.clone(),
                        extended_value_type: None,
                        value_descriptions: Vec::new(),
                    },
                )
                .unwrap()
            })
            .collect();

        assert_eq!(decoded[0].value, "6 km/h");
        assert_eq!(decoded[1].value, "-1 C");
        assert_eq!(decoded[2].value, "10");
    }

    #[test]
    fn decodes_signal_value_descriptions_for_graph_display() {
        let dbc = Dbc::try_from(
            r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 1 Node
 SG_ Mode : 0|2@1+ (2,1) [0|7] "" Node
VAL_ 291 Mode 0 "Off" 1 "On";
"#,
        )
        .unwrap();
        let message = &dbc.messages()[0];
        let signal = &message.signals()[0];
        let value_descriptions: Vec<(f64, String)> = dbc
            .value_descriptions_for_signal(*message.id(), signal.name())
            .unwrap()
            .iter()
            .map(|description| (*description.id(), description.description().clone()))
            .collect();

        let decoded = decode_signal(
            &[1],
            &DbcSignal {
                definition: signal.clone(),
                extended_value_type: None,
                value_descriptions: value_descriptions.clone(),
            },
        )
        .unwrap();

        assert_eq!(decoded.numeric_value, 3.0);
        assert_eq!(decoded.value_description.as_deref(), Some("On"));

        let mut database = DbcDatabase::default();
        database.insert_message(
            (291, false),
            message.name().clone(),
            vec![DbcSignal {
                definition: signal.clone(),
                extended_value_type: None,
                value_descriptions,
            }],
        );
        assert_eq!(
            database.signal_value_descriptions(291, false, "Mode"),
            vec![(1.0, "Off".to_string()), (3.0, "On".to_string())]
        );
    }

    #[test]
    fn signal_catalog_contains_message_signal_and_unit() {
        let dbc = Dbc::try_from(
            r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 1 Node
 SG_ Speed : 0|8@1+ (0.5,0) [0|127.5] "km/h" Node
"#,
        )
        .unwrap();
        let message = &dbc.messages()[0];
        let signals = message
            .signals()
            .iter()
            .map(|signal| DbcSignal {
                definition: signal.clone(),
                extended_value_type: None,
                value_descriptions: Vec::new(),
            })
            .collect();
        let mut database = DbcDatabase::default();
        database.insert_message((291, false), message.name().clone(), signals);

        let catalog = database.signal_catalog();

        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].id, 291);
        assert_eq!(catalog[0].message_name, "TestMessage");
        assert_eq!(catalog[0].signal_name, "Speed");
        assert_eq!(catalog[0].unit, "km/h");
    }

    #[test]
    fn test_extract_dbc_cycle_times() {
        let raw = r#"
BA_ "GenMsgCycleTime" BO_ 291 100;
BA_ "GenMsgCycleTime" BO_ 0x124 250.5;
BA_ "GenMsgCycleTime" BO_ 999 not_a_number;
BA_ "VehicleAcceleration" BO_ 291 999;
"#;

        let cycle_times = extract_dbc_cycle_times(raw);
        assert_eq!(cycle_times.len(), 2);
        assert_eq!(cycle_times.get(&291), Some(&100.0));
        assert_eq!(cycle_times.get(&0x124), Some(&250.5));

        let content = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 1 Node
 SG_ Speed : 0|8@1+ (0.5,0) [0|127.5] "km/h" Node
BO_ 292 SecondMessage: 1 Node
 SG_ Other : 0|8@1+ (1,0) [0|255] "" Node
BA_ "GenMsgCycleTime" BO_ 291 100;
BA_ "GenMsgCycleTime" BO_ 292 250.5;
BA_ "VehicleAcceleration" BO_ 291 999;
"#;

        let database = DbcDatabase::from_text(content).unwrap();
        assert_eq!(database.cycle_times_ms.get(&291), Some(&100.0));
        assert_eq!(database.cycle_times_ms.get(&292), Some(&250.5));
        assert_eq!(database.cycle_times_ms.len(), 2);
    }
}
