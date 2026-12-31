use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};

use rustpython_vm as vm;
use vm::{function::OptionalArg, PyObjectRef, VirtualMachine};

use super::{extract_byte_list, format_python_error};
use crate::state::{CanMessage, SharedStats, WorkerCommand};

const DEFAULT_CYCLIC_INTERVAL_MS: f64 = 100.0;

pub(super) struct CyclicTxTask {
    pub(super) channel: u8,
    pub(super) id: u32,
    pub(super) is_fd: bool,
    pub(super) data: Vec<u8>,
    pub(super) interval: Duration,
    pub(super) next_due: Instant,
    pub(super) callback: PyObjectRef,
}

#[derive(Clone, Copy)]
pub(super) enum MessagePattern {
    Any,
    Id(u32),
}

#[derive(Clone, Copy)]
pub(super) struct MessageFilter {
    pub(super) pattern: MessagePattern,
    pub(super) channel: Option<u8>,
}

impl MessageFilter {
    pub(super) fn matches(self, message: &CanMessage) -> bool {
        let channel_ok = match self.channel {
            Some(expected_ch) => message.channel == expected_ch,
            None => true,
        };
        let id_ok = match self.pattern {
            MessagePattern::Any => true,
            MessagePattern::Id(expected_id) => message.id == expected_id,
        };
        channel_ok && id_ok
    }
}

