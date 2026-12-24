use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::dbc::DbcDatabase;
use crate::filter::{TraceFrame, TraceProtocol};

pub enum ExportFormat {
    Csv,
    Asc,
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
            "ASC export supports CAN frames only; use CSV to export LIN captures.".to_string(),
        );
    }

    let file = File::create(path).map_err(|e| format!("Failed to create export file: {e}"))?;
    let mut writer = BufWriter::new(file);

    match format {
        ExportFormat::Csv => write_csv(&mut writer, frames, dbc_can1, dbc_can2)?,
        ExportFormat::Asc => write_asc(&mut writer, frames)?,
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush export file: {e}"))?;
    Ok(frames.len())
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
        let name = if f.protocol == TraceProtocol::Can {
            dbc.lookup_name(f.id, f.is_extended).unwrap_or("")
        } else {
            ""
        };
        let dir = if f.is_rx { "Rx" } else { "Tx" };

        writeln!(
            w,
            "{:.6},{},{},{},{},{},{},{}",
            f.timestamp_sec,
            if f.protocol == TraceProtocol::Can && f.is_fd {
                "CAN-FD"
            } else {
                f.protocol.label()
            },
            f.channel,
            dir,
            f.id_hex(),
            name,
            f.data.len(),
            f.data_hex()
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_asc<W: Write>(w: &mut W, frames: &[TraceFrame]) -> Result<(), String> {
    // Standard Vector ASC header
    writeln!(w, "date Mon Dec 21 08:15:00 PM 2026").map_err(|e| e.to_string())?;
    writeln!(w, "base hex  timestamps absolute").map_err(|e| e.to_string())?;
    writeln!(w, "internal events logged").map_err(|e| e.to_string())?;
    writeln!(w, "Begin Triggerblock").map_err(|e| e.to_string())?;

    for f in frames {
        let dir = if f.is_rx { "Rx" } else { "Tx" };
        let id_str = if f.is_extended {
            format!("{:X}x", f.id) // Vector ASC appends 'x' for 29-bit Extended IDs
        } else {
            format!("{:X}", f.id)
        };

        if f.is_fd {
            writeln!(
                w,
                "   {:.6} CANFD {} {} {} 0 0 0 {} {} {}",
                f.timestamp_sec,
                f.channel,
                dir,
                id_str,
                f.data.len(),
                f.data.len(),
                f.data_hex()
            )
            .map_err(|e| e.to_string())?;
        } else {
            writeln!(
                w,
                "   {:.6} {}  {:<15} {}   d {} {}",
                f.timestamp_sec,
                f.channel,
                id_str,
                dir,
                f.data.len(),
                f.data_hex()
            )
            .map_err(|e| e.to_string())?;
        }
    }

    writeln!(w, "End TriggerBlock").map_err(|e| e.to_string())?;
    Ok(())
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
        write_asc(&mut output, &[frame]).unwrap();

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
