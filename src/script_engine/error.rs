//! Structured script error reporting for the embedded RustPython VM.
//!
//! Every failure mode of a script (compile-time syntax errors, import
//! failures, uncaught Python exceptions and recovered internal VM panics) is
//! converted into a [`ScriptError`] so that the UI, the console log and the
//! HTTP Control API can all present the same diagnostics.

use std::panic::{catch_unwind, AssertUnwindSafe};

use rustpython_vm as vm;
use serde::Serialize;
use vm::{
    builtins::{PyBaseExceptionRef, PyTraceback},
    compiler::{CompileError, CompileOpts, Mode},
    AsObject, VirtualMachine,
};

/// Exception type reported when an internal RustPython panic is recovered.
pub const PANIC_EXC_TYPE: &str = "InternalVMError";

/// High level classification of a script failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ScriptErrorKind {
    SyntaxError,
    ImportError,
    RuntimeError,
    PanicRecovered,
}

impl ScriptErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SyntaxError => "SyntaxError",
            Self::ImportError => "ImportError",
            Self::RuntimeError => "RuntimeError",
            Self::PanicRecovered => "PanicRecovered",
        }
    }
}

/// Structured description of a single script failure.
#[derive(Debug, Clone, Serialize)]
pub struct ScriptError {
    pub kind: ScriptErrorKind,
    /// Python exception class name, e.g. `SyntaxError` or `ZeroDivisionError`.
    pub exc_type: String,
    /// Human readable error summary.
    pub message: String,
    /// 1-based line number inside the active script, when known.
    pub line: Option<usize>,
    /// 1-based column offset inside the active script, when known.
    pub column: Option<usize>,
    /// Full formatted Python traceback (or the recovered panic message).
    pub traceback: String,
}

impl ScriptError {
    /// `line N, col M` style location label, empty when no location is known.
    pub fn location_label(&self) -> String {
        match (self.line, self.column) {
            (Some(line), Some(column)) => format!("line {line}, col {column}"),
            (Some(line), None) => format!("line {line}"),
            _ => String::new(),
        }
    }

    /// One line summary used by the console panel (`<exc_type> (line N): msg`).
    pub fn summary(&self) -> String {
        match self.line {
            Some(line) => format!("{} (line {}): {}", self.exc_type, line, self.message),
            None => format!("{}: {}", self.exc_type, self.message),
        }
    }
}

/// Lifecycle state of a script tab.
#[derive(Debug, Clone, Default)]
pub enum ScriptStatus {
    #[default]
    Idle,
    Running,
    Stopped,
    Failed(ScriptError),
}

impl ScriptStatus {
    /// Lower case label used by the Control API JSON payload.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Failed(_) => "failed",
        }
    }

    pub fn error(&self) -> Option<&ScriptError> {
        match self {
            Self::Failed(err) => Some(err),
            _ => None,
        }
    }
}

/// Convert a compile error (parse or codegen) into a [`ScriptError`].
pub fn parse_error_to_script_error(err: &CompileError, source_name: &str) -> ScriptError {
    let line = err
        .location
        .as_ref()
        .map(|location| location.row.to_usize());
    let column = err
        .location
        .as_ref()
        .map(|location| location.column.to_usize());
    let message = err.error.to_string();
    let traceback = format!(
        "  File \"{source_name}\", line {}, column {}\nSyntaxError: {message}",
        line.unwrap_or(1),
        column.unwrap_or(1),
    );

    ScriptError {
        kind: ScriptErrorKind::SyntaxError,
        exc_type: "SyntaxError".to_string(),
        message,
        line,
        column,
        traceback,
    }
}

/// Convert a Python exception into a [`ScriptError`].
pub fn py_exception_to_script_error(vm: &VirtualMachine, exc: &PyBaseExceptionRef) -> ScriptError {
    let exc_type = exc.class().name().to_string();

    let message = exc
        .as_object()
        .str(vm)
        .map(|text| text.as_str().to_string())
        .unwrap_or_else(|_| exc_type.clone());

    // `SyntaxError` (and friends) carry explicit `lineno` / `offset` attributes;
    // runtime exceptions only expose the location through their traceback.
    let mut line = exc
        .as_object()
        .get_attr("lineno", vm)
        .ok()
        .and_then(|value| value.try_into_value::<usize>(vm).ok())
        .filter(|line| *line > 0);

    let column = exc
        .as_object()
        .get_attr("offset", vm)
        .ok()
        .and_then(|value| value.try_into_value::<usize>(vm).ok())
        .filter(|column| *column > 0);

    if line.is_none() {
        line = traceback_line_number(vm, exc);
    }

    let mut tb_buf = String::new();
    let traceback = if vm.write_exception(&mut tb_buf, exc).is_ok() && !tb_buf.trim().is_empty() {
        tb_buf.trim_end().to_string()
    } else {
        format!("{exc_type}: {message}")
    };

    let kind = match exc_type.as_str() {
        "SyntaxError" | "IndentationError" | "TabError" => ScriptErrorKind::SyntaxError,
        "ImportError" | "ModuleNotFoundError" => ScriptErrorKind::ImportError,
        _ => ScriptErrorKind::RuntimeError,
    };

    ScriptError {
        kind,
        exc_type,
        message,
        line,
        column,
        traceback,
    }
}

/// Line number of the last traceback frame that belongs to `script_name`.
///
/// Runtime exceptions are often raised inside library or helper modules; this
/// maps them back to the line of the user's script that triggered them.
pub fn script_frame_line_number(
    vm: &VirtualMachine,
    exc: &PyBaseExceptionRef,
    script_name: &str,
) -> Option<usize> {
    let traceback = exc.as_object().get_attr("__traceback__", vm).ok()?;
    let traceback = traceback.downcast::<PyTraceback>().ok()?;
    let mut line = None;
    for entry in traceback.iter() {
        if entry.frame.code.co_filename().as_str() == script_name {
            let lineno = entry.lineno.to_usize();
            if lineno > 0 {
                line = Some(lineno);
            }
        }
    }
    line
}

