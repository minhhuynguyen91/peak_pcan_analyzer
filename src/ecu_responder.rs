//! Software ECU responder for headless/control-API UDS tests.
//!
//! The responder listens for ISO-TP requests on a configured test ID and sends
//! configured responses (including multi-frame responses, delays, NRC 0x78
//! pending-then-final, and a small 0x27 seed/key exchange) back on the response
//! ID. It uses the same worker/ISO-TP path as the rest of the application, so
//! it works with the virtual backend and with hardware test setups.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

use crate::cdd::CddTransportConfig;
use crate::isotp::{
    send_isotp_payload_via, send_uds_payload_with_transport, IsoTpReassembler, IsoTpReceive,
    IsoTpTransport,
};
use crate::sim::bus::SimFrame;
use crate::sim::service::{ParticipantHandle, SimServiceError, SimulationService};
use crate::state::{CanMessage, SharedStats, WorkerCommand};
use crate::tx_generator::fault::OutboundCanFrame;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ResponderRule {
    pub request_hex: String,
    pub response_hex: String,
    #[serde(default)]
    pub delay_ms: u64,
    /// Optional NRC 0x78 response sent before the final response after `delay_ms`.
    #[serde(default)]
    pub pending_response_hex: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ResponderSecurity {
    #[serde(default)]
    pub seed_hex: String,
    #[serde(default)]
    pub xor_mask: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ResponderConfig {
    pub channel: u8,
    pub request_id: u32,
    pub response_id: u32,
    #[serde(default)]
    pub is_extended: bool,
    #[serde(default)]
    pub is_fd: bool,
    #[serde(default)]
    pub brs: bool,
    #[serde(default)]
    pub st_min_ms: u8,
    #[serde(default)]
    pub block_size: u8,
    #[serde(default)]
    pub rules: Vec<ResponderRule>,
    #[serde(default)]
    pub security: Option<ResponderSecurity>,
}

fn normalize_hex(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_whitespace() && *character != ':')
        .collect::<String>()
        .to_ascii_uppercase()
}

fn parse_hex(value: &str) -> Vec<u8> {
    value
        .chars()
        .filter(|character| !character.is_whitespace() && *character != ':')
        .collect::<String>()
        .as_bytes()
        .chunks(2)
        .filter_map(|pair| {
            if pair.len() == 2 {
                u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()
            } else {
                None
            }
        })
        .collect()
}

fn pdu_hex(pdu: &[u8]) -> String {
    pdu.iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join("")
}

struct ResponderState {
    last_seed: Option<Vec<u8>>,
}

impl ResponderState {
    fn new() -> Self {
        Self { last_seed: None }
    }
}

fn resolve_response(
    pdu: &[u8],
    config: &ResponderConfig,
    state: &mut ResponderState,
) -> Option<Vec<u8>> {
    let normalized = pdu_hex(pdu);
    let sid = pdu.first().copied().unwrap_or(0);

    if sid == 0x27 && pdu.get(1) == Some(&0x01) {
        if let Some(security) = &config.security {
            let seed = parse_hex(&security.seed_hex);
            if !seed.is_empty() {
                state.last_seed = Some(seed.clone());
                let mut response = vec![0x67, 0x01];
                response.extend_from_slice(&seed);
                return Some(response);
            }
        }
    }

    if sid == 0x27 && pdu.get(1) == Some(&0x02) {
        if let (Some(security), Some(seed)) = (&config.security, state.last_seed.as_ref()) {
            let key: Vec<u8> = seed.iter().map(|byte| byte ^ security.xor_mask).collect();
            let mut response = vec![0x67, 0x02];
            response.extend_from_slice(&key);
            return Some(response);
        }
    }

    for rule in &config.rules {
        if normalize_hex(&rule.request_hex) == normalized {
            return Some(parse_hex(&rule.response_hex));
        }
    }

    let negative = vec![0x7F, sid, 0x7F];
    Some(negative)
}

/// Handle for a running software ECU responder.
pub struct ResponderHandle {
    stop: Arc<AtomicBool>,
    participant: Option<ParticipantHandle>,
    thread: JoinHandle<()>,
}

impl ResponderHandle {
    pub fn participant_id(&self) -> Option<crate::sim::bus::ParticipantId> {
        self.participant.as_ref().map(ParticipantHandle::id)
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(participant) = self.participant {
            let _ = participant.close();
        }
        let _ = self.thread.join();
    }
}

struct ResponderSimTransport {
    participant: ParticipantHandle,
    stats: Arc<SharedStats>,
    open_channels: [bool; 2],
}

impl IsoTpTransport for ResponderSimTransport {
    fn send_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        let plan = self.stats.plan_outbound_tx(
            OutboundCanFrame::new(channel, id, id > 0x7FF, is_fd, data).with_brs(is_fd && brs),
            self.open_channels,
        );
        for frame in plan.frames {
            self.participant
                .send(SimFrame::new(
                    frame.channel,
                    frame.can_id,
                    frame.is_extended,
                    frame.is_fd,
                    frame.is_fd && frame.brs,
                    frame.data,
                ))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn receive_frame(&self, timeout: Duration) -> IsoTpReceive {
        match self.participant.receive_timeout(Some(timeout)) {
            Ok(Some(received)) => IsoTpReceive::Frame(CanMessage {
                id: received.frame.id,
                dlc: received.frame.data.len(),
                data: received.frame.data,
                channel: received.frame.channel,
            }),
            Ok(None) => IsoTpReceive::Timeout,
            Err(error) => IsoTpReceive::Closed(error.to_string()),
        }
    }
}

/// Starts an ECU responder as an independent participant on `service`.
///
/// The responder receives requests from GUI, scripts, and Control API clients
/// without receiving its own outbound frames, and routes responses through the
/// shared pre-acceptance fault pipeline.
pub fn start_responder_on_simulation(
    service: &SimulationService,
    stats: Arc<SharedStats>,
    open_channels: [bool; 2],
    config: ResponderConfig,
) -> Result<ResponderHandle, String> {
    let participant = service
        .register_participant(1024)
        .map_err(|error| format!("Failed to register simulation ECU responder: {error}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let thread_participant = participant.clone();

    let handle = thread::Builder::new()
        .name("sim-ecu-responder".to_string())
        .spawn(move || {
            let mut reassembler = IsoTpReassembler::default();
            let mut state = ResponderState::new();
            let transport = ResponderSimTransport {
                participant: thread_participant.clone(),
                stats,
                open_channels,
            };

            while !thread_stop.load(Ordering::Relaxed) {
                match thread_participant.receive_timeout(Some(Duration::from_millis(50))) {
                    Ok(Some(received)) => {
                        if received.frame.channel != config.channel
                            || received.frame.id != config.request_id
                        {
                            continue;
                        }
                        let Some(pdu) = reassembler.on_rx_frame(&received.frame.data) else {
                            continue;
                        };
                        let Some(response) = resolve_response(&pdu, &config, &mut state) else {
                            continue;
                        };

                        let rule = config
                            .rules
                            .iter()
                            .find(|rule| normalize_hex(&rule.request_hex) == pdu_hex(&pdu));
                        let delay = rule.map(|rule| rule.delay_ms).unwrap_or(0);
                        let pending = rule
                            .and_then(|rule| rule.pending_response_hex.as_deref())
                            .map(parse_hex)
                            .filter(|pending| !pending.is_empty());

                        if let Some(pending) = pending {
                            let _ = send_isotp_payload_via(
                                &transport,
                                &thread_stop,
                                config.channel,
                                config.is_fd,
                                config.response_id,
                                config.request_id,
                                &pending,
                            );
                            if thread_stop.load(Ordering::Relaxed) || thread_participant.is_closed()
                            {
                                break;
                            }
                            thread::sleep(Duration::from_millis(delay));
                        } else if delay > 0 {
                            thread::sleep(Duration::from_millis(delay));
                        }

                        if thread_stop.load(Ordering::Relaxed) || thread_participant.is_closed() {
                            break;
                        }
                        let _ = send_isotp_payload_via(
                            &transport,
                            &thread_stop,
                            config.channel,
                            config.is_fd,
                            config.response_id,
                            config.request_id,
                            &response,
                        );
                    }
                    Ok(None) => {}
                    Err(
                        SimServiceError::EndpointClosed
                        | SimServiceError::NoActiveSession
                        | SimServiceError::StaleSession { .. }
                        | SimServiceError::WorkerUnavailable,
                    ) => break,
                    Err(_) => break,
                }
            }
        })
        .map_err(|error| format!("Failed to spawn simulation ECU responder: {error}"))?;

    Ok(ResponderHandle {
        stop,
        participant: Some(participant),
        thread: handle,
    })
}

/// Start a responder that listens on `config.request_id` and responds on
/// `config.response_id`. The returned handle stops the responder when dropped
/// explicitly via [`ResponderHandle::stop`].
pub fn start_responder(
    stats: Arc<SharedStats>,
    cmd_tx: UnboundedSender<WorkerCommand>,
    config: ResponderConfig,
) -> ResponderHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        let (message_tx, message_rx) =
            std::sync::mpsc::sync_channel::<crate::state::CanMessage>(512);
        let Ok((sub_id, _)) = stats.subscribe_script_messages(message_tx) else {
            return;
        };

        let mut reassembler = IsoTpReassembler::default();
        let mut state = ResponderState::new();
        let transport = CddTransportConfig {
            ecu_qualifier: String::new(),
            channel: config.channel,
            use_can_fd: config.is_fd,
            req_can_id: config.response_id,
            res_can_id: config.request_id,
            func_can_id: config.request_id,
            st_min_ms: config.st_min_ms,
            block_size: config.block_size,
            filler_byte: 0x00,
            pad_frames: true,
            brs: config.brs,
        };

        while !thread_stop.load(Ordering::Relaxed) {
            match message_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(message) => {
                    if message.channel != config.channel || message.id != config.request_id {
                        continue;
                    }
                    let Some(pdu) = reassembler.on_rx_frame(&message.data) else {
                        continue;
                    };

                    let Some(response) = resolve_response(&pdu, &config, &mut state) else {
                        continue;
                    };

                    let rule = config
                        .rules
                        .iter()
                        .find(|rule| normalize_hex(&rule.request_hex) == pdu_hex(&pdu));
                    let delay = rule.map(|rule| rule.delay_ms).unwrap_or(0);
                    let pending = rule
                        .and_then(|rule| rule.pending_response_hex.as_deref())
                        .map(parse_hex)
                        .filter(|pending| !pending.is_empty());

                    if let Some(pending) = pending {
                        let _ = send_uds_payload_with_transport(
                            &cmd_tx,
                            &stats,
                            &thread_stop,
                            config.channel,
                            config.response_id,
                            config.request_id,
                            &pending,
                            &transport,
                            None,
                        );
                        if thread_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(delay));
                    } else if delay > 0 {
                        thread::sleep(Duration::from_millis(delay));
                    }

                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let _ = send_uds_payload_with_transport(
                        &cmd_tx,
                        &stats,
                        &thread_stop,
                        config.channel,
                        config.response_id,
                        config.request_id,
                        &response,
                        &transport,
                        None,
                    );
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        let _ = stats.unsubscribe_script_messages(sub_id);
    });

    ResponderHandle {
        stop,
        participant: None,
        thread: handle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responder_matches_rules_and_derives_xor_key() {
        let config = ResponderConfig {
            channel: 1,
            request_id: 0x7E0,
            response_id: 0x7E8,
            is_extended: false,
            is_fd: false,
            brs: false,
            st_min_ms: 0,
            block_size: 8,
            rules: vec![ResponderRule {
                request_hex: "22 F1 90".to_string(),
                response_hex: "62 F1 90 01 02 03".to_string(),
                delay_ms: 0,
                pending_response_hex: None,
            }],
            security: Some(ResponderSecurity {
                seed_hex: "AA BB".to_string(),
                xor_mask: 0x5A,
            }),
        };
        let mut state = ResponderState::new();

        let seed = resolve_response(&[0x27, 0x01], &config, &mut state).unwrap();
        assert_eq!(seed, vec![0x67, 0x01, 0xAA, 0xBB]);
        let key = resolve_response(&[0x27, 0x02], &config, &mut state).unwrap();
        assert_eq!(key, vec![0x67, 0x02, 0xF0, 0xE1]);

        let response = resolve_response(&[0x22, 0xF1, 0x90], &config, &mut state).unwrap();
        assert_eq!(response, vec![0x62, 0xF1, 0x90, 0x01, 0x02, 0x03]);
        assert_eq!(
            resolve_response(&[0x22, 0xF1, 0x91], &config, &mut state).unwrap(),
            vec![0x7F, 0x22, 0x7F]
        );
    }
}
