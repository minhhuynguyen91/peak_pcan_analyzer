//! Unified Seed/Key (UDS 0x27 Security Access) abstraction.
//!
//! Provides a single [`SeedKeyProvider`] trait used by the UDS console,
//! Python scripts, and the future vFlash module, plus the 0x27 request/seed
//! -> compute key -> send key state machine.

use std::fmt;
use std::time::Duration;

mod python_provider;
mod vector_dll;

pub use python_provider::PythonProvider;
pub use vector_dll::VectorDllProvider;

/// Request passed to a [`SeedKeyProvider`] to compute a security key.
#[derive(Debug, Clone)]
pub struct KeyGenRequest {
    pub seed: Vec<u8>,
    pub security_level: u32,
    pub variant: String,
    pub options: Option<String>,
    pub max_key_size: usize,
}

impl Default for KeyGenRequest {
    fn default() -> Self {
        Self {
            seed: Vec::new(),
            security_level: 0x01,
            variant: String::new(),
            options: None,
            max_key_size: 64,
        }
    }
}

/// Outcome of a security access exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecurityAccessOutcome {
    /// The ECU returned an all-zero seed: it is already unlocked. No key was sent.
    AlreadyUnlocked { seed: Vec<u8> },
    /// The key was sent and the ECU answered positively.
    Unlocked { seed: Vec<u8>, key: Vec<u8> },
}

/// All errors raised by the security access subsystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecurityError {
    /// The requested seed subfunction is not an odd value in 0x01..=0x7D.
    InvalidSecurityLevel(u32),
    /// The ECU rejected the computed key (NRC 0x35).
    InvalidKey,
    /// Too many failed attempts (NRC 0x36).
    ExceededNumberOfAttempts,
    /// Required time delay not expired (NRC 0x37).
    RequiredTimeDelayNotExpired,
    /// Platform cannot host the requested provider (e.g. Vector DLL on non-Windows).
    UnsupportedPlatform(String),
    /// The SeedKey DLL could not be loaded or is missing required exports.
    InvalidDll(String),
    /// ISO-TP transport error.
    Transport(String),
    /// Timed out waiting for an ECU response.
    Timeout(String),
    /// Error surfaced from a SeedKeyProvider implementation.
    Provider(String),
    /// Negative response for service 0x27.
    Nrc { code: u8, text: String },
    /// Response could not be interpreted as a valid 0x27 exchange PDU.
    UnexpectedResponse(String),
    /// Underlying IO error.
    Io(String),
}

impl fmt::Display for SecurityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecurityError::InvalidSecurityLevel(level) => {
                write!(f, "invalid security level 0x{level:02X}: must be odd and in 0x01..=0x7D")
            }
            SecurityError::InvalidKey => write!(f, "ECU rejected the key (NRC 0x35 InvalidKey)"),
            SecurityError::ExceededNumberOfAttempts => {
                write!(f, "security access attempts exceeded (NRC 0x36)")
            }
            SecurityError::RequiredTimeDelayNotExpired => {
                write!(f, "required time delay not expired (NRC 0x37)")
            }
            SecurityError::UnsupportedPlatform(msg) => write!(f, "unsupported platform: {msg}"),
            SecurityError::InvalidDll(msg) => write!(f, "invalid SeedKey DLL: {msg}"),
            SecurityError::Transport(msg) => write!(f, "UDS transport error: {msg}"),
            SecurityError::Timeout(msg) => write!(f, "UDS response timeout: {msg}"),
            SecurityError::Provider(msg) => write!(f, "seed key provider error: {msg}"),
            SecurityError::Nrc { code, text } => {
                write!(f, "UDS 0x27 negative response NRC 0x{code:02X} ({text})")
            }
            SecurityError::UnexpectedResponse(msg) => write!(f, "unexpected ECU response: {msg}"),
            SecurityError::Io(msg) => write!(f, "IO error: {msg}"),
        }
    }
}

impl std::error::Error for SecurityError {}

/// Valid UDS security access seed subfunctions: odd values 0x01..=0x7D.
pub fn is_valid_seed_level(level: u32) -> bool {
    level >= 0x01 && level <= 0x7D && level % 2 == 1
}

/// All valid seed subfunction levels.
pub fn valid_seed_levels() -> Vec<u32> {
    (0x01..=0x7D).step_by(2).collect()
}

fn nrc_error(code: u8) -> SecurityError {
    match code {
        0x35 => SecurityError::InvalidKey,
        0x36 => SecurityError::ExceededNumberOfAttempts,
        0x37 => SecurityError::RequiredTimeDelayNotExpired,
        code => SecurityError::Nrc {
            code,
            text: format!("NRC 0x{code:02X}"),
        },
    }
}

