use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use crate::ldf::{
    LdfDatabase, LdfFrame, LdfScheduleCommand, LdfScheduleEntry, LdfScheduleTable, LinChecksumType,
};

/// A frame produced by the LIN master scheduler, ready for transmission.
#[derive(Clone, Debug)]
pub struct LinTxFrame {
    pub channel: u8,
    pub frame_id: u8,
    pub data: Vec<u8>,
    pub checksum_type: LinChecksumType,
}

/// Per-channel state of the LIN master schedule table executor.
#[derive(Clone, Debug, Default)]
pub struct LinSchedulerState {
    pub active_table: Option<String>,
    pub running: bool,
    pub current_entry_idx: usize,
    pub next_due: Option<Instant>,
    pub master_tx_overrides: HashMap<u8, Vec<u8>>,
    pub one_shot_queue: VecDeque<LinTxFrame>,
}

impl LinSchedulerState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Selects the schedule table to run. Returns an error when unknown.
    pub fn select_table(&mut self, name: &str, db: &LdfDatabase) -> Result<(), String> {
        if db.schedule_tables.iter().any(|table| table.name == name) {
            self.active_table = Some(name.to_string());
            self.current_entry_idx = 0;
            self.next_due = None;
            Ok(())
        } else {
            Err(format!("Schedule table '{name}' is not defined in the LDF."))
        }
    }

    pub fn start(&mut self, db: &LdfDatabase) -> Result<(), String> {
        if self.active_table.is_none() {
            return Err("No LIN schedule table is selected.".to_string());
        }
        let table = db
            .schedule_tables
            .iter()
            .find(|table| table.name == self.active_table.as_deref().unwrap())
            .ok_or_else(|| "Selected LIN schedule table is missing.".to_string())?;
        if table.entries.is_empty() {
            return Err("Selected LIN schedule table has no entries.".to_string());
        }
        self.running = true;
        self.current_entry_idx = 0;
        self.next_due = Some(Instant::now());
        Ok(())
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.current_entry_idx = 0;
        self.next_due = None;
        self.one_shot_queue.clear();
    }

    pub fn set_override(&mut self, frame_id: u8, payload: Vec<u8>) {
        self.master_tx_overrides.insert(frame_id & 0x3F, payload);
    }

    pub fn clear_override(&mut self, frame_id: u8) {
        self.master_tx_overrides.remove(&(frame_id & 0x3F));
    }

    pub fn enqueue_one_shot(&mut self, frame: LinTxFrame) {
        self.one_shot_queue.push_back(frame);
    }

    /// Advances the schedule clock. Returns the next frame to transmit, if any.
    pub fn tick(&mut self, db: &LdfDatabase, now: Instant) -> Option<LinTxFrame> {
        // One-shot frames take priority over the cyclic table.
        if let Some(frame) = self.one_shot_queue.pop_front() {
            return Some(frame);
        }

        if !self.running {
            return None;
        }

        let Some(table_name) = self.active_table.as_deref() else {
            return None;
        };
        let Some(table) = db.schedule_tables.iter().find(|t| t.name == table_name) else {
            return None;
        };
        if table.entries.is_empty() {
            return None;
        }

        let Some(next_due) = self.next_due else {
            self.next_due = Some(now);
            return None;
        };
        if now < next_due {
            return None;
        }

        let entry_count = table.entries.len();
        let idx = self.current_entry_idx % entry_count;
        loop {
            let entry = &table.entries[idx];
            match &entry.command {
                LdfScheduleCommand::Delay(delay) => {
                    self.next_due = Some(now + std::time::Duration::from_secs_f64(*delay));
                    self.current_entry_idx = idx + 1;
                    return None;
                }
                command @ LdfScheduleCommand::Frame(_)
                | command @ LdfScheduleCommand::MasterReq(_)
                | command @ LdfScheduleCommand::SlaveResp(_) => {
                    let delay = entry.delay_ms;
                    self.next_due = Some(now + std::time::Duration::from_secs_f64(delay));
                    self.current_entry_idx = idx + 1;
                    let frame_id = command.frame_id()? & 0x3F;
                    return build_tx_frame(db, frame_id, &self.master_tx_overrides).map(
                        |(data, checksum_type)| LinTxFrame {
                            channel: 0, // filled in by the caller/worker
                            frame_id,
                            data,
                            checksum_type,
                        },
                    );
                }
                LdfScheduleCommand::FreeFormat(text) => {
                    let delay = entry.delay_ms;
                    self.next_due = Some(now + std::time::Duration::from_secs_f64(delay));
                    self.current_entry_idx = idx + 1;
                    let data = text.as_bytes().to_vec();
                    return Some(LinTxFrame {
                        channel: 0,
                        frame_id: 0x3C,
                        data,
                        checksum_type: LinChecksumType::Classic,
                    });
                }
            }
        }
    }
}

