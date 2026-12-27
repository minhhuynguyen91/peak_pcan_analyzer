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

#[derive(Clone, Debug)]
pub struct LdfSignal {
    pub name: String,
    pub start_bit: u64,
    pub length: u64,
    pub is_big_endian: bool,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct LdfFrame {
    pub name: String,
    pub id: u8,
    pub length: u8,
    pub checksum_type: LinChecksumType,
    pub signals: Vec<LdfSignal>,
}

#[derive(Default)]
pub struct LdfDatabase {
    pub loaded_file_name: Option<String>,
    pub loaded_file_path: Option<PathBuf>,
    pub loaded_file_paths: Vec<PathBuf>,
    frames: HashMap<u8, LdfFrame>,
    frame_order: Vec<u8>,
}

impl LdfDatabase {
    pub fn add_from_path(&mut self, path: &Path) -> Result<bool, String> {
        if self.loaded_file_paths.iter().any(|loaded| loaded == path) {
            return Ok(false);
        }

        let bytes = fs::read(path).map_err(|e| format!("Failed to read LDF file: {e}"))?;
        let content = String::from_utf8_lossy(&bytes);

        let mut frames = Vec::new();

        let frames_region = extract_balanced_block(&content, "Frames");
        for block in extract_frame_blocks(&frames_region) {
            let frame = parse_frame_block(&block);
            frames.push(frame);
        }

        for frame in frames {
            if !self.frames.contains_key(&frame.id) {
                self.frame_order.push(frame.id);
                self.frames.insert(frame.id, frame);
            }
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

    pub fn frame(&self, frame_id: u8) -> Option<&LdfFrame> {
        self.frames.get(&(frame_id & 0x3F))
    }

    /// Decodes all signals defined for `frame_id` from raw `data` bytes.
    /// Returns `None` if the frame is not in the database.
    pub fn decode_signal_values(&self, frame_id: u8, data: &[u8]) -> Option<Vec<(String, String)>> {
        let frame = self.frame(frame_id)?;
        let mut signals = Vec::new();
        for sig in &frame.signals {
            let raw = extract_signal_bits(data, sig.start_bit, sig.length, sig.is_big_endian);
            signals.push((sig.name.clone(), format!("{raw}")));
        }
        Some(signals)
    }

    #[allow(dead_code)]
    pub fn frame_names(&self) -> Vec<String> {
        self.frame_order
            .iter()
            .filter_map(|id| self.frames.get(id).map(|f| f.name.clone()))
            .collect()
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.frames.clear();
        self.frame_order.clear();
        self.loaded_file_name = None;
        self.loaded_file_path = None;
        self.loaded_file_paths.clear();
    }
}

fn extract_balanced_block(content: &str, keyword: &str) -> String {
    let mut start = None;
    for (i, w) in content.match_indices(keyword) {
        if content[i + w.len()..].trim_start().starts_with('{') {
            start = Some(i + w.len());
            break;
        }
    }
    let Some(start) = start else {
        return String::new();
    };
    let mut depth = 0i32;
    for (i, ch) in content[start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return content[start..start + i].to_string();
                }
            }
            _ => {}
        }
    }
    String::new()
}

fn extract_frame_blocks(frames_region: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < frames_region.len() {
        let rest = &frames_region[i..];
        let Some(pos) = rest.find("Frame") else {
            break;
        };
        let abs = i + pos;
        let after = &frames_region[abs + 5..];
        let trimmed = after.trim_start();
        if !trimmed.starts_with('{') {
            i = abs + 5;
            continue;
        }
        let name_end = abs + 5 + (after.len() - trimmed.len());
        let brace_start = name_end;
        let mut depth = 0i32;
        let mut end = None;
        for (j, ch) in frames_region[brace_start..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(brace_start + j);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(end) = end {
            blocks.push(frames_region[abs..end + 1].to_string());
            i = end + 1;
        } else {
            break;
        }
    }
    blocks
}

fn parse_frame_block(block: &str) -> LdfFrame {
    let name = extract_frame_name(block).unwrap_or_default();
    let id = extract_field_u8(block, "ID").unwrap_or(0);
    let length = extract_field_u8(block, "Length").unwrap_or(8).min(8);
    let checksum_type = extract_checksum_type(block);
    let signals = extract_signals(block);
    LdfFrame {
        name,
        id: id & 0x3F,
        length,
        checksum_type,
        signals,
    }
}

fn extract_frame_name(block: &str) -> Option<String> {
    let after = block.strip_prefix("Frame")?;
    let before_brace = after.split('{').next()?;
    let name = before_brace.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn extract_field_u8(block: &str, field: &str) -> Option<u8> {
    let pattern = format!("{field} =");
    let mut pos = 0;
    while let Some(found) = block[pos..].find(&pattern) {
        let abs = pos + found + pattern.len();
        let after_eq = &block[abs..];
        let digits: String = after_eq
            .chars()
            .skip_while(|c| c.is_whitespace())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return u8::from_str_radix(&digits, 10).ok();
        }
        pos = abs;
    }
    None
}

fn extract_checksum_type(block: &str) -> LinChecksumType {
    let lower = block.to_ascii_lowercase();
    if lower.contains("enhanced") {
        LinChecksumType::Enhanced
    } else {
        LinChecksumType::Classic
    }
}

/// Signal pattern: `Name length startbit @ order+ (min,max) [min|max] "unit";`
fn extract_signals(block: &str) -> Vec<LdfSignal> {
    let mut signals = Vec::new();
    let mut i = 0;
    let bytes = block.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let name_start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = &block[name_start..i];
            let rest = &block[i..];
            let ws = leading_ws(rest);
            let len_str = take_number(&rest[ws..]);
            let len_end = ws + len_str.len();
            let after_len = &rest[len_end..];
            let ws2 = leading_ws(after_len);
            let start_str = take_number(&after_len[ws2..]);
            if len_str.is_empty() || start_str.is_empty() {
                continue;
            }
            let after_start = &after_len[ws2 + start_str.len()..];
            let ws3 = leading_ws(after_start);
            let after_at = &after_start[ws3..];
            if after_at.starts_with('@') {
                let after_at = &after_at[1..];
                let ws4 = leading_ws(after_at);
                let order_char = after_at.as_bytes().get(ws4);
                let is_big_endian = matches!(order_char, Some(b'+'));
                let length: u64 = len_str.parse().unwrap_or(1);
                let start_bit: u64 = start_str.parse().unwrap_or(0);
                signals.push(LdfSignal {
                    name: name.to_string(),
                    start_bit,
                    length,
                    is_big_endian,
                });
            }
        } else {
            i += 1;
        }
    }
    signals
}

