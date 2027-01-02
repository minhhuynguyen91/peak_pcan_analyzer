use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::fmt;

/// A point on the simulation session clock, in arbitrary monotonic ticks.
pub type SimTime = u64;

/// Stable identity for one participant for the lifetime of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParticipantId(u64);

/// Stable identity for one monitor subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonitorId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimFrame {
    pub channel: u8,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub brs: bool,
    pub data: Vec<u8>,
}

impl SimFrame {
    pub fn new(
        channel: u8,
        id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Self {
        Self {
            channel,
            id,
            is_extended,
            is_fd,
            brs,
            data,
        }
    }

    pub fn classic(channel: u8, id: u32, data: impl Into<Vec<u8>>) -> Self {
        Self::new(channel, id, id > 0x7FF, false, false, data.into())
    }

    pub fn fd(channel: u8, id: u32, brs: bool, data: impl Into<Vec<u8>>) -> Self {
        Self::new(channel, id, id > 0x7FF, true, brs, data.into())
    }
}

/// One accepted transmission, as seen by bus monitors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedFrame {
    pub sequence: u64,
    pub accepted_at: SimTime,
    pub sender: ParticipantId,
    pub frame: SimFrame,
}

/// One frame delivered to a participant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedFrame {
    pub sequence: u64,
    pub accepted_at: SimTime,
    pub delivered_at: SimTime,
    pub sender: ParticipantId,
    pub frame: SimFrame,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimBusError {
    SessionClosed,
    UnknownParticipant(ParticipantId),
    UnknownMonitor(MonitorId),
    InvalidCapacity,
    InvalidChannel(u8),
    ChannelDisabled(u8),
    InvalidFrame(String),
    TimeRegression {
        current: SimTime,
        requested: SimTime,
    },
}

impl fmt::Display for SimBusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SessionClosed => write!(f, "simulation session is closed"),
            Self::UnknownParticipant(id) => {
                write!(f, "simulation participant {} is not open", id.0)
            }
            Self::UnknownMonitor(id) => write!(f, "simulation monitor {} is not open", id.0),
            Self::InvalidCapacity => write!(f, "queue capacity must be greater than zero"),
            Self::InvalidChannel(channel) => {
                write!(f, "simulation channel must be 1 or 2, got {channel}")
            }
            Self::ChannelDisabled(channel) => {
                write!(f, "simulation channel {channel} is disabled")
            }
            Self::InvalidFrame(reason) => write!(f, "invalid simulation frame: {reason}"),
            Self::TimeRegression { current, requested } => write!(
                f,
                "simulation clock cannot move backwards from {current} to {requested}"
            ),
        }
    }
}

impl std::error::Error for SimBusError {}

#[derive(Clone, Debug)]
struct FrameRecord {
    sequence: u64,
    accepted_at: SimTime,
    sender: ParticipantId,
    frame: SimFrame,
}

#[derive(Clone, Debug)]
struct Inbox {
    frames: VecDeque<ReceivedFrame>,
    capacity: usize,
    dropped: u64,
}

impl Inbox {
    fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(capacity.min(1024)),
            capacity,
            dropped: 0,
        }
    }

    /// Keep the newest frames when a consumer falls behind.
    fn push(&mut self, frame: ReceivedFrame) {
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
            self.dropped += 1;
        }
        self.frames.push_back(frame);
    }
}

#[derive(Clone, Debug)]
struct Monitor {
    inbox: Inbox,
}

#[derive(Clone, Debug)]
struct Participant {
    inbox: Inbox,
}

#[derive(Clone, Debug)]
struct PendingDelivery {
    due_at: SimTime,
    sequence: u64,
    recipient: ParticipantId,
    record: FrameRecord,
}

