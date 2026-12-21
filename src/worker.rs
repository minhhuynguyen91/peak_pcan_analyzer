use std::sync::{atomic::Ordering, Arc};
use std::time::Duration;

use automotive::{
    adapters::get_adapter,
    can::{AsyncCanAdapter, Frame, Identifier},
};
use tokio::sync::mpsc;

use crate::filter::TraceFrame;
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
        rt.block_on(pcan_worker_loop(cmd_rx, stats));
    });
}

async fn pcan_worker_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<WorkerCommand>,
    stats: Arc<SharedStats>,
) {
    let mut active_adapter: Option<AsyncCanAdapter> = None;

    loop {
        if let Some(adapter) = active_adapter.as_mut() {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        WorkerCommand::StopMeasurement => {
                            active_adapter = None;
                            stats.is_running.store(false, Ordering::Relaxed);
                        }
                        WorkerCommand::SendTestFrame { channel } => {
                            send_test_frame(adapter, channel, &stats).await;
                        }
                        WorkerCommand::StartMeasurement { .. } => {}
                    }
                }
                    frames = adapter.recv_for(Duration::from_millis(20)) => {
                    if !frames.is_empty() {
                        stats.can1_rx.fetch_add(frames.len() as u64, Ordering::Relaxed);
                        let ts = stats.elapsed_sec();
                        for frame in frames {
                            if let Some(ident) = frame.id() {
                                let (id, is_extended) = extract_id(&ident);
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
                            "Could not open PCAN-USB Pro FD ({err:?}). Verify USB connection and drivers."
                        )));
                    }
                }
            }
        } else {
            break;
        }
    }
}

fn extract_id(id: &Identifier) -> (u32, bool) {
    match *id {
        Identifier::Standard(std_id) => (std_id.as_raw() as u32, false),
        Identifier::Extended(ext_id) => (ext_id.as_raw(), true),
    }
}

async fn send_test_frame(adapter: &mut AsyncCanAdapter, channel: u8, stats: &SharedStats) {
    let raw_id: u32 = if channel == 1 { 0x101 } else { 0x102 };
    let payload = [channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00];

    let Ok(id) = Identifier::standard(raw_id) else {
        return;
    };
    let Ok(frame) = Frame::builder(id).data(&payload).build() else {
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
            is_extended: false,
            is_rx: false,
            data: payload.to_vec(),
        });
    }
}