fn leading_ws(s: &str) -> usize {
    s.bytes().take_while(|b| b.is_ascii_whitespace()).count()
}

fn take_number(s: &str) -> String {
    s.bytes()
     .skip_while(|b| b.is_ascii_whitespace())
     .take_while(|b| b.is_ascii_digit())
     .map(|b| b as char)
     .collect()
}

/// Extracts an unsigned integer value from `buffer` starting at `start_bit`
/// with `length` bits, honoring `is_big_endian` byte order.
#[allow(dead_code)]
pub fn extract_signal_bits(buffer: &[u8], start_bit: u64, length: u64, is_big_endian: bool) -> u64 {
    if length == 0 || length > 64 {
        return 0;
    }
    let mut value: u64 = 0;
    for i in 0..length {
        let bit = if is_big_endian {
            start_bit + i
        } else {
            start_bit + (length - 1 - i)
        };
        let byte_idx = (bit / 8) as usize;
        let bit_idx = 7 - (bit % 8);
        if byte_idx < buffer.len() && (buffer[byte_idx] >> bit_idx) & 1 == 1 {
            value |= 1 << i;
        }
    }
    value
}

/// Packs `value` into `buffer` starting at `start_bit` with `length` bits,
/// honoring `is_big_endian` byte order.
#[allow(dead_code)]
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
    for i in 0..length {
        let bit = if is_big_endian {
            start_bit + i
        } else {
            start_bit + (length - 1 - i)
        };
        let byte_idx = (bit / 8) as usize;
        let bit_idx = 7 - (bit % 8);
        if byte_idx < buffer.len() {
            let bit_val = (value >> i) & 1;
            if bit_val == 1 {
                buffer[byte_idx] |= 1 << bit_idx;
            } else {
                buffer[byte_idx] &= !(1 << bit_idx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_ldf_frame() {
        let ldif = r#"
Frames {
    Frame EngineStatus {
        ID = 16;
        Length = 4;
        Publisher = Master;
        ChecksumType = Classic;
        SigA 8 0 @ 0+ (0,255) [0|1] "";
        SigB 8 8 @ 0+ (0,255) [0|1] "";
    };
};
"#;
        let region = extract_balanced_block(ldif, "Frames");
        assert!(!region.is_empty());
        let blocks = extract_frame_blocks(&region);
        assert_eq!(blocks.len(), 1);
        let frame = parse_frame_block(&blocks[0]);
        assert_eq!(frame.name, "EngineStatus");
        assert_eq!(frame.id, 16);
        assert_eq!(frame.length, 4);
        assert_eq!(frame.checksum_type, LinChecksumType::Classic);
        assert_eq!(frame.signals.len(), 2);
        assert_eq!(frame.signals[0].name, "SigA");
        assert_eq!(frame.signals[0].start_bit, 0);
        assert_eq!(frame.signals[0].length, 8);
        assert!(frame.signals[0].is_big_endian);
    }

    #[test]
    fn database_frame_lookup() {
        let mut db = LdfDatabase::default();
        // Manually insert a frame to test lookup since file parsing needs a path.
        db.frames.insert(0x10, LdfFrame {
            name: "EngineStatus".to_string(),
            id: 0x10,
            length: 4,
            checksum_type: LinChecksumType::Classic,
            signals: vec![],
        });
        db.frame_order.push(0x10);
        assert!(db.frame(0x10).is_some());
        assert_eq!(db.frame(0x10).unwrap().name, "EngineStatus");
        assert!(db.frame(0xFF).is_none());
    }
}
