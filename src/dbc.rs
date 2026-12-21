use std::collections::HashMap;
use std::fs;
use std::path::Path;

use can_dbc::{MessageId, DBC};

#[derive(Default)]
pub struct DbcDatabase {
    pub loaded_file_name: Option<String>,
    /// Maps (raw_can_id, is_extended) -> Message Name (e.g., "EngineStatus")
    pub message_names: HashMap<(u32, bool), String>,
}

impl DbcDatabase {
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|e| format!("Failed to read DBC file: {e}"))?;
        // Use lossy UTF-8 so Windows-1252 unit symbols (e.g., °C) in Vector DBCs parse cleanly
        let content = String::from_utf8_lossy(&bytes);

        let dbc = DBC::try_from(content.as_ref())
            .map_err(|e| format!("DBC syntax error: {e:?}"))?;

        let mut message_names = HashMap::new();
        for msg in dbc.messages() {
            let (raw_id, is_ext) = match *msg.message_id() {
                MessageId::Standard(id) => (id as u32, false),
                // Mask off the 29-bit extended flag bit (0x8000_0000) used in DBC files
                MessageId::Extended(id) => (id & 0x1FFF_FFFF, true),
            };
            message_names.insert((raw_id, is_ext), msg.message_name().clone());
        }

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string());

        Ok(Self {
            loaded_file_name: file_name,
            message_names,
        })
    }

    pub fn lookup_name(&self, id: u32, is_extended: bool) -> Option<&str> {
        self.message_names.get(&(id, is_extended)).map(|s| s.as_str())
    }

    /// Resolves either a hex ID ("0x404", "404") or a DBC Message Name ("EngineStatus") to a CAN ID
    pub fn resolve_id_or_name(&self, query: &str) -> Option<u32> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }

        // 1. Try matching a loaded DBC Message Name (case-insensitive)
        for (&(id, _is_ext), name) in &self.message_names {
            if name.eq_ignore_ascii_case(trimmed) {
                return Some(id);
            }
        }

        // 2. Fallback to parsing as Hex CAN ID ("0x404" or "404")
        let hex_str = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        u32::from_str_radix(hex_str, 16).ok()
    }
}
