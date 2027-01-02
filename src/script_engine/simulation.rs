use std::fmt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use tokio::sync::mpsc;

use super::endpoint::ScriptEndpoint;
use super::{ScriptController, ScriptEntry};
use crate::sim::service::{ParticipantHandle, SimServiceError, SimulationService};
use crate::state::{SharedStats, WorkerCommand};

const SIMULATION_SCRIPT_INBOX_CAPACITY: usize = 1024;

/// Error returned while attaching a script VM to a simulation session.
#[derive(Debug)]
pub(crate) enum ScriptSimulationError {
    Service(SimServiceError),
    AlreadyRunning,
    ScriptRejected,
}

impl fmt::Display for ScriptSimulationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Service(error) => error.fmt(f),
            Self::AlreadyRunning => write!(f, "script is already running"),
            Self::ScriptRejected => write!(f, "script could not be started"),
        }
    }
}

impl std::error::Error for ScriptSimulationError {}

impl From<SimServiceError> for ScriptSimulationError {
    fn from(error: SimServiceError) -> Self {
        Self::Service(error)
    }
}

/// Connects script VMs to a [`SimulationService`] as independent participants.
///
/// Every script gets its own participant and [`ScriptEndpoint`], so it receives
/// other participants' frames but never its own. Stopping the simulation
/// session closes all participant endpoints, which cancels listener waits,
/// blocking ISO-TP receives, and `sleep_ms`.
pub(crate) struct SimulationScriptRunner {
    service: SimulationService,
    stats: Arc<SharedStats>,
    script_ctrl: Arc<Mutex<ScriptController>>,
    participant_capacity: usize,
    /// Reserved for script functions that still produce worker commands. No
    /// hardware worker exists in simulation, so commands remain unprocessed.
    command_tx: mpsc::UnboundedSender<WorkerCommand>,
    _command_rx: Mutex<mpsc::UnboundedReceiver<WorkerCommand>>,
}

impl SimulationScriptRunner {
    pub(crate) fn new(
        service: SimulationService,
        stats: Arc<SharedStats>,
        script_ctrl: Arc<Mutex<ScriptController>>,
    ) -> Self {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        Self {
            service,
            stats,
            script_ctrl,
            participant_capacity: SIMULATION_SCRIPT_INBOX_CAPACITY,
            command_tx,
            _command_rx: Mutex::new(command_rx),
        }
    }