impl PartialEq for PendingDelivery {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for PendingDelivery {}

impl PartialOrd for PendingDelivery {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PendingDelivery {
    fn cmp(&self, other: &Self) -> Ordering {
        self.due_at
            .cmp(&other.due_at)
            .then_with(|| self.sequence.cmp(&other.sequence))
            .then_with(|| self.recipient.cmp(&other.recipient))
    }
}

/// A synchronous, single-threaded virtual CAN bus.
///
/// Time only moves through [`advance_to`](Self::advance_to). Accepted frames
/// are recorded for monitors immediately, while participant deliveries become
/// receivable only after the clock has reached their due time.
pub struct SimSession {
    now: SimTime,
    closed: bool,
    channels: [bool; 2],
    next_participant_id: u64,
    next_monitor_id: u64,
    next_sequence: u64,
    participants: HashMap<ParticipantId, Participant>,
    monitors: HashMap<MonitorId, Monitor>,
    pending: BinaryHeap<Reverse<PendingDelivery>>,
}

impl SimSession {
    /// Create a session with both channels disabled. Use
    /// [`set_channel_enabled`](Self::set_channel_enabled) to enable them.
    pub fn new(now: SimTime) -> Self {
        Self {
            now,
            closed: false,
            channels: [false; 2],
            next_participant_id: 1,
            next_monitor_id: 1,
            next_sequence: 1,
            participants: HashMap::new(),
            monitors: HashMap::new(),
            pending: BinaryHeap::new(),
        }
    }

