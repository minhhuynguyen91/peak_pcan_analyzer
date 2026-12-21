use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::dbc::DbcDatabase;
use crate::filter::TraceFrame;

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
    writeln!(w, "Time_s,Channel,Direction,ID_Hex,Message_Name,DLC,Data_Hex")
        .map_err(|e| e.to_string())?;

    for f in frames {
        let dbc = if f.channel == 1 { dbc_can1 } else { dbc_can2 };
        let name = dbc.lookup_name(f.id, f.is_extended).unwrap_or("");
        let dir = if f.is_rx { "Rx" } else { "Tx" };

        writeln!(
            w,
            "{:.6},CAN {},{},{},{},{},{}",
            f.timestamp_sec,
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

    writeln!(w, "End TriggerBlock").map_err(|e| e.to_string())?;
    Ok(())
}
