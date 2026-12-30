use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use autors_blf::objects::{
    length_to_dlc, AppId, BlfObject, CanErrorExt, CanErrorExtFlags, CanFd64Flags, CanFdError64,
    CanFdManaged, CanMessage2, Header, LinMessage2, ObjectFlags, Time,
};
use autors_blf::BlfWriter;

use crate::filter::{TraceEventKind, TraceFrame, TraceProtocol};

const CAN_EXT_ID_FLAG: u32 = 0x8000_0000;
const CAN_EXT_ID_MASK: u32 = 0x1FFF_FFFF;
const CAN_STD_ID_MASK: u32 = 0x7FF;

pub fn export_blf(path: &Path, frames: &[TraceFrame]) -> Result<usize, String> {
    let file = File::create(path).map_err(|e| format!("Failed to create BLF file: {e}"))?;
    let writer = BufWriter::new(file);

    let now = SystemTime::now();
    let max_ts = frames
        .iter()
        .map(|f| f.timestamp_sec)
        .filter(|t| t.is_finite() && *t >= 0.0)
        .fold(0.0_f64, f64::max);

    let mut header = Header::new(true, AppId::CANOE, 1, 0, 0);
    header.start = Time::from_system_time(now).unwrap_or_default();
    header.end = Time::from_system_time(now + Duration::from_secs_f64(max_ts)).unwrap_or_default();

    let mut blf_writer =
        BlfWriter::new(writer, header).map_err(|e| format!("Failed to initialize BLF writer: {e}"))?;

    for frame in frames {
        let obj = trace_frame_to_blf_object(frame);
        blf_writer
            .write_object(&obj)
            .map_err(|e| format!("Failed to write BLF object: {e}"))?;
    }

    blf_writer
        .finish()
        .map_err(|e| format!("Failed to finalize BLF file: {e}"))?;

    Ok(frames.len())
}

/// `Write + Seek` wrapper that tracks total bytes written to the underlying stream.
pub struct CountingWriter<W> {
    inner: W,
    bytes_written: Arc<AtomicU64>,
}

impl<W> CountingWriter<W> {
    pub fn new(inner: W, bytes_written: Arc<AtomicU64>) -> Self {
        Self {
            inner,
            bytes_written,
        }
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes_written.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Seek> Seek for CountingWriter<W> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Incremental streaming BLF writer that appends frames to disk and finalizes
/// BLF headers and object counts on `stop()` or `Drop`.
pub struct BlfStreamWriter {
    writer: Option<BlfWriter<CountingWriter<BufWriter<File>>>>,
    frames_written: u64,
}

impl BlfStreamWriter {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with_counter(path, Arc::new(AtomicU64::new(0)))
    }

    pub fn open_with_counter(path: &Path, bytes_written: Arc<AtomicU64>) -> Result<Self, String> {
        let file = File::create(path).map_err(|e| format!("Failed to create BLF file: {e}"))?;
        let buf_writer = BufWriter::with_capacity(64 * 1024, file);
        let counting = CountingWriter::new(buf_writer, bytes_written);

        let now = SystemTime::now();
        let mut header = Header::new(true, AppId::CANOE, 1, 0, 0);
        header.start = Time::from_system_time(now).unwrap_or_default();

        let blf_writer = BlfWriter::new(counting, header)
            .map_err(|e| format!("Failed to initialize BLF writer: {e}"))?;

        Ok(Self {
            writer: Some(blf_writer),
            frames_written: 0,
        })
    }

    pub fn write_frame(&mut self, frame: &TraceFrame) -> Result<(), String> {
        let Some(writer) = self.writer.as_mut() else {
            return Err("BLF stream writer is already closed".to_string());
        };
        let obj = trace_frame_to_blf_object(frame);
        writer
            .write_object(&obj)
            .map_err(|e| format!("Failed to write BLF object: {e}"))?;
        self.frames_written += 1;
        Ok(())
    }

    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }

    pub fn stop(&mut self) -> Result<u64, String> {
        if let Some(writer) = self.writer.take() {
            writer
                .finish()
                .map_err(|e| format!("Failed to finalize BLF file: {e}"))?;
        }
        Ok(self.frames_written)
    }
}

impl Drop for BlfStreamWriter {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.finish();
        }
    }
}

