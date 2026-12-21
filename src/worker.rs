use std::sync::{atomic::Ordering, Arc};
use std::time::Duration;

use automotive::{
    adapters::get_adapter,
    can::{AsyncCanAdapter, Frame, Identifier},
};
use tokio::sync::mpsc;

use crate::state::{SharedStats, WorkerCommand};

/// Spawns the dedicated OS thread running the multi-threaded Tokio CAN runtime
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
                        // TODO: Push `frames` into your CAN Trace ring buffer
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

async fn send_test_frame(adapter: &mut AsyncCanAdapter, channel: u8, stats: &SharedStats) {
    let raw_id = if channel == 1 { 0x101 } else { 0x102 };
    let Ok(id) = Identifier::standard(raw_id) else {
        return;
    };
    let Ok(frame) = Frame::builder(id)
        .data(&[channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00])
        .build()
    else {
        return;
    };

    if adapter.send(&frame).await.is_ok() {
        if channel == 1 {
            stats.can1_tx.fetch_add(1, Ordering::Relaxed);
        } else {
            stats.can2_tx.fetch_add(1, Ordering::Relaxed);
        }
    }
}