    pub fn now(&self) -> SimTime {
        self.now
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn set_channel_enabled(&mut self, channel: u8, enabled: bool) -> Result<(), SimBusError> {
        let index = channel_index(channel)?;
        self.channels[index] = enabled;
        Ok(())
    }

    pub fn is_channel_enabled(&self, channel: u8) -> Result<bool, SimBusError> {
        Ok(self.channels[channel_index(channel)?])
    }

    pub fn register_participant(&mut self, capacity: usize) -> Result<ParticipantId, SimBusError> {
        if self.closed {
            return Err(SimBusError::SessionClosed);
        }
        if capacity == 0 {
            return Err(SimBusError::InvalidCapacity);
        }
        let id = ParticipantId(self.next_participant_id);
        self.next_participant_id += 1;
        self.participants.insert(
            id,
            Participant {
                inbox: Inbox::new(capacity),
            },
        );
        Ok(id)
    }

    pub fn register_monitor(&mut self, capacity: usize) -> Result<MonitorId, SimBusError> {
        if self.closed {
            return Err(SimBusError::SessionClosed);
        }
        if capacity == 0 {
            return Err(SimBusError::InvalidCapacity);
        }
        let id = MonitorId(self.next_monitor_id);
        self.next_monitor_id += 1;
        self.monitors.insert(
            id,
            Monitor {
                inbox: Inbox::new(capacity),
            },
        );
        Ok(id)
    }

    /// Close one participant and discard its queued and pending deliveries.
    pub fn close_participant(&mut self, id: ParticipantId) -> bool {
        self.participants.remove(&id).is_some()
    }

    /// Close one monitor subscription.
    pub fn close_monitor(&mut self, id: MonitorId) -> bool {
        self.monitors.remove(&id).is_some()
    }

    /// Submit a frame at the current session time.
    ///
    /// Monitors are updated immediately. Copies for other participants are
    /// scheduled for delivery and require [`advance_to`](Self::advance_to)
    /// before they can be received. The sender never receives its own frame.
    pub fn send(
        &mut self,
        sender: ParticipantId,
        frame: SimFrame,
    ) -> Result<AcceptedFrame, SimBusError> {
        if self.closed {
            return Err(SimBusError::SessionClosed);
        }
        if !self.participants.contains_key(&sender) {
            return Err(SimBusError::UnknownParticipant(sender));
        }
        validate_frame(&frame, &self.channels)?;

        let sequence = self.next_sequence;
        self.next_sequence += 1;
        let record = FrameRecord {
            sequence,
            accepted_at: self.now,
            sender,
            frame,
        };
        let accepted = AcceptedFrame {
            sequence,
            accepted_at: record.accepted_at,
            sender,
            frame: record.frame.clone(),
        };

        for monitor in self.monitors.values_mut() {
            monitor.inbox.push(ReceivedFrame {
                sequence,
                accepted_at: record.accepted_at,
                delivered_at: self.now,
                sender,
                frame: record.frame.clone(),
            });
        }

        let recipients: Vec<_> = self
            .participants
            .keys()
            .copied()
            .filter(|recipient| *recipient != sender)
            .collect();
        for recipient in recipients {
            self.pending.push(Reverse(PendingDelivery {
                due_at: self.now,
                sequence,
                recipient,
                record: record.clone(),
            }));
        }

        Ok(accepted)
    }

    /// Advance the session clock and deliver all frames due by `time`.
    ///
    /// Returns the number of participant deliveries enqueued. Pending copies
    /// for participants closed in the meantime are discarded.
    pub fn advance_to(&mut self, time: SimTime) -> Result<usize, SimBusError> {
        if time < self.now {
            return Err(SimBusError::TimeRegression {
                current: self.now,
                requested: time,
            });
        }
        self.now = time;
        let mut delivered = 0;
        while self
            .pending
            .peek()
            .is_some_and(|pending| pending.0.due_at <= self.now)
        {
            let pending = self
                .pending
                .pop()
                .expect("peek confirmed a pending delivery")
                .0;
            let Some(participant) = self.participants.get_mut(&pending.recipient) else {
                continue;
            };
            participant.inbox.push(ReceivedFrame {
                sequence: pending.sequence,
                accepted_at: pending.record.accepted_at,
                delivered_at: pending.due_at,
                sender: pending.record.sender,
                frame: pending.record.frame,
            });
            delivered += 1;
        }
        Ok(delivered)
    }

    /// Take the next frame delivered to a participant, in delivery order.
    pub fn receive(&mut self, id: ParticipantId) -> Option<ReceivedFrame> {
        self.participants
            .get_mut(&id)
            .and_then(|participant| participant.inbox.frames.pop_front())
    }

    /// Take the next accepted frame from a monitor, in acceptance order.
    pub fn receive_from_monitor(&mut self, id: MonitorId) -> Option<AcceptedFrame> {
        let frame = self.monitors.get_mut(&id)?.inbox.frames.pop_front()?;
        Some(AcceptedFrame {
            sequence: frame.sequence,
            accepted_at: frame.accepted_at,
            sender: frame.sender,
            frame: frame.frame,
        })
    }

    pub fn participant_dropped_frames(&self, id: ParticipantId) -> Option<u64> {
        self.participants
            .get(&id)
            .map(|participant| participant.inbox.dropped)
    }

    pub fn monitor_dropped_frames(&self, id: MonitorId) -> Option<u64> {
        self.monitors.get(&id).map(|monitor| monitor.inbox.dropped)
    }

    /// Permanently close the session and discard every participant, monitor,
    /// queue, and pending delivery.
    pub fn close(&mut self) {
        self.closed = true;
        self.participants.clear();
        self.monitors.clear();
        self.pending.clear();
    }
}

fn channel_index(channel: u8) -> Result<usize, SimBusError> {
    match channel {
        1 => Ok(0),
        2 => Ok(1),
        other => Err(SimBusError::InvalidChannel(other)),
    }
}

fn validate_frame(frame: &SimFrame, channels: &[bool; 2]) -> Result<(), SimBusError> {
    let channel = channel_index(frame.channel)?;
    if !channels[channel] {
        return Err(SimBusError::ChannelDisabled(frame.channel));
    }
    if frame.is_extended {
        if frame.id > 0x1FFF_FFFF {
            return Err(SimBusError::InvalidFrame(
                "extended CAN ID must fit in 29 bits (maximum 0x1FFFFFFF)".to_string(),
            ));
        }
    } else if frame.id > 0x7FF {
        return Err(SimBusError::InvalidFrame(
            "standard CAN ID must fit in 11 bits (maximum 0x7FF); set is_extended for 29-bit IDs"
                .to_string(),
        ));
    }
    if !frame.is_fd && frame.brs {
        return Err(SimBusError::InvalidFrame(
            "bit-rate switching is only valid for CAN FD frames".to_string(),
        ));
    }
    let limit = if frame.is_fd { 64 } else { 8 };
    if frame.data.len() > limit {
        let kind = if frame.is_fd { "CAN FD" } else { "classic CAN" };
        return Err(SimBusError::InvalidFrame(format!(
            "{kind} payload cannot exceed {limit} bytes"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> SimSession {
        let mut session = SimSession::new(0);
        session.set_channel_enabled(1, true).unwrap();
        session.set_channel_enabled(2, true).unwrap();
        session
    }

    #[test]
    fn sender_does_not_receive_its_own_frame_but_others_and_monitor_do() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let receiver = bus.register_participant(8).unwrap();
        let monitor = bus.register_monitor(8).unwrap();

        bus.send(sender, SimFrame::classic(1, 0x123, [1, 2, 3]))
            .unwrap();
        assert!(bus.receive(sender).is_none());
        assert!(
            bus.receive(receiver).is_none(),
            "delivery requires a clock advance"
        );

        assert_eq!(bus.advance_to(0).unwrap(), 1);
        assert!(bus.receive(sender).is_none());
        let received = bus.receive(receiver).unwrap();
        assert_eq!(received.sender, sender);
        assert_eq!(received.frame, SimFrame::classic(1, 0x123, [1, 2, 3]));
        assert_eq!(received.delivered_at, 0);

        let seen = bus.receive_from_monitor(monitor).unwrap();
        assert_eq!(seen.sender, sender);
        assert_eq!(seen.frame, received.frame);
        assert!(bus.receive_from_monitor(monitor).is_none());
    }

    #[test]
    fn monitor_sees_accepted_frames_even_without_receivers() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let monitor = bus.register_monitor(8).unwrap();

        bus.send(sender, SimFrame::fd(2, 0x18FF_1234, true, [0xAA; 64]))
            .unwrap();

        let frame = bus.receive_from_monitor(monitor).unwrap();
        assert!(frame.frame.is_fd);
        assert!(frame.frame.brs);
        assert_eq!(frame.frame.channel, 2);
        assert_eq!(frame.frame.data.len(), 64);
    }

    #[test]
    fn same_time_deliveries_follow_submission_order() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let receiver = bus.register_participant(8).unwrap();

        for id in [0x101, 0x102, 0x103] {
            bus.send(sender, SimFrame::classic(1, id, [])).unwrap();
        }
        bus.advance_to(0).unwrap();

        for expected in [0x101, 0x102, 0x103] {
            let received = bus.receive(receiver).unwrap();
            assert_eq!(received.frame.id, expected);
        }
        assert!(bus.receive(receiver).is_none());
    }

    #[test]
    fn channel_configuration_and_payload_limits_are_enforced() {
        let mut bus = SimSession::new(0);
        let sender = bus.register_participant(8).unwrap();
        let monitor = bus.register_monitor(8).unwrap();

        assert_eq!(
            bus.send(sender, SimFrame::classic(1, 0x100, [])),
            Err(SimBusError::ChannelDisabled(1))
        );
        bus.set_channel_enabled(1, true).unwrap();
        assert_eq!(
            bus.send(sender, SimFrame::classic(3, 0x100, [])),
            Err(SimBusError::InvalidChannel(3))
        );
        assert_eq!(
            bus.send(
                sender,
                SimFrame::new(1, 0x800, false, false, false, vec![])
            ),
            Err(SimBusError::InvalidFrame(
                "standard CAN ID must fit in 11 bits (maximum 0x7FF); set is_extended for 29-bit IDs"
                    .to_string()
            ))
        );
        assert!(matches!(
            bus.send(sender, SimFrame::classic(1, 0x100, [0; 9])),
            Err(SimBusError::InvalidFrame(_))
        ));
        assert!(matches!(
            bus.send(sender, SimFrame::fd(1, 0x100, false, [0; 65])),
            Err(SimBusError::InvalidFrame(_))
        ));
        assert!(matches!(
            bus.send(sender, SimFrame::new(1, 0x100, false, false, true, vec![])),
            Err(SimBusError::InvalidFrame(_))
        ));
        assert!(bus.receive_from_monitor(monitor).is_none());

        bus.send(sender, SimFrame::classic(1, 0x100, [0; 8]))
            .unwrap();
        bus.send(sender, SimFrame::fd(1, 0x100, false, [0; 64]))
            .unwrap();
        assert!(bus.receive_from_monitor(monitor).is_some());
        assert!(bus.receive_from_monitor(monitor).is_some());
    }

    #[test]
    fn slow_recipient_drops_its_oldest_frames_without_affecting_others() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let slow = bus.register_participant(1).unwrap();
        let fast = bus.register_participant(8).unwrap();

        for id in [0x101, 0x102, 0x103] {
            bus.send(sender, SimFrame::classic(1, id, [])).unwrap();
        }
        bus.advance_to(0).unwrap();

        assert_eq!(bus.participant_dropped_frames(slow), Some(2));
        let newest = bus.receive(slow).unwrap();
        assert_eq!(newest.frame.id, 0x103);
        assert!(bus.receive(slow).is_none());

        let fast_ids: Vec<_> = std::iter::from_fn(|| bus.receive(fast))
            .map(|frame| frame.frame.id)
            .collect();
        assert_eq!(fast_ids, vec![0x101, 0x102, 0x103]);
        assert_eq!(bus.participant_dropped_frames(fast), Some(0));
    }

    #[test]
    fn monitor_overflow_keeps_newest_frames_and_counts_drops() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let monitor = bus.register_monitor(1).unwrap();

        for id in [0x101, 0x102] {
            bus.send(sender, SimFrame::classic(1, id, [])).unwrap();
        }

        assert_eq!(bus.monitor_dropped_frames(monitor), Some(1));
        assert_eq!(bus.receive_from_monitor(monitor).unwrap().frame.id, 0x102);
        assert!(bus.receive_from_monitor(monitor).is_none());
    }