fn build_tx_frame(
    db: &LdfDatabase,
    frame_id: u8,
    overrides: &HashMap<u8, Vec<u8>>,
) -> Option<(Vec<u8>, LinChecksumType)> {
    let frame = db.frame(frame_id)?;
    let checksum_type = frame.checksum_type;

    let mut data = db.encode_frame(frame_id, &HashMap::<String, f64>::new());
    data.resize(frame.length as usize, 0x00);

    if let Some(override_payload) = overrides.get(&(frame_id & 0x3F)) {
        for (index, byte) in override_payload.iter().enumerate() {
            if index < data.len() {
                data[index] = *byte;
            }
        }
    }

    // Recompute the checksum over the payload and store it in the last byte.
    if !data.is_empty() {
        let payload_len = data.len();
        let checksum =
            crate::ldf::calculate_checksum(frame_id, &data[..payload_len - 1], checksum_type);
        data[payload_len - 1] = checksum;
    }

    Some((data, checksum_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_db() -> LdfDatabase {
        let cem = LdfFrame {
            name: "CEM_Frm1".to_string(),
            id: 0x01,
            length: 2,
            checksum_type: LinChecksumType::Enhanced,
            signals: vec![],
            publisher: "CEM".to_string(),
            subscribers: Vec::new(),
            signal_metadata: Vec::new(),
            checksum_explicit: true,
        };
        let lsm = LdfFrame {
            name: "LSM_Frm1".to_string(),
            id: 0x02,
            length: 1,
            checksum_type: LinChecksumType::Enhanced,
            signals: vec![],
            publisher: "LSM".to_string(),
            subscribers: Vec::new(),
            signal_metadata: Vec::new(),
            checksum_explicit: true,
        };
        let normal = LdfScheduleTable {
            name: "Normal_Schedule".to_string(),
            entries: vec![
                LdfScheduleEntry {
                    command: LdfScheduleCommand::Frame(0x01),
                    delay_ms: 15.0,
                },
                LdfScheduleEntry {
                    command: LdfScheduleCommand::Frame(0x02),
                    delay_ms: 15.0,
                },
            ],
        };
        let mut db = LdfDatabase::default();
        db.frames = HashMap::from([(0x01, cem), (0x02, lsm)]);
        db.schedule_tables = vec![normal];
        db
    }

    #[test]
    fn scheduler_selects_and_starts_table() {
        let db = sample_db();
        let mut state = LinSchedulerState::new();
        assert!(state.select_table("Normal_Schedule", &db).is_ok());
        assert!(state.select_table("Missing", &db).is_err());
        assert!(!state.running);
        assert!(state.start(&db).is_ok());
        assert!(state.running);
        assert_eq!(state.active_table.as_deref(), Some("Normal_Schedule"));
        state.stop();
        assert!(!state.running);
    }

    #[test]
    fn scheduler_emits_frames_in_table_order_with_delays() {
        let db = sample_db();
        let mut state = LinSchedulerState::new();
        state.select_table("Normal_Schedule", &db).unwrap();
        state.start(&db).unwrap();

        let now = Instant::now();
        let frame = state.tick(&db, now).unwrap();
        assert_eq!(frame.frame_id, 0x01);
        assert!(db.validate_frame(0x01, &frame.data));

        // Not due again yet.
        assert!(state.tick(&db, now).is_none());

        let later = now + std::time::Duration::from_secs_f64(15.0);
        let frame = state.tick(&db, later).unwrap();
        assert_eq!(frame.frame_id, 0x02);

        let later2 = later + std::time::Duration::from_secs_f64(15.0);
        let frame = state.tick(&db, later2).unwrap();
        assert_eq!(frame.frame_id, 0x01);
    }

    #[test]
    fn scheduler_applies_tx_overrides_and_recomputes_checksum() {
        let db = sample_db();
        let mut state = LinSchedulerState::new();
        state.select_table("Normal_Schedule", &db).unwrap();
        state.start(&db).unwrap();

        let _ = state.tick(&db, Instant::now()).unwrap();

        state.set_override(0x01, vec![0xAA, 0x55]);
        let now = Instant::now() + std::time::Duration::from_secs_f64(15.0);
        let _ = state.tick(&db, now).unwrap();
        let now = now + std::time::Duration::from_secs_f64(15.0);
        let frame = state.tick(&db, now).unwrap();
        assert_eq!(frame.frame_id, 0x01);
        assert_eq!(frame.data[0], 0xAA);
        assert!(db.validate_frame(0x01, &frame.data));
    }

    #[test]
    fn scheduler_stops_and_discards_one_shot() {
        let db = sample_db();
        let mut state = LinSchedulerState::new();
        state.select_table("Normal_Schedule", &db).unwrap();
        state.start(&db).unwrap();

        state.enqueue_one_shot(LinTxFrame {
            channel: 1,
            frame_id: 0x02,
            data: vec![0x01],
            checksum_type: LinChecksumType::Enhanced,
        });
        let frame = state.tick(&db, Instant::now()).unwrap();
        assert_eq!(frame.frame_id, 0x02);
        assert_eq!(frame.data, vec![0x01]);
        assert!(state.one_shot_queue.is_empty());

        state.stop();
        assert!(state.tick(&db, Instant::now()).is_none());
    }

    #[test]
    fn scheduler_ignores_ticks_when_stopped() {
        let db = sample_db();
        let mut state = LinSchedulerState::new();
        state.select_table("Normal_Schedule", &db).unwrap();
        state.stop();
        assert!(state.tick(&db, Instant::now()).is_none());
    }
}
