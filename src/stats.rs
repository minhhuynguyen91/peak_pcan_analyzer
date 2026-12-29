use std::collections::{HashMap, VecDeque};

/// Per-CAN-ID cycle-time and jitter statistics using Welford's online algorithm.
#[derive(Clone, Debug, Default)]
pub struct IdTimingStats {
    pub count: u64,
    pub is_fd: bool,
    pub last_timestamp_us: Option<u64>,
    pub nominal_cycle_ms: Option<f64>,
    pub last_dt_ms: f64,
    pub min_dt_ms: f64,
    pub max_dt_ms: f64,
    pub mean_dt_ms: f64,
    pub m2: f64,
    pub timeout_count: u64,
    /// 21-bucket distribution centered on nominal_cycle_ms (or mean_dt_ms), spanning ±25%.
    pub histogram: [u32; 21],
}

impl IdTimingStats {
    pub fn record(&mut self, timestamp_us: u64, is_fd: bool) {
        self.count += 1;
        self.is_fd = is_fd;

        if let Some(prev_us) = self.last_timestamp_us {
            let dt_ms = timestamp_us.saturating_sub(prev_us) as f64 / 1_000.0;
            self.last_dt_ms = dt_ms;

            if self.count == 2 {
                self.min_dt_ms = dt_ms;
                self.max_dt_ms = dt_ms;
                self.mean_dt_ms = dt_ms;
                self.m2 = 0.0;
            } else {
                self.min_dt_ms = self.min_dt_ms.min(dt_ms);
                self.max_dt_ms = self.max_dt_ms.max(dt_ms);

                let n = (self.count - 1) as f64;
                let delta = dt_ms - self.mean_dt_ms;
                self.mean_dt_ms += delta / n;
                let delta2 = dt_ms - self.mean_dt_ms;
                self.m2 += delta * delta2;
            }

            if let Some(nom) = self.nominal_cycle_ms {
                if nom > 0.0 && dt_ms > (nom * 1.8).max(nom + 3.0) {
                    self.timeout_count += 1;
                }
            }

            self.update_histogram(dt_ms);
        }

        self.last_timestamp_us = Some(timestamp_us);
    }

    pub fn std_dev_ms(&self) -> f64 {
        if self.count > 2 {
            (self.m2 / (self.count - 2) as f64).sqrt()
        } else {
            0.0
        }
    }

    pub fn frequency_hz(&self) -> f64 {
        if self.mean_dt_ms > 0.0 {
            1_000.0 / self.mean_dt_ms
        } else {
            0.0
        }
    }

    /// Maximum deviation from nominal cycle time (or half peak-to-peak spread if no nominal).
    pub fn max_jitter_ms(&self) -> f64 {
        if self.count < 2 {
            return 0.0;
        }
        if let Some(nom) = self.nominal_cycle_ms {
            (self.max_dt_ms - nom)
                .abs()
                .max((self.min_dt_ms - nom).abs())
        } else {
            (self.max_dt_ms - self.min_dt_ms) * 0.5
        }
    }

    /// Percentage deviation relative to nominal cycle time (returns 0.0 if event-driven / no nominal).
    pub fn deviation_pct(&self) -> f64 {
        if self.count < 2 {
            return 0.0;
        }
        if let Some(nom) = self.nominal_cycle_ms {
            if nom > 0.0 {
                return (self.max_jitter_ms() / nom) * 100.0;
            }
        }
        0.0
    }

    fn update_histogram(&mut self, dt_ms: f64) {
        let center = self.nominal_cycle_ms.unwrap_or(self.mean_dt_ms);
        if center <= 0.0 {
            return;
        }
        let ratio = (dt_ms - center) / (center * 0.25);
        let idx = ((ratio + 1.0) * 10.0).round().clamp(0.0, 20.0) as usize;
        self.histogram[idx] = self.histogram[idx].saturating_add(1);
    }
}

/// Rolling window entry for bus load and FPS calculations.
#[derive(Clone, Copy, Debug)]
struct FrameWindowEntry {
    timestamp_us: u64,
    wire_time_us: f64,
    is_error: bool,
}

/// Aggregated statistics for a single CAN/CAN-FD channel.
#[derive(Clone, Debug)]
pub struct ChannelBusStats {
    pub arb_bitrate: u32,
    pub data_bitrate: u32,
    pub total_frames: u64,
    pub std_frames: u64,
    pub ext_frames: u64,
    pub fd_frames: u64,
    pub error_frames: u64,
    pub bus_load_pct: f64,
    pub peak_bus_load_pct: f64,
    pub fps: f64,
    pub error_fps: f64,
    pub peak_burst_10ms: u32,
    pub ids: HashMap<(u32, bool), IdTimingStats>,
    nominal_cycles: HashMap<u32, f64>,
    window_250ms: VecDeque<FrameWindowEntry>,
    window_10ms: VecDeque<u64>,
}

