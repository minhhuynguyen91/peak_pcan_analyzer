use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::cdd::CddDtcEntry;
use crate::state::{ChannelDiagnosticsState, SharedStats, UdsLogEntry, WorkerCommand};
use crate::uds_dtc::{j2012::format_dtc, parser_19::DtcInfoResponse, status_mask::DtcStatusMask};

struct TesterPresentTransmission {
    channel: u8,
    can_id: u32,
    is_extended: bool,
    is_fd: bool,
    pdu: Vec<u8>,
    transport: crate::cdd::CddTransportConfig,
}

struct TesterPresentSchedule {
    config: crate::state::TesterPresentConfig,
    next_send: Instant,
}

fn collect_due_tester_present(
    stats: &SharedStats,
    active_channels: [bool; 2],
    schedules: &mut [Option<TesterPresentSchedule>; 2],
    now: Instant,
) -> Vec<TesterPresentTransmission> {
    let Ok(diagnostics) = stats.diagnostics.lock() else {
        stats.set_error(Some(
            "Unable to read Tester Present settings: diagnostics state lock is poisoned."
                .to_string(),
        ));
        return Vec::new();
    };

    let mut due = Vec::new();
    for (index, channel) in [1, 2].into_iter().enumerate() {
        let Some(channel_state) = diagnostics.channel_state(channel) else {
            schedules[index] = None;
            continue;
        };
        let config = channel_state.tester_present;
        if !active_channels[index] || !config.enabled {
            schedules[index] = None;
            continue;
        }

        let interval = Duration::from_millis(u64::from(config.interval_ms.max(1)));
        let is_due = match &schedules[index] {
            Some(schedule) if schedule.config == config => now >= schedule.next_send,
            _ => {
                schedules[index] = Some(TesterPresentSchedule {
                    config,
                    next_send: now + interval,
                });
                false
            }
        };
        if !is_due {
            continue;
        }

        schedules[index] = Some(TesterPresentSchedule {
            config,
            next_send: now + interval,
        });
        let can_id = match config.addressing {
            crate::state::UdsAddressing::Physical => channel_state.req_id,
            crate::state::UdsAddressing::Functional => channel_state.transport.func_can_id,
        };
        let is_extended = match config.addressing {
            crate::state::UdsAddressing::Physical => channel_state.is_extended,
            crate::state::UdsAddressing::Functional => can_id > 0x7FF,
        };
        let mut transport = channel_state.transport.clone();
        transport.channel = channel;
        due.push(TesterPresentTransmission {
            channel,
            can_id,
            is_extended,
            is_fd: channel_state.is_fd,
            pdu: vec![
                0x3E,
                match config.subfunction {
                    crate::state::TesterPresentSubfunction::Standard => 0x00,
                    crate::state::TesterPresentSubfunction::SuppressPositiveResponse => 0x80,
                },
            ],
            transport,
        });
    }
    due
}

fn record_uds_request(stats: &SharedStats, channel: u8, can_id: u32, pdu: &[u8]) {
    let summary = crate::state::decode_uds_summary(pdu, true);
    let Ok(mut diagnostics) = stats.diagnostics.lock() else {
        stats.set_error(Some(
            "Unable to log UDS request: diagnostics state lock is poisoned.".to_string(),
        ));
        return;
    };
    diagnostics.push_log(UdsLogEntry {
        timestamp_sec: stats.elapsed_sec(),
        channel,
        is_request: true,
        can_id,
        pdu: pdu.to_vec(),
        summary,
    });
}

struct DtcCyclicTransmission {
    channel: u8,
    can_id: u32,
    is_extended: bool,
    is_fd: bool,
    pdu: Vec<u8>,
    transport: crate::cdd::CddTransportConfig,
}

struct DtcCyclicSchedule {
    config: crate::state::DtcCyclicConfig,
    next_send: Instant,
}

fn collect_due_dtc_cyclic(
    stats: &SharedStats,
    active_channels: [bool; 2],
    schedules: &mut [Option<DtcCyclicSchedule>; 2],
    now: Instant,
) -> Vec<DtcCyclicTransmission> {
    let Ok(diagnostics) = stats.diagnostics.lock() else {
        stats.set_error(Some(
            "Unable to read cyclic DTC settings: diagnostics state lock is poisoned."
                .to_string(),
        ));
        return Vec::new();
    };

    let mut due = Vec::new();
    for (index, channel) in [1, 2].into_iter().enumerate() {
        let Some(channel_state) = diagnostics.channel_state(channel) else {
            schedules[index] = None;
            continue;
        };
        let config = channel_state.dtc_state.dtc_cyclic.clone();
        if !active_channels[index] || !config.enabled {
            schedules[index] = None;
            continue;
        }

        let interval = Duration::from_millis(u64::from(config.interval_ms.max(1)));
        let is_due = match &schedules[index] {
            Some(schedule) if schedule.config == config => now >= schedule.next_send,
            _ => {
                schedules[index] = Some(DtcCyclicSchedule {
                    config: config.clone(),
                    next_send: now + interval,
                });
                false
            }
        };
        if !is_due {
            continue;
        }

        schedules[index] = Some(DtcCyclicSchedule {
            config,
            next_send: now + interval,
        });
        let can_id = match channel_state.uds_addressing {
            crate::state::UdsAddressing::Physical => channel_state.req_id,
            crate::state::UdsAddressing::Functional => channel_state.transport.func_can_id,
        };
        let is_extended = match channel_state.uds_addressing {
            crate::state::UdsAddressing::Physical => channel_state.is_extended,
            crate::state::UdsAddressing::Functional => can_id > 0x7FF,
        };
        let mut transport = channel_state.transport.clone();
        transport.channel = channel;
        due.push(DtcCyclicTransmission {
            channel,
            can_id,
            is_extended,
            is_fd: channel_state.is_fd,
            pdu: vec![0x19, 0x02, channel_state.dtc_state.filter_mask],
            transport,
        });
    }
    due
}