pub(super) fn register_bus_module(
    vm: &VirtualMachine,
    scope: &vm::scope::Scope,
    callbacks: &Rc<RefCell<Vec<(MessageFilter, PyObjectRef)>>>,
    env_var_callbacks: &Rc<RefCell<Vec<(String, PyObjectRef)>>>,
    cyclic_tasks: &Rc<RefCell<Vec<CyclicTxTask>>>,
    stats: &Arc<SharedStats>,
    stop_flag: &Arc<AtomicBool>,
) -> vm::PyResult<PyObjectRef> {
    let callback_registry = Rc::clone(callbacks);
    let on_message = vm.new_function(
        "on_message",
        move |args: vm::function::FuncArgs, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
            let pattern = args.args.first().cloned().ok_or_else(|| {
                vm.new_type_error("on_message requires a CAN ID or '*'".to_string())
            })?;
            let channel = optional_channel_arg(&args, 1, vm)?;
            let parsed_pattern = parse_message_pattern(pattern, vm)?;
            let parsed_channel = parse_channel_arg(channel, vm)?;
            let filter = MessageFilter {
                pattern: parsed_pattern,
                channel: parsed_channel,
            };
            let callback_registry = Rc::clone(&callback_registry);
            let decorator = vm.new_function(
                "register_message_handler",
                move |callback: PyObjectRef, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
                    if !callback.is_callable() {
                        return Err(vm.new_type_error(
                            "on_message decorator requires a callable".to_string(),
                        ));
                    }
                    callback_registry
                        .borrow_mut()
                        .push((filter, callback.clone()));
                    Ok(callback)
                },
            );
            Ok(decorator.into())
        },
    );

    let bus_module = vm.new_module("bus", vm.ctx.new_dict(), None);
    bus_module.set_attr("on_message", on_message, vm)?;

    let env_var_registry = Rc::clone(env_var_callbacks);
    let on_env_var = vm.new_function(
        "on_env_var",
        move |name: String, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
            let registry = Rc::clone(&env_var_registry);
            let decorator = vm.new_function(
                "register_env_var_handler",
                move |callback: PyObjectRef, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
                    if !callback.is_callable() {
                        return Err(vm.new_type_error(
                            "on_env_var decorator requires a callable".to_string(),
                        ));
                    }
                    registry.borrow_mut().push((name.clone(), callback.clone()));
                    Ok(callback)
                },
            );
            Ok(decorator.into())
        },
    );
    bus_module.set_attr("on_env_var", on_env_var, vm)?;

    let wait_stats = Arc::clone(stats);
    let wait_cancel = Arc::clone(stop_flag);
    let wait_for_message = vm.new_function(
        "wait_for_message",
        move |args: vm::function::FuncArgs, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
            let message_id = args.args.first().cloned().ok_or_else(|| {
                vm.new_type_error("wait_for_message requires a CAN ID".to_string())
            })?;
            let timeout_ms = args.args.get(1).cloned().ok_or_else(|| {
                vm.new_type_error("wait_for_message requires timeout_ms".to_string())
            })?;
            let channel = optional_channel_arg(&args, 2, vm)?;
            let parsed_id = parse_wait_message_id(message_id, vm);
            let parsed_timeout = parse_wait_timeout_ms(timeout_ms, vm);
            let parsed_channel = parse_channel_arg(channel, vm)?;
            let stats = Arc::clone(&wait_stats);
            let cancel = Arc::clone(&wait_cancel);

            let decorator = vm.new_function(
                "wait_for_message_decorator",
                move |callback: PyObjectRef, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
                    if !callback.is_callable() {
                        return Err(vm.new_type_error(
                            "wait_for_message decorator requires a callable".to_string(),
                        ));
                    }

                    let result = match (parsed_id, parsed_timeout) {
                        (Some(id), Some(ms)) => {
                            wait_for_can_message(&stats, &cancel, id, ms, parsed_channel)
                        }
                        _ => -1,
                    };

                    let status_obj: PyObjectRef = vm.ctx.new_int(result).into();
                    invoke_wait_callback(&callback, &status_obj, vm)?;
                    Ok(status_obj)
                },
            );
            Ok(decorator.into())
        },
    );
    bus_module.set_attr("wait_for_message", wait_for_message, vm)?;

    for (name, is_fd) in [("send_can_cyclic", false), ("send_can_fd_cyclic", true)] {
        let cyclic_registry = Rc::clone(cyclic_tasks);
        let decorator_factory = vm.new_function(
            name,
            move |args: vm::function::FuncArgs, vm: &VirtualMachine| -> vm::PyResult<PyObjectRef> {
                let (channel, id, data, interval) = parse_cyclic_args(&args, is_fd, vm)?;
                let cyclic_registry = Rc::clone(&cyclic_registry);
                let decorator = vm.new_function(
                    "register_cyclic_tx",
                    move |callback: PyObjectRef,
                          vm: &VirtualMachine|
                          -> vm::PyResult<PyObjectRef> {
                        if !callback.is_callable() {
                            return Err(
                                vm.new_type_error(format!("{name} decorator requires a callable"))
                            );
                        }
                        cyclic_registry.borrow_mut().push(CyclicTxTask {
                            channel,
                            id,
                            is_fd,
                            data: data.clone(),
                            interval,
                            next_due: Instant::now(),
                            callback: callback.clone(),
                        });
                        Ok(callback)
                    },
                );
                Ok(decorator.into())
            },
        );
        let fn_obj: PyObjectRef = decorator_factory.into();
        bus_module.set_attr(name, fn_obj.clone(), vm)?;
        scope.globals.set_item(name, fn_obj, vm)?;
    }

    let bus_object: PyObjectRef = bus_module.into();
    let sys_modules = vm.sys_module.get_attr("modules", vm)?;
    sys_modules.set_item("bus", bus_object.clone(), vm)?;
    scope.globals.set_item("bus", bus_object, vm)?;

    let message_class_code = r#"
class _CANMessage:
    def __init__(self, id, dlc, data, channel):
        self.id = id
        self.dlc = dlc
        self.data = data
        self.channel = channel

    def byte(self, index):
        return self.data[index]