impl Default for ChannelBusStats {
    fn default() -> Self {
        Self::new(500_000, 2_000_000)
    }
}

impl ChannelBusStats {
    pub fn new(arb_bitrate: u32, data_bitrate: u32) -> Self {
        Self {
            arb_bitrate: arb_bitrate.max(1),
            data_bitrate: data_bitrate.max(1),
            total_frames: 0,
            std_frames: 0,
            ext_frames: 0,
            fd_frames: 0,
            error_frames: 0,
            bus_load_pct: 0.0,
            peak_bus_load_pct: 0.0,
            fps: 0.0,
            error_fps: 0.0,
            peak_burst_10ms: 0,
            ids: HashMap::new(),
            nominal_cycles: HashMap::new(),
            window_250ms: VecDeque::with_capacity(2048),
            window_10ms: VecDeque::with_capacity(256),
        }
    }

    pub fn set_bitrates(&mut self, arb_bitrate: u32, data_bitrate: u32) {
        self.arb_bitrate = arb_bitrate.max(1);
        self.data_bitrate = data_bitrate.max(1);
    }

    pub fn set_nominal_cycles(&mut self, map: HashMap<u32, f64>) {
        self.nominal_cycles = map;
        for ((id, _ext), stats) in &mut self.ids {
            stats.nominal_cycle_ms = self.nominal_cycles.get(id).copied();
            stats.histogram = [0; 21];
        }
    }

    pub fn reset(&mut self) {
        self.total_frames = 0;
        self.std_frames = 0;
        self.ext_frames = 0;
        self.fd_frames = 0;
        self.error_frames = 0;
        self.bus_load_pct = 0.0;
        self.peak_bus_load_pct = 0.0;
        self.fps = 0.0;
        self.error_fps = 0.0;
        self.peak_burst_10ms = 0;
        self.ids.clear();
        self.window_250ms.clear();
        self.window_10ms.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_frame(
        &mut self,
        can_id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        payload_len: usize,
        timestamp_us: u64,
        is_error: bool,
    ) {
        self.total_frames += 1;

        if is_error {
            self.error_frames += 1;
        } else {
            if is_extended {
                self.ext_frames += 1;
            } else {
                self.std_frames += 1;
            }
            if is_fd {
                self.fd_frames += 1;
            }

            let nominal = self.nominal_cycles.get(&can_id).copied();
            let entry = self
                .ids
                .entry((can_id, is_extended))
                .or_insert_with(|| IdTimingStats {
                    nominal_cycle_ms: nominal,
                    ..Default::default()
                });
            entry.record(timestamp_us, is_fd);
        }

        let (arb_bits, data_bits) =
            estimate_frame_bits(is_extended, is_fd, brs, payload_len, is_error);
        let wire_time_us = (arb_bits as f64 * 1_000_000.0 / self.arb_bitrate as f64)
            + (data_bits as f64 * 1_000_000.0 / self.data_bitrate as f64);

        self.window_250ms.push_back(FrameWindowEntry {
            timestamp_us,
            wire_time_us,
            is_error,
        });
        while let Some(front) = self.window_250ms.front() {
            if timestamp_us.saturating_sub(front.timestamp_us) > 250_000 {
                self.window_250ms.pop_front();
            } else {
                break;
            }
        }

        let mut total_wire_us = 0.0;
        let mut err_count = 0u32;
        for f in &self.window_250ms {
            total_wire_us += f.wire_time_us;
            if f.is_error {
                err_count += 1;
            }
        }

        // Convert 250 ms window to percentage and per-second rates
        self.bus_load_pct = ((total_wire_us / 250_000.0) * 100.0).clamp(0.0, 100.0);
        self.peak_bus_load_pct = self.peak_bus_load_pct.max(self.bus_load_pct);
        self.fps = self.window_250ms.len() as f64 * 4.0;
        self.error_fps = err_count as f64 * 4.0;

        self.window_10ms.push_back(timestamp_us);
        while let Some(&front_ts) = self.window_10ms.front() {
            if timestamp_us.saturating_sub(front_ts) > 10_000 {
                self.window_10ms.pop_front();
            } else {
                break;
            }
        }
        self.peak_burst_10ms = self.peak_burst_10ms.max(self.window_10ms.len() as u32);
    }

    /// Decays live load/FPS to 0 when the bus goes idle (call periodically from UI or worker).
    pub fn tick_idle(&mut self, now_us: u64) {
        while let Some(front) = self.window_250ms.front() {
            if now_us.saturating_sub(front.timestamp_us) > 250_000 {
                self.window_250ms.pop_front();
            } else {
                break;
            }
        }
        if self.window_250ms.is_empty() {
            self.bus_load_pct = 0.0;
            self.fps = 0.0;
            self.error_fps = 0.0;
        }
    }
}

/// Top-level container managing statistics for Channel A (0) and Channel B (1).
#[derive(Clone, Debug, Default)]
pub struct BusStatsManager {
    pub channels: [ChannelBusStats; 2],
}

impl BusStatsManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn channel(&self, ch_idx: usize) -> Option<&ChannelBusStats> {
        self.channels.get(ch_idx)
    }