/// Unified trait implemented by every seed/key backend (Vector DLL, Python
/// script, future built-in algorithms).
pub trait SeedKeyProvider: Send + Sync {
    /// Compute the key for `req`. `seed` is the raw seed bytes returned by
    /// the ECU for `security_level` (the seed subfunction).
    fn generate_key(&self, req: &KeyGenRequest) -> Result<Vec<u8>, SecurityError>;
    /// Human-readable provider name shown in the UI.
    fn name(&self) -> &str;
}

/// Send/receive callbacks driving the 0x27 state machine. `send_pdu` transmits
/// a complete UDS PDU over ISO-TP; `receive_pdu` waits up to `timeout` for the
/// next complete ISO-TP PDU from the ECU (retrying on 0x78 response pending is
/// handled inside the state machine).
pub fn perform_security_access<S, R>(
    provider: &dyn SeedKeyProvider,
    level: u32,
    variant: &str,
    options: Option<&str>,
    mut send_pdu: S,
    mut receive_pdu: R,
    timeout: Duration,
) -> Result<SecurityAccessOutcome, SecurityError>
where
    S: FnMut(&[u8]) -> Result<(), SecurityError>,
    R: FnMut(Duration) -> Result<Vec<u8>, SecurityError>,
{
    if !is_valid_seed_level(level) {
        return Err(SecurityError::InvalidSecurityLevel(level));
    }

    // 1. RequestSeed: [0x27, level]
    send_pdu(&[0x27, level as u8])?;

    // 2. Receive seed response, retrying on 0x78 Response Pending.
    let seed = loop {
        let pdu = receive_pdu(timeout)?;
        if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 && pdu[2] == 0x78 {
            continue; // Response Pending -> keep waiting within the same timeout
        }
        if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 {
            return Err(nrc_error(pdu[2]));
        }
        if pdu.len() >= 2 && pdu[0] == 0x67 && pdu[1] as u32 == level {
            break pdu[2..].to_vec();
        }
        return Err(SecurityError::UnexpectedResponse(format!(
            "expected positive seed response 0x67 0x{level:02X}, got {}",
            pdu.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
        )));
    };

    // ECU already unlocked: all-zero seed -> do not send a key.
    if seed.iter().all(|&b| b == 0x00) {
        return Ok(SecurityAccessOutcome::AlreadyUnlocked { seed });
    }

    // 3. ComputeKey via the provider.
    let key = provider.generate_key(&KeyGenRequest {
        seed: seed.clone(),
        security_level: level,
        variant: variant.to_string(),
        options: options.map(|s| s.to_string()),
        max_key_size: 64,
    })?;

    // 4. SendKey: [0x27, level + 1, key...]
    let mut send_key_pdu = vec![0x27u8, (level + 1) as u8];
    send_key_pdu.extend_from_slice(&key);
    send_pdu(&send_key_pdu)?;

    // 5. Verify positive response [0x67, level + 1].
    let pdu = receive_pdu(timeout)?;
    if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 {
        return Err(nrc_error(pdu[2]));
    }
    if pdu.len() >= 2 && pdu[0] == 0x67 && pdu[1] as u32 == level + 1 {
        Ok(SecurityAccessOutcome::Unlocked { seed, key })
    } else {
        Err(SecurityError::UnexpectedResponse(format!(
            "expected positive key response 0x67 0x{:02X}, got {}",
            level + 1,
            pdu.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    struct XorProvider;
    impl SeedKeyProvider for XorProvider {
        fn generate_key(&self, req: &KeyGenRequest) -> Result<Vec<u8>, SecurityError> {
            let mask = (req.security_level & 0xFF) as u8;
            Ok(req.seed.iter().map(|b| b ^ mask).collect())
        }
        fn name(&self) -> &str {
            "test-xor"
        }
    }

    struct MockTransport {
        sent: Arc<Mutex<Vec<Vec<u8>>>>,
        responses: Arc<Mutex<VecDeque<Vec<u8>>>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                sent: Arc::new(Mutex::new(Vec::new())),
                responses: Arc::new(Mutex::new(VecDeque::new())),
            }
        }
        fn with_response(self, pdu: Vec<u8>) -> Self {
            self.responses.lock().unwrap().push_back(pdu);
            self
        }
    }

    fn make_channels(transport: &MockTransport) -> (
        impl FnMut(&[u8]) -> Result<(), SecurityError> + '_,
        impl FnMut(Duration) -> Result<Vec<u8>, SecurityError> + '_,
    ) {
        let sent = Arc::clone(&transport.sent);
        let responses = Arc::clone(&transport.responses);
        let send = move |pdu: &[u8]| {
            sent.lock().unwrap().push(pdu.to_vec());
            Ok(())
        };
        let recv = move |_timeout: Duration| {
            responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| SecurityError::Timeout("no more mock responses".into()))
        };
        (send, recv)
    }

    #[test]
    fn valid_seed_levels_and_validation() {
        assert!(is_valid_seed_level(0x01));
        assert!(is_valid_seed_level(0x7D));
        assert!(!is_valid_seed_level(0x00));
        assert!(!is_valid_seed_level(0x02));
        assert!(!is_valid_seed_level(0x7E));
        assert_eq!(valid_seed_levels()[0], 0x01);
        assert_eq!(valid_seed_levels().last(), Some(&0x7D));
    }

    #[test]
    fn performs_full_unlock_exchange() {
        let transport = MockTransport::new()
            .with_response(vec![0x67, 0x01, 0x11, 0x22, 0x33])
            .with_response(vec![0x67, 0x02]);
        let (mut send, mut recv) = make_channels(&transport);
        let provider = XorProvider;
        let outcome = perform_security_access(
            &provider,
            0x01,
            "",
            None,
            &mut send,
            &mut recv,
            Duration::from_secs(1),
        )
        .unwrap();
        match outcome {
            SecurityAccessOutcome::Unlocked { seed, key } => {
                assert_eq!(seed, vec![0x11, 0x22, 0x33]);
                assert_eq!(key, vec![0x10, 0x23, 0x32]);
            }
            _ => panic!("expected unlocked, got {outcome:?}"),
        }
        let sent = transport.sent.lock().unwrap();
        assert_eq!(sent[0], vec![0x27, 0x01]);
        assert_eq!(sent[1], vec![0x27, 0x02, 0x10, 0x23, 0x32]);
    }

    #[test]
    fn all_zero_seed_reports_already_unlocked_and_sends_no_key() {
        let transport = MockTransport::new()
            .with_response(vec![0x67, 0x03, 0x00, 0x00])
            .with_response(vec![0x67, 0x02]); // must not be consumed
        let (mut send, mut recv) = make_channels(&transport);
        let provider = XorProvider;
        let outcome = perform_security_access(
            &provider,
            0x03,
            "CommonDiagnostics",
            None,
            &mut send,
            &mut recv,
            Duration::from_secs(1),
        )
        .unwrap();
        matches!(outcome, SecurityAccessOutcome::AlreadyUnlocked { .. });
        let sent = transport.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0], vec![0x27, 0x03]);
    }

    #[test]
    fn nrc_errors_are_mapped() {
        for (nrc, expected) in [
            (0x35, SecurityError::InvalidKey),
            (0x36, SecurityError::ExceededNumberOfAttempts),
            (0x37, SecurityError::RequiredTimeDelayNotExpired),
        ] {
            let transport = MockTransport::new()
                .with_response(vec![0x67, 0x01, 0x11, 0x22])
                .with_response(vec![0x7F, 0x27, nrc]);
            let (mut send, mut recv) = make_channels(&transport);
            let provider = XorProvider;
            let err = perform_security_access(
                &provider, 0x01, "", None, &mut send, &mut recv, Duration::from_secs(1),
            )
            .unwrap_err();
            assert_eq!(err, expected, "NRC 0x{nrc:02X}");
        }
    }

    #[test]
    fn response_pending_is_retried() {
        let transport = MockTransport::new()
            .with_response(vec![0x7F, 0x27, 0x78])
            .with_response(vec![0x67, 0x01, 0xAA])
            .with_response(vec![0x67, 0x02]);
        let (mut send, mut recv) = make_channels(&transport);
        let provider = XorProvider;
        let outcome = perform_security_access(
            &provider, 0x01, "", None, &mut send, &mut recv, Duration::from_secs(1),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            SecurityAccessOutcome::Unlocked { seed, .. } if seed == vec![0xAA]
        ));
    }

    #[test]
    fn invalid_level_is_rejected_before_any_transmit() {
        let transport = MockTransport::new();
        let (mut send, mut recv) = make_channels(&transport);
        let provider = XorProvider;
        let err = perform_security_access(
            &provider, 0x02, "", None, &mut send, &mut recv, Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(matches!(err, SecurityError::InvalidSecurityLevel(0x02)));
        assert!(transport.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn unexpected_positive_response_is_an_error() {
        let transport = MockTransport::new()
            .with_response(vec![0x67, 0x01, 0x01])
            .with_response(vec![0x50, 0x01]);
        let (mut send, mut recv) = make_channels(&transport);
        let provider = XorProvider;
        let err = perform_security_access(
            &provider, 0x01, "", None, &mut send, &mut recv, Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(matches!(err, SecurityError::UnexpectedResponse(_)));
    }
}
