//! Python-backed SeedKeyProvider.
//!
//! Runs the active Python script tab's `generate_key(seed: bytes, level: int,
//! variant: str = "") -> bytes` inside an embedded rustpython VM, so users on
//! Linux/macOS (or without a compiled Vector DLL) can still perform UDS 0x27.

use std::path::PathBuf;
use std::sync::Arc;

use rustpython_vm as vm;
use rustpython_vm::builtins::PyBaseExceptionRef;
use rustpython_vm::object::PyObjectPayload;
use rustpython_vm::builtins::PyBytes;
use rustpython_vm::{Interpreter, PyObjectRef, VirtualMachine};

use crate::script_engine::{make_module, ScriptController};
use crate::uds_security::{KeyGenRequest, SeedKeyProvider, SecurityError};

pub struct PythonProvider {
    controller: Arc<std::sync::Mutex<ScriptController>>,
}

struct ProviderScript {
    code: String,
    path: Option<PathBuf>,
}

impl PythonProvider {
    pub fn new(controller: Arc<std::sync::Mutex<ScriptController>>) -> Self {
        Self { controller }
    }
}

impl SeedKeyProvider for PythonProvider {
    fn generate_key(&self, req: &KeyGenRequest) -> Result<Vec<u8>, SecurityError> {
        let script = {
            let guard = self
                .controller
                .lock()
                .map_err(|_| SecurityError::Provider("Python script controller lock is poisoned".to_string()))?;
            guard
                .active_script()
                .map(|script| ProviderScript {
                    code: script.code.clone(),
                    path: script.path.clone(),
                })
        };
        let Some(script) = script else {
            return Err(SecurityError::Provider(
                "No active Python script selected as SeedKey provider".to_string(),
            ));
        };

        let mut settings = vm::Settings::default();
        if let Some(parent) = script.path.as_deref().and_then(|path| path.parent()) {
            if !parent.as_os_str().is_empty() {
                settings.path_list.push(parent.to_string_lossy().into_owned());
                let libs = parent.join("libs");
                if libs.is_dir() {
                    settings.path_list.push(libs.to_string_lossy().into_owned());
                }
            }
        }
        settings.path_list.push("./scripts/libs".to_string());

        let interp = Interpreter::with_init(settings, |vm| {
            vm.add_native_modules(rustpython_stdlib::get_module_inits());
            vm.add_frozen(rustpython_pylib::FROZEN_STDLIB);
            vm.add_native_module("can_utils", Box::new(make_module));
        });

        interp.enter(|vm| -> Result<Vec<u8>, SecurityError> {
            let scope = vm.new_scope_with_builtins();
            let globals = scope.globals.clone();
            vm.run_code_string(scope, &script.code, "<seed_key_provider>".to_string())
                .map_err(|exc| python_error(vm, &exc))?;

            let func: PyObjectRef = globals
                .get_item("generate_key", vm)
                .map_err(|_| {
                    SecurityError::Provider(
                        "the active Python script exposes no generate_key(seed, level, variant) function".to_string(),
                    )
                })?;

            let result = func.call((
                vm.ctx.new_bytes(req.seed.clone()),
                vm.ctx.new_int(req.security_level),
                vm.ctx.new_str(req.variant.as_str()),
            ), vm)
            .map_err(|exc| python_error(vm, &exc))?;

            let bytes_obj = result
                .downcast_ref::<PyBytes>()
                .ok_or_else(|| {
                    SecurityError::Provider("Python generate_key must return bytes".to_string())
                })?;
            Ok(bytes_obj.as_bytes().to_vec())
        })
    }

    fn name(&self) -> &str {
        "Python Script"
    }
}

fn python_error(vm: &VirtualMachine, exc: &PyBaseExceptionRef) -> SecurityError {
    let mut text = String::new();
    let _ = vm.write_exception(&mut text, exc);
    SecurityError::Provider(format!("Python seed key error: {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_provider_calls_script_generate_key() {
        let mut controller = ScriptController::default();
        let code = r#"
def generate_key(seed: bytes, level: int, variant: str = "") -> bytes:
    mask = level & 0xFF
    return bytes([b ^ mask for b in seed])
"#;
        controller.add_or_reload_script(PathBuf::from("/tmp/security_provider.py"), code.to_string());
        let provider = PythonProvider::new(Arc::new(std::sync::Mutex::new(controller)));

        let req = KeyGenRequest {
            seed: vec![0x11, 0x22, 0x33],
            security_level: 0x01,
            variant: "CommonDiagnostics".to_string(),
            options: None,
            max_key_size: 64,
        };
        let key = provider.generate_key(&req).unwrap();
        assert_eq!(key, vec![0x10, 0x23, 0x32]);
        assert_eq!(provider.name(), "Python Script");
    }

    #[test]
    fn python_provider_errors_without_active_script() {
        let controller = ScriptController::default();
        let provider = PythonProvider::new(Arc::new(std::sync::Mutex::new(controller)));
        let req = KeyGenRequest {
            seed: vec![0xAA],
            security_level: 0x01,
            variant: String::new(),
            options: None,
            max_key_size: 64,
        };
        let err = provider.generate_key(&req).unwrap_err();
        assert!(matches!(err, SecurityError::Provider(_)));
    }
}