    pub fn channel_mut(&mut self, ch_idx: usize) -> Option<&mut ChannelBusStats> {
        self.channels.get_mut(ch_idx)
    }

    pub fn reset_all(&mut self) {
        for ch in &mut self.channels {
            ch.reset();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_frame(
        &mut self,
        ch_idx: usize,
        can_id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        payload_len: usize,
        timestamp_us: u64,
        is_error: bool,
    ) {
        if let Some(ch) = self.channels.get_mut(ch_idx) {
            ch.record_frame(
                can_id,
                is_extended,
                is_fd,
                brs,
                payload_len,
                timestamp_us,
                is_error,
            );
        }
    }
}

/// Estimates `(arbitration_bits, data_bits)` including average bit-stuffing overhead.
pub fn estimate_frame_bits(
    is_extended: bool,
    is_fd: bool,
    brs: bool,
    payload_len: usize,
    is_error: bool,
) -> (u32, u32) {
    if is_error {
        // Active/Passive error flag (6 bits) + echo (6 bits) + delimiter (8 bits) + IFS (3 bits)
        return (23, 0);
    }

    let len = payload_len.min(64) as u32;

    if !is_fd {
        let len = len.min(8);
        let base = if is_extended { 67 } else { 47 } + 8 * len;
        // Average bit stuffing adds ~1 bit per 5 stuffed bits
        let stuff = (if is_extended { 54 } else { 34 } + 8 * len) / 5;
        return (base + stuff, 0);
    }

    // CAN FD frame
    let arb_bits = if is_extended { 49 } else { 30 };
    let crc_bits = if len <= 16 { 27 } else { 32 }; // Includes fixed stuff bits in FD CRC
    let data_phase = 5 + 8 * len + crc_bits + 6; // Control/DLC + Data + CRC + ACK/EOF/IFS
    let data_stuff = (8 * len) / 5;
    let total_data = data_phase + data_stuff;

    if brs {
        (arb_bits, total_data)
    } else {
        (arb_bits + total_data, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_welford_timing_and_timeouts() {
        let mut stats = IdTimingStats {
            nominal_cycle_ms: Some(10.0),
            ..Default::default()
        };

        stats.record(0, false);
        stats.record(10_000, false);
        stats.record(20_000, false);
        stats.record(30_000, false);

        assert_eq!(stats.count, 4);
        assert!((stats.mean_dt_ms - 10.0).abs() < 1e-6);
        assert!(stats.std_dev_ms() < 1e-6);
        assert_eq!(stats.timeout_count, 0);

        // Simulate a dropped frame (20 ms gap > 1.8 * 10 ms)
        stats.record(50_000, false);
        assert_eq!(stats.timeout_count, 1);
        assert!((stats.max_dt_ms - 20.0).abs() < 1e-6);
        assert!((stats.max_jitter_ms() - 10.0).abs() < 1e-6);
    }

    #[test]
    fn test_channel_bus_load() {
        let mut ch = ChannelBusStats::new(500_000, 2_000_000);
        // Send 250 classic 8-byte frames in 250 ms (= 1000 fps)
        for i in 0..250u64 {
            ch.record_frame(0x100, false, false, false, 8, i * 1_000, false);
        }
        assert!((ch.fps - 1_000.0).abs() < 1e-3);
        // ~127 bits * 1000 fps / 500,000 bps ≈ 25.4%
        assert!(ch.bus_load_pct > 22.0 && ch.bus_load_pct < 28.0);
        assert_eq!(ch.peak_burst_10ms, 11);
    }
}