pub fn spawn_can_worker(cmd_rx: mpsc::UnboundedReceiver<WorkerCommand>, stats: Arc<SharedStats>) {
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

fn handle_rx_uds_check(
    channel: u8,
    id: u32,
    data: &[u8],
    isotp: &mut crate::isotp::IsoTpReassembler,
    stats: &SharedStats,
) -> Option<(u8, u32, bool, bool, Vec<u8>)> {
    let (matches_resp, req_id, is_ext, is_fd) = {
        let Ok(diag) = stats.diagnostics.lock() else {
            return None;
        };
        let Some(channel_diag) = diag.channel_state(channel) else {
            return None;
        };
        (
            channel_diag.resp_id == id,
            channel_diag.req_id,
            channel_diag.is_extended,
            channel_diag.is_fd,
        )
    };

    if !matches_resp {
        return None;
    }

    let is_first_frame = !data.is_empty() && ((data[0] & 0xF0) == 0x10);
    if let Some(pdu) = isotp.on_rx_frame(data) {
        let (_is_pos, summary) = crate::isotp::decode_uds_response_summary(&pdu);
        let is_clear = pdu.first() == Some(&0x54);
        let parsed_dtcinfo = if pdu.first() == Some(&0x59) {
            crate::uds_dtc::parser_19::parse_59_response(&pdu).ok()
        } else {
            None
        };
        if let Ok(mut diag) = stats.diagnostics.lock() {
            if let Some(channel_diag) = diag.channel_state_mut(channel) {
                channel_diag.record_response_feedback(&pdu);
            }
            diag.push_log(UdsLogEntry {
                timestamp_sec: stats.elapsed_sec(),
                channel,
                is_request: false,
                can_id: id,
                pdu,
                summary,
            });

            if is_clear {
                if let Some(channel_diag) = diag.channel_state_mut(channel) {
                    channel_diag.dtc_state.dtcs.clear();
                    channel_diag.dtc_state.last_updated = Some(Instant::now());
                }
            }
            if let Some(parsed) = parsed_dtcinfo {
                if let Some(channel_diag) = diag.channel_state_mut(channel) {
                    apply_dtc_information_response(channel_diag, parsed);
                }
            }
        }
    }

    if is_first_frame {
        Some((
            channel,
            req_id,
            is_ext,
            is_fd,
            vec![0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        ))
    } else {
        None
    }
}

fn build_dtc_record(
    raw: u32,
    status: u8,
    cdd_entries: &HashMap<u32, CddDtcEntry>,
) -> crate::state::DtcRecord {
    let formatted = format_dtc(raw);
    let cdd_entry = cdd_entries.get(&raw);
    crate::state::DtcRecord {
        raw_code: raw,
        formatted_code: formatted.display,
        ftb_description: formatted.ftb_description,
        cdd_description: cdd_entry.map(|entry| entry.description.clone()),
        status: DtcStatusMask(status),
        snapshots: Vec::new(),
        extended_data: Vec::new(),
    }
}

fn apply_dtc_information_response(
    channel: &mut ChannelDiagnosticsState,
    parsed: DtcInfoResponse,
) {
    let now = Instant::now();
    channel.dtc_state.last_updated = Some(now);
    match parsed {
        DtcInfoResponse::ReportDtcByStatusMask {
            availability_mask,
            entries,
        }
        | DtcInfoResponse::ReportSupportedDtc {
            availability_mask,
            entries,
        } => {
            channel.dtc_state.availability_mask = Some(availability_mask);
            channel.dtc_state.dtcs = entries
                .into_iter()
                .map(|entry| {
                    build_dtc_record(
                        entry.raw,
                        entry.status,
                        &channel.dtc_state.cdd_dtc_entries,
                    )
                })
                .collect();
        }
        DtcInfoResponse::ReportDtcSnapshotRecordByDtcNumber { raw, records, .. } => {
            if let Some(record) = channel
                .dtc_state
                .dtcs
                .iter_mut()
                .find(|record| record.raw_code == raw)
            {
                record.snapshots.extend(records.into_iter().map(|snapshot| crate::state::DtcSnapshotRecord {
                    record_number: snapshot.record_number,
                    num_dids: snapshot.num_dids,
                    data: snapshot.data,
                }));
            }
        }
        DtcInfoResponse::ReportExtendedDataRecordByDtcNumber { raw, records, .. } => {
            if let Some(record) = channel
                .dtc_state
                .dtcs
                .iter_mut()
                .find(|record| record.raw_code == raw)
            {
                record.extended_data.extend(records.into_iter().map(|extended| crate::state::DtcExtendedRecord {
                    record_number: extended.record_number,
                    data: extended.data,
                }));
            }
        }
    }
}

// =========================================================================
// 1. WINDOWS BACKEND: PEAK PCANBasic.dll + Inline CAN Error Rows + UDS
// =========================================================================
#[cfg(target_os = "windows")]
mod windows_pcan {
    use std::sync::{atomic::Ordering, Arc};
    use std::time::{Duration, Instant};

    use tokio::sync::mpsc;

    use super::{collect_due_dtc_cyclic, collect_due_tester_present, handle_rx_uds_check, record_uds_request};
    use crate::filter::{CanErrorDetail, TraceFrame};
    use crate::isotp::{build_isotp_tx_frames, IsoTpReassembler};
    use crate::pcan_basic as pcan;
    use crate::plin::{LinManager, LinReceivedMessage};
    use crate::state::{CanMessage, ChannelProtocol, SharedStats, WorkerCommand};
    use crate::tx_generator::fault::OutboundCanFrame;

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
        let mut lin_manager: Option<LinManager> = None;
        let mut lin1_hardware = None;
        let mut lin2_hardware = None;
        let mut isotp = IsoTpReassembler::default();
        let mut tester_present_schedules = [None, None];
        let mut dtc_cyclic_schedules = [None, None];

        loop {
            if ch1_open || ch2_open || lin1_hardware.is_some() || lin2_hardware.is_some() {
                if ch1_open {
                    poll_channel_fd(CH1_HANDLE, 1, &mut isotp, &stats);
                }
                if ch2_open {
                    poll_channel_fd(CH2_HANDLE, 2, &mut isotp, &stats);
                }
                if let Some(manager) = &lin_manager {
                    poll_lin_channels(manager, lin1_hardware, lin2_hardware, &stats);
                }

                let due_frames = stats
                    .tx_list
                    .lock()
                    .map(|mut g| g.collect_due_cyclic(Instant::now()))
                    .unwrap_or_default();

                for (ch, id, is_ext, is_fd, data) in due_frames {
                    let open_channels = [ch1_open, ch2_open];
                    let plan = stats.plan_outbound_tx(
                        OutboundCanFrame::new(ch, id, is_ext, is_fd, data).with_brs(true),
                        open_channels,
                    );
                    for tx in plan.frames {
                        if let Some(handle) = can_handle(tx.channel, ch1_open, ch2_open) {
                            send_fd_frame_tagged(
                                handle,
                                tx.channel,
                                tx.can_id,
                                tx.is_extended,
                                tx.is_fd,
                                tx.brs,
                                &tx.data,
                                &stats,
                                plan.fault_tagged,
                            );
                        }
                    }
                }

                let due_lin = stats
                    .lin_list
                    .lock()
                    .map(|mut g| g.collect_due_cyclic(Instant::now()))
                    .unwrap_or_default();
                for (ch, id, data) in due_lin {
                    stats.push_trace(TraceFrame::new_lin_frame(
                        stats.elapsed_sec(),
                        ch,
                        u32::from(id),
                        data,
                    ));
                    if ch == 1 {
                        stats.can1_tx.fetch_add(1, Ordering::Relaxed);
                    } else {
                        stats.can2_tx.fetch_add(1, Ordering::Relaxed);
                    }
                }

                let tester_present_requests = collect_due_tester_present(
                    &stats,
                    [ch1_open, ch2_open],
                    &mut tester_present_schedules,
                    Instant::now(),
                );
                for request in tester_present_requests {
                    if let Some(handle) = can_handle(request.channel, ch1_open, ch2_open) {
                        record_uds_request(&stats, request.channel, request.can_id, &request.pdu);
                        for frame in build_isotp_tx_frames(&request.pdu, &request.transport) {
                            send_fd_frame(
                                handle,
                                request.channel,
                                request.can_id,
                                request.is_extended,
                                request.is_fd,
                                request.transport.brs,
                                &frame,
                                &stats,
                            );
                        }
                    }
                }

                let dtc_cyclic_requests = collect_due_dtc_cyclic(
                    &stats,
                    [ch1_open, ch2_open],
                    &mut dtc_cyclic_schedules,
                    Instant::now(),
                );
                for request in dtc_cyclic_requests {
                    if let Some(handle) = can_handle(request.channel, ch1_open, ch2_open) {
                        record_uds_request(&stats, request.channel, request.can_id, &request.pdu);
                        for frame in build_isotp_tx_frames(&request.pdu, &request.transport) {
                            send_fd_frame(
                                handle,
                                request.channel,
                                request.can_id,
                                request.is_extended,
                                request.is_fd,
                                request.transport.brs,
                                &frame,
                                &stats,
                            );
                        }
                    }
                }

                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => {
                        match cmd {
                            WorkerCommand::StopMeasurement => {
                                if ch1_open { let _ = pcan::Uninitialize(CH1_HANDLE); }
                                if ch2_open { let _ = pcan::Uninitialize(CH2_HANDLE); }
                                ch1_open = false;
                                ch2_open = false;
                                lin1_hardware = None;
                                lin2_hardware = None;
                                lin_manager = None;
                                tester_present_schedules = [None, None];
                                dtc_cyclic_schedules = [None, None];
                                stats.is_running.store(false, Ordering::Relaxed);
                            }
                            WorkerCommand::SendTestFrame { channel } => {
                                if let Some(handle) = can_handle(channel, ch1_open, ch2_open) {
                                    let raw_id = if channel == 1 { 0x101 } else { 0x102 };
                                    let payload =
                                        [channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00];
                                    send_fd_frame(
                                        handle, channel, raw_id, false, true, true, &payload, &stats,
                                    );
                                } else {
                                    report_channel_not_can(channel, &stats);
                                }
                            }
                            WorkerCommand::SendCustomFrame { channel, id, is_extended, is_fd, brs, data } => {
                                let plan = stats.plan_outbound_tx(
                                    OutboundCanFrame::new(channel, id, is_extended, is_fd, data)
                                        .with_brs(brs),
                                    [ch1_open, ch2_open],
                                );
                                if plan.is_dropped() {
                                    continue;
                                }
                                for tx in plan.frames {
                                    if let Some(handle) =
                                        can_handle(tx.channel, ch1_open, ch2_open)
                                    {
                                        send_fd_frame_tagged(
                                            handle,
                                            tx.channel,
                                            tx.can_id,
                                            tx.is_extended,
                                            tx.is_fd,
                                            tx.brs,
                                            &tx.data,
                                            &stats,
                                            plan.fault_tagged,
                                        );
                                    } else {
                                        report_channel_not_can(tx.channel, &stats);
                                    }
                                }
                            }
                            WorkerCommand::SendUdsRequest { channel, req_id, is_extended, is_fd, brs, pdu, transport } => {
                                let Some(handle) = can_handle(channel, ch1_open, ch2_open) else {
                                    report_channel_not_can(channel, &stats);
                                    continue;
                                };
                                record_uds_request(&stats, channel, req_id, &pdu);
                                for seg in build_isotp_tx_frames(&pdu, &transport) {
                                    send_fd_frame(handle, channel, req_id, is_extended, is_fd, brs, &seg, &stats);
                                }
                            }
                            WorkerCommand::SendLinFrame {
                                channel,
                                frame_id,
                                length,
                                checksum_type: _,
                                data,
                            } => {
                                if stats.is_running.load(Ordering::Relaxed)
                                    && (channel == 1 || channel == 2)
                                {
                                    let frame_id = frame_id & 0x3F;
                                    let payload: Vec<u8> = data
                                        .into_iter()
                                        .take(length.min(8) as usize)
                                        .collect();
                                    stats.push_trace(TraceFrame::new_lin_frame(
                                        stats.elapsed_sec(),
                                        channel,
                                        u32::from(frame_id),
                                        payload.clone(),
                                    ));
                                    if channel == 1 {
                                        stats.can1_tx.fetch_add(1, Ordering::Relaxed);
                                    } else {
                                        stats.can2_tx.fetch_add(1, Ordering::Relaxed);
                                    }
                                } else {
                                    report_channel_not_lin(channel, &stats);
                                }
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
                    can1_protocol,
                    can2_protocol,
                    lin1_bitrate,
                    lin2_bitrate,
                    can1_arb_bitrate,
                    can1_data_bitrate,
                    can2_arb_bitrate,
                    can2_data_bitrate,
                } = cmd
                {
                    if !can1_enabled && !can2_enabled {
                        continue;
                    }

                    stats.reset_counters();

                    if can1_enabled && can1_protocol == ChannelProtocol::Can {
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

                    if can2_enabled && can2_protocol == ChannelProtocol::Can {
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
                    stats.bus_stats.lock().unwrap().reset_all();
                    if can1_enabled && can1_protocol == ChannelProtocol::Can {
                        stats
                            .bus_stats
                            .lock()
                            .unwrap()
                            .channel_mut(0)
                            .unwrap()
                            .set_bitrates(can1_arb_bitrate, can1_data_bitrate);
                    }
                    if can2_enabled && can2_protocol == ChannelProtocol::Can {
                        stats
                            .bus_stats
                            .lock()
                            .unwrap()
                            .channel_mut(1)
                            .unwrap()
                            .set_bitrates(can2_arb_bitrate, can2_data_bitrate);
                    }

                    if (can1_enabled && can1_protocol == ChannelProtocol::Lin)
                        || (can2_enabled && can2_protocol == ChannelProtocol::Lin)
                    {
                        match LinManager::new() {
                            Ok(manager) => lin_manager = Some(manager),
                            Err(error) => stats.set_error(Some(error)),
                        }
                    }

                    if let Some(manager) = lin_manager.as_mut() {
                        if can1_enabled && can1_protocol == ChannelProtocol::Lin {
                            match manager.connect_channel(1, lin1_bitrate) {
                                Ok(hardware) => lin1_hardware = Some(hardware),
                                Err(error) => stats.set_error(Some(error)),
                            }
                        }
                        if can2_enabled && can2_protocol == ChannelProtocol::Lin {
                            match manager.connect_channel(2, lin2_bitrate) {
                                Ok(hardware) => lin2_hardware = Some(hardware),
                                Err(error) => stats.set_error(Some(error)),
                            }
                        }
                    }

                    if ch1_open || ch2_open || lin1_hardware.is_some() || lin2_hardware.is_some() {
                        stats.reset_env_vars_on_restart();
                        stats.is_running.store(true, Ordering::Relaxed);
                    } else {
                        lin_manager = None;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn can_handle(channel: u8, ch1_open: bool, ch2_open: bool) -> Option<u16> {
        match channel {
            1 if ch1_open => Some(CH1_HANDLE),
            2 if ch2_open => Some(CH2_HANDLE),
            _ => None,
        }
    }

fn report_channel_not_can(channel: u8, stats: &SharedStats) {
    stats.set_error(Some(format!(
        "Channel {channel} is not active in CAN mode; CAN transmission is unavailable."
    )));
}

fn report_channel_not_lin(channel: u8, stats: &SharedStats) {
    stats.set_error(Some(format!(
        "Channel {channel} is not active in LIN mode; LIN transmission is unavailable."
    )));
}

    fn poll_lin_channels(
        manager: &LinManager,
        channel1_hardware: Option<u16>,
        channel2_hardware: Option<u16>,
        stats: &SharedStats,
    ) {
        for _ in 0..256 {
            let message: LinReceivedMessage = match manager.read() {
                Ok(Some(message)) => message,
                Ok(None) => break,
                Err(error) => {
                    stats.set_error(Some(error));
                    break;
                }
            };
            if message.message_type != 0 {
                continue;
            }

            let channel = if Some(message.hardware) == channel1_hardware {
                1
            } else if Some(message.hardware) == channel2_hardware {
                2
            } else {
                continue;
            };
            let data = message.data[..usize::from(message.length.min(8))].to_vec();
            if channel == 1 {
                stats.can1_rx.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.can2_rx.fetch_add(1, Ordering::Relaxed);
            }
            stats.push_trace(TraceFrame::new_lin_frame(
                stats.elapsed_sec(),
                channel,
                u32::from(message.frame_id & 0x3F),
                data,
            ));
        }
    }

    fn poll_channel_fd(
        handle: u16,
        channel: u8,
        isotp: &mut IsoTpReassembler,
        stats: &SharedStats,
    ) {
        while let Ok((msg, _timestamp)) = pcan::ReadFD(handle) {
            let is_err_frame = (msg.MSGTYPE & pcan::PCAN_MESSAGE_ERRFRAME as u8) != 0;
            if is_err_frame {
                stats.push_trace(TraceFrame::new_error(
                    stats.elapsed_sec(),
                    channel,
                    true,
                    CanErrorDetail {
                        ecc: "100000101xxxxx".to_string(),
                        code: "Stuff / Bus Error Frame".to_string(),
                        position: "5".to_string(),
                        related_id: Some(msg.ID),
                        related_dlc: Some(dlc_to_len(msg.DLC)),
                        related_data: None,
                    },
                ));
                continue;
            }

            let is_extended = (msg.MSGTYPE & pcan::PCAN_MESSAGE_EXTENDED as u8) != 0;
            let is_fd = (msg.MSGTYPE & pcan::PCAN_MESSAGE_FD as u8) != 0;
            let len = dlc_to_len(msg.DLC);
            let payload = msg.DATA[..len].to_vec();
            if let Err(error) = stats.publish_script_message(CanMessage {
                id: msg.ID,
                dlc: len,
                data: payload.clone(),
                channel,
            }) {
                stats.set_error(Some(error));
            }

            if channel == 1 {
                stats.can1_rx.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.can2_rx.fetch_add(1, Ordering::Relaxed);
            }

            if let Some((fc_ch, fc_id, fc_ext, fc_fd, fc_data)) =
                handle_rx_uds_check(channel, msg.ID, &payload, isotp, stats)
            {
                let fc_handle = if fc_ch == 1 { CH1_HANDLE } else { CH2_HANDLE };
                send_fd_frame(fc_handle, fc_ch, fc_id, fc_ext, fc_fd, true, &fc_data, stats);
            }
            stats.push_trace(TraceFrame::new_can_frame(
                stats.elapsed_sec(),
                channel,
                msg.ID,
                is_extended,
                is_fd,
                true,
                payload,
            ));
            let ts_us = (stats.elapsed_sec() * 1_000_000.0) as u64;
            if let Ok(mut bs) = stats.bus_stats.lock() {
                if let Some(ch) = bs.channel_mut((channel as usize).saturating_sub(1)) {
                    ch.record_frame(msg.ID, is_extended, is_fd, false, len, ts_us, false);
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn send_fd_frame(
        handle: u16,
        channel: u8,
        id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        data: &[u8],
        stats: &SharedStats,
    ) {
        send_fd_frame_tagged(
            handle,
            channel,
            id,
            is_extended,
            is_fd,
            brs,
            data,
            stats,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn send_fd_frame_tagged(
        handle: u16,
        channel: u8,
        id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        data: &[u8],
        stats: &SharedStats,
        fault_tagged: bool,
    ) {
        let mut msg: pcan::TPCANMsgFD = unsafe { std::mem::zeroed() };
        msg.ID = id;
        msg.DLC = len_to_dlc(data.len());
        let mut msg_type = 0u8;
        if is_extended {
            msg_type |= pcan::PCAN_MESSAGE_EXTENDED as u8;
        }
        if is_fd {
            msg_type |= pcan::PCAN_MESSAGE_FD as u8;
            if brs {
                msg_type |= pcan::PCAN_MESSAGE_BRS as u8;
            }
        }
        msg.MSGTYPE = msg_type;
        let copy_len = data.len().min(64);
        msg.DATA[..copy_len].copy_from_slice(&data[..copy_len]);
        match pcan::WriteFD(handle, &mut msg) {
            Ok(()) => {
                if channel == 1 {
                    stats.can1_tx.fetch_add(1, Ordering::Relaxed);
                } else {
                    stats.can2_tx.fetch_add(1, Ordering::Relaxed);
                }
                stats.push_trace(
                    TraceFrame::new_can_frame(
                        stats.elapsed_sec(),
                        channel,
                        id,
                        is_extended,
                        is_fd,
                        false,
                        data[..copy_len].to_vec(),
                    )
                    .with_fault_tag(fault_tagged),
                );
                let ts_us = (stats.elapsed_sec() * 1_000_000.0) as u64;
                if let Ok(mut bs) = stats.bus_stats.lock() {
                    if let Some(ch) = bs.channel_mut((channel as usize).saturating_sub(1)) {
                        ch.record_frame(
                            id,
                            is_extended,
                            is_fd,
                            brs,
                            copy_len,
                            ts_us,
                            false,
                        );
                    }
                }
            }
            Err(status) => {
                let (ecc, code, pos) = decode_pcan_error(status);
                stats.push_trace(TraceFrame::new_error(
                    stats.elapsed_sec(),
                    channel,
                    false,
                    CanErrorDetail {
                        ecc,
                        code,
                        position: pos,
                        related_id: Some(id),
                        related_dlc: Some(copy_len),
                        related_data: Some(data[..copy_len].to_vec()),
                    },
                ));
                let ts_us = (stats.elapsed_sec() * 1_000_000.0) as u64;
                if let Ok(mut bs) = stats.bus_stats.lock() {
                    if let Some(ch) = bs.channel_mut((channel as usize).saturating_sub(1)) {
                        ch.record_frame(
                            id,
                            is_extended,
                            is_fd,
                            brs,
                            copy_len,
                            ts_us,
                            true,
                        );
                    }
                }
            }
        }
    }
    fn decode_pcan_error(status: u32) -> (String, String, String) {
        match status {
            x if (x & pcan::PCAN_ERROR_BUSOFF) != 0 => (
                "11000000xxxxx".to_string(),
                "Bus Off (No ACK / Shorted Bus)".to_string(),
                "68".to_string(),
            ),
            x if (x & pcan::PCAN_ERROR_BUSHEAVY) != 0 => (
                "11000000xxxxx".to_string(),
                "Bit / Stuff Error (Bus Heavy)".to_string(),
                "68".to_string(),
            ),
            x if (x & pcan::PCAN_ERROR_BUSLIGHT) != 0 => (
                "100000101xxxxx".to_string(),
                "ACK / Form Error (Bus Warning)".to_string(),
                "5".to_string(),
            ),
            _ => (
                format!("0x{status:04X}"),
                format!("TX / Bus Error (0x{status:X})"),
                "-".to_string(),
            ),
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
// 2. MACOS / LINUX BACKEND: Uses automotive crate + Inline Errors + UDS
// =========================================================================
#[cfg(not(target_os = "windows"))]
mod unix_automotive {
    use super::{collect_due_dtc_cyclic, collect_due_tester_present, handle_rx_uds_check, record_uds_request};
    use crate::filter::{CanErrorDetail, TraceFrame};
    use crate::isotp::{build_isotp_tx_frames, IsoTpReassembler};
    use crate::state::CanMessage;
    use crate::state::{ChannelProtocol, SharedStats, WorkerCommand};
    use crate::tx_generator::fault::OutboundCanFrame;
    use automotive::{
        adapters::get_adapter,
        can::{AsyncCanAdapter, Frame, Identifier},
    };
    use std::sync::{atomic::Ordering, Arc};
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc;
    pub async fn automotive_worker_loop(
        mut cmd_rx: mpsc::UnboundedReceiver<WorkerCommand>,
        stats: Arc<SharedStats>,
    ) {
        let mut active_adapter: Option<AsyncCanAdapter> = None;
        let mut active_channels = [false, false];
        let mut isotp = IsoTpReassembler::default();
        let mut tester_present_schedules = [None, None];
        let mut dtc_cyclic_schedules = [None, None];
        loop {
            if let Some(adapter) = active_adapter.as_mut() {
                let due_frames = stats
                    .tx_list
                    .lock()
                    .map(|mut g| g.collect_due_cyclic(Instant::now()))
                    .unwrap_or_default();
                for (ch, id, is_ext, is_fd, data) in due_frames {
                    let plan = stats.plan_outbound_tx(
                        OutboundCanFrame::new(ch, id, is_ext, is_fd, data).with_brs(true),
                        active_channels,
                    );
                    for tx in plan.frames {
                        if !active_channels[(tx.channel.clamp(1, 2) - 1) as usize] {
                            continue;
                        }
                        send_unix_frame_tagged(
                            adapter,
                            tx.channel,
                            tx.can_id,
                            tx.is_extended,
                            tx.is_fd,
                            tx.brs,
                            &tx.data,
                            &stats,
                            plan.fault_tagged,
                        )
                        .await;
                    }
                }

                let due_lin = stats
                    .lin_list
                    .lock()
                    .map(|mut g| g.collect_due_cyclic(Instant::now()))
                    .unwrap_or_default();
                for (ch, id, data) in due_lin {
                    stats.push_trace(TraceFrame::new_lin_frame(
                        stats.elapsed_sec(),
                        ch,
                        u32::from(id),
                        data,
                    ));
                    if ch == 1 {
                        stats.can1_tx.fetch_add(1, Ordering::Relaxed);
                    } else {
                        stats.can2_tx.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let tester_present_requests = collect_due_tester_present(
                    &stats,
                    active_channels,
                    &mut tester_present_schedules,
                    Instant::now(),
                );
                for request in tester_present_requests {
                    record_uds_request(&stats, request.channel, request.can_id, &request.pdu);
                    for frame in build_isotp_tx_frames(&request.pdu, &request.transport) {
                        send_unix_frame(
                            adapter,
                            request.channel,
                            request.can_id,
                            request.is_extended,
                            request.is_fd,
                            request.transport.brs,
                            &frame,
                            &stats,
                        )
                        .await;
                    }
                }

                let dtc_cyclic_requests = collect_due_dtc_cyclic(
                    &stats,
                    active_channels,
                    &mut dtc_cyclic_schedules,
                    Instant::now(),
                );
                for request in dtc_cyclic_requests {
                    record_uds_request(&stats, request.channel, request.can_id, &request.pdu);
                    for frame in build_isotp_tx_frames(&request.pdu, &request.transport) {
                        send_unix_frame(
                            adapter,
                            request.channel,
                            request.can_id,
                            request.is_extended,
                            request.is_fd,
                            request.transport.brs,
                            &frame,
                            &stats,
                        )
                        .await;
                    }
                }

                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => {
                        match cmd {
                            WorkerCommand::StopMeasurement => {
                                active_adapter = None;
                                active_channels = [false, false];
                                tester_present_schedules = [None, None];
                                dtc_cyclic_schedules = [None, None];
                                stats.is_running.store(false, Ordering::Relaxed);
                            }
                            WorkerCommand::SendTestFrame { channel } => {
                                let raw_id = if channel == 1 { 0x101 } else { 0x102 };
                                let payload = [channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00];
                                send_unix_frame(adapter, channel, raw_id, false, true, true, &payload, &stats).await;
                            }
                            WorkerCommand::SendCustomFrame { channel, id, is_extended, is_fd, brs, data } => {
                                let plan = stats.plan_outbound_tx(
                                    OutboundCanFrame::new(channel, id, is_extended, is_fd, data)
                                        .with_brs(brs),
                                    active_channels,
                                );
                                for tx in plan.frames {
                                    if !active_channels[(tx.channel.clamp(1, 2) - 1) as usize] {
                                        continue;
                                    }
                                    send_unix_frame_tagged(
                                        adapter,
                                        tx.channel,
                                        tx.can_id,
                                        tx.is_extended,
                                        tx.is_fd,
                                        tx.brs,
                                        &tx.data,
                                        &stats,
                                        plan.fault_tagged,
                                    )
                                    .await;
                                }
                            }
                            WorkerCommand::SendUdsRequest { channel, req_id, is_extended, is_fd, brs, pdu, transport } => {
                                record_uds_request(&stats, channel, req_id, &pdu);
                                for seg in build_isotp_tx_frames(&pdu, &transport) {
                                    send_unix_frame(adapter, channel, req_id, is_extended, is_fd, brs, &seg, &stats).await;
                                }
                            }
                            WorkerCommand::SendLinFrame {
                                channel,
                                frame_id,
                                length,
                                checksum_type: _,
                                data,
                            } => {
                                if stats.is_running.load(Ordering::Relaxed)
                                    && (channel == 1 || channel == 2)
                                {
                                    let frame_id = frame_id & 0x3F;
                                    let payload: Vec<u8> = data
                                        .into_iter()
                                        .take(length.min(8) as usize)
                                        .collect();
                                    stats.push_trace(TraceFrame::new_lin_frame(
                                        stats.elapsed_sec(),
                                        channel,
                                        u32::from(frame_id),
                                        payload.clone(),
                                    ));
                                    if channel == 1 {
                                        stats.can1_tx.fetch_add(1, Ordering::Relaxed);
                                    } else {
                                        stats.can2_tx.fetch_add(1, Ordering::Relaxed);
                                    }
                                } else {
                                    report_channel_not_lin(channel, &stats);
                                }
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
                                    let payload = frame.data().to_vec();
                                    let payload_len = payload.len();
                                    let is_fd = frame.is_fd();
                                    if let Err(error) = stats.publish_script_message(CanMessage {
                                        id,
                                        dlc: payload.len(),
                                        data: payload.clone(),
                                        channel: 1,
                                    }) {
                                        stats.set_error(Some(error));
                                    }
                                    if let Some((fc_ch, fc_id, fc_ext, fc_fd, fc_data)) =
                                    handle_rx_uds_check(1, id, &payload, &mut isotp, &stats)
                                    {
                                        send_unix_frame(adapter, fc_ch, fc_id, fc_ext, fc_fd, true, &fc_data, &stats).await;
                                    }
                                    stats.push_trace(TraceFrame::new_can_frame(
                                    ts,
                                    1,
                                    id,
                                    is_extended,
                                    is_fd,
                                    true,
                                    payload,
                                    ));
                                    let ts_us = (ts * 1_000_000.0) as u64;
                                    let brs = match frame.content() {
                                        automotive::can::FrameContent::Fd { brs, .. } => *brs,
                                        _ => false,
                                    };
                                    if let Ok(mut bs) = stats.bus_stats.lock() {
                                        if let Some(ch) = bs.channel_mut(0) {
                                            ch.record_frame(
                                                id,
                                                is_extended,
                                                is_fd,
                                                brs,
                                                payload_len,
                                                ts_us,
                                                false,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if let Some(cmd) = cmd_rx.recv().await {
                if let WorkerCommand::StartMeasurement {
                    can1_enabled,
                    can2_enabled,
                    can1_protocol,
                    can2_protocol,
                    lin1_bitrate,
                    lin2_bitrate,
                    can1_arb_bitrate,
                    can1_data_bitrate,
                    can2_arb_bitrate,
                    can2_data_bitrate,
                } = cmd
                {
                    if !can1_enabled && !can2_enabled {
                        continue;
                    }
                    if (can1_enabled && can1_protocol == ChannelProtocol::Lin)
                        || (can2_enabled && can2_protocol == ChannelProtocol::Lin)
                    {
                        let requested_lin_channels = [
                            (
                                can1_enabled && can1_protocol == ChannelProtocol::Lin,
                                1,
                                lin1_bitrate,
                            ),
                            (
                                can2_enabled && can2_protocol == ChannelProtocol::Lin,
                                2,
                                lin2_bitrate,
                            ),
                        ]
                        .into_iter()
                        .filter(|(enabled, _, _)| *enabled)
                        .map(|(_, channel, bitrate)| format!("Ch {channel}: {bitrate} bit/s"))
                        .collect::<Vec<_>>()
                        .join(", ");
                        stats.set_error(Some(
                            format!(
                                "LIN capture ({requested_lin_channels}) is available only on Windows with the PEAK LIN driver and PLinApi.dll."
                            ),
                        ));
                        continue;
                    }
                    match get_adapter() {
                        Ok(adapter) => {
                            stats.reset_counters();
                            stats.reset_env_vars_on_restart();
                            stats.is_running.store(true, Ordering::Relaxed);
                            active_channels = [can1_enabled, can2_enabled];
                            tester_present_schedules = [None, None];
                            active_adapter = Some(adapter);
                            stats.bus_stats.lock().unwrap().reset_all();
                            if can1_enabled && can1_protocol == ChannelProtocol::Can {
                                stats
                                    .bus_stats
                                    .lock()
                                    .unwrap()
                                    .channel_mut(0)
                                    .unwrap()
                                    .set_bitrates(can1_arb_bitrate, can1_data_bitrate);
                            }
                            if can2_enabled && can2_protocol == ChannelProtocol::Can {
                                stats
                                    .bus_stats
                                    .lock()
                                    .unwrap()
                                    .channel_mut(1)
                                    .unwrap()
                                    .set_bitrates(can2_arb_bitrate, can2_data_bitrate);
                            }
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
fn report_channel_not_lin(channel: u8, stats: &SharedStats) {
        stats.set_error(Some(format!(
            "Channel {channel} is not active in LIN mode; LIN transmission is unavailable."
        )));
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_unix_frame(
        adapter: &mut AsyncCanAdapter,
        channel: u8,
        raw_id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        payload: &[u8],
        stats: &SharedStats,
    ) {
        send_unix_frame_tagged(
            adapter,
            channel,
            raw_id,
            is_extended,
            is_fd,
            brs,
            payload,
            stats,
            false,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_unix_frame_tagged(
        adapter: &mut AsyncCanAdapter,
        channel: u8,
        raw_id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        payload: &[u8],
        stats: &SharedStats,
        fault_tagged: bool,
    ) {
        let ident = if is_extended {
            Identifier::extended(raw_id)
        } else {
            Identifier::standard(raw_id)
        };
        let Ok(id) = ident else { return };
        let Ok(frame) = Frame::builder(id).fd(is_fd).brs(brs).data(payload).build() else {
            return;
        };
        match adapter.send(&frame).await {
            Ok(()) => {
                if channel == 1 {
                    stats.can1_tx.fetch_add(1, Ordering::Relaxed);
                } else {
                    stats.can2_tx.fetch_add(1, Ordering::Relaxed);
                }
                stats.push_trace(
                    TraceFrame::new_can_frame(
                        stats.elapsed_sec(),
                        channel,
                        raw_id,
                        is_extended,
                        is_fd,
                        false,
                        payload.to_vec(),
                    )
                    .with_fault_tag(fault_tagged),
                );
                let ts_us = (stats.elapsed_sec() * 1_000_000.0) as u64;
                if let Ok(mut bs) = stats.bus_stats.lock() {
                    if let Some(ch) = bs.channel_mut((channel as usize).saturating_sub(1)) {
                        ch.record_frame(
                            raw_id,
                            is_extended,
                            is_fd,
                            brs,
                            payload.len(),
                            ts_us,
                            false,
                        );
                    }
                }
            }
            Err(err) => {
                stats.push_trace(TraceFrame::new_error(
                    stats.elapsed_sec(),
                    channel,
                    false,
                    CanErrorDetail {
                        ecc: "11000000xxxxx".to_string(),
                        code: format!("Bit / ACK Error ({err:?})"),
                        position: "68".to_string(),
                        related_id: Some(raw_id),
                        related_dlc: Some(payload.len()),
                        related_data: Some(payload.to_vec()),
                    },
                ));
                let ts_us = (stats.elapsed_sec() * 1_000_000.0) as u64;
                if let Ok(mut bs) = stats.bus_stats.lock() {
                    if let Some(ch) = bs.channel_mut((channel as usize).saturating_sub(1)) {
                        ch.record_frame(
                            raw_id,
                            is_extended,
                            is_fd,
                            brs,
                            payload.len(),
                            ts_us,
                            true,
                        );
                    }
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::state::{DtcCyclicConfig, TesterPresentConfig, TesterPresentSubfunction, UdsAddressing};

        #[test]
        fn tester_present_waits_for_interval_and_uses_configured_target_and_payload() {
            let stats = SharedStats::default();
            {
                let mut diagnostics = stats.diagnostics.lock().unwrap();
                let channel = diagnostics.channel_state_mut(1).unwrap();
                channel.tester_present = TesterPresentConfig {
                    enabled: true,
                    interval_ms: 2_000,
                    ..Default::default()
                };
            }

            let start = Instant::now();
            let mut schedules = [None, None];
            assert!(
                collect_due_tester_present(&stats, [true, false], &mut schedules, start).is_empty()
            );
            assert!(collect_due_tester_present(
                &stats,
                [true, false],
                &mut schedules,
                start + Duration::from_millis(1_999)
            )
            .is_empty());

            let due = collect_due_tester_present(
                &stats,
                [true, false],
                &mut schedules,
                start + Duration::from_secs(2),
            );
            assert_eq!(due.len(), 1);
            assert_eq!(due[0].channel, 1);
            assert_eq!(due[0].can_id, 0x7E0);
            assert_eq!(due[0].pdu, [0x3E, 0x00]);

            {
                let mut diagnostics = stats.diagnostics.lock().unwrap();
                let channel = diagnostics.channel_state_mut(1).unwrap();
                channel.transport.func_can_id = 0x7DF;
                channel.tester_present.addressing = UdsAddressing::Functional;
                channel.tester_present.subfunction =
                    TesterPresentSubfunction::SuppressPositiveResponse;
            }
            let changed_at = start + Duration::from_secs(2);
            assert!(
                collect_due_tester_present(&stats, [true, false], &mut schedules, changed_at)
                    .is_empty()
            );
            let due = collect_due_tester_present(
                &stats,
                [true, false],
                &mut schedules,
                changed_at + Duration::from_secs(2),
            );
            assert_eq!(due.len(), 1);
            assert_eq!(due[0].can_id, 0x7DF);
            assert_eq!(due[0].pdu, [0x3E, 0x80]);
        }

        #[test]
        fn tester_present_is_not_scheduled_when_disabled_or_channel_is_inactive() {
            let stats = SharedStats::default();
            let mut schedules = [None, None];
            let now = Instant::now();
            assert!(
                collect_due_tester_present(&stats, [true, false], &mut schedules, now).is_empty()
            );

            {
                let mut diagnostics = stats.diagnostics.lock().unwrap();
                diagnostics
                    .channel_state_mut(1)
                    .unwrap()
                    .tester_present
                    .enabled = true;
            }
            assert!(
                collect_due_tester_present(&stats, [false, false], &mut schedules, now).is_empty()
            );
            assert!(schedules[0].is_none());
        }

        #[test]
        fn uds_59_response_populates_per_channel_dtc_state() {
            let stats = SharedStats::default();
            {
                let mut diag = stats.diagnostics.lock().unwrap();
                let channel = diag.channel_state_mut(1).unwrap();
                channel.resp_id = 0x7E8;
            }
            let mut isotp = IsoTpReassembler::default();
            let pdu = [0x59, 0x02, 0xFF, 0x01, 0x23, 0x13, 0x09];
            let mut frame = vec![0x07];
            frame.extend_from_slice(&pdu);
            let _ = super::super::handle_rx_uds_check(1, 0x7E8, &frame, &mut isotp, &stats);

            let diag = stats.diagnostics.lock().unwrap();
            let state = diag.channel_state(1).unwrap();
            assert_eq!(state.dtc_state.availability_mask, Some(0xFF));
            assert_eq!(state.dtc_state.dtcs.len(), 1);
            assert_eq!(state.dtc_state.dtcs[0].raw_code, 0x012313);
            assert_eq!(state.dtc_state.dtcs[0].formatted_code, "P0123-13");
            assert_eq!(state.dtc_state.dtcs[0].ftb_description, "Circuit Open");
            assert!(state.dtc_state.dtcs[0].status.test_failed());
            assert!(state.dtc_state.dtcs[0].status.confirmed_dtc());
            assert!(!state.dtc_state.dtcs[0].status.pending_dtc());
            assert!(state.dtc_state.dtcs[0].cdd_description.is_none());
            assert!(state.dtc_state.last_updated.is_some());
        }

        #[test]
        fn uds_54_response_clears_dtc_state() {
            let stats = SharedStats::default();
            {
                let mut diag = stats.diagnostics.lock().unwrap();
                let channel = diag.channel_state_mut(1).unwrap();
                channel.resp_id = 0x7E8;
            }
            let mut isotp = IsoTpReassembler::default();
            let present = [
                0x59, 0x02, 0xFF, 0x01, 0x23, 0x13, 0x09, 0x00, 0x10, 0x05, 0x04,
            ];
            let mut present_frame = vec![0x07];
            present_frame.extend_from_slice(&present);
            let _ = super::super::handle_rx_uds_check(1, 0x7E8, &present_frame, &mut isotp, &stats);
            {
                let diag = stats.diagnostics.lock().unwrap();
                assert!(!diag.channel_state(1).unwrap().dtc_state.dtcs.is_empty());
            }
            let cleared = [0x54, 0xFF, 0xFF, 0xFF];
            let mut cleared_frame = vec![0x04];
            cleared_frame.extend_from_slice(&cleared);
            let _ = super::super::handle_rx_uds_check(1, 0x7E8, &cleared_frame, &mut isotp, &stats);

            let diag = stats.diagnostics.lock().unwrap();
            let state = diag.channel_state(1).unwrap();
            assert!(state.dtc_state.dtcs.is_empty());
            assert!(state.dtc_state.last_updated.is_some());
        }

        #[test]
        fn uds_response_on_wrong_response_id_is_ignored() {
            let stats = SharedStats::default();
            let mut isotp = IsoTpReassembler::default();
            let pdu = [0x59, 0x02, 0xFF, 0x01, 0x23, 0x13, 0x09];
            let mut frame = vec![0x07];
            frame.extend_from_slice(&pdu);
            let _ = super::super::handle_rx_uds_check(1, 0x7E9, &frame, &mut isotp, &stats);

            let diag = stats.diagnostics.lock().unwrap();
            assert!(diag.channel_state(1).unwrap().dtc_state.dtcs.is_empty());
        }

        #[test]
        fn cyclic_dtc_collector_fires_after_interval_and_uses_channel_transport() {
            let stats = SharedStats::default();
            {
                let mut diagnostics = stats.diagnostics.lock().unwrap();
                let channel = diagnostics.channel_state_mut(1).unwrap();
                channel.dtc_state.dtc_cyclic = DtcCyclicConfig {
                    enabled: true,
                    interval_ms: 500,
                };
            }

            let start = Instant::now();
            let mut schedules = [None, None];
            assert!(
                collect_due_dtc_cyclic(&stats, [true, false], &mut schedules, start).is_empty()
            );
            let due = collect_due_dtc_cyclic(
                &stats,
                [true, false],
                &mut schedules,
                start + Duration::from_millis(500),
            );
            assert_eq!(due.len(), 1);
            assert_eq!(due[0].channel, 1);
            assert_eq!(due[0].pdu, [0x19, 0x02, 0xFF]);
            assert_eq!(due[0].can_id, 0x7E0);
        }

        #[test]
        fn cyclic_dtc_collector_respects_functional_addressing() {
            let stats = SharedStats::default();
            {
                let mut diagnostics = stats.diagnostics.lock().unwrap();
                let channel = diagnostics.channel_state_mut(1).unwrap();
                channel.uds_addressing = UdsAddressing::Functional;
                channel.dtc_state.dtc_cyclic = DtcCyclicConfig {
                    enabled: true,
                    interval_ms: 100,
                };
            }

            let start = Instant::now();
            let mut schedules = [None, None];
            let _ = collect_due_dtc_cyclic(
                &stats,
                [true, false],
                &mut schedules,
                start,
            );
            let due = collect_due_dtc_cyclic(
                &stats,
                [true, false],
                &mut schedules,
                start + Duration::from_millis(100),
            );
            assert_eq!(due.len(), 1);
            assert_eq!(due[0].can_id, 0x7DF);
        }

        #[test]
        fn cyclic_dtc_collector_skips_when_disabled_or_channel_inactive() {
            let stats = SharedStats::default();
            let mut schedules = [None, None];
            let now = Instant::now();
            assert!(
                collect_due_dtc_cyclic(&stats, [true, false], &mut schedules, now).is_empty()
            );

            {
                let mut diagnostics = stats.diagnostics.lock().unwrap();
                diagnostics
                    .channel_state_mut(1)
                    .unwrap()
                    .dtc_state
                    .dtc_cyclic
                    .enabled = true;
            }
            assert!(
                collect_due_dtc_cyclic(&stats, [false, false], &mut schedules, now).is_empty()
            );
            assert!(schedules[0].is_none());
        }
    }
}
