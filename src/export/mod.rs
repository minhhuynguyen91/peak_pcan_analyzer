pub mod blf;
pub mod uds_report;

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use chrono::Local;
use crate::dbc::DbcDatabase;
use crate::stats::ChannelBusStats;
use crate::filter::{TraceFrame, TraceProtocol, TraceEventKind};
pub enum ExportFormat {
    Csv,
    Asc,
    Blf,
}

pub fn export_trace_frames(
    path: &Path,
    format: ExportFormat,
    frames: &[TraceFrame],
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> Result<usize, String> {
    if matches!(&format, ExportFormat::Asc)
        && frames
            .iter()
            .any(|frame| frame.protocol == TraceProtocol::Lin)
    {
        return Err(
            "ASC export supports CAN frames only; use CSV or BLF to export LIN captures."
                .to_string(),
        );
    }

    if matches!(&format, ExportFormat::Blf) {
        return blf::export_blf(path, frames);
    }

    let file = File::create(path).map_err(|e| format!("Failed to create export file: {e}"))?;
    let mut writer = BufWriter::new(file);

    match format {
        ExportFormat::Csv => write_csv(&mut writer, frames, dbc_can1, dbc_can2)?,
        ExportFormat::Asc => write_asc(&mut writer, frames, dbc_can1, dbc_can2)?,
        ExportFormat::Blf => unreachable!(),
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush export file: {e}"))?;
    Ok(frames.len())
}

pub fn format_frame_csv_row(frame: &TraceFrame, dbc_can: &DbcDatabase) -> String {
    let name = if frame.protocol == TraceProtocol::Can {
        dbc_can
            .lookup_name(frame.id, frame.is_extended)
            .unwrap_or("")
    } else {
        ""
    };
    let dir = if frame.is_rx { "Rx" } else { "Tx" };

    format!(
        "{:.6},{},{},{},{},{},{},{}",
        frame.timestamp_sec,
        if frame.protocol == TraceProtocol::Can && frame.is_fd {
            "CAN-FD"
        } else {
            frame.protocol.label()
        },
        frame.channel,
        dir,
        frame.id_hex(),
        name,
        frame.data.len(),
        frame.data_hex()
    )
}

pub fn export_frame_csv(
    path: &Path,
    frame: &TraceFrame,
    dbc_can: &DbcDatabase,
) -> Result<usize, String> {
    export_trace_frames(
        path,
        ExportFormat::Csv,
        std::slice::from_ref(frame),
        dbc_can,
        dbc_can,
    )
}

fn write_csv<W: Write>(
    w: &mut W,
    frames: &[TraceFrame],
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> Result<(), String> {
    writeln!(
        w,
        "Time_s,Protocol,Channel,Direction,ID_Hex,Message_Name,DLC,Data_Hex"
    )
    .map_err(|e| e.to_string())?;

    for f in frames {
        let dbc = if f.channel == 1 { dbc_can1 } else { dbc_can2 };
        writeln!(w, "{}", format_frame_csv_row(f, dbc)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_asc<W: Write>(
    w: &mut W,
    frames: &[TraceFrame],
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> Result<(), String> {
    // Vector CANoe ASC header
    let now = Local::now();
    let formatted_date = format!(
        "{} {} {}",
        now.format("%a %b %e %I:%M:%S%.3f"),
        now.format("%P"), // lowercase "am" / "pm"
        now.format("%Y"),
    );
    writeln!(w, "date {formatted_date}").map_err(|e| e.to_string())?;
    writeln!(w, "base hex  timestamps absolute").map_err(|e| e.to_string())?;
    writeln!(w, "internal events logged").map_err(|e| e.to_string())?;
    writeln!(w, "// version 11.0.0").map_err(|e| e.to_string())?;

    for f in frames {
        let dir = if f.is_rx { "Rx" } else { "Tx" };

        // Handle CAN Error Frames cleanly in Vector format
        if f.kind == TraceEventKind::CanError {
            let proto = if f.is_fd { "CANFD" } else { "CAN" };
            writeln!(
                w,
                "{:>11.6} {:<7} {:>1} {:<4} ErrorFrame",
                f.timestamp_sec, proto, f.channel, dir
            )
            .map_err(|e| e.to_string())?;
            continue;
        }

        let dbc = if f.channel == 1 { dbc_can1 } else { dbc_can2 };
        let sym_name = dbc.lookup_name(f.id, f.is_extended).unwrap_or("");

        // CANoe uses lowercase hex for IDs and appends 'x' for 29-bit extended IDs
        let id_str = if f.is_extended {
            format!("{:x}x", f.id)
        } else {
            format!("{:x}", f.id)
        };

        // CANoe uses lowercase hex for payload bytes
        let data_hex_lower = f
            .data
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect::<Vec<_>>()
            .join(" ");

        if f.is_fd {
            let brs = if f.data.len() > 8 { 1 } else { 0 };
            let esi = 0;
            let dlc_hex = canfd_len_to_dlc(f.data.len());

            writeln!(
                w,
                "{:>11.6} CANFD {:>3} {:<4} {:>9} {:<32} {} {} {:x} {:>2} {}",
                f.timestamp_sec,
                f.channel,
                dir,
                id_str,
                sym_name,
                brs,
                esi,
                dlc_hex,
                f.data.len(),
                data_hex_lower
            )
            .map_err(|e| e.to_string())?;
        } else {
            writeln!(
                w,
                "{:>11.6} {:>3} {:>15} {:<4} d {} {}",
                f.timestamp_sec,
                f.channel,
                id_str,
                dir,
                f.data.len(),
                data_hex_lower
            )
            .map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

fn canfd_len_to_dlc(len: usize) -> u8 {
    match len {
        0..=8 => len as u8,
        9..=12 => 9,
        13..=16 => 10, // 0xA
        17..=20 => 11, // 0xB
        21..=24 => 12, // 0xC
        25..=32 => 13, // 0xD
        33..=48 => 14, // 0xE
        _ => 15,       // 0xF (up to 64 bytes)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_preserves_lin_protocol_and_uses_lin_id_format() {
        let frame = TraceFrame::new_lin_frame(2.0, 2, 0x12, vec![0xAA]);
        let mut output = Vec::new();

        write_csv(
            &mut output,
            &[frame],
            &DbcDatabase::default(),
            &DbcDatabase::default(),
        )
        .unwrap();

        let csv = String::from_utf8(output).unwrap();
        assert!(csv.contains("Time_s,Protocol,Channel,Direction"));
        assert!(csv.contains("2.000000,LIN,2,Rx,0x12,,1,AA"));
    }

    #[test]
    fn asc_export_round_trips_can_fd_records() {
        let frame =
            TraceFrame::new_can_frame(1.25, 2, 0x1ABCDE, true, true, false, vec![0x11, 0x22, 0x33]);
        let mut output = Vec::new();
        write_asc(&mut output, &[frame], &DbcDatabase::default(), &DbcDatabase::default()).unwrap();

        let report =
            crate::replay::parse_trace_text(std::str::from_utf8(&output).unwrap(), "asc").unwrap();
        assert_eq!(report.frames.len(), 1);
        assert!(report.frames[0].is_fd);
        assert!(report.frames[0].is_extended);
        assert!(!report.frames[0].is_rx);
        assert_eq!(report.frames[0].data, vec![0x11, 0x22, 0x33]);
    }

    #[test]
    fn csv_export_round_trips_can_fd_records() {
        let frame = TraceFrame::new_can_frame(1.25, 1, 0x123, false, true, true, vec![0xAA, 0xBB]);
        let mut output = Vec::new();
        write_csv(
            &mut output,
            &[frame],
            &DbcDatabase::default(),
            &DbcDatabase::default(),
        )
        .unwrap();

        let report =
            crate::replay::parse_trace_text(std::str::from_utf8(&output).unwrap(), "csv").unwrap();
        assert_eq!(report.frames.len(), 1);
        assert!(report.frames[0].is_fd);
        assert_eq!(report.frames[0].data, vec![0xAA, 0xBB]);
    }
}


pub fn export_bus_stats_csv(
    path: &Path,
    channel_label: &str,
    stats: &ChannelBusStats,
    msg_names: &std::collections::HashMap<(u32, bool), String>,
) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("Failed to create export file: {e}"))?;
    let mut writer = BufWriter::new(file);

    writeln!(
        writer,
        "Channel,ID_Hex,Extended,Protocol,Name,Count,Rate_Hz,Nominal_ms,Last_ms,Min_ms,Avg_ms,Max_ms,MaxJitter_ms,StdDev_ms,Timeouts"
    )
    .map_err(|e| format!("Failed to write CSV header: {e}"))?;

    let mut keys: Vec<(u32, bool)> = stats.ids.keys().copied().collect();
    keys.sort_by_key(|(id, _)| *id);

    for (id, is_extended) in keys {
        let Some(id_stats) = stats.ids.get(&(id, is_extended)) else {
            continue;
        };
        let name = msg_names.get(&(id, is_extended)).cloned().unwrap_or_default();
        let protocol = if id_stats.is_fd { "CAN FD" } else { "CAN" };
        let extended = if is_extended { "true" } else { "false" };
        writeln!(
            writer,
            "{},{:#X},{},{},{},{},{:.2},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{}",
            channel_label,
            id,
            extended,
            protocol,
            name,
            id_stats.count,
            id_stats.frequency_hz(),
            id_stats
                .nominal_cycle_ms
                .map(|v| format!("{:.3}", v))
                .unwrap_or_default(),
            id_stats.last_dt_ms,
            id_stats.min_dt_ms,
            id_stats.mean_dt_ms,
            id_stats.max_dt_ms,
            id_stats.max_jitter_ms(),
            id_stats.std_dev_ms(),
            id_stats.timeout_count,
        )
        .map_err(|e| format!("Failed to write CSV row: {e}"))?;
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush export file: {e}"))?;
    Ok(())
}
