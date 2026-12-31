#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use roxmltree::Document;

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct DecodedSignal {
    pub name: String,
    pub value: String,
    pub numeric_value: f64,
    pub value_description: Option<String>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct ArxmlSignalInfo {
    pub id: u32,
    pub is_extended: bool,
    pub message_name: String,
    pub signal_name: String,
    pub unit: String,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct EditableArxmlSignal {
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

#[derive(Default)]
#[allow(dead_code)]
pub struct ArxmlDatabase {
    pub loaded_file_name: Option<String>,
    pub loaded_file_path: Option<PathBuf>,
    pub loaded_file_paths: Vec<PathBuf>,
    pub message_names: HashMap<(u32, bool), String>,
    message_signals: HashMap<(u32, bool), Vec<ArxmlSignal>>,
    message_order: Vec<(u32, bool)>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct ArxmlSignal {
    name: String,
    start_bit: u64,
    size: u64,
    factor: f64,
    offset: f64,
    big_endian: bool,
    signed: bool,
    unit: String,
}

impl ArxmlDatabase {
    #[allow(dead_code)]
    pub fn add_from_path(&mut self, path: &Path) -> Result<bool, String> {
        if self.loaded_file_paths.iter().any(|loaded| loaded == path) {
            return Ok(false);
        }
        let bytes = fs::read(path).map_err(|e| format!("Failed to read ARXML file: {e}"))?;
        let content = String::from_utf8_lossy(&bytes);
        let doc = Document::parse(&content).map_err(|e| format!("ARXML syntax error: {e}"))?;

        let mut messages: Vec<((u32, bool), String)> = Vec::new();
        for node in doc.descendants() {
            if node.tag_name().name() == "CAN-FRAME" {
                let name = node
                    .children()
                    .find(|n| n.tag_name().name() == "SHORT-NAME")
                    .and_then(|n| n.text())
                    .unwrap_or("CAN_Frame")
                    .to_string();
                let id = node
                    .children()
                    .find(|n| n.tag_name().name() == "ID")
                    .and_then(|n| n.text())
                    .and_then(|t| {
                        let s = t.trim();
                        s.parse().ok().or_else(|| {
                            let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
                            u32::from_str_radix(h, 16).ok()
                        })
                    })
                    .unwrap_or(0);
                let is_ext = id > 0x7FF;
                messages.push(((id, is_ext), name));
            }
        }

        for (key, name) in messages {
            if !self.message_names.contains_key(&key) {
                self.message_order.push(key);
                self.message_names.insert(key, name);
                self.message_signals.insert(key, Vec::new());
            }
        }

        self.loaded_file_paths.push(path.to_path_buf());
        self.loaded_file_path.get_or_insert_with(|| path.to_path_buf());
        self.loaded_file_name = Some(
            self.loaded_file_paths
                .iter()
                .map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned()))
                .collect::<Vec<_>>()
                .join(", "),
        );
        Ok(true)
    }

    pub fn lookup_name(&self, id: u32, is_extended: bool) -> Option<&str> {
        self.message_names.get(&(id, is_extended)).map(|s| s.as_str())
    }

    /// Returns all loaded ARXML messages in order for the Fault Injector target list.
    pub fn messages(&self) -> Vec<crate::dbc::DbcMessage> {
        self.message_order
            .iter()
            .filter_map(|key| {
                let name = self.message_names.get(key)?.clone();
                let signals = self
                    .message_signals
                    .get(key)
                    .map(|sigs| {
                        sigs.iter()
                            .map(|s| crate::dbc::DbcMessageSignal {
                                name: s.name.clone(),
                                start_bit: s.start_bit,
                                bit_length: s.size,
                                factor: s.factor,
                                offset: s.offset,
                                min: 0.0,
                                max: 0.0,
                                init_raw_value: None,
                                is_big_endian: s.big_endian,
                                is_signed: s.signed,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(crate::dbc::DbcMessage {
                    id: key.0,
                    is_extended: key.1,
                    is_fd: false,
                    dlc: 8,
                    name,
                    cycle_time_ms: None,
                    signals,
                })
            })
            .collect()
    }

    pub fn editable_message(&self, id: u32, is_extended: bool) -> Option<(String, Vec<EditableArxmlSignal>)> {
        let key = (id, is_extended);
        let msg_name = self.message_names.get(&key)?.clone();
        let signals = self.message_signals.get(&key)?;
        let rows = signals
            .iter()
            .map(|s| EditableArxmlSignal {
                name: s.name.clone(),
                start_bit: s.start_bit,
                length: s.size,
                factor: s.factor,
                offset: s.offset,
                unit: s.unit.clone(),
                is_big_endian: s.big_endian,
                is_signed: s.signed,
                value_descriptions: Vec::new(),
            })
            .collect();
        Some((msg_name, rows))
    }

    pub fn signal_catalog(&self) -> Vec<ArxmlSignalInfo> {
        self.message_order
            .iter()
            .flat_map(|key| {
                let message_name = self.message_names.get(key)?.clone();
                let signals = self.message_signals.get(key)?;
                Some(signals.iter().map(|s| ArxmlSignalInfo {
                    id: key.0,
                    is_extended: key.1,
                    message_name: message_name.clone(),
                    signal_name: s.name.clone(),
                    unit: s.unit.clone(),
                }).collect::<Vec<_>>())
            })
            .flatten()
            .collect()
    }

    pub fn decode_signal_values(&self, _id: u32, _is_extended: bool, _data: &[u8]) -> Option<Vec<DecodedSignal>> {
        None
    }

    pub fn signal_value_descriptions(&self, _id: u32, _is_extended: bool, _signal_name: &str) -> Vec<(f64, String)> {
        Vec::new()
    }

    pub fn resolve_id_or_name(&self, query: &str) -> Option<u32> {
        let trimmed = query.trim();
        if trimmed.is_empty() { return None; }
        for &(id, _) in &self.message_order {
            if self.message_names.get(&(id, false)).map(|n| n.eq_ignore_ascii_case(trimmed)).unwrap_or(false)
                || self.message_names.get(&(id, true)).map(|n| n.eq_ignore_ascii_case(trimmed)).unwrap_or(false) {
                return Some(id);
            }
        }
        let hex_str = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")).unwrap_or(trimmed);
        u32::from_str_radix(hex_str, 16).ok()
    }
}

pub fn extract_signal_bits(data: &[u8], start_bit: u64, size: u64, is_big_endian: bool) -> u64 {
    crate::dbc::extract_signal_bits(data, start_bit, size, is_big_endian)
}

#[allow(dead_code)]
pub fn pack_signal_bits(data: &mut [u8], start_bit: u64, size: u64, is_big_endian: bool, raw: u64) {
    crate::dbc::pack_signal_bits(data, start_bit, size, is_big_endian, raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_can_frame_id_and_name() {
        let xml = r#"<AUTOSAR><AR-PACKAGES><AR-PACKAGE><ELEMENTS>
          <CAN-FRAME><SHORT-NAME>EngineStatus</SHORT-NAME><ID>291</ID></CAN-FRAME>
        </ELEMENTS></AR-PACKAGE></AR-PACKAGES></AUTOSAR>"#;
        let dir = std::env::temp_dir();
        let path = dir.join("test.arxml");
        std::fs::write(&path, xml).unwrap();
        let mut db = ArxmlDatabase::default();
        assert!(db.add_from_path(&path).unwrap());
        assert_eq!(db.lookup_name(291, false), Some("EngineStatus"));
    }
}