"#;
    vm.run_code_string(
        scope.clone(),
        message_class_code,
        "<CAN message type>".to_string(),
    )?;
    scope.globals.get_item("_CANMessage", vm)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_message_listener_loop(
    vm: &VirtualMachine,
    callbacks: &Rc<RefCell<Vec<(MessageFilter, PyObjectRef)>>>,
    env_var_callbacks: &Rc<RefCell<Vec<(String, PyObjectRef)>>>,
    cyclic_tasks: &Rc<RefCell<Vec<CyclicTxTask>>>,
    message_class: &PyObjectRef,
    main_loop: Option<&PyObjectRef>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    stop_flag: &AtomicBool,
    callback_active: &AtomicBool,
    status: &Mutex<String>,
    import_path_hint: &str,
) -> String {
    let handler_count = callbacks.borrow().len();
    let env_var_handler_count = env_var_callbacks.borrow().len();
    let cyclic_count = cyclic_tasks.borrow().len();
    if handler_count == 0 && env_var_handler_count == 0 && cyclic_count == 0 {
        return "Finished successfully".to_string();
    }

    let subscription = if handler_count > 0 {
        let (message_tx, message_rx) = std_mpsc::sync_channel(1024);
        match stats.subscribe_script_messages(message_tx) {
            Ok((subscription_id, dropped_frames)) => {
                Some((message_rx, subscription_id, dropped_frames))
            }
            Err(error) => return format!("Message subscription failed: {error}"),
        }
    } else {
        None
    };

    let env_var_subscription = if env_var_handler_count > 0 {
        let (env_var_tx, env_var_rx) = std_mpsc::channel();
        match stats.subscribe_script_env_vars(env_var_tx) {
            Ok(subscription_id) => Some((env_var_rx, subscription_id)),
            Err(error) => return format!("Env Var subscription failed: {error}"),
        }
    } else {
        None
    };

    if let Ok(mut current_status) = status.lock() {
        let listening = match (handler_count, env_var_handler_count) {
            (0, 0) => String::new(),
            (0, env) => format!("Listening for Env Var changes ({env} handler(s))"),
            (can, 0) => format!("Listening for CAN messages ({can} handler(s))"),
            (can, env) => format!("Listening ({can} CAN + {env} Env Var handler(s))"),
        };
        *current_status = match (listening.is_empty(), cyclic_count) {
            (true, cyclic) => format!("Running cyclic TX ({cyclic} task(s))"),
            (false, 0) => listening,
            (false, cyclic) => format!("{listening} & cyclic TX ({cyclic} task(s))"),
        };
    }

    let mut listener_status = "Stopped by user".to_string();
    while !stop_flag.load(Ordering::Relaxed) {
        let tick_timeout = next_cyclic_wait(&cyclic_tasks.borrow()).min(Duration::from_millis(50));

        if let Some((message_rx, _, dropped_frames)) = &subscription {
            match message_rx.recv_timeout(tick_timeout) {
                Ok(message) => {
                    let dropped = dropped_frames.swap(0, Ordering::Relaxed);
                    if dropped > 0 {
                        if let Ok(mut current_status) = status.lock() {
                            *current_status = format!(
                                "Listening for CAN messages ({dropped} queued frame(s) dropped)"
                            );
                        }
                    }

                    let handlers: Vec<PyObjectRef> = callbacks
                        .borrow()
                        .iter()
                        .filter(|(filter, _)| filter.matches(&message))
                        .map(|(_, callback)| callback.clone())
                        .collect();

                    if !handlers.is_empty() {
                        match make_python_message(vm, message_class, &message) {
                            Ok(message_object) => {
                                for callback in handlers {
                                    callback_active.store(true, Ordering::Relaxed);
                                    let result = callback.call((message_object.clone(),), vm);
                                    callback_active.store(false, Ordering::Relaxed);
                                    if let Err(exc) = result {
                                        if let Ok(mut current_status) = status.lock() {
                                            *current_status =
                                                format_python_error(vm, &exc, import_path_hint);
                                        }
                                    }
                                }
                            }
                            Err(exc) => {
                                if let Ok(mut current_status) = status.lock() {
                                    *current_status =
                                        format_python_error(vm, &exc, import_path_hint);
                                }
                            }
                        }
                    }
                }
                Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                    listener_status = "CAN message subscription closed".to_string();
                    break;
                }
            }
        } else {
            std::thread::sleep(tick_timeout);
        }

        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        if let Some((env_var_rx, _)) = &env_var_subscription {
            for name in env_var_rx.try_iter() {
                let handlers: Vec<PyObjectRef> = env_var_callbacks
                    .borrow()
                    .iter()
                    .filter(|(registered_name, _)| registered_name == &name)
                    .map(|(_, callback)| callback.clone())
                    .collect();
                if handlers.is_empty() {
                    continue;
                }
                let value = {
                    let Ok(env_vars) = stats.env_vars.lock() else {
                        listener_status = "Env Var store lock is poisoned".to_string();
                        break;
                    };
                    let Some(var) = env_vars.get(&name) else {
                        continue;
                    };
                    match super::env_var_to_pyobj(vm, &var.value) {
                        Ok(value) => value,
                        Err(exc) => {
                            listener_status = format_python_error(vm, &exc, import_path_hint);
                            continue;
                        }
                    }
                };
                let py_name: PyObjectRef = vm.ctx.new_str(name.as_str()).into();
                for callback in handlers {
                    callback_active.store(true, Ordering::Relaxed);
                    let result = callback.call((py_name.clone(), value.clone()), vm);
                    callback_active.store(false, Ordering::Relaxed);
                    if let Err(exc) = result {
                        if let Ok(mut current_status) = status.lock() {
                            *current_status = format_python_error(vm, &exc, import_path_hint);
                        }
                    }
                }
            }
        }

        run_due_cyclic_tasks(
            vm,
            &mut cyclic_tasks.borrow_mut(),
            cmd_tx,
            status,
            import_path_hint,
        );

        if let Some(main_loop) = main_loop {
            if let Err(exc) = main_loop.call((), vm) {
                if let Ok(mut current_status) = status.lock() {
                    *current_status = format_python_error(vm, &exc, import_path_hint);
                }
            }
        }
    }

    if let Some((_, subscription_id, _)) = subscription {
        if let Err(error) = stats.unsubscribe_script_messages(subscription_id) {
            return format!("Message subscription cleanup failed: {error}");
        }
        if let Some((_, subscription_id)) = env_var_subscription {
            if let Err(error) = stats.unsubscribe_script_env_vars(subscription_id) {
                return format!("Env Var subscription cleanup failed: {error}");
            }
        }
    }
    listener_status
}