    #[test]
    fn closing_a_participant_discards_pending_deliveries_and_rejects_sends() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let receiver = bus.register_participant(8).unwrap();

        bus.send(sender, SimFrame::classic(1, 0x100, [])).unwrap();
        assert!(bus.close_participant(receiver));
        assert!(!bus.close_participant(receiver));
        assert_eq!(bus.advance_to(0).unwrap(), 0);
        assert!(bus.receive(receiver).is_none());
        assert_eq!(
            bus.send(receiver, SimFrame::classic(1, 0x100, [])),
            Err(SimBusError::UnknownParticipant(receiver))
        );
        assert!(bus.participant_dropped_frames(receiver).is_none());
    }

    #[test]
    fn closing_a_session_discards_everything() {
        let mut bus = session();
        let sender = bus.register_participant(8).unwrap();
        let receiver = bus.register_participant(8).unwrap();
        let monitor = bus.register_monitor(8).unwrap();

        bus.send(sender, SimFrame::classic(1, 0x100, [])).unwrap();
        bus.close();

        assert!(bus.is_closed());
        assert_eq!(bus.advance_to(1).unwrap(), 0);
        assert!(bus.receive(receiver).is_none());
        assert!(bus.receive_from_monitor(monitor).is_none());
        assert_eq!(
            bus.send(sender, SimFrame::classic(1, 0x100, [])),
            Err(SimBusError::SessionClosed)
        );
        assert_eq!(bus.register_participant(8), Err(SimBusError::SessionClosed));
        assert_eq!(bus.register_monitor(8), Err(SimBusError::SessionClosed));
    }

    #[test]
    fn clock_cannot_move_backwards_and_capacity_must_be_positive() {
        let mut bus = SimSession::new(10);
        assert_eq!(
            bus.advance_to(9),
            Err(SimBusError::TimeRegression {
                current: 10,
                requested: 9
            })
        );
        assert_eq!(bus.now(), 10);
        assert_eq!(bus.advance_to(10), Ok(0));
        assert_eq!(
            bus.register_participant(0),
            Err(SimBusError::InvalidCapacity)
        );
        assert_eq!(bus.register_monitor(0), Err(SimBusError::InvalidCapacity));
        assert_eq!(
            bus.set_channel_enabled(0, true),
            Err(SimBusError::InvalidChannel(0))
        );
    }
}
