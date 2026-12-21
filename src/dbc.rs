use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use can_dbc::{Dbc, MessageId};

#[derive(Default)]
pub struct DbcDatabase {
    pub loaded_file_name: Option<String>,
    pub loaded_file_path: Option<PathBuf>,
    /// Maps (raw_can_id, is_extended) -> Message Name (e.g., "EngineStatus")
    pub message_names: HashMap<(u32, bool), String>,
}

impl DbcDatabase {
        pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|e| format!("Failed to read DBC file: {e}"))?;
        let content = String::from_utf8_lossy(&bytes);

        let dbc = Dbc::try_from(content.as_ref())
            .map_err(|e| format!("DBC syntax error: {e:?}"))?;

        let mut message_names = HashMap::new();
        for msg in dbc.messages() {
            let (raw_id, is_ext) = match *msg.id() {
                MessageId::Standard(id) => (id as u32, false),
                MessageId::Extended(id) => (id & 0x1FFF_FFFF, true),
            };
            message_names.insert((raw_id, is_ext), msg.name().to_string());
        }

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string());

        Ok(Self {
            loaded_file_name: file_name,
            loaded_file_path: Some(path.to_path_buf()),
            message_names,
        })
    }

    pub fn lookup_name(&self, id: u32, is_extended: bool) -> Option<&str> {
        self.message_names.get(&(id, is_extended)).map(|s| s.as_str())
    }

    pub fn resolve_id_or_name(&self, query: &str) -> Option<u32> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }

        for (&(id, _is_ext), name) in &self.message_names {
            if name.eq_ignore_ascii_case(trimmed) {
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