pub(super) fn parse_channel_arg(
    channel: OptionalArg<PyObjectRef>,
    vm: &VirtualMachine,
) -> vm::PyResult<Option<u8>> {
    match channel {
        OptionalArg::Missing => Ok(None),
        OptionalArg::Present(obj) => {
            if vm.is_none(&obj) {
                return Ok(None);
            }
            let ch: u8 = obj.try_into_value(vm)?;
            if ch == 1 || ch == 2 {
                Ok(Some(ch))
            } else {
                Err(vm.new_value_error("channel must be 1 or 2".to_string()))
            }
        }
    }
}

fn optional_channel_arg(
    args: &vm::function::FuncArgs,
    position: usize,
    vm: &VirtualMachine,
) -> vm::PyResult<OptionalArg<PyObjectRef>> {
    if args.args.len() > position + 1 || args.kwargs.keys().any(|name| name != "channel") {
        return Err(vm.new_type_error("unexpected argument to bus message decorator".to_string()));
    }

    match (args.args.get(position), args.kwargs.get("channel")) {
        (Some(_), Some(_)) => {
            Err(vm.new_type_error("channel specified more than once".to_string()))
        }
        (Some(channel), None) => Ok(OptionalArg::Present(channel.clone())),
        (None, Some(channel)) => Ok(OptionalArg::Present(channel.clone())),
        (None, None) => Ok(OptionalArg::Missing),
    }
}

pub(super) fn parse_wait_timeout_ms(timeout_ms: PyObjectRef, vm: &VirtualMachine) -> Option<f64> {
    let ms = if let Ok(value) = timeout_ms.clone().try_into_value::<f64>(vm) {
        value
    } else {
        timeout_ms.try_into_value::<i64>(vm).ok()? as f64
    };
    (ms.is_finite() && ms >= 0.0).then_some(ms)
}

fn parse_wait_message_id(message_id: PyObjectRef, vm: &VirtualMachine) -> Option<u32> {
    let id = message_id.try_into_value::<u32>(vm).ok()?;
    (id <= 0x1FFF_FFFF).then_some(id)
}