    /// Attach `script` to the active simulation session and start its VM.
    ///
    /// The returned handle identifies the script's participant for this
    /// session generation. Starting the same script again requires stopping
    /// its previous run first.
    pub(crate) fn start(
        &self,
        script: &ScriptEntry,
    ) -> Result<ParticipantHandle, ScriptSimulationError> {
        if script.is_running.load(Ordering::Relaxed) {
            return Err(ScriptSimulationError::AlreadyRunning);
        }

        let participant = self
            .service
            .register_participant(self.participant_capacity)?;
        let endpoint =
            ScriptEndpoint::simulation_with_faults(participant.clone(), Arc::clone(&self.stats));
        let started = script.start_with_endpoint(
            endpoint.clone(),
            self.command_tx.clone(),
            Arc::clone(&self.stats),
            Arc::clone(&self.script_ctrl),
        );
        if !started {
            endpoint.close();
            return Err(ScriptSimulationError::ScriptRejected);
        }
        Ok(participant)
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::panel::{EnvVar, EnvVarType};
    use crate::script_engine::ScriptStatus;

    fn wait_until_finished(script: &ScriptEntry) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !script.is_running.load(Ordering::Relaxed),
            "script {} did not exit; status: {:?}, last status: {:?}",
            script.name,
            script.status(),
            script.last_status.lock().map(|status| status.clone())
        );
    }

    fn wait_for_status(script: &ScriptEntry, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if script.last_status.lock().unwrap().contains(expected) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "script status did not contain {expected:?}; current status: {:?}",
            script.last_status.lock().map(|status| status.clone())
        );
    }

    fn runner(service: &SimulationService) -> SimulationScriptRunner {
        SimulationScriptRunner::new(
            service.clone(),
            Arc::new(SharedStats::default()),
            Arc::new(Mutex::new(ScriptController::default())),
        )
    }

    #[test]
    fn responder_and_tester_scripts_exchange_isotp_frames_as_participants() {
        let service = SimulationService::new();
        service.start(true, false).unwrap();
        let monitor = service.register_monitor(64).unwrap();
        let runner = runner(&service);

        let responder = ScriptEntry::new(
            "responder.py",
            None,
            r#"
import bus

while True:
    @bus.wait_for_message(0x7E0, 5000, channel=1)
    def respond(status):
        if status == 1:
            send_isotp1(0x7E8, 0x7E0, [0x62, 0xF1, 0x90])

    if respond == -1:
        break
"#,
        );
        let tester = ScriptEntry::new(
            "tester.py",
            None,
            r#"
response = request_isotp1(0x7E0, 0x7E8, [0x22, 0xF1, 0x90], 5000)
assert list(response) == [0x62, 0xF1, 0x90], response
"#,
        );

        let responder_handle = runner.start(&responder).unwrap();
        let tester_handle = runner.start(&tester).unwrap();
        assert_eq!(responder_handle.generation(), tester_handle.generation());
        assert_ne!(responder_handle.id(), tester_handle.id());

        wait_for_status(&tester, "Finished successfully");
        wait_until_finished(&tester);
        assert!(!matches!(tester.status(), ScriptStatus::Failed(_)));

        let request = monitor
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(request.sender, tester_handle.id());
        assert_eq!(request.frame.channel, 1);
        assert_eq!(request.frame.id, 0x7E0);
        assert!(!request.frame.is_fd);
        assert_eq!(request.frame.data, vec![0x03, 0x22, 0xF1, 0x90, 0, 0, 0, 0]);

        let response = monitor
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(response.sender, responder_handle.id());
        assert_eq!(response.frame.channel, 1);
        assert_eq!(response.frame.id, 0x7E8);
        assert_eq!(
            response.frame.data,
            vec![0x03, 0x62, 0xF1, 0x90, 0, 0, 0, 0]
        );
        assert!(
            monitor.try_receive().unwrap().is_none(),
            "each frame must appear in the monitor trace exactly once"
        );
        assert!(responder.is_running.load(Ordering::Relaxed));

        service.stop().unwrap();
        wait_until_finished(&responder);
    }

    #[test]
    fn session_stop_interrupts_outstanding_request_and_wait() {
        let service = SimulationService::new();
        service.start(true, false).unwrap();
        let monitor = service.register_monitor(64).unwrap();
        let runner = runner(&service);

        let requester = ScriptEntry::new(
            "requester.py",
            None,
            "request_isotp1(0x7E0, 0x7E8, [0x22, 0xF1, 0x90], 30000)",
        );
        let waiter = ScriptEntry::new(
            "waiter.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x700, 30000)
def wait(status):
    pass
"#,
        );
        let requester_handle = runner.start(&requester).unwrap();
        let waiter_handle = runner.start(&waiter).unwrap();

        let request = monitor
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(request.frame.id, 0x7E0);
        requester_handle.wait_until_receiving_for_tests();
        waiter_handle.wait_until_receiving_for_tests();

        service.stop().unwrap();
        wait_until_finished(&requester);
        wait_until_finished(&waiter);
        assert!(matches!(
            requester.status(),
            ScriptStatus::Failed(error)
                if error.message.contains("simulation endpoint is closed")
        ));
    }

    #[test]
    fn session_stop_interrupts_sleep_ms_and_lets_vm_exit() {
        let service = SimulationService::new();
        service.start(true, false).unwrap();
        let monitor = service.register_monitor(16).unwrap();
        let runner = runner(&service);

        let script = ScriptEntry::new(
            "sleeper.py",
            None,
            "send_can1(0x100, [1])\nsleep_ms(30000)\nsend_can1(0x101, [2])",
        );
        runner.start(&script).unwrap();
        let first = monitor
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(first.frame.id, 0x100);

        service.stop().unwrap();
        wait_until_finished(&script);
    }

    #[test]
    fn restarted_session_ignores_a_late_script_from_the_previous_session() {
        let service = SimulationService::new();
        let stats = Arc::new(SharedStats::default());
        stats
            .env_vars
            .lock()
            .unwrap()
            .insert("release".to_string(), EnvVar::new(EnvVarType::Int(0)));
        let runner = SimulationScriptRunner::new(
            service.clone(),
            Arc::clone(&stats),
            Arc::new(Mutex::new(ScriptController::default())),
        );

        let first_generation = service.start(true, true).unwrap();
        let late = ScriptEntry::new(
            "late.py",
            None,
            "while get_env('release') != 1:\n    pass\nsend_can1(0x555, [0xAA])\n",
        );
        let late_handle = runner.start(&late).unwrap();
        assert_eq!(late_handle.generation(), first_generation);
        service.stop().unwrap();

        let second_generation = service.start(true, true).unwrap();
        assert_ne!(first_generation, second_generation);
        let monitor = service.register_monitor(16).unwrap();

        let fresh = ScriptEntry::new("fresh.py", None, "send_can1(0x666, [0xBB])");
        let fresh_handle = runner.start(&fresh).unwrap();
        assert_eq!(fresh_handle.generation(), second_generation);
        wait_for_status(&fresh, "Finished successfully");
        wait_until_finished(&fresh);

        let fresh_frame = monitor
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(fresh_frame.sender, fresh_handle.id());
        assert_eq!(fresh_frame.frame.id, 0x666);

        stats
            .env_vars
            .lock()
            .unwrap()
            .get_mut("release")
            .unwrap()
            .value = EnvVarType::Int(1);
        wait_until_finished(&late);
        assert!(matches!(
            late.status(),
            ScriptStatus::Failed(error) if error.message.contains("handle belongs to session")
        ));
        assert!(
            monitor.try_receive().unwrap().is_none(),
            "the old session's late script must not send into the restarted session"
        );
    }
}
