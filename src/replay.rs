use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use autors_blf::objects::{
    BlfObject, CanErrorExtFlags, CanFd64Flags, CanFdFlags, CanFlags, dlc_to_length,
};
use autors_blf::BlfReader;

use crate::filter::{CanErrorDetail, TraceEventKind, TraceFrame, TraceProtocol};

#[derive(Clone, Debug, PartialEq)]
pub struct ReplayFrame {
    pub timestamp_s: f64,
    pub channel: u8,
    pub protocol: TraceProtocol,
    pub kind: TraceEventKind,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub is_rx: bool,
    pub dlc: u8,
    pub data: Vec<u8>,
    pub error_detail: Option<CanErrorDetail>,
}

impl ReplayFrame {
    pub fn to_trace_frame(&self) -> TraceFrame {
        if self.kind == TraceEventKind::CanError {
            return TraceFrame::new_error(
                self.timestamp_s,
                self.channel,
                self.is_rx,
                self.error_detail.clone().unwrap_or_else(|| CanErrorDetail {
                    ecc: String::new(),
                    code: "CAN Error Frame".to_string(),
                    position: String::new(),
                    related_id: None,
                    related_dlc: None,
                    related_data: None,
                }),
            );
        }
        if self.protocol == TraceProtocol::Lin {
            let mut frame = TraceFrame::new_lin_frame(
                self.timestamp_s,
                self.channel,
                self.id,
                self.data.clone(),
            );
            frame.is_rx = self.is_rx;
            return frame;
        }
        TraceFrame::new_can_frame(
            self.timestamp_s,
            self.channel,
            self.id,
            self.is_extended,
            self.is_fd,
            self.is_rx,
            self.data.clone(),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct ParseReport {
    pub frames: Vec<ReplayFrame>,
    pub lines: usize,
    pub skipped_lines: usize,
    pub warnings: Vec<String>,
}

impl ParseReport {
    fn warn(&mut self, line: usize, message: impl Into<String>) {
        self.skipped_lines += 1;
        if self.warnings.len() < 100 {
            self.warnings
                .push(format!("Line {line}: {}", message.into()));
        }
    }

    fn normalize_timestamps(&mut self) {
        let Some(origin) = self.frames.first().map(|frame| frame.timestamp_s) else {
            return;
        };
        for frame in &mut self.frames {
            frame.timestamp_s = (frame.timestamp_s - origin).max(0.0);
        }
    }
}

pub fn load_trace_file(path: &Path) -> Result<ParseReport, String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("blf") {
        return load_blf(path);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("Failed to read trace file {}: {error}", path.display()))?;
    parse_trace_text(&text, extension)
}

/// Resets bus statistics and feeds every non-LIN frame of `report` into them,
/// so offline traces populate per-ID cycle-time and bus-load stats.
pub fn feed_bus_stats(stats: &crate::state::SharedStats, report: &ParseReport) {
    if let Ok(mut bus_stats) = stats.bus_stats.lock() {
        bus_stats.reset_all();
    }
    for frame in &report.frames {
        if frame.protocol == TraceProtocol::Lin {
            continue;
        }
        let channel_idx = (frame.channel as usize).saturating_sub(1);
        let timestamp_us = (frame.timestamp_s * 1_000_000.0) as u64;
        let is_error = frame.kind == TraceEventKind::CanError;
        if let Ok(mut bus_stats) = stats.bus_stats.lock() {
            if let Some(ch) = bus_stats.channel_mut(channel_idx) {
                ch.record_frame(
                    frame.id,
                    frame.is_extended,
                    frame.is_fd,
                    frame.is_fd,
                    frame.data.len(),
                    timestamp_us,
                    is_error,
                );
            }
        }
    }
}

pub fn load_blf(path: &Path) -> Result<ParseReport, String> {
    let file = File::open(path)
        .map_err(|error| format!("Failed to open BLF file {}: {error}", path.display()))?;
    let reader = BlfReader::new(BufReader::new(file))
        .map_err(|error| format!("Failed to read BLF header {}: {error}", path.display()))?;

    let mut report = ParseReport::default();
    for (idx, item) in reader.enumerate() {
        report.lines += 1;
        let obj = match item {
            Ok(obj) => obj,
            Err(error) => {
                report.warn(idx + 1, format!("BLF parse error: {error}"));
                break;
            }
        };

        if let Some(frame) = blf_object_to_replay_frame(obj) {
            report.frames.push(frame);
        }
    }
    report.normalize_timestamps();
    Ok(report)
}

fn blf_object_to_replay_frame(obj: BlfObject) -> Option<ReplayFrame> {
    const CAN_EXT_ID_FLAG: u32 = 0x8000_0000;
    const CAN_ID_MASK: u32 = 0x1FFF_FFFF;

    let normalize_channel = |ch: u16| -> u8 { u8::try_from(ch).unwrap_or(1).max(1) };
    let decode_can_id = |raw_id: u32| -> (u32, bool) {
        let id = raw_id & CAN_ID_MASK;
        let is_extended = (raw_id & CAN_EXT_ID_FLAG) != 0 || id > 0x7FF;
        (id, is_extended)
    };

    match obj {
        BlfObject::CanMessage(msg) => {
            let (id, is_extended) = decode_can_id(msg.id);
            let is_rx = !msg.flags.contains(CanFlags::TX);
            let is_rtr = msg.flags.contains(CanFlags::RTR);
            let len = (msg.dlc as usize).min(msg.data.len());
            let data = if is_rtr {
                Vec::new()
            } else {
                msg.data[..len].to_vec()
            };
            Some(ReplayFrame {
                timestamp_s: msg.header.timestamp_seconds(),
                channel: normalize_channel(msg.channel),
                protocol: TraceProtocol::Can,
                kind: TraceEventKind::Frame,
                id,
                is_extended,
                is_fd: false,
                is_rx,
                dlc: msg.dlc,
                data,
                error_detail: None,
            })
        }
        BlfObject::CanMessage2(msg) => {
            let (id, is_extended) = decode_can_id(msg.id);
            let is_rx = !msg.flags.contains(CanFlags::TX);
            let is_rtr = msg.flags.contains(CanFlags::RTR);
            let len = (msg.dlc as usize).min(msg.data.len());
            let data = if is_rtr {
                Vec::new()
            } else {
                msg.data[..len].to_vec()
            };
            Some(ReplayFrame {
                timestamp_s: msg.header.timestamp_seconds(),
                channel: normalize_channel(msg.channel),
                protocol: TraceProtocol::Can,
                kind: TraceEventKind::Frame,
                id,
                is_extended,
                is_fd: false,
                is_rx,
                dlc: msg.dlc,
                data,
                error_detail: None,
            })
        }
        BlfObject::CanFdMessage(msg) => {
            let (id, is_extended) = decode_can_id(msg.id);
            let is_rx = !msg.flags.contains(CanFlags::TX);
            let len = if msg.valid_data_bytes > 0 {
                (msg.valid_data_bytes as usize).min(msg.data.len())
            } else {
                dlc_to_length(msg.dlc).min(msg.data.len())
            };
            let is_fd = msg.fd_flags.contains(CanFdFlags::EDL) || len > 8;
            Some(ReplayFrame {
                timestamp_s: msg.header.timestamp_seconds(),
                channel: normalize_channel(msg.channel),
                protocol: TraceProtocol::Can,
                kind: TraceEventKind::Frame,
                id,
                is_extended,
                is_fd,
                is_rx,
                dlc: msg.dlc,
                data: msg.data[..len].to_vec(),
                error_detail: None,
            })
        }
        BlfObject::CanFdMessage64(msg) => {
            let (id, is_extended) = decode_can_id(msg.id);
            let is_rx = msg.dir == 0;
            let is_fd = msg.fd_flags.contains(CanFd64Flags::EDL) || msg.data.len() > 8;
            Some(ReplayFrame {
                timestamp_s: msg.header.timestamp_seconds(),
                channel: normalize_channel(u16::from(msg.channel)),
                protocol: TraceProtocol::Can,
                kind: TraceEventKind::Frame,
                id,
                is_extended,
                is_fd,
                is_rx,
                dlc: msg.dlc,
                data: msg.data,
                error_detail: None,
            })
        }
        BlfObject::CanError(err) => Some(ReplayFrame {
            timestamp_s: err.header.timestamp_seconds(),
            channel: normalize_channel(err.channel),
            protocol: TraceProtocol::Can,
            kind: TraceEventKind::CanError,
            id: 0,
            is_extended: false,
            is_fd: false,
            is_rx: true,
            dlc: 0,
            data: Vec::new(),
            error_detail: Some(CanErrorDetail {
                ecc: String::new(),
                code: "CAN Error Frame".to_string(),
                position: String::new(),
                related_id: None,
                related_dlc: None,
                related_data: None,
            }),
        }),
        BlfObject::CanErrorExt(err) => {
            let related_id = (err.id != 0).then_some(err.id & CAN_ID_MASK);
            let is_rx_err = err.flags.contains(CanErrorExtFlags::RX)
                || err.flags.contains(CanErrorExtFlags::RX_ERROR)
                || !err.flags.contains(CanErrorExtFlags::TX_ERROR);
            Some(ReplayFrame {
                timestamp_s: err.header.timestamp_seconds(),
                channel: normalize_channel(err.channel),
                protocol: TraceProtocol::Can,
                kind: TraceEventKind::CanError,
                id: related_id.unwrap_or(0),
                is_extended: false,
                is_fd: false,
                is_rx: is_rx_err,
                dlc: err.dlc,
                data: err.data.clone(),
                error_detail: Some(CanErrorDetail {
                    ecc: format!("0x{:02X}", err.ecc.0),
                    code: format!("CAN Error (0x{:04X})", err.flags.0),
                    position: err.position.to_string(),
                    related_id,
                    related_dlc: (err.dlc > 0).then_some(err.dlc as usize),
                    related_data: (!err.data.is_empty()).then_some(err.data),
                }),
            })
        }
        BlfObject::CanFdError64(err) => {
            let related_id = (err.id != 0).then_some(err.id & CAN_ID_MASK);
            Some(ReplayFrame {
                timestamp_s: err.header.timestamp_seconds(),
                channel: normalize_channel(u16::from(err.channel)),
                protocol: TraceProtocol::Can,
                kind: TraceEventKind::CanError,
                id: related_id.unwrap_or(0),
                is_extended: false,
                is_fd: true,
                is_rx: true,
                dlc: err.dlc,
                data: err.data.clone(),
                error_detail: Some(CanErrorDetail {
                    ecc: format!("0x{:02X}", err.ecc),
                    code: format!("CAN FD Error (0x{:04X})", err.flags),
                    position: err.error_position.to_string(),
                    related_id,
                    related_dlc: (err.dlc > 0).then_some(err.dlc as usize),
                    related_data: (!err.data.is_empty()).then_some(err.data),
                }),
            })
        }
        BlfObject::LinMessage(msg) => {
            let len = (msg.dlc as usize).min(msg.data.len());
            Some(ReplayFrame {
                timestamp_s: msg.header.timestamp_seconds(),
                channel: normalize_channel(msg.channel),
                protocol: TraceProtocol::Lin,
                kind: TraceEventKind::Frame,
                id: u32::from(msg.id & 0x3F),
                is_extended: false,
                is_fd: false,
                is_rx: msg.dir == 0,
                dlc: msg.dlc,
                data: msg.data[..len].to_vec(),
                error_detail: None,
            })
        }
        BlfObject::LinMessage2(msg) => {
            let len = (msg.dlc as usize).min(msg.data.len());
            Some(ReplayFrame {
                timestamp_s: msg.header.timestamp_seconds(),
                channel: normalize_channel(msg.channel),
                protocol: TraceProtocol::Lin,
                kind: TraceEventKind::Frame,
                id: u32::from(msg.id & 0x3F),
                is_extended: false,
                is_fd: false,
                is_rx: msg.dir == 0,
                dlc: msg.dlc,
                data: msg.data[..len].to_vec(),
                error_detail: None,
            })
        }
        _ => None,
    }
}

pub fn parse_trace_text(text: &str, extension: &str) -> Result<ParseReport, String> {
    match extension.to_ascii_lowercase().as_str() {
        "csv" => Ok(parse_csv(text)),
        "asc" => Ok(parse_asc(text)),
        _ => {
            let first_content = text
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if first_content.contains("time_s") && first_content.contains("direction") {
                Ok(parse_csv(text))
            } else {
                Ok(parse_asc(text))
            }
        }
    }
}

fn parse_asc(text: &str) -> ParseReport {
    let mut report = ParseReport::default();
    let mut base = 16;
    for (line_index, line) in text.lines().enumerate() {
        report.lines += 1;
        let content = line.trim();
        if content.is_empty()
            || content.starts_with("//")
            || content.starts_with("date ")
            || content.eq_ignore_ascii_case("internal events logged")
            || content.eq_ignore_ascii_case("begin triggerblock")
            || content.eq_ignore_ascii_case("end triggerblock")
            || content.starts_with("timestamps ")
        {
            continue;
        }
        if let Some(header_base) = content.strip_prefix("base ") {
            base = if header_base
                .split_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("dec"))
            {
                10
            } else {
                16
            };
            continue;
        }

        // Ignore CANoe environment variable assignments and bus status lines
        if content.contains(":=") || content.contains("Status:") {
            continue;
        }

        let fields: Vec<_> = content.split_whitespace().collect();
        let Some(timestamp) = fields.first().and_then(|value| value.parse::<f64>().ok()) else {
            continue;
        };
        if !timestamp.is_finite() {
            report.warn(line_index + 1, "invalid timestamp");
            continue;
        }

        // Skip Vector CAN / CANFD ErrorFrame events without counting them as malformed lines
        if fields.get(2).is_some_and(|f| f.eq_ignore_ascii_case("ErrorFrame"))
            || fields.get(4).is_some_and(|f| f.eq_ignore_ascii_case("ErrorFrame"))
        {
            continue;
        }
        
        match parse_asc_frame(&fields, timestamp, base) {
            Ok(frame) => report.frames.push(frame),
            Err(error) => report.warn(line_index + 1, error),
        }
    }
    report.normalize_timestamps();
    report
}


fn parse_asc_frame(fields: &[&str], timestamp_s: f64, base: u32) -> Result<ReplayFrame, String> {
    if fields
        .get(1)
        .is_some_and(|field| field.eq_ignore_ascii_case("CANFD"))
    {
        return parse_asc_fd(fields, timestamp_s, base);
    }
    parse_asc_classic(fields, timestamp_s, base)
}

fn parse_asc_classic(fields: &[&str], timestamp_s: f64, base: u32) -> Result<ReplayFrame, String> {
    if fields.len() < 5 {
        return Err("incomplete classic CAN record".to_string());
    }
    let channel = parse_channel(fields[1])?;
    let (id, is_extended) = parse_id(fields[2], base)?;
    let is_rx = parse_direction(fields[3])?;
    let data_marker_index = fields
        .iter()
        .position(|field| field.eq_ignore_ascii_case("d"))
        .ok_or_else(|| "classic CAN record is missing the data marker".to_string())?;
    let dlc = fields
        .get(data_marker_index + 1)
        .ok_or_else(|| "classic CAN record is missing DLC".to_string())?
        .parse::<u8>()
        .map_err(|_| "invalid classic CAN DLC".to_string())?;
    if dlc > 8 {
        return Err("classic CAN DLC exceeds 8".to_string());
    }
    let data = parse_data(fields.get(data_marker_index + 2..).unwrap_or_default())?;
    if data.len() < dlc as usize {
        return Err("classic CAN payload has fewer bytes than its DLC".to_string());
    }
    let data = data.into_iter().take(dlc as usize).collect();
    Ok(ReplayFrame {
        timestamp_s,
        channel,
        protocol: TraceProtocol::Can,
        kind: TraceEventKind::Frame,
        id,
        is_extended,
        is_fd: false,
        is_rx,
        dlc,
        data,
        error_detail: None,
    })
}

fn parse_asc_fd(fields: &[&str], timestamp_s: f64, base: u32) -> Result<ReplayFrame, String> {
    let channel = fields
        .get(2)
        .ok_or_else(|| "CAN-FD record is missing channel".to_string())
        .and_then(|value| parse_channel(value))?;
    let direction_index = fields
        .iter()
        .position(|field| is_direction(field))
        .ok_or_else(|| "CAN-FD record is missing direction".to_string())?;
    let is_rx = parse_direction(fields[direction_index])?;
    let (id, is_extended) = fields
        .get(direction_index + 1)
        .ok_or_else(|| "CAN-FD record is missing CAN ID".to_string())
        .and_then(|value| parse_id(value, base))?;

    // After CAN ID, there is an optional symbolic name (or extra flag) before:
    // <BRS> <ESI> <DLC_hex> <DataLength_dec> <Byte0> ... <ByteN-1> [trailing CANoe stats...]
    let search_start = direction_index + 2;
    let search_end = fields.len().saturating_sub(4).min(direction_index + 6);

    let mut fallback: Option<ReplayFrame> = None;

    for brs_idx in search_start..=search_end {
        let Some(brs_str) = fields.get(brs_idx) else { continue };
        let Some(esi_str) = fields.get(brs_idx + 1) else { continue };
        if !matches!(*brs_str, "0" | "1") || !matches!(*esi_str, "0" | "1") {
            continue;
        }

        let Some(dlc_str) = fields.get(brs_idx + 2) else { continue };
        let Some(len_str) = fields.get(brs_idx + 3) else { continue };

        // DLC in CANoe CANFD is hex (0..=f), while DataLength is decimal (0..=64)
        let Ok(dlc) = u8::from_str_radix(dlc_str, 16) else { continue };
        let Ok(data_len) = len_str.parse::<usize>() else { continue };
        if dlc > 15 || data_len > 64 {
            continue;
        }

        let data_start = brs_idx + 4;
        let data_end = data_start + data_len;
        if fields.len() < data_end {
            continue;
        }

        // Parse strictly `data_len` bytes so trailing CANoe diagnostic numbers are ignored
        let Ok(data) = parse_data(&fields[data_start..data_end]) else {
            continue;
        };

        let is_well_formed = dlc == data_len as u8 && data.len() == dlc as usize;
        let frame = ReplayFrame {
            timestamp_s,
            channel,
            protocol: TraceProtocol::Can,
            kind: TraceEventKind::Frame,
            id,
            is_extended: is_extended || id > 0x7FF,
            is_fd: true,
            is_rx,
            dlc,
            data,
            error_detail: None,
        };

        // Some exports include an extra flag before BRS/ESI. Prefer the layout
        // where the DLC and data length agree, since that is the well-formed one.
        if is_well_formed {
            return Ok(frame);
        }
        fallback.get_or_insert(frame);
    }

    fallback.ok_or_else(|| "CAN-FD record has invalid DLC, data length, or payload".to_string())
}


fn parse_csv(text: &str) -> ParseReport {
    let mut report = ParseReport::default();
    let mut has_header = false;
    for (line_index, line) in text.lines().enumerate() {
        report.lines += 1;
        let content = line.trim();
        if content.is_empty() || content.starts_with("//") {
            continue;
        }
        let fields: Vec<_> = content.split(',').map(str::trim).collect();
        if !has_header
            && fields
                .first()
                .is_some_and(|field| field.eq_ignore_ascii_case("time_s"))
        {
            has_header = true;
            continue;
        }
        match parse_csv_frame(&fields) {
            Ok(frame) => report.frames.push(frame),
            Err(error) => report.warn(line_index + 1, error),
        }
    }
    report.normalize_timestamps();
    report
}

fn parse_csv_frame(fields: &[&str]) -> Result<ReplayFrame, String> {
    if fields.len() < 8 {
        return Err("CSV record must have at least 8 columns".to_string());
    }
    let timestamp_s = fields[0]
        .parse::<f64>()
        .map_err(|_| "invalid CSV timestamp".to_string())?;
    if !timestamp_s.is_finite() {
        return Err("invalid CSV timestamp".to_string());
    }
    let protocol = fields[1].to_ascii_lowercase();
    let channel = parse_channel(fields[2])?;
    let is_rx = parse_direction(fields[3])?;
    let (id, id_extended) = parse_id(fields[4], 16)?;
    let dlc = fields[6]
        .parse::<u8>()
        .map_err(|_| "invalid CSV DLC".to_string())?;
    if dlc > 64 {
        return Err("CSV DLC exceeds 64".to_string());
    }
    let data = parse_data(&fields[7].split_whitespace().collect::<Vec<_>>())?;
    if data.len() < dlc as usize {
        return Err("CSV payload has fewer bytes than its DLC".to_string());
    }
    let is_fd = matches!(protocol.as_str(), "canfd" | "can-fd" | "fd") || dlc > 8;
    if !matches!(protocol.as_str(), "can" | "canfd" | "can-fd" | "fd") {
        return Err(format!("unsupported CSV protocol '{}'", fields[1]));
    }
    Ok(ReplayFrame {
        timestamp_s,
        channel,
        protocol: TraceProtocol::Can,
        kind: TraceEventKind::Frame,
        id,
        is_extended: id_extended || id > 0x7FF,
        is_fd,
        is_rx,
        dlc,
        data: data.into_iter().take(dlc as usize).collect(),
        error_detail: None,
    })
}

fn parse_channel(value: &str) -> Result<u8, String> {
    let channel = value
        .parse::<u8>()
        .map_err(|_| format!("invalid channel '{value}'"))?;
    if !(1..=2).contains(&channel) {
        return Err(format!("unsupported CAN channel '{channel}'"));
    }
    Ok(channel)
}

fn is_direction(value: &str) -> bool {
    value.eq_ignore_ascii_case("rx") || value.eq_ignore_ascii_case("tx")
}

fn parse_direction(value: &str) -> Result<bool, String> {
    if value.eq_ignore_ascii_case("rx") {
        Ok(true)
    } else if value.eq_ignore_ascii_case("tx") {
        Ok(false)
    } else {
        Err(format!("invalid direction '{value}'"))
    }
}

fn parse_id(value: &str, base: u32) -> Result<(u32, bool), String> {
    let (value, is_extended) = value
        .strip_suffix('x')
        .or_else(|| value.strip_suffix('X'))
        .map_or((value, false), |value| (value, true));
    let value = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    let id = u32::from_str_radix(value, base).map_err(|_| format!("invalid CAN ID '{value}'"))?;
    if id > 0x1FFF_FFFF {
        return Err(format!("CAN ID '{value}' exceeds 29 bits"));
    }
    Ok((id, is_extended))
}

fn parse_data(fields: &[&str]) -> Result<Vec<u8>, String> {
    if fields.len() > 64 {
        return Err("CAN payload exceeds 64 bytes".to_string());
    }
    fields
        .iter()
        .map(|field| {
            let value = field
                .strip_prefix("0x")
                .or_else(|| field.strip_prefix("0X"))
                .unwrap_or(field);
            u8::from_str_radix(value, 16).map_err(|_| format!("invalid payload byte '{field}'"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_asc_classic_hex_and_normalizes_timestamp() {
        let text = "\
date Mon Dec 21 08:15:00 PM 2026
base hex timestamps absolute
Begin Triggerblock
  10.250000 1 123 Rx d 2 11 22
  10.500000 2 1ABCDEFx Tx d 1 FF
End TriggerBlock
";
        let report = parse_trace_text(text, "asc").unwrap();
        assert_eq!(report.frames.len(), 2);
        assert_eq!(report.frames[0].timestamp_s, 0.0);
        assert_eq!(report.frames[1].timestamp_s, 0.25);
        assert_eq!(report.frames[0].id, 0x123);
        assert!(report.frames[1].is_extended);
        assert_eq!(report.frames[1].channel, 2);
        assert!(!report.frames[1].is_rx);
    }

    #[test]
    fn parses_asc_decimal_ids_and_can_fd_frames() {
        let text = "\
base dec timestamps relative
0.0 1 291 Rx d 2 AA BB
0.5 CANFD 2 Tx 123 0 0 0 3 3 11 22 00
";
        let report = parse_trace_text(text, "asc").unwrap();
        assert_eq!(report.frames.len(), 2);
        assert_eq!(report.frames[0].id, 291);
        assert_eq!(report.frames[1].id, 123);
        assert!(report.frames[1].is_fd);
        assert_eq!(report.frames[1].dlc, 3);
        assert_eq!(report.frames[1].data, vec![0x11, 0x22, 0x00]);
        assert_eq!(report.frames[1].timestamp_s, 0.5);
    }

    #[test]
    fn parses_exported_csv_and_skips_malformed_rows_with_warnings() {
        let text = "\
Time_s,Protocol,Channel,Direction,ID_Hex,Message_Name,DLC,Data_Hex
4.000000,CAN,1,Rx,0x123,Engine,2,11 22
4.250000,CAN-FD,2,Tx,0x1ABCDE,,3,AA BB CC
bad,CAN,1,Rx,0x123,Engine,1,FF
";
        let report = parse_trace_text(text, "csv").unwrap();
        assert_eq!(report.frames.len(), 2);
        assert_eq!(report.frames[0].timestamp_s, 0.0);
        assert_eq!(report.frames[1].timestamp_s, 0.25);
        assert!(report.frames[1].is_fd);
        assert_eq!(report.frames[1].data, vec![0xAA, 0xBB, 0xCC]);
        assert_eq!(report.skipped_lines, 1);
        assert_eq!(report.warnings.len(), 1);
    }

    #[test]
    fn malformed_asc_frames_are_reported_without_aborting_parse() {
        let report = parse_trace_text(
            "base hex\n0.0 1 123 Rx d 2 11\n0.1 3 123 Rx d 1 22\n0.2 1 124 Rx d 1 33\n",
            "asc",
        )
        .unwrap();
        assert_eq!(report.frames.len(), 1);
        assert_eq!(report.skipped_lines, 2);
    }
}