fn trace_frame_to_blf_object(frame: &TraceFrame) -> BlfObject {
    let timestamp_ns = if frame.timestamp_sec.is_finite() && frame.timestamp_sec > 0.0 {
        (frame.timestamp_sec * 1_000_000_000.0).round() as u64
    } else {
        0
    };
    let channel = frame.channel.max(1);

    if frame.kind == TraceEventKind::CanError {
        if frame.is_fd {
            let mut err = CanFdError64::new(ObjectFlags::TIME_ONE_NANS, timestamp_ns);
            err.channel = channel;
            err.id = frame.id & CAN_EXT_ID_MASK;
            err.dlc = length_to_dlc(frame.data.len().min(64));
            err.valid_data_bytes = frame.data.len().min(64) as u8;
            err.data = frame.data.iter().copied().take(64).collect();
            return BlfObject::CanFdError64(err);
        }

        let mut err = CanErrorExt::new(ObjectFlags::TIME_ONE_NANS, timestamp_ns);
        err.channel = u16::from(channel);
        err.id = frame.id & CAN_EXT_ID_MASK;
        err.dlc = frame.data.len().min(8) as u8;
        err.flags = if frame.is_rx {
            CanErrorExtFlags::RX_ERROR
        } else {
            CanErrorExtFlags::TX_ERROR
        };
        err.data = frame.data.iter().copied().take(8).collect();
        return BlfObject::CanErrorExt(err);
    }

    if frame.protocol == TraceProtocol::Lin {
        let lin_id = (frame.id & 0x3F) as u8;
        let len = frame.data.len().min(8);
        let msg = LinMessage2::new(
            ObjectFlags::TIME_ONE_NANS,
            timestamp_ns,
            u16::from(channel),
            lin_id,
            &frame.data[..len],
            0,
            1,
            !frame.is_rx,
        );
        return BlfObject::LinMessage2(msg);
    }

    let raw_id = if frame.is_extended {
        (frame.id & CAN_EXT_ID_MASK) | CAN_EXT_ID_FLAG
    } else {
        frame.id & CAN_STD_ID_MASK
    };

    if frame.is_fd {
        let len = frame.data.len().min(64);
        let mut msg = CanFdManaged::new(ObjectFlags::TIME_ONE_NANS, timestamp_ns);
        msg.channel = channel;
        msg.dlc = length_to_dlc(len);
        msg.valid_data_bytes = len as u8;
        msg.id = raw_id;
        let mut fd_flags = CanFd64Flags::EDL;
        if len > 8 {
            fd_flags = fd_flags | CanFd64Flags::BRS;
        }
        msg.fd_flags = fd_flags;
        msg.dir = u8::from(!frame.is_rx);
        msg.data = frame.data[..len].to_vec();
        return BlfObject::CanFdMessage64(msg);
    }

    let len = frame.data.len().min(8);
    let msg = CanMessage2::new(
        ObjectFlags::TIME_ONE_NANS,
        timestamp_ns,
        u16::from(channel),
        raw_id,
        &frame.data[..len],
        !frame.is_rx,
    );
    BlfObject::CanMessage2(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::CanErrorDetail;
    use crate::replay::load_blf;

    #[test]
    fn blf_round_trips_classic_can_fd_error_and_lin_frames() {
        let mut fd_payload = vec![0u8; 64];
        for (i, byte) in fd_payload.iter_mut().enumerate() {
            *byte = i as u8;
        }

        let mut lin_tx = TraceFrame::new_lin_frame(0.75, 2, 0x2A, vec![0xDE, 0xAD, 0xBE, 0xEF]);
        lin_tx.is_rx = false;

        let frames = vec![
            TraceFrame::new_can_frame(0.0, 1, 0x123, false, false, true, vec![0x11, 0x22, 0x33]),
            TraceFrame::new_can_frame(
                0.25,
                2,
                0x1ABCDE,
                true,
                false,
                false,
                vec![0xAA, 0xBB],
            ),
            TraceFrame::new_can_frame(0.5, 1, 0x456, false, true, true, fd_payload.clone()),
            lin_tx,
            TraceFrame::new_error(
                1.0,
                1,
                true,
                CanErrorDetail {
                    ecc: "0x01".to_string(),
                    code: "Bit Error".to_string(),
                    position: "3".to_string(),
                    related_id: Some(0x123),
                    related_dlc: Some(2),
                    related_data: Some(vec![0x01, 0x02]),
                },
            ),
        ];

        let temp_dir = std::env::temp_dir();
        let blf_path = temp_dir.join(format!("pcan_pro_fd_test_{}.blf", std::process::id()));

        let written = export_blf(&blf_path, &frames).unwrap();
        assert_eq!(written, frames.len());

        let report = load_blf(&blf_path).unwrap();
        let _ = std::fs::remove_file(&blf_path);

        assert_eq!(report.skipped_lines, 0);
        assert_eq!(report.frames.len(), frames.len());

        // 1. Classic CAN standard ID, Rx, ch 1
        assert_eq!(report.frames[0].protocol, TraceProtocol::Can);
        assert_eq!(report.frames[0].channel, 1);
        assert_eq!(report.frames[0].id, 0x123);
        assert!(!report.frames[0].is_extended);
        assert!(!report.frames[0].is_fd);
        assert!(report.frames[0].is_rx);
        assert_eq!(report.frames[0].data, vec![0x11, 0x22, 0x33]);
        assert!((report.frames[0].timestamp_s - 0.0).abs() < 1e-6);

        // 2. Classic CAN extended ID, Tx, ch 2
        assert_eq!(report.frames[1].protocol, TraceProtocol::Can);
        assert_eq!(report.frames[1].channel, 2);
        assert_eq!(report.frames[1].id, 0x1ABCDE);
        assert!(report.frames[1].is_extended);
        assert!(!report.frames[1].is_fd);
        assert!(!report.frames[1].is_rx);
        assert_eq!(report.frames[1].data, vec![0xAA, 0xBB]);
        assert!((report.frames[1].timestamp_s - 0.25).abs() < 1e-6);

        // 3. CAN FD 64-byte payload, Rx, ch 1
        assert_eq!(report.frames[2].protocol, TraceProtocol::Can);
        assert_eq!(report.frames[2].channel, 1);
        assert_eq!(report.frames[2].id, 0x456);
        assert!(!report.frames[2].is_extended);
        assert!(report.frames[2].is_fd);
        assert!(report.frames[2].is_rx);
        assert_eq!(report.frames[2].data, fd_payload);
        assert!((report.frames[2].timestamp_s - 0.5).abs() < 1e-6);

        // 4. LIN frame, Tx, ch 2
        assert_eq!(report.frames[3].protocol, TraceProtocol::Lin);
        assert_eq!(report.frames[3].channel, 2);
        assert_eq!(report.frames[3].id, 0x2A);
        assert!(!report.frames[3].is_rx);
        assert_eq!(report.frames[3].data, vec![0xDE, 0xAD, 0xBE, 0xEF]);
        assert!((report.frames[3].timestamp_s - 0.75).abs() < 1e-6);

        // 5. CAN Error frame, ch 1
        assert_eq!(report.frames[4].kind, TraceEventKind::CanError);
        assert_eq!(report.frames[4].channel, 1);
        assert!((report.frames[4].timestamp_s - 1.0).abs() < 1e-6);
    }

    #[test]
    fn blf_stream_writer_round_trips_10000_mixed_frames() {
        let temp_dir = std::env::temp_dir();
        let blf_path = temp_dir.join(format!("pcan_pro_fd_stream_10k_{}.blf", std::process::id()));
        let bytes_counter = Arc::new(AtomicU64::new(0));
        let mut writer = BlfStreamWriter::open_with_counter(&blf_path, Arc::clone(&bytes_counter))
            .expect("open BlfStreamWriter");

        let total = 10_000usize;
        for i in 0..total {
            let ts = i as f64 * 0.0001;
            let frame = match i % 3 {
                0 => TraceFrame::new_can_frame(
                    ts,
                    1,
                    0x100 + (i as u32 & 0xFF),
                    false,
                    false,
                    true,
                    vec![0x11, 0x22, (i & 0xFF) as u8],
                ),
                1 => TraceFrame::new_can_frame(
                    ts,
                    2,
                    0x1ABC_0000 | (i as u32 & 0xFF),
                    true,
                    true,
                    false,
                    vec![0xAA; 16],
                ),
                _ => TraceFrame::new_lin_frame(
                    ts,
                    1,
                    (i as u32) & 0x3F,
                    vec![0xDE, 0xAD, 0xBE, (i & 0xFF) as u8],
                ),
            };
            writer.write_frame(&frame).expect("write streamed frame");
        }

        let written = writer.stop().expect("finalize streamed BLF");
        assert_eq!(written, total as u64);
        assert!(bytes_counter.load(Ordering::Relaxed) > 0);

        let report = load_blf(&blf_path).expect("read back streamed BLF");
        let _ = std::fs::remove_file(&blf_path);

        assert_eq!(report.skipped_lines, 0);
        assert_eq!(report.frames.len(), total);
        assert_eq!(report.frames[0].protocol, TraceProtocol::Can);
        assert_eq!(report.frames[1].is_fd, true);
        assert_eq!(report.frames[2].protocol, TraceProtocol::Lin);
    }
}
