use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinChecksumType {
    #[default]
    Classic,
    Enhanced,
}

impl LinChecksumType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Enhanced => "Enhanced",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LdfEncodingValue {
    pub raw: u64,
    pub label: String,
}

impl LdfEncodingValue {
    pub fn new(raw: u64, label: impl Into<String>) -> Self {
        Self {
            raw,
            label: label.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LdfSignalMetadata {
    pub min: f64,
    pub max: f64,
    pub unit: String,
    pub encoding: String,
    pub enum_values: Vec<LdfEncodingValue>,
}

impl LdfSignalMetadata {
    fn default_for(bits: u64) -> Self {
        let max_raw = if bits >= 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        Self {
            min: 0.0,
            max: max_raw as f64,
            unit: String::new(),
            encoding: "physical_value".to_string(),
            enum_values: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LdfSignal {
    pub name: String,
    pub start_bit: u64,
    pub length: u64,
    pub is_big_endian: bool,
}

#[derive(Clone, Debug)]
pub struct LdfFrame {
    pub name: String,
    pub id: u8,
    pub length: u8,
    pub checksum_type: LinChecksumType,
    pub signals: Vec<LdfSignal>,
    pub publisher: String,
    pub subscribers: Vec<String>,
    pub signal_metadata: Vec<LdfSignalMetadata>,
    pub checksum_explicit: bool,
}

#[derive(Clone, Debug)]
pub struct LdfScheduleEntry {
    pub command: LdfScheduleCommand,
    pub delay_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LdfScheduleCommand {
    Frame(u8),
    MasterReq(u8),
    SlaveResp(u8),
    Delay(f64),
    FreeFormat(String),
}

impl LdfScheduleCommand {
    pub fn frame_id(&self) -> Option<u8> {
        match self {
            Self::Frame(id) | Self::MasterReq(id) | Self::SlaveResp(id) => Some(*id & 0x3F),
            Self::Delay(_) | Self::FreeFormat(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LdfScheduleTable {
    pub name: String,
    pub entries: Vec<LdfScheduleEntry>,
}

impl LdfScheduleTable {
    pub fn frame_entries(&self) -> impl Iterator<Item = &LdfScheduleEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.command.frame_id().is_some())
    }
}

#[derive(Clone, Debug, Default)]
pub struct LdfNode {
    pub name: String,
    pub node_type: String,
}

#[derive(Default)]
pub struct LdfDatabase {
    pub protocol_version: String,
    pub baudrate: u32,
    pub master_node: String,
    pub timebase_ms: f64,
    pub jitter_ms: f64,
    pub signals: HashMap<String, LdfSignalMetadata>,
    pub frames: HashMap<u8, LdfFrame>,
    pub signal_encodings: HashMap<String, Vec<LdfEncodingValue>>,
    pub signal_representations: HashMap<String, String>,
    pub schedule_tables: Vec<LdfScheduleTable>,
    pub nodes: Vec<LdfNode>,
    pub loaded_file_name: Option<String>,
    pub loaded_file_path: Option<PathBuf>,
    pub loaded_file_paths: Vec<PathBuf>,
    frame_order: Vec<u8>,
}

impl LdfDatabase {
    pub fn add_from_path(&mut self, path: &Path) -> Result<bool, String> {
        if self.loaded_file_paths.iter().any(|loaded| loaded == path) {
            return Ok(false);
        }

        let bytes = fs::read(path).map_err(|e| format!("Failed to read LDF file: {e}"))?;
        let content = String::from_utf8_lossy(&bytes);
        let parsed = parse_ldf(&content).map_err(|e| format!("{}: {e}", path.display()))?;

        for (id, frame) in parsed.frames {
            if !self.frames.contains_key(&id) {
                self.frame_order.push(id);
                self.frames.insert(id, frame);
            }
        }
        for (name, metadata) in parsed.signals {
            self.signals.entry(name).or_insert(metadata);
        }
        for (name, encodings) in parsed.signal_encodings {
            self.signal_encodings.entry(name).or_insert(encodings);
        }
        self.signal_representations
            .extend(parsed.signal_representations);
        for table in parsed.schedule_tables {
            if !self.schedule_tables.iter().any(|existing| existing.name == table.name) {
                self.schedule_tables.push(table);
            }
        }
        self.nodes.extend(parsed.nodes);
        if self.master_node.is_empty() {
            self.master_node = parsed.master_node;
        }
        if self.baudrate == 0 {
            self.baudrate = parsed.baudrate;
        }
        if self.protocol_version.is_empty() {
            self.protocol_version = parsed.protocol_version;
        }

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

    pub fn frame_signal_count(&self, frame_id: u8) -> usize {
        self.frame(frame_id).map(|frame| frame.signals.len()).unwrap_or(0)
    }

    pub fn frame(&self, frame_id: u8) -> Option<&LdfFrame> {
        self.frames.get(&(frame_id & 0x3F))
    }

    pub fn frame_order(&self) -> &[u8] {
        &self.frame_order
    }

    pub fn frame_names(&self) -> Vec<String> {
        self.frame_order
            .iter()
            .filter_map(|id| self.frames.get(id).map(|f| f.name.clone()))
            .collect()
    }

    pub fn schedule_table(&self, name: &str) -> Option<&LdfScheduleTable> {
        self.schedule_tables
            .iter()
            .find(|table| table.name.eq_ignore_ascii_case(name))
    }

    pub fn schedule_table_names(&self) -> Vec<String> {
        self.schedule_tables
            .iter()
            .map(|table| table.name.clone())
            .collect()
    }

    pub fn signal_metadata(&self, signal_name: &str) -> Option<&LdfSignalMetadata> {
        self.signals.get(signal_name)
    }

    pub fn frame_signal_metadata(
        &self,
        frame_id: u8,
        signal_index: usize,
    ) -> Option<&LdfSignalMetadata> {
        let frame = self.frame(frame_id)?;
        frame
            .signal_metadata
            .get(signal_index)
            .filter(|metadata| !metadata.is_default())
            .or_else(|| frame.signals.get(signal_index).and_then(|signal| self.signals.get(&signal.name)))
    }

    pub fn checksum_type_for(&self, frame_id: u8) -> LinChecksumType {
        self.frame(frame_id)
            .map(|frame| frame.checksum_type)
            .unwrap_or_else(|| {
                if self.protocol_version.starts_with('2') && frame_id & 0x3F != 0x3C && frame_id & 0x3F != 0x3D {
                    LinChecksumType::Enhanced
                } else {
                    LinChecksumType::Classic
                }
            })
    }

    /// Decodes all signals defined for `frame_id` from raw `data` using physical
    /// scaling and logical enum labels. Returns `None` if the frame is not in
    /// the database.
    pub fn decode_signal_values(&self, frame_id: u8, data: &[u8]) -> Option<Vec<(String, String)>> {
        let frame = self.frame(frame_id)?;
        let mut signals = Vec::with_capacity(frame.signals.len());
        for (index, signal) in frame.signals.iter().enumerate() {
            let metadata = self
                .frame_signal_metadata(frame_id, index)
                .cloned()
                .unwrap_or_else(|| LdfSignalMetadata::default_for(signal.length));
            let raw = extract_signal_bits(data, signal.start_bit, signal.length, signal.is_big_endian);
            signals.push((signal.name.clone(), format_signal_value(&metadata, raw, signal.length)));
        }
        Some(signals)
    }

    /// Decodes the raw integer values (no physical scaling or enum labels).
    pub fn decode_signal_values_raw(
        &self,
        frame_id: u8,
        data: &[u8],
    ) -> Option<Vec<(String, String)>> {
        let frame = self.frame(frame_id)?;
        Some(
            frame
                .signals
                .iter()
                .map(|signal| {
                    let raw = extract_signal_bits(data, signal.start_bit, signal.length, signal.is_big_endian);
                    (signal.name.clone(), raw.to_string())
                })
                .collect(),
        )
    }

    /// Decodes a frame into physical values. Returns `None` when the frame is
    /// unknown or the payload length does not match the frame length.
    pub fn decode_frame(&self, frame_id: u8, data: &[u8]) -> Option<Vec<(String, String)>> {
        let frame = self.frame(frame_id)?;
        if data.len() < frame.length as usize {
            return None;
        }
        self.decode_signal_values(frame_id, data)
    }

    /// Verifies the LIN checksum. The final byte of `data` is treated as the
    /// checksum; all preceding bytes (plus the protected PID for enhanced
    /// checksums) are covered.
    pub fn validate_frame(&self, frame_id: u8, data: &[u8]) -> bool {
        let Some(frame) = self.frame(frame_id) else {
            return false;
        };
        if data.len() != frame.length as usize || frame.length == 0 {
            return false;
        }
        let expected = calculate_checksum(
            frame.id,
            &data[..data.len() - 1],
            frame.checksum_type,
        );
        expected == data[data.len() - 1]
    }

    pub fn checksum_valid(&self, frame_id: u8, data: &[u8]) -> bool {
        self.validate_frame(frame_id, data)
    }

    /// Encodes physical signal values into a frame payload, including the
    /// checksum byte. Returns an empty vector when the frame is unknown.
    pub fn encode_frame(&self, frame_id: u8, signals: &HashMap<String, f64>) -> Vec<u8> {
        self.try_encode_frame(frame_id, signals)
            .unwrap_or_default()
    }

    /// Encodes physical signal values expressed either as numbers or as logical
    /// enum labels, including the checksum byte.
    pub fn encode_frame_values(
        &self,
        frame_id: u8,
        signals: &HashMap<String, String>,
    ) -> Option<Vec<u8>> {
        let frame = self.frame(frame_id)?;
        let mut data = vec![0u8; frame.length as usize];
        for (index, signal) in frame.signals.iter().enumerate() {
            let Some(raw_value) = signals.get(&signal.name) else {
                continue;
            };
            let metadata = self
                .frame_signal_metadata(frame_id, index)
                .cloned()
                .unwrap_or_else(|| LdfSignalMetadata::default_for(signal.length));
            let raw = encode_signal_value(&metadata, raw_value, signal.length)?;
            pack_signal_bits(
                &mut data,
                signal.start_bit,
                signal.length,
                signal.is_big_endian,
                raw,
            );
        }
        let checksum = calculate_checksum(frame.id, &data, frame.checksum_type);
        if let Some(last) = data.last_mut() {
            *last = checksum;
        }
        Some(data)
    }

    pub fn try_encode_frame(
        &self,
        frame_id: u8,
        signals: &HashMap<String, f64>,
    ) -> Option<Vec<u8>> {
        let frame = self.frame(frame_id)?;
        let mut data = vec![0u8; frame.length as usize];
        for (index, signal) in frame.signals.iter().enumerate() {
            let Some(value) = signals.get(&signal.name) else {
                continue;
            };
            let metadata = self
                .frame_signal_metadata(frame_id, index)
                .cloned()
                .unwrap_or_else(|| LdfSignalMetadata::default_for(signal.length));
            let raw = physical_to_raw(*value, &metadata, signal.length);
            pack_signal_bits(
                &mut data,
                signal.start_bit,
                signal.length,
                signal.is_big_endian,
                raw,
            );
        }
        let checksum = calculate_checksum(frame.id, &data, frame.checksum_type);
        if let Some(last) = data.last_mut() {
            *last = checksum;
        }
        Some(data)
    }

    pub fn clear(&mut self) {
        self.signals.clear();
        self.frames.clear();
        self.signal_encodings.clear();
        self.signal_representations.clear();
        self.schedule_tables.clear();
        self.nodes.clear();
        self.frame_order.clear();
        self.loaded_file_name = None;
        self.loaded_file_path = None;
        self.loaded_file_paths.clear();
        self.protocol_version.clear();
        self.baudrate = 0;
        self.master_node.clear();
        self.timebase_ms = 0.0;
        self.jitter_ms = 0.0;
    }
}

impl LdfSignalMetadata {
    fn is_default(&self) -> bool {
        self.min == 0.0
            && self.max == 0.0
            && self.unit.is_empty()
            && self.encoding.is_empty()
            && self.enum_values.is_empty()
    }
}

pub fn get_protected_id(frame_id: u8) -> u16 {
    let id = frame_id & 0x3F;
    let p0 = (id ^ (id >> 1) ^ (id >> 2) ^ (id >> 4)) & 1;
    let p1 = !((id >> 1) ^ (id >> 3) ^ (id >> 4) ^ (id >> 5)) & 1;
    (id | (p0 << 6) | (p1 << 7)) as u16
}

/// Calculates the checksum over `payload` (which must not contain the checksum
/// byte). Enhanced checksums include the protected PID, except for the
/// diagnostic frames 0x3C/0x3D which always use the classic checksum.
pub fn calculate_checksum(
    frame_id: u8,
    payload: &[u8],
    checksum_type: LinChecksumType,
) -> u8 {
    let id = frame_id & 0x3F;
    let use_enhanced = checksum_type == LinChecksumType::Enhanced
        && id != 0x3C
        && id != 0x3D;
    if use_enhanced {
        let mut sum = get_protected_id(id) as u32;
        for byte in payload {
            sum += *byte as u32;
            if sum > 0xFF {
                sum = (sum & 0xFF) + 1;
            }
        }
        (!sum as u8) & 0xFF
    } else {
        let mut sum = 0u32;
        for byte in payload {
            sum += *byte as u32;
            if sum > 0xFF {
                sum = (sum & 0xFF) + 1;
            }
        }
        (!sum as u8) & 0xFF
    }
}

/// Calculates a checksum from a complete frame including its checksum byte.
pub fn calculate_frame_checksum(frame_id: u8, data: &[u8], checksum_type: LinChecksumType) -> u8 {
    match data.split_last() {
        Some((_, payload)) => calculate_checksum(frame_id, payload, checksum_type),
        None => 0,
    }
}

fn physical_to_raw(value: f64, metadata: &LdfSignalMetadata, bits: u64) -> u64 {
    let max_raw = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let span = metadata.max - metadata.min;
    if span == 0.0 || !span.is_finite() {
        return 0;
    }
    let ratio = ((value - metadata.min) / span).clamp(0.0, 1.0);
    let raw = ratio * max_raw as f64;
    if raw >= max_raw as f64 {
        max_raw
    } else if raw <= 0.0 {
        0
    } else {
        raw.round() as u64
    }
}

fn encode_signal_value(
    metadata: &LdfSignalMetadata,
    raw_value: &str,
    bits: u64,
) -> Option<u64> {
    let trimmed = raw_value.trim();
    if let Ok(number) = trimmed.parse::<f64>() {
        return Some(physical_to_raw(number, metadata, bits));
    }
    metadata
        .enum_values
        .iter()
        .find(|entry| entry.label.eq_ignore_ascii_case(trimmed))
        .map(|entry| entry.raw)
        .or_else(|| trimmed.parse::<u64>().ok())
}

fn format_signal_value(metadata: &LdfSignalMetadata, raw: u64, bits: u64) -> String {
    if let Some(entry) = metadata
        .enum_values
        .iter()
        .find(|entry| entry.raw == raw)
    {
        return entry.label.clone();
    }

    let max_raw = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let scaled = if metadata.max.is_finite()
        && metadata.min.is_finite()
        && metadata.max > metadata.min
        && max_raw > 0
    {
        metadata.min + (raw as f64 / max_raw as f64) * (metadata.max - metadata.min)
    } else {
        raw as f64
    };
    format_scaled(scaled)
}

fn format_scaled(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        let formatted = format!("{value:.6}");
        formatted.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub fn extract_signal_bits(buffer: &[u8], start_bit: u64, length: u64, is_big_endian: bool) -> u64 {
    if length == 0 || length > 64 {
        return 0;
    }
    let total_bits = (buffer.len() as u64).saturating_mul(8);
    let mut raw = 0u64;
    if !is_big_endian {
        // Intel / little endian: LSB at `start_bit`, bits increment upwards.
        for offset in 0..length {
            let bit_position = start_bit + offset;
            if bit_position >= total_bits {
                break;
            }
            let bit = (buffer[(bit_position / 8) as usize] >> (bit_position % 8)) & 1;
            raw |= u64::from(bit) << offset;
        }
    } else {
        // Motorola / big endian: MSB at `start_bit`, bits decrement within a
        // byte and wrap to bit 7 of the following byte.
        let mut bit_position = start_bit;
        for _offset in 0..length {
            if bit_position >= total_bits {
                break;
            }
            let bit = (buffer[(bit_position / 8) as usize] >> (bit_position % 8)) & 1;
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

pub fn pack_signal_bits(
    buffer: &mut [u8],
    start_bit: u64,
    length: u64,
    is_big_endian: bool,
    value: u64,
) {
    if length == 0 || length > 64 {
        return;
    }
    let total_bits = (buffer.len() as u64).saturating_mul(8);
    if !is_big_endian {
        for offset in 0..length {
            let bit_position = start_bit + offset;
            if bit_position >= total_bits {
                break;
            }
            let byte_idx = (bit_position / 8) as usize;
            let bit_idx = (bit_position % 8) as u8;
            if ((value >> offset) & 1) == 1 {
                buffer[byte_idx] |= 1 << bit_idx;
            } else {
                buffer[byte_idx] &= !(1 << bit_idx);
            }
        }
    } else {
        let mut bit_position = start_bit;
        for offset in 0..length {
            if bit_position >= total_bits {
                break;
            }
            let byte_idx = (bit_position / 8) as usize;
            let bit_idx = (bit_position % 8) as u8;
            let bit = ((value >> (length - 1 - offset)) & 1) as u8;
            if bit == 1 {
                buffer[byte_idx] |= 1 << bit_idx;
            } else {
                buffer[byte_idx] &= !(1 << bit_idx);
            }
            bit_position = if bit_position % 8 == 0 {
                bit_position + 15
            } else {
                bit_position - 1
            };
        }
    }
}

// ============================================================================
// LDF parsing
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Number(String),
    String(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Semicolon,
    Comma,
    Assign,
    At,
    Plus,
    Minus,
    Pipe,
}

fn tokenize(input: &str) -> Vec<Token> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index] as char;
        match ch {
            whitespace if whitespace.is_whitespace() => {
                index += 1;
            }
            '"' => {
                index += 1;
                let mut value = String::new();
                while index < bytes.len() && bytes[index] as char != '"' {
                    if bytes[index] as char == '\\' && index + 1 < bytes.len() {
                        index += 1;
                        value.push(bytes[index] as char);
                    } else {
                        value.push(bytes[index] as char);
                    }
                    index += 1;
                }
                if index < bytes.len() {
                    index += 1;
                }
                tokens.push(Token::String(value));
            }
            '0'..='9' => {
                let start = index;
                while index < bytes.len() {
                    let current = bytes[index] as char;
                    if current.is_ascii_alphanumeric() || current == '.' || current == '_' {
                        index += 1;
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Number(
                    input[start..index].to_string(),
                ));
            }
            '-' if index + 1 < bytes.len() && (bytes[index + 1] as char).is_ascii_digit() => {
                let start = index;
                index += 1;
                while index < bytes.len() {
                    let current = bytes[index] as char;
                    if current.is_ascii_alphanumeric() || current == '.' || current == '_' {
                        index += 1;
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Number(input[start..index].to_string()));
            }
            ch if ch.is_ascii_alphabetic() || ch == '_' => {
                let start = index;
                index += 1;
                while index < bytes.len() {
                    let current = bytes[index] as char;
                    if current.is_ascii_alphanumeric() || current == '_' || current == '$' {
                        index += 1;
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Ident(input[start..index].to_string()));
            }
            '{' => {
                tokens.push(Token::LBrace);
                index += 1;
            }
            '}' => {
                tokens.push(Token::RBrace);
                index += 1;
            }
            '[' => {
                tokens.push(Token::LBracket);
                index += 1;
            }
            ']' => {
                tokens.push(Token::RBracket);
                index += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                index += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                index += 1;
            }
            ';' => {
                tokens.push(Token::Semicolon);
                index += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                index += 1;
            }
            '=' => {
                tokens.push(Token::Assign);
                index += 1;
            }
            '@' => {
                tokens.push(Token::At);
                index += 1;
            }
            '+' => {
                tokens.push(Token::Plus);
                index += 1;
            }
            '-' => {
                tokens.push(Token::Minus);
                index += 1;
            }
            '|' => {
                tokens.push(Token::Pipe);
                index += 1;
            }
            _ => index += 1,
        }
    }
    tokens
}

fn strip_comments(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;
    let bytes = input.as_bytes();
    while index < bytes.len() {
        if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
        } else if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            index += 2;
            while index + 1 < bytes.len()
                && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
            {
                index += 1;
            }
            index = (index + 2).min(bytes.len());
        } else {
            let ch = input[index..].chars().next().unwrap_or_default();
            output.push(ch);
            index += ch.len_utf8();
        }
    }
    output
}

fn number_value(text: &str) -> Option<f64> {
    if let Some(hex) = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16).ok().map(|value| value as f64);
    }
    text.parse::<f64>().ok()
}

fn number_u64(text: &str) -> Option<u64> {
    let cleaned = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .map(|hex| u64::from_str_radix(hex, 16).ok())
        .unwrap_or_else(|| text.parse::<u64>().ok())?;
    Some(cleaned)
}

pub fn parse_ldf(content: &str) -> Result<LdfDatabase, String> {
    let content = strip_comments(content);
    let tokens = tokenize(&content);
    let mut database = LdfDatabase::default();

    let mut index = 0usize;
    while index < tokens.len() {
        match &tokens[index] {
            Token::Ident(name) if name.eq_ignore_ascii_case("LIN_speed") => {
                index = skip_assignment(&tokens, index);
                if let Some(Token::Number(value)) = tokens.get(index) {
                    database.baudrate = number_u64(value).unwrap_or(0) as u32;
                }
                index = skip_semicolon(&tokens, index);
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Timebase") => {
                index = skip_assignment(&tokens, index);
                if let Some(Token::Number(value)) = tokens.get(index) {
                    database.timebase_ms = value.parse().unwrap_or(0.0);
                }
                index = skip_semicolon(&tokens, index);
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Jitter") => {
                index = skip_assignment(&tokens, index);
                if let Some(Token::Number(value)) = tokens.get(index) {
                    database.jitter_ms = value.parse().unwrap_or(0.0);
                }
                index = skip_semicolon(&tokens, index);
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Nodes") => {
                let Some((start, end)) = find_block_range(&tokens, index, "Nodes") else {
                    index += 1;
                    continue;
                };
                parse_nodes(&tokens[start..end], &mut database);
                index = end + 1;
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Frames") => {
                let Some((start, end)) = find_block_range(&tokens, index, "Frames") else {
                    return Err("Frames block not found".to_string());
                };
                parse_frames(&tokens[start..end], &mut database)?;
                index = end + 1;
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Signal_encoding_types") => {
                let Some((start, end)) = find_block_range(&tokens, index, "Signal_encoding_types") else {
                    index += 1;
                    continue;
                };
                parse_signal_encoding_types(&tokens[start..end], &mut database);
                index = end + 1;
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Signal_representation") => {
                let Some((start, end)) = find_block_range(&tokens, index, "Signal_representation") else {
                    index += 1;
                    continue;
                };
                parse_signal_representation(&tokens[start..end], &mut database);
                index = end + 1;
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("Schedule_tables") => {
                let Some((start, end)) = find_block_range(&tokens, index, "Schedule_tables") else {
                    index += 1;
                    continue;
                };
                parse_schedule_tables(&tokens[start..end], &mut database);
                index = end + 1;
            }
            Token::Ident(name) if name.starts_with("LIN_2_") || name.eq_ignore_ascii_case("LIN_1_3") => {
                database.protocol_version = name.clone();
                index += 1;
            }
            _ => index += 1,
        }
    }

    if database.frames.is_empty() {
        return Err("no Frame blocks found".to_string());
    }
    if database.protocol_version.is_empty() {
        database.protocol_version = "2.1".to_string();
    }
    apply_default_checksum_types(&mut database);
    merge_frame_metadata(&mut database);
    Ok(database)
}

fn merge_frame_metadata(database: &mut LdfDatabase) {
    let frames: Vec<u8> = database.frames.keys().copied().collect();
    for id in frames {
        let frame = database.frames.get_mut(&id).unwrap();
        let global_signals: HashMap<String, LdfSignalMetadata> =
            database.signals.clone();
        for (index, signal) in frame.signals.iter().enumerate() {
            let global = match global_signals.get(&signal.name) {
                Some(global) => global,
                None => continue,
            };
            let metadata = {
                if index >= frame.signal_metadata.len() {
                    frame.signal_metadata.resize(index + 1, LdfSignalMetadata::default());
                }
                &mut frame.signal_metadata[index]
            };
            if metadata.encoding.is_empty() {
                metadata.encoding = global.encoding.clone();
            }
            if metadata.enum_values.is_empty() {
                metadata.enum_values = global.enum_values.clone();
            }
            if metadata.unit.is_empty() {
                metadata.unit = global.unit.clone();
            }
            if metadata.is_default() {
                metadata.min = global.min;
                metadata.max = global.max;
            }
        }
    }
}

fn apply_default_checksum_types(database: &mut LdfDatabase) {
    let enhanced = database.protocol_version.starts_with('2');
    for frame in database.frames.values_mut() {
        let id = frame.id & 0x3F;
        if !frame.checksum_explicit && id != 0x3C && id != 0x3D && enhanced {
            frame.checksum_type = LinChecksumType::Enhanced;
        }
    }
}

fn skip_assignment(tokens: &[Token], index: usize) -> usize {
    let mut index = index;
    if index < tokens.len() && matches!(tokens.get(index), Some(Token::Ident(_))) {
        index += 1;
    }
    if index < tokens.len() && matches!(tokens.get(index), Some(Token::Assign)) {
        index += 1;
    }
    index
}

fn skip_semicolon(tokens: &[Token], index: usize) -> usize {
    if index < tokens.len() && matches!(tokens.get(index), Some(Token::Semicolon)) {
        index + 1
    } else {
        index
    }
}

fn find_block_range(tokens: &[Token], start: usize, keyword: &str) -> Option<(usize, usize)> {
    let mut index = start;
    while index < tokens.len() {
        if matches!(tokens.get(index), Some(Token::Ident(name)) if name.eq_ignore_ascii_case(keyword)) {
            let mut cursor = index + 1;
            while cursor < tokens.len() && matches!(tokens.get(cursor), Some(Token::Ident(_)) | Some(Token::Number(_)) | Some(Token::String(_))) {
                cursor += 1;
            }
            if matches!(tokens.get(cursor), Some(Token::LBrace)) {
                return Some(match_brace(tokens, cursor)?);
            }
        }
        index += 1;
    }
    None
}

fn match_brace(tokens: &[Token], open: usize) -> Option<(usize, usize)> {
    let mut depth = 0i32;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::LBrace => depth += 1,
            Token::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return Some((open + 1, index));
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_nodes(tokens: &[Token], database: &mut LdfDatabase) {
    let mut index = 0usize;
    while index < tokens.len() {
        if matches!(tokens.get(index), Some(Token::Ident(name)) if name.eq_ignore_ascii_case("Node")) {
            let mut cursor = index + 1;
            let name = match tokens.get(cursor) {
                Some(Token::Ident(name)) => name.clone(),
                _ => {
                    index += 1;
                    continue;
                }
            };
            cursor += 1;
            let mut node_type = String::new();
            if matches!(tokens.get(cursor), Some(Token::Ident(keyword)) if keyword.eq_ignore_ascii_case("NODE_TYPE")) {
                cursor += 1;
            }
            if let Some(Token::Ident(type_name)) = tokens.get(cursor) {
                node_type = type_name.clone();
                cursor += 1;
            }
            database.nodes.push(LdfNode { name, node_type });
            match find_matching_block(tokens, cursor) {
                Some((_, end)) => index = end + 1,
                None => index = cursor,
            }
        } else {
            index += 1;
        }
    }

    if database.master_node.is_empty() {
        database.master_node = database
            .nodes
            .iter()
            .find(|node| node.node_type.to_ascii_lowercase().contains("master"))
            .map(|node| node.name.clone())
            .or_else(|| database.nodes.first().map(|node| node.name.clone()))
            .unwrap_or_default();
    }
}

fn find_matching_block(tokens: &[Token], start: usize) -> Option<(usize, usize)> {
    let open = tokens.get(start)?;
    if !matches!(open, Token::LBrace) {
        return None;
    }
    match_brace(tokens, start)
}

fn parse_frames(tokens: &[Token], database: &mut LdfDatabase) -> Result<(), String> {
    let mut index = 0usize;
    while index < tokens.len() {
        if matches!(tokens.get(index), Some(Token::Ident(name)) if name.eq_ignore_ascii_case("Frame")) {
            let mut cursor = index + 1;
            let name = match tokens.get(cursor) {
                Some(Token::Ident(name)) => name.clone(),
                _ => {
                    index += 1;
                    continue;
                }
            };
            cursor += 1;
            let Some((block_start, block_end)) = find_matching_block(tokens, cursor) else {
                return Err(format!("Frame '{name}' has no body"));
            };
            let frame = parse_frame_block(&tokens[block_start..block_end], name)?;
            if !database.frames.contains_key(&frame.id) {
                database.frame_order.push(frame.id);
                database.frames.insert(frame.id, frame);
            }
            index = block_end + 1;
        } else {
            index += 1;
        }
    }
    Ok(())
}

fn parse_frame_block(tokens: &[Token], name: String) -> Result<LdfFrame, String> {
    let mut id: u8 = 0;
    let mut length: u8 = 8;
    let mut publisher = String::new();
    let mut checksum_type: Option<LinChecksumType> = None;
    let mut signals: Vec<LdfSignal> = Vec::new();
    let mut metadata: Vec<LdfSignalMetadata> = Vec::new();

    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        match token {
            Token::Ident(key) if key.eq_ignore_ascii_case("ID") => {
                index = skip_assignment(tokens, index);
                if let Some(Token::Number(value)) = tokens.get(index) {
                    id = number_u64(value).unwrap_or(0) as u8;
                }
                index = skip_semicolon(tokens, index);
            }
            Token::Ident(key) if key.eq_ignore_ascii_case("Length") => {
                index = skip_assignment(tokens, index);
                if let Some(Token::Number(value)) = tokens.get(index) {
                    length = number_u64(value).unwrap_or(8) as u8;
                }
                index = skip_semicolon(tokens, index);
            }
            Token::Ident(key) if key.eq_ignore_ascii_case("Publisher") => {
                index = skip_assignment(tokens, index);
                publisher = match tokens.get(index) {
                    Some(Token::Ident(value)) | Some(Token::String(value)) => value.clone(),
                    _ => String::new(),
                };
                index = skip_semicolon(tokens, index);
            }
            Token::Ident(key) if key.eq_ignore_ascii_case("ChecksumType") => {
                index = skip_assignment(tokens, index);
                if let Some(Token::Ident(value)) = tokens.get(index) {
                    checksum_type = Some(match value.to_ascii_lowercase().as_str() {
                        "enhanced" => LinChecksumType::Enhanced,
                        _ => LinChecksumType::Classic,
                    });
                }
                index = skip_semicolon(tokens, index);
            }
            Token::Ident(name) => {
                if index + 3 < tokens.len()
                    && matches!(tokens.get(index + 1), Some(Token::Number(_)))
                    && matches!(tokens.get(index + 2), Some(Token::Number(_)))
                    && matches!(tokens.get(index + 3), Some(Token::At))
                {
                    let mut endian_index = index + 4;
                    if matches!(tokens.get(endian_index), Some(Token::Number(_))) {
                        endian_index += 1;
                    }
                    let is_big_endian = match tokens.get(endian_index) {
                        Some(Token::Plus) => true,
                        Some(Token::Minus) => false,
                        _ => {
                            index += 1;
                            continue;
                        }
                    };
                    let signal_length =
                        number_u64(match tokens.get(index + 1) {
                            Some(Token::Number(value)) => value,
                            _ => "",
                        })
                        .unwrap_or(0);
                    let start_bit =
                        number_u64(match tokens.get(index + 2) {
                            Some(Token::Number(value)) => value,
                            _ => "",
                        })
                        .unwrap_or(0);
                    if signal_length > 0 && start_bit + signal_length <= 64 {
                        let (min, max, unit, enum_values) =
                            parse_signal_attributes(&tokens[endian_index + 1..]);
                        signals.push(LdfSignal {
                            name: name.clone(),
                            start_bit,
                            length: signal_length,
                            is_big_endian,
                        });
                        metadata.push(LdfSignalMetadata {
                            min,
                            max,
                            unit,
                            encoding: String::new(),
                            enum_values,
                        });
                        index = skip_to_semicolon(tokens, endian_index + 1);
                        continue;
                    }
                }
                index += 1;
            }
            _ => index += 1,
        }
    }

    if id > 0x3F {
        id &= 0x3F;
    }
    length = length.clamp(0, 8);
    Ok(LdfFrame {
        name,
        id,
        length,
        checksum_type: checksum_type.unwrap_or(LinChecksumType::Classic),
        signals,
        publisher,
        subscribers: Vec::new(),
        signal_metadata: metadata,
        checksum_explicit: checksum_type.is_some(),
    })
}

fn skip_to_semicolon(tokens: &[Token], mut index: usize) -> usize {
    while index < tokens.len() && !matches!(tokens.get(index), Some(Token::Semicolon)) {
        index += 1;
    }
    if index < tokens.len() {
        index + 1
    } else {
        index
    }
}

fn parse_signal_attributes(tokens: &[Token]) -> (f64, f64, String, Vec<LdfEncodingValue>) {
    let mut min = 0.0;
    let mut max = 0.0;
    let mut unit = String::new();
    let mut enum_values = Vec::new();
    let mut index = 0usize;
    if index < tokens.len() && matches!(tokens.get(index), Some(Token::LParen)) {
        index += 1;
        if let Some(Token::Number(value)) = tokens.get(index) {
            min = number_value(value).unwrap_or(0.0);
        }
        index += 1;
        if index < tokens.len() && matches!(tokens.get(index), Some(Token::Comma)) {
            index += 1;
        }
        if let Some(Token::Number(value)) = tokens.get(index) {
            max = number_value(value).unwrap_or(0.0);
        }
        index += 1;
        if index < tokens.len() && matches!(tokens.get(index), Some(Token::RParen)) {
            index += 1;
        }
    }
    if index < tokens.len() && matches!(tokens.get(index), Some(Token::LBracket)) {
        index += 1;
        while index < tokens.len() && !matches!(tokens.get(index), Some(Token::RBracket)) {
            if let Some(Token::Number(raw)) = tokens.get(index) {
                let raw = number_u64(raw).unwrap_or(0);
                index += 1;
                if index < tokens.len() && matches!(tokens.get(index), Some(Token::Pipe)) {
                    index += 1;
                }
                let label = match tokens.get(index) {
                    Some(Token::String(value)) => value.clone(),
                    Some(Token::Ident(value)) => value.clone(),
                    _ => String::new(),
                };
                index += 1;
                enum_values.push(LdfEncodingValue::new(raw, label));
                if index < tokens.len() && matches!(tokens.get(index), Some(Token::Comma)) {
                    index += 1;
                }
            } else {
                index += 1;
            }
        }
    }
    if index < tokens.len() {
        match tokens.get(index) {
            Some(Token::String(value)) => unit = value.clone(),
            _ => {}
        }
    }
    (min, max, unit, enum_values)
}

fn parse_signal_encoding_types(tokens: &[Token], database: &mut LdfDatabase) {
    let mut index = 0usize;
    while index < tokens.len() {
        let encoding = match tokens.get(index) {
            Some(Token::Ident(value))
                if value.eq_ignore_ascii_case("logical_value")
                    || value.eq_ignore_ascii_case("physical_value") =>
            {
                value.clone()
            }
            _ => {
                index += 1;
                continue;
            }
        };
        index += 1;
        let name = match tokens.get(index) {
            Some(Token::String(value)) => value.clone(),
            _ => {
                index += 1;
                continue;
            }
        };
        index += 1;
        let mut min = 0.0;
        let mut max = 0.0;
        if index < tokens.len() && matches!(tokens.get(index), Some(Token::LParen)) {
            index += 1;
            if let Some(Token::Number(value)) = tokens.get(index) {
                min = number_value(value).unwrap_or(0.0);
            }
            index += 1;
            if index < tokens.len() && matches!(tokens.get(index), Some(Token::Comma)) {
                index += 1;
            }
            if let Some(Token::Number(value)) = tokens.get(index) {
                max = number_value(value).unwrap_or(0.0);
            }
            index += 1;
            if index < tokens.len() && matches!(tokens.get(index), Some(Token::RParen)) {
                index += 1;
            }
        }
        let mut enum_values = Vec::new();
        if index < tokens.len() && matches!(tokens.get(index), Some(Token::LBracket)) {
            index += 1;
            while index < tokens.len() && !matches!(tokens.get(index), Some(Token::RBracket)) {
                if let Some(Token::Number(raw)) = tokens.get(index) {
                    let raw = number_u64(raw).unwrap_or(0);
                    index += 1;
                    if index < tokens.len() && matches!(tokens.get(index), Some(Token::Pipe)) {
                        index += 1;
                    }
                    let label = match tokens.get(index) {
                        Some(Token::String(value)) => value.clone(),
                        Some(Token::Ident(value)) => value.clone(),
                        _ => String::new(),
                    };
                    index += 1;
                    enum_values.push(LdfEncodingValue::new(raw, label));
                    if index < tokens.len() && matches!(tokens.get(index), Some(Token::Comma)) {
                        index += 1;
                    }
                } else {
                    index += 1;
                }
            }
            if index < tokens.len() && matches!(tokens.get(index), Some(Token::RBracket)) {
                index += 1;
            }
        }
        let mut unit = String::new();
        if index < tokens.len() {
            match tokens.get(index) {
                Some(Token::String(value)) => unit = value.clone(),
                _ => {}
            }
        }
        let metadata = LdfSignalMetadata {
            min,
            max,
            unit,
            encoding: encoding.clone(),
            enum_values: enum_values.clone(),
        };
        database.signals.insert(name.clone(), metadata.clone());
        if !enum_values.is_empty() {
            database.signal_encodings.insert(name.clone(), enum_values);
        }
        database.signal_representations.insert(name, encoding);
        index = skip_semicolon(tokens, index);
    }
}

fn parse_signal_representation(tokens: &[Token], database: &mut LdfDatabase) {
    let mut index = 0usize;
    while index < tokens.len() {
        if let Some(Token::String(name)) = tokens.get(index) {
            let mut cursor = index + 1;
            if cursor < tokens.len() && matches!(tokens.get(cursor), Some(Token::Assign)) {
                cursor += 1;
            }
            if let Some(Token::Ident(encoding)) = tokens.get(cursor) {
                database
                    .signal_representations
                    .insert(name.clone(), encoding.clone());
                index = skip_semicolon(tokens, cursor);
                continue;
            }
        }
        index += 1;
    }
}

fn parse_schedule_tables(tokens: &[Token], database: &mut LdfDatabase) {
    let mut index = 0usize;
    while index < tokens.len() {
        if let Some(Token::Ident(name)) = tokens.get(index) {
            let cursor = index + 1;
            if matches!(tokens.get(cursor), Some(Token::LBrace)) {
                if let Some((block_start, block_end)) = match_brace(tokens, cursor) {
                    let entries = parse_schedule_entries(&tokens[block_start..block_end]);
                    database.schedule_tables.push(LdfScheduleTable {
                        name: name.clone(),
                        entries,
                    });
                    index = block_end + 1;
                    continue;
                }
            }
        }
        index += 1;
    }
}

fn parse_schedule_entries(tokens: &[Token]) -> Vec<LdfScheduleEntry> {
    let mut entries = Vec::new();
    let mut pending_delay = 0.0f64;
    let mut index = 0usize;
    while index < tokens.len() {
        let keyword = match tokens.get(index) {
            Some(Token::Ident(value)) => value.to_ascii_lowercase(),
            _ => {
                index += 1;
                continue;
            }
        };
        match keyword.as_str() {
            "delay" => {
                index += 1;
                if let Some(Token::Number(value)) = tokens.get(index) {
                    pending_delay = value.parse().unwrap_or(0.0);
                }
                index = skip_semicolon(tokens, index);
            }
            "master_req" | "master_req " | "slave_resp" | "frame" | "req" | "resp" => {
                let command = match keyword.as_str() {
                    "master_req" => LdfScheduleCommand::MasterReq,
                    "slave_resp" => LdfScheduleCommand::SlaveResp,
                    _ => LdfScheduleCommand::Frame,
                };
                index += 1;
                if index < tokens.len() && matches!(tokens.get(index), Some(Token::LBracket)) {
                    index += 1;
                }
                let id = match tokens.get(index) {
                    Some(Token::Number(value)) => number_u64(value).unwrap_or(0) as u8,
                    _ => 0,
                };
                index += 1;
                let mut delay = pending_delay;
                if let Some(Token::Number(value)) = tokens.get(index) {
                    delay = value.parse().unwrap_or(0.0);
                    index += 1;
                }
                if index < tokens.len() && matches!(tokens.get(index), Some(Token::RBracket)) {
                    index += 1;
                }
                entries.push(LdfScheduleEntry {
                    command: command(id),
                    delay_ms: delay,
                });
                index = skip_semicolon(tokens, index);
            }
            "free_format" | "free" => {
                index += 1;
                let mut value = String::new();
                if let Some(Token::String(text)) = tokens.get(index) {
                    value = text.clone();
                    index += 1;
                } else {
                    while index < tokens.len() && !matches!(tokens.get(index), Some(Token::Semicolon)) {
                        if let Token::Ident(text) | Token::Number(text) | Token::String(text) = &tokens[index]
                        {
                            if !value.is_empty() {
                                value.push(' ');
                            }
                            value.push_str(text);
                        }
                        index += 1;
                    }
                }
                entries.push(LdfScheduleEntry {
                    command: LdfScheduleCommand::FreeFormat(value),
                    delay_ms: pending_delay,
                });
                index = skip_semicolon(tokens, index);
            }
            _ => index += 1,
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_LDF: &str = r#"
LIN_2_1
LIN_speed = 19200;

Nodes {
    Node master_1 NODE_TYPE Master_1 {
        Identifier = 21;
    };
    Node ecu_1 NODE_TYPE Slave_1 {
        Identifier = 22;
    };
};

Frames {
    Frame EngineStatus {
        ID = 0x10;
        Length = 4;
        Publisher = master_1;
        ChecksumType = Enhanced;
        EngineSpeed 16 7 @ 0+ (0,8000) [0|"idle", 8192|"idle-1000"] "rpm";
        CoolantTemp 8 16 @ 0- (-40,150) "degC";
    };
    Frame DiagnosticReq {
        ID = 0x3C;
        Length = 3;
        Publisher = master_1;
        ChecksumType = Classic;
        RequestType 8 0 @ 0- (0,3) "enum";
    };
};

Signal_encoding_types {
    logical_value "EngineSpeed" (0,8000) [0|"idle", 8192|"idle-1000"] "rpm";
    physical_value "CoolantTemp" (-40,150) "degC";
};

Signal_representation {
    "EngineSpeed" = logical_value;
    "CoolantTemp" = physical_value;
};

Schedule_tables {
    TestTable {
        master_req [ 0x10 10 ];
        slave_resp [ 0x10 5 ];
        delay 20;
        master_req [ 0x3C ];
    };
};
"#;

    #[test]
    fn parses_full_ldf_database() {
        let db = parse_ldf(SAMPLE_LDF).unwrap();
        assert_eq!(db.baudrate, 19_200);
        assert_eq!(db.master_node, "master_1");
        assert_eq!(db.protocol_version, "LIN_2_1");
        assert_eq!(db.frames.len(), 2);
        let frame = db.frame(0x10).unwrap();
        assert_eq!(frame.name, "EngineStatus");
        assert_eq!(frame.length, 4);
        assert_eq!(frame.publisher, "master_1");
        assert_eq!(frame.signals.len(), 2);
        assert!(frame.signals[0].is_big_endian);
        assert!(!frame.signals[1].is_big_endian);
        assert_eq!(frame.checksum_type, LinChecksumType::Enhanced);

        let speed = db.signal_metadata("EngineSpeed").unwrap();
        assert_eq!(speed.min, 0.0);
        assert_eq!(speed.max, 8000.0);
        assert_eq!(speed.unit, "rpm");
        assert_eq!(speed.enum_values.len(), 2);

        let table = db.schedule_table("TestTable").unwrap();
        assert_eq!(table.entries.len(), 3);
        assert!(matches!(
            table.entries[0].command,
            LdfScheduleCommand::MasterReq(0x10)
        ));
        assert_eq!(table.entries[0].delay_ms, 10.0);
        assert!(matches!(
            table.entries[1].command,
            LdfScheduleCommand::SlaveResp(0x10)
        ));
        assert_eq!(table.entries[1].delay_ms, 5.0);
        assert!(matches!(
            table.entries[2].command,
            LdfScheduleCommand::MasterReq(0x3C)
        ));
        assert_eq!(table.entries[2].delay_ms, 20.0);
    }

    #[test]
    fn decodes_intel_and_motorola_signals_with_scaling_and_enums() {
        let db = parse_ldf(SAMPLE_LDF).unwrap();
        // 0x10: speed = 1000 rpm and temperature = 25 degC.
        let mut signals = HashMap::new();
        signals.insert("EngineSpeed".to_string(), 1000.0);
        signals.insert("CoolantTemp".to_string(), 25.0);
        let data = db.encode_frame(0x10, &signals);

        let decoded = db.decode_frame(0x10, &data).unwrap();
        assert_eq!(decoded[0].0, "EngineSpeed");
        assert_eq!(decoded[0].1, "idle-1000");
        assert_eq!(decoded[1].0, "CoolantTemp");
        let coolant: f64 = decoded[1].1.parse().unwrap();
        // The signal is 8 bits wide, so physical values are quantised.
        assert!((coolant - 25.0).abs() < 0.5);

        assert!(db.validate_frame(0x10, &data));
    }

    #[test]
    fn encodes_physical_values_and_recomputes_checksum() {
        let db = parse_ldf(SAMPLE_LDF).unwrap();
        let mut signals = HashMap::new();
        signals.insert("EngineSpeed".to_string(), 1000.0);
        signals.insert("CoolantTemp".to_string(), 25.0);
        let data = db.encode_frame(0x10, &signals);
        assert_eq!(data.len(), 4);
        assert!(db.validate_frame(0x10, &data));
        assert_eq!(db.decode_frame(0x10, &data).unwrap()[0].1, "idle-1000");

        let mut raw_signals = HashMap::new();
        raw_signals.insert("EngineSpeed".to_string(), 1000.0);
        let raw = db.encode_frame(0x10, &raw_signals);
        assert_ne!(raw, data);
    }

    #[test]
    fn encodes_enum_labels() {
        let db = parse_ldf(SAMPLE_LDF).unwrap();
        let mut signals = HashMap::new();
        signals.insert("EngineSpeed".to_string(), "idle".to_string());
        signals.insert("CoolantTemp".to_string(), "25".to_string());
        let data = db.encode_frame_values(0x10, &signals).unwrap();
        assert!(db.validate_frame(0x10, &data));
        assert_eq!(db.decode_frame(0x10, &data).unwrap()[0].1, "idle");
    }

    #[test]
    fn enhanced_checksum_includes_pid_and_diagnostic_frames_use_classic() {
        let payload = [0x01, 0x02, 0x03, 0x04];
        let classic = calculate_checksum(0x10, &payload, LinChecksumType::Classic);
        let enhanced = calculate_checksum(0x10, &payload, LinChecksumType::Enhanced);
        assert_ne!(classic, enhanced);
        assert_eq!(
            enhanced,
            calculate_checksum(
                0x10,
                &payload,
                LinChecksumType::Enhanced,
            )
        );
        let diagnostic = calculate_checksum(0x3C, &payload, LinChecksumType::Enhanced);
        assert_eq!(diagnostic, calculate_checksum(0x3C, &payload, LinChecksumType::Classic));
        assert_eq!(get_protected_id(0x10), 0x50);
        assert_eq!(get_protected_id(0x11), 0x11);
    }

    #[test]
    fn supports_schedule_delay_entries_and_free_format() {
        let content = r#"
LIN_2_1
LIN_speed = 19200;
Frames {
    Frame A { ID = 0x10; Length = 2; Publisher = master; ChecksumType = Classic; };
};
Schedule_tables {
    Table {
        frame 0x10 10;
        master_req [ 0x3C 2 ];
        slave_resp [ 0x3D 3 ];
        free_format "CUSTOM";
    };
};
"#;
        let db = parse_ldf(content).unwrap();
        let table = db.schedule_table("Table").unwrap();
        assert_eq!(table.entries.len(), 4);
        assert!(matches!(
            table.entries[0].command,
            LdfScheduleCommand::Frame(0x10)
        ));
        assert_eq!(table.entries[0].delay_ms, 10.0);
        assert_eq!(table.entries[1].command, LdfScheduleCommand::MasterReq(0x3C));
        assert_eq!(table.entries[1].delay_ms, 2.0);
        assert_eq!(table.entries[2].command, LdfScheduleCommand::SlaveResp(0x3D));
        assert_eq!(table.entries[2].delay_ms, 3.0);
        assert!(matches!(
            table.entries[3].command,
            LdfScheduleCommand::FreeFormat(ref value) if value == "CUSTOM"
        ));
    }

    #[test]
    fn strips_comments_and_handles_multiple_frames() {
        let content = r#"
/* header comment */
LIN_2_1 // trailing comment
LIN_speed = 9600;
Frames {
    Frame One { ID = 1; Length = 1; Publisher = m; ChecksumType = Classic; SigA 1 0 @ 0- (0,1); };
    Frame Two { ID = 2; Length = 2; Publisher = m; ChecksumType = Classic; SigB 8 0 @ 0- (0,255); };
};
"#;
        let db = parse_ldf(content).unwrap();
        assert_eq!(db.frames.len(), 2);
        assert_eq!(db.frame(1).unwrap().signals[0].name, "SigA");
        assert_eq!(db.frame(2).unwrap().signals[0].name, "SigB");
    }
}