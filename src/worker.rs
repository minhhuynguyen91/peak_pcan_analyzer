use std::sync::Arc;

use tokio::sync::mpsc;

use crate::state::{SharedStats, WorkerCommand};

pub fn spawn_can_worker(
cmd_rx: mpsc::UnboundedReceiver<WorkerCommand>,
stats: Arc<SharedStats>,
) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

        #[cfg(target_os = "windows")]
        rt.block_on(windows_pcan::pcan_basic_worker_loop(cmd_rx, stats));

        #[cfg(not(target_os = "windows"))]
        rt.block_on(unix_automotive::automotive_worker_loop(cmd_rx, stats));
    });
}

// =========================================================================
// 1. WINDOWS BACKEND: PEAK PCANBasic.dll + Cyclic/Event TX Scheduler
// =========================================================================
#[cfg(target_os = "windows")]
mod windows_pcan {
    use std::sync::{atomic::Ordering, Arc};
    use std::time::{Duration, Instant};

    use tokio::sync::mpsc;

    use crate::filter::TraceFrame;
    use crate::state::{SharedStats, WorkerCommand};
    use crate::PCANBasic as pcan;

    const CH1_HANDLE: u16 = pcan::PCAN_USBBUS1 as u16;
    const CH2_HANDLE: u16 = pcan::PCAN_USBBUS2 as u16;

    const BITRATE_500K_2M: &str =
    "f_clock_mhz=80, nom_brp=2, nom_tseg1=63, nom_tseg2=16, nom_sjw=16, data_brp=2, data_tseg1=15, data_tseg2=4, data_sjw=4";