fn wait_for_can_message(
    stats: &SharedStats,
    stop_flag: &AtomicBool,
    message_id: u32,
    timeout_ms: f64,
    channel: Option<u8>,
) -> i32 {
    let (wait_tx, wait_rx) = std_mpsc::sync_channel(256);
    let Ok((sub_id, _)) = stats.subscribe_script_messages(wait_tx) else {
        return -1;
    };

    let deadline = Instant::now() + Duration::from_secs_f64(timeout_ms / 1000.0);
    let mut result = -1;

    while !stop_flag.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        match wait_rx.recv_timeout(slice) {
            Ok(msg)
                if msg.id == message_id
                    && channel.map_or(true, |expected_ch| msg.channel == expected_ch) =>
            {
                result = 1;
                break;
            }
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if stats.unsubscribe_script_messages(sub_id).is_err() {
        return -1;
    }
    result
}

fn invoke_wait_callback(
    callback: &PyObjectRef,
    status_obj: &PyObjectRef,
    vm: &VirtualMachine,
) -> vm::PyResult<()> {
    let arg_count = callback
        .get_attr("__code__", vm)
        .and_then(|code| code.get_attr("co_argcount", vm))
        .and_then(|count| count.try_into_value::<usize>(vm))
        .ok();

    match arg_count {
        Some(0) => {
            callback.call((), vm)?;
        }
        _ => {
            callback.call((status_obj.clone(),), vm)?;
        }
    }
    Ok(())
}

fn parse_message_pattern(
    pattern: PyObjectRef,
    vm: &VirtualMachine,
) -> vm::PyResult<MessagePattern> {
    if let Ok(id) = pattern.clone().try_into_value::<u32>(vm) {
        if id <= 0x1FFF_FFFF {
            return Ok(MessagePattern::Id(id));
        }
        return Err(vm.new_value_error("CAN message ID must fit in 29 bits".to_string()));
    }

    match pattern.try_into_value::<String>(vm) {
        Ok(pattern) if pattern == "*" => Ok(MessagePattern::Any),
        _ => Err(vm.new_value_error(
            "on_message pattern must be a CAN ID or the wildcard '*'".to_string(),
        )),
    }
}

fn make_python_message(
    vm: &VirtualMachine,
    message_class: &PyObjectRef,
    message: &CanMessage,
) -> vm::PyResult<PyObjectRef> {
    let data = vm.ctx.new_list(
        message
            .data
            .iter()
            .map(|byte| vm.ctx.new_int(*byte as u32).into())
            .collect(),
    );
    let args = vec![
        vm.ctx.new_int(message.id).into(),
        vm.ctx.new_int(message.dlc as u32).into(),
        data.into(),
        vm.ctx.new_int(message.channel as u32).into(),
    ];
    message_class.call(args, vm)
}

fn parse_cyclic_args(
    args: &vm::function::FuncArgs,
    is_fd: bool,
    vm: &VirtualMachine,
) -> vm::PyResult<(u8, u32, Vec<u8>, Duration)> {
    if args.args.len() > 4 {
        return Err(vm.new_type_error("too many positional arguments".to_string()));
    }
    for key in args.kwargs.keys() {
        if !matches!(
            key.as_str(),
            "channel" | "message_id" | "id" | "data" | "interval_ms" | "cycle_ms"
        ) {
            return Err(vm.new_type_error(format!("unexpected keyword argument '{key}'")));
        }
    }

    let channel_obj = match (args.args.first(), args.kwargs.get("channel")) {
        (Some(_), Some(_)) => {
            return Err(vm.new_type_error("channel specified more than once".to_string()))
        }
        (Some(v), None) | (None, Some(v)) => v.clone(),
        (None, None) => {
            return Err(vm.new_type_error("missing required argument 'channel'".to_string()))
        }
    };
    let channel: u8 = channel_obj.try_into_value(vm)?;
    if channel != 1 && channel != 2 {
        return Err(vm.new_value_error("channel must be 1 or 2".to_string()));
    }

    let kw_id = args
        .kwargs
        .get("message_id")
        .or_else(|| args.kwargs.get("id"));
    if args.kwargs.contains_key("message_id") && args.kwargs.contains_key("id") {
        return Err(vm.new_type_error("message_id specified more than once".to_string()));
    }
    let id_obj = match (args.args.get(1), kw_id) {
        (Some(_), Some(_)) => {
            return Err(vm.new_type_error("message_id specified more than once".to_string()))
        }
        (Some(v), None) | (None, Some(v)) => v.clone(),
        (None, None) => {
            return Err(vm.new_type_error("missing required argument 'message_id'".to_string()))
        }
    };
    let id: u32 = id_obj.try_into_value(vm)?;
    if id > 0x1FFF_FFFF {
        return Err(vm.new_value_error("CAN message ID must fit in 29 bits".to_string()));
    }

    let data_obj = match (args.args.get(2), args.kwargs.get("data")) {
        (Some(_), Some(_)) => {
            return Err(vm.new_type_error("data specified more than once".to_string()))
        }
        (Some(v), None) | (None, Some(v)) => v.clone(),
        (None, None) => {
            return Err(vm.new_type_error("missing required argument 'data'".to_string()))
        }
    };
    let data_list: vm::builtins::PyListRef = data_obj.try_into_value(vm)?;
    let data = extract_byte_list(&data_list, vm)?;
    let max_len = if is_fd { 64 } else { 8 };
    if data.len() > max_len {
        return Err(vm.new_value_error(format!(
            "payload length {} exceeds maximum {} bytes",
            data.len(),
            max_len
        )));
    }

    let kw_interval = args
        .kwargs
        .get("interval_ms")
        .or_else(|| args.kwargs.get("cycle_ms"));
    if args.kwargs.contains_key("interval_ms") && args.kwargs.contains_key("cycle_ms") {
        return Err(vm.new_type_error("interval_ms specified more than once".to_string()));
    }
    let interval_ms = match (args.args.get(3), kw_interval) {
        (Some(_), Some(_)) => {
            return Err(vm.new_type_error("interval_ms specified more than once".to_string()))
        }
        (Some(v), None) | (None, Some(v)) => {
            if let Ok(ms) = v.clone().try_into_value::<f64>(vm) {
                ms
            } else {
                v.clone().try_into_value::<i64>(vm)? as f64
            }
        }
        (None, None) => DEFAULT_CYCLIC_INTERVAL_MS,
    };
    if !interval_ms.is_finite() || interval_ms <= 0.0 {
        return Err(vm.new_value_error("interval_ms must be greater than 0".to_string()));
    }

    Ok((
        channel,
        id,
        data,
        Duration::from_secs_f64(interval_ms / 1000.0),
    ))
}

fn next_cyclic_wait(tasks: &[CyclicTxTask]) -> Duration {
    if tasks.is_empty() {
        return Duration::from_millis(50);
    }
    let now = Instant::now();
    let earliest = tasks
        .iter()
        .map(|task| task.next_due.saturating_duration_since(now))
        .min()
        .unwrap_or(Duration::from_millis(50));
    earliest.clamp(Duration::from_millis(1), Duration::from_millis(50))
}

fn run_due_cyclic_tasks(
    vm: &VirtualMachine,
    tasks: &mut [CyclicTxTask],
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    status: &Mutex<String>,
    import_path_hint: &str,
) {
    let now = Instant::now();
    for task in tasks.iter_mut() {
        if now < task.next_due {
            continue;
        }
        while task.next_due <= now {
            task.next_due += task.interval;
        }

        let arg_count = task
            .callback
            .get_attr("__code__", vm)
            .and_then(|code| code.get_attr("co_argcount", vm))
            .and_then(|count| count.try_into_value::<usize>(vm))
            .ok();

        let call_result = match arg_count {
            Some(0) => task.callback.call((), vm),
            _ => {
                let py_data = vm.ctx.new_list(
                    task.data
                        .iter()
                        .map(|byte| vm.ctx.new_int(*byte as u32).into())
                        .collect(),
                );
                task.callback.call((PyObjectRef::from(py_data),), vm)
            }
        };

        match call_result {
            Ok(ret) if !vm.is_none(&ret) => {
                let max_len = if task.is_fd { 64 } else { 8 };
                match ret
                    .try_into_value::<vm::builtins::PyListRef>(vm)
                    .and_then(|list| extract_byte_list(&list, vm))
                {
                    Ok(new_data) if new_data.len() <= max_len => {
                        task.data = new_data;
                    }
                    Ok(new_data) => {
                        let exc = vm.new_value_error(format!(
                            "payload length {} exceeds maximum {} bytes",
                            new_data.len(),
                            max_len
                        ));
                        if let Ok(mut current_status) = status.lock() {
                            *current_status = format_python_error(vm, &exc, import_path_hint);
                        }
                    }
                    Err(exc) => {
                        if let Ok(mut current_status) = status.lock() {
                            *current_status = format_python_error(vm, &exc, import_path_hint);
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(exc) => {
                if let Ok(mut current_status) = status.lock() {
                    *current_status = format_python_error(vm, &exc, import_path_hint);
                }
            }
        }

        let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
            channel: task.channel,
            id: task.id,
            is_extended: task.id > 0x7FF,
            is_fd: task.is_fd,
            brs: task.is_fd,
            data: task.data.clone(),
        });
    }
}
