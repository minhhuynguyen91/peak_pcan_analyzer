mod statusbar;
mod toolbar;
mod trace;
mod workspace;

use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, Instant};

use eframe::egui;
use tokio::sync::mpsc;

use crate::dbc::DbcDatabase;
use crate::filter::AnalysisFilter;
use crate::state::{SharedStats, WorkerCommand};

pub struct PcanProFdApp {
    pub(crate) cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
    pub(crate) stats: Arc<SharedStats>,
    pub(crate) start_time: Option<Instant>,
    pub(crate) can1_enabled: bool,
    pub(crate) can2_enabled: bool,
    pub(crate) can1_bitrate: String,
    pub(crate) can2_bitrate: String,
    pub(crate) filter: AnalysisFilter,
    pub(crate) dbc: DbcDatabase,
    pub(crate) dbc_error: Option<String>,
}

impl PcanProFdApp {
    pub fn new(cmd_tx: mpsc::UnboundedSender<WorkerCommand>, stats: Arc<SharedStats>) -> Self {
        Self {
            cmd_tx,
            stats,
            start_time: None,
            can1_enabled: true,
            can2_enabled: true,
            can1_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            can2_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            filter: AnalysisFilter::default(),
            dbc: DbcDatabase::default(),
            dbc_error: None,
        }
    }
}

impl eframe::App for PcanProFdApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let is_running = self.stats.is_running.load(Ordering::Relaxed);

        if is_running {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        toolbar::render_toolbar(self, ctx, is_running);
        statusbar::render_statusbar(self, ctx, is_running);
        workspace::render_workspace(self, ctx);
    }
}