    pub async fn pcan_basic_worker_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<WorkerCommand>,
    stats: Arc<SharedStats>,
    ) {
        let mut ch1_open = false;
        let mut ch2_open = false;

        loop {
            if ch1_open || ch2_open {
                // 1. Drain RX queues
                if ch1_open {
                    poll_channel_fd(CH1_HANDLE, 1, &stats);
                }
                if ch2_open {
                    poll_channel_fd(CH2_HANDLE, 2, &stats);
                }

                // 2. Transmit any due cyclic messages from the Interactive Generator
                let due_frames = stats
                .tx_list
                .lock()
                .map(|mut g| g.collect_due_cyclic(Instant::now()))
                .unwrap_or_default();

                for (ch, id, is_ext, is_fd, data) in due_frames {
                    if ch == 1 && ch1_open {
                        send_fd_frame(CH1_HANDLE, 1, id, is_ext, is_fd, &data, &stats);
                    } else if ch == 2 && ch2_open {
                        send_fd_frame(CH2_HANDLE, 2, id, is_ext, is_fd, &data, &stats);
                    }
                }

                // 3. Handle commands or sleep 1 ms for cyclic timer resolution
                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => {
                        match cmd {
                            WorkerCommand::StopMeasurement => {
                                if ch1_open { let _ = pcan::Uninitialize(CH1_HANDLE); }
                                if ch2_open { let _ = pcan::Uninitialize(CH2_HANDLE); }
                                ch1_open = false;
                                ch2_open = false;
                                stats.is_running.store(false, Ordering::Relaxed);
                            }
                            WorkerCommand::SendTestFrame { channel } => {
                                let handle = if channel == 1 { CH1_HANDLE } else { CH2_HANDLE };
                                let raw_id = if channel == 1 { 0x101 } else { 0x102 };
                                let payload = [channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00];
                                send_fd_frame(handle, channel, raw_id, false, true, &payload, &stats);
                            }
                            WorkerCommand::SendCustomFrame { channel, id, is_extended, is_fd, data } => {
                                let handle = if channel == 1 { CH1_HANDLE } else { CH2_HANDLE };
                                send_fd_frame(handle, channel, id, is_extended, is_fd, &data, &stats);
                            }
                            WorkerCommand::StartMeasurement { .. } => {}
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(1)) => {}
                }
            } else if let Some(cmd) = cmd_rx.recv().await {
                if let WorkerCommand::StartMeasurement {
                    can1_enabled,
                    can2_enabled,
                } = cmd
                {
                    if !can1_enabled && !can2_enabled {
                        continue;
                    }

                    stats.reset_counters();

                    if can1_enabled {
                        match pcan::InitializeFD(CH1_HANDLE, BITRATE_500K_2M) {
                            Ok(()) => ch1_open = true,
                            Err(status) => {
                                stats.set_error(Some(format!(
                                "PCAN_USBBUS1 init failed (error 0x{:X}). Verify PEAK driver & PCANBasic.dll.",
                                status
                                )));
                            }
                        }
                    }

                    if can2_enabled {
                        match pcan::InitializeFD(CH2_HANDLE, BITRATE_500K_2M) {
                            Ok(()) => ch2_open = true,
                            Err(status) => {
                                stats.set_error(Some(format!(
                                "PCAN_USBBUS2 init failed (error 0x{:X}).",
                                status
                                )));
                            }
                        }
                    }

                    if ch1_open || ch2_open {
                        stats.is_running.store(true, Ordering::Relaxed);
                    }
                }
            } else {
                break;
            }
        }
    }

    fn poll_channel_fd(handle: u16, channel: u8, stats: &SharedStats) {
        while let Ok((msg, _timestamp)) = pcan::ReadFD(handle) {
            let is_extended = (msg.MSGTYPE & pcan::PCAN_MESSAGE_EXTENDED as u8) != 0;
            let len = dlc_to_len(msg.DLC);

            if channel == 1 {
                stats.can1_rx.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.can2_rx.fetch_add(1, Ordering::Relaxed);
            }

            stats.push_trace(TraceFrame {
                timestamp_sec: stats.elapsed_sec(),
                channel,
                id: msg.ID,
                is_extended,
                is_rx: true,
                data: msg.DATA[..len].to_vec(),
            });
        }
    }

    fn send_fd_frame(
    handle: u16,
    channel: u8,
    id: u32,
    is_extended: bool,
    is_fd: bool,
    data: &[u8],
    stats: &SharedStats,
    ) {
        let mut msg: pcan::TPCANMsgFD = unsafe { std::mem::zeroed() };
        msg.ID = id;
        msg.DLC = len_to_dlc(data.len());

        let mut msg_type = 0u8;
        if is_extended {
            msg_type |= pcan::PCAN_MESSAGE_EXTENDED as u8;
        }
        if is_fd {
            msg_type |= (pcan::PCAN_MESSAGE_FD | pcan::PCAN_MESSAGE_BRS) as u8;
        }
        msg.MSGTYPE = msg_type;

        let copy_len = data.len().min(64);
        msg.DATA[..copy_len].copy_from_slice(&data[..copy_len]);

        if pcan::WriteFD(handle, &mut msg).is_ok() {
            if channel == 1 {
                stats.can1_tx.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.can2_tx.fetch_add(1, Ordering::Relaxed);
            }
            stats.push_trace(TraceFrame {
                timestamp_sec: stats.elapsed_sec(),
                channel,
                id,
                is_extended,
                is_rx: false,
                data: data[..copy_len].to_vec(),
            });
        }
    }

    fn dlc_to_len(dlc: u8) -> usize {
        match dlc {
            0..=8 => dlc as usize,
            9 => 12,
            10 => 16,
            11 => 20,
            12 => 24,
            13 => 32,
            14 => 48,
            15 => 64,
            _ => 8,
        }
    }

    fn len_to_dlc(len: usize) -> u8 {
        match len {
            0..=8 => len as u8,
            9..=12 => 9,
            13..=16 => 10,
            17..=20 => 11,
            21..=24 => 12,
            25..=32 => 13,
            33..=48 => 14,
            _ => 15,
        }
    }
}

// =========================================================================
// 2. MACOS / LINUX BACKEND: Uses `automotive` crate
// =========================================================================
#[cfg(not(target_os = "windows"))]
mod unix_automotive {
    use std::sync::{atomic::Ordering, Arc};
    use std::time::{Duration, Instant};

