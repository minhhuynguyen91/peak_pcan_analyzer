use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use can_dbc::{Dbc, MessageId};

#[derive(Default)]
pub struct DbcDatabase {
    pub loaded_file_name: Option<String>,
    pub loaded_file_path: Option<PathBuf>,
    pub loaded_file_paths: Vec<PathBuf>,
    /// Maps (raw_can_id, is_extended) -> Message Name (e.g., "EngineStatus")
    pub message_names: HashMap<(u32, bool), String>,
    message_order: Vec<(u32, bool)>,
}

impl DbcDatabase {
    pub fn add_from_path(&mut self, path: &Path) -> Result<bool, String> {
        if self.loaded_file_paths.iter().any(|loaded| loaded == path) {
            return Ok(false);
        }

        let bytes = fs::read(path).map_err(|e| format!("Failed to read DBC file: {e}"))?;
        let content = String::from_utf8_lossy(&bytes);

        let dbc =
            Dbc::try_from(content.as_ref()).map_err(|e| format!("DBC syntax error: {e:?}"))?;

        let mut messages = Vec::new();
        for msg in dbc.messages() {
            let (raw_id, is_ext) = match *msg.id() {
                MessageId::Standard(id) => (id as u32, false),
                MessageId::Extended(id) => (id & 0x1FFF_FFFF, true),
            };
            messages.push(((raw_id, is_ext), msg.name().to_string()));
        }

        for (key, name) in messages {
            self.insert_message_name(key, name);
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

    fn insert_message_name(&mut self, key: (u32, bool), name: String) {
        if !self.message_names.contains_key(&key) {
            self.message_order.push(key);
            self.message_names.insert(key, name);
        }
    }

    pub fn lookup_name(&self, id: u32, is_extended: bool) -> Option<&str> {
        self.message_names
            .get(&(id, is_extended))
            .map(|s| s.as_str())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_first_definition_for_duplicate_message_ids() {
        let mut database = DbcDatabase::default();
        let message_id = (0x123, false);
        database.insert_message_name(message_id, "FirstMessage".to_string());
        database.insert_message_name(message_id, "LaterMessage".to_string());

        assert_eq!(database.lookup_name(0x123, false), Some("FirstMessage"));
    }
}