/// Line number of the innermost traceback frame, when the exception has one.
fn traceback_line_number(vm: &VirtualMachine, exc: &PyBaseExceptionRef) -> Option<usize> {
    let mut traceback = exc.as_object().get_attr("__traceback__", vm).ok()?;
    let mut line = None;
    // Bounded walk: guards against malformed or cyclic `tb_next` chains.
    for _ in 0..512 {
        if vm.is_none(&traceback) {
            break;
        }
        if let Some(lineno) = traceback
            .get_attr("tb_lineno", vm)
            .ok()
            .and_then(|value| value.try_into_value::<usize>(vm).ok())
            .filter(|lineno| *lineno > 0)
        {
            line = Some(lineno);
        }
        traceback = traceback.get_attr("tb_next", vm).ok()?;
    }
    line
}

/// Convert a recovered panic payload into a [`ScriptError`].
pub fn panic_to_script_error(panic_payload: Box<dyn std::any::Any + Send>) -> ScriptError {
    let panic_msg = if let Some(message) = panic_payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic_payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "Unknown internal RustPython panic".to_string()
    };

    ScriptError {
        kind: ScriptErrorKind::PanicRecovered,
        exc_type: PANIC_EXC_TYPE.to_string(),
        message: panic_msg.clone(),
        line: None,
        column: None,
        traceback: format!("Recovered VM panic:\n{panic_msg}"),
    }
}

/// Run `op`, converting an unwinding panic into [`ScriptErrorKind::PanicRecovered`].
pub fn run_guarded<F>(op: F) -> Result<(), ScriptError>
where
    F: FnOnce() -> Result<(), ScriptError>,
{
    match catch_unwind(AssertUnwindSafe(op)) {
        Ok(result) => result,
        Err(panic_payload) => Err(panic_to_script_error(panic_payload)),
    }
}

/// Compile `source` without executing it.
///
/// Used by the pre-flight check on **Run** so that syntax errors are reported
/// synchronously without spawning a VM thread.
pub fn check_syntax(source: &str, source_name: &str) -> Result<(), ScriptError> {
    run_guarded(|| {
        vm::compiler::compile(
            source,
            Mode::Exec,
            source_name.to_owned(),
            CompileOpts::default(),
        )
        .map(|_| ())
        .map_err(|err| parse_error_to_script_error(&err, source_name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_error_maps_to_syntax_error_with_location() {
        let source = "def foo(\n  pass";
        let err = vm::compiler::compile(
            source,
            Mode::Exec,
            "broken.py".to_owned(),
            CompileOpts::default(),
        )
        .expect_err("source should not compile");
        let script_error = parse_error_to_script_error(&err, "broken.py");
        assert_eq!(script_error.kind, ScriptErrorKind::SyntaxError);
        assert_eq!(script_error.exc_type, "SyntaxError");
        assert!(script_error.line.is_some());
        assert!(script_error.traceback.contains("broken.py"));
        assert!(script_error.traceback.contains("SyntaxError"));
    }

    #[test]
    fn check_syntax_accepts_valid_source_and_rejects_invalid_source() {
        assert!(check_syntax("x = 1\n", "ok.py").is_ok());

        let err = check_syntax("def foo(\n  pass", "broken.py").unwrap_err();
        assert_eq!(err.kind, ScriptErrorKind::SyntaxError);
        assert!(err.message.contains("syntax") || !err.message.is_empty());
    }

    #[test]
    fn status_labels_and_error_accessors() {
        assert_eq!(ScriptStatus::Idle.as_str(), "idle");
        assert_eq!(ScriptStatus::Running.as_str(), "running");
        assert_eq!(ScriptStatus::Stopped.as_str(), "stopped");

        let err = ScriptError {
            kind: ScriptErrorKind::RuntimeError,
            exc_type: "ValueError".to_string(),
            message: "bad payload".to_string(),
            line: Some(4),
            column: None,
            traceback: "ValueError: bad payload".to_string(),
        };
        assert_eq!(err.location_label(), "line 4");
        assert_eq!(err.summary(), "ValueError (line 4): bad payload");

        let failed = ScriptStatus::Failed(err);
        assert_eq!(failed.as_str(), "failed");
        assert_eq!(
            failed.error().map(|err| err.exc_type.as_str()),
            Some("ValueError")
        );
    }

    #[test]
    fn run_guarded_recovers_internal_panics() {
        let error = run_guarded(|| panic!("vm exploded")).unwrap_err();
        assert_eq!(error.kind, ScriptErrorKind::PanicRecovered);
        assert_eq!(error.exc_type, PANIC_EXC_TYPE);
        assert!(error.message.contains("vm exploded"));
        assert!(error.traceback.contains("Recovered VM panic"));
        assert_eq!(error.line, None);
        assert_eq!(error.column, None);
    }

    #[test]
    fn run_guarded_passes_script_results_through() {
        assert!(run_guarded(|| Ok(())).is_ok());

        let error = run_guarded(|| {
            Err(ScriptError {
                kind: ScriptErrorKind::RuntimeError,
                exc_type: "ValueError".to_string(),
                message: "bad payload".to_string(),
                line: Some(2),
                column: Some(4),
                traceback: "ValueError: bad payload".to_string(),
            })
        })
        .unwrap_err();
        assert_eq!(error.exc_type, "ValueError");
        assert_eq!(error.line, Some(2));
    }
}