    use automotive::{
        adapters::get_adapter,
        can::{AsyncCanAdapter, Frame, Identifier},
    };
    use tokio::sync::mpsc;

    use crate::filter::TraceFrame;
    use crate::state::{SharedStats, WorkerCommand};

    pub async fn automotive_worker_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<WorkerCommand>,
    stats: Arc<SharedStats>,
    ) {
        let mut active_adapter: Option<AsyncCanAdapter> = None;

        loop {
            if let Some(adapter) = active_adapter.as_mut() {
                let due_frames = stats
                .tx_list
                .lock()
                .map(|mut g| g.collect_due_cyclic(Instant::now()))
                .unwrap_or_default();

                for (ch, id, is_ext, is_fd, data) in due_frames {
                    send_unix_frame(adapter, ch, id, is_ext, is_fd, &data, &stats).await;
                }


                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => {
                        match cmd {
                            WorkerCommand::StopMeasurement => {
                                active_adapter = None;
                                stats.is_running.store(false, Ordering::Relaxed);
                            }
                            WorkerCommand::SendTestFrame { channel } => {
                                let raw_id = if channel == 1 { 0x101 } else { 0x102 };
                                let payload = [channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00];
                                send_unix_frame(adapter, channel, raw_id, false, true, &payload, &stats).await;
                            }
                            WorkerCommand::SendCustomFrame { channel, id, is_extended, is_fd, data } => {
                                send_unix_frame(adapter, channel, id, is_extended, is_fd, &data, &stats).await;
                            }

                            WorkerCommand::StartMeasurement { .. } => {}
                        }
                    }
                    frames = adapter.recv_for(Duration::from_millis(5)) => {
                        if !frames.is_empty() {
                            stats.can1_rx.fetch_add(frames.len() as u64, Ordering::Relaxed);
                            let ts = stats.elapsed_sec();
                            for frame in frames {
                                if let Some(ident) = frame.id() {
                                    let (id, is_extended) = match ident {
                                        Identifier::Standard(std_id) => (std_id.as_raw() as u32, false),
                                        Identifier::Extended(ext_id) => (ext_id.as_raw(), true),
                                    };
                                    stats.push_trace(TraceFrame {
                                        timestamp_sec: ts,
                                        channel: 1,
                                        id,
                                        is_extended,
                                        is_rx: true,
                                        data: frame.data().to_vec(),
                                    });
                                }
                            }
                        }
                    }
                }
            } else if let Some(cmd) = cmd_rx.recv().await {
                if let WorkerCommand::StartMeasurement {
                    can1_enabled,
                    can2_enabled,
                } = cmd
                {
                    if !can1_enabled && !can2_enabled {
                        continue;
                    }
                    match get_adapter() {
                        Ok(adapter) => {
                            stats.reset_counters();
                            stats.is_running.store(true, Ordering::Relaxed);
                            active_adapter = Some(adapter);
                        }
                        Err(err) => {
                            stats.set_error(Some(format!(
                            "Could not open PCAN-USB Pro FD ({err:?}). Verify USB connection."
                            )));
                        }
                    }
                }
            } else {
                break;
            }
        }
    }
    async fn send_unix_frame(
        adapter: &mut AsyncCanAdapter,
        channel: u8,
        raw_id: u32,
        is_extended: bool,
        is_fd: bool,
        payload: &[u8],
        stats: &SharedStats,
    ) {
        let ident = if is_extended {
            Identifier::extended(raw_id)
        } else {
            Identifier::standard(raw_id)
        };
        let Ok(id) = ident else { return };
        let Ok(frame) = Frame::builder(id).fd(is_fd).data(payload).build() else {
            return;
        };

        if adapter.send(&frame).await.is_ok() {
            if channel == 1 {
                stats.can1_tx.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.can2_tx.fetch_add(1, Ordering::Relaxed);
            }
            stats.push_trace(TraceFrame {
                timestamp_sec: stats.elapsed_sec(),
                channel,
                id: raw_id,
                is_extended,
                is_rx: false,
                data: payload.to_vec(),
            });
        }
    }

}