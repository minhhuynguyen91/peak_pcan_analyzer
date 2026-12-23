use std::fs;

use eframe::egui::{self, Color32, RichText};

use crate::script_engine::ScriptController;
use crate::ui::theme::AppColors;

pub(super) fn render_toolbar(
    script: &mut ScriptController,
    hw_running: bool,
    active_running: bool,
    trigger_start: &mut bool,
    trigger_stop: &mut bool,
    ctx: &egui::Context,
) {
    egui::TopBottomPanel::top("script_toolbar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let can_run = hw_running && !active_running;
            let run_btn = egui::Button::new(
                RichText::new("▶ Run Script")
                    .strong()
                    .color(if can_run { Color32::WHITE } else { Color32::GRAY }),
            )
            .fill(if can_run {
                AppColors::START_GREEN
            } else {
                Color32::from_rgb(45, 55, 48)
            });

            if ui
                .add_enabled(can_run, run_btn)
                .on_hover_text("Start hardware measurement first")
                .clicked()
            {
                *trigger_start = true;
            }

            if ui
                .add_enabled(active_running, egui::Button::new("⏹ Stop Script"))
                .clicked()
            {
                *trigger_stop = true;
            }

            ui.separator();

            if ui.button("➕ New").clicked() {
                script.add_new_script();
            }

            if ui.button("📂 Load .py").clicked() {
                load_scripts_with_dialog(script);
            }

            if ui.button("💾 Save .py").clicked() {
                save_active_script_with_dialog(script);
            }

            if ui.button("❔ Help").clicked() {
                script.show_help_window = true;
            }
        });

        if let Some(active) = script.active_script() {
            if let Ok(status) = active.last_status.lock() {
                ui.label(
                    RichText::new(format!("[{}] Status: {status}", active.name))
                        .color(AppColors::DBC_NAME),
                );
            }
        }
        ui.add_space(4.0);
    });
}

pub(super) fn render_help_window(script: &mut ScriptController, ctx: &egui::Context) {
    if !script.show_help_window {
        return;
    }

    let mut is_open = script.show_help_window;
    egui::Window::new("Python Script Help")
        .open(&mut is_open)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(520.0)
                .show(ui, |ui| {
                    ui.heading("CAN commands");
                    ui.label("The embedded interpreter exposes these application functions:");
                    ui.add_space(6.0);

                    egui::Grid::new("python_script_help_commands")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.monospace("send_can1(id, data)");
                            ui.label("Send classic CAN on channel 1 (up to 8 bytes).");
                            ui.end_row();

                            ui.monospace("send_can2(id, data)");
                            ui.label("Send classic CAN on channel 2 (up to 8 bytes).");
                            ui.end_row();

                            ui.monospace("send_fd1(id, data)");
                            ui.label("Send CAN FD on channel 1 (up to 64 bytes).");
                            ui.end_row();

                            ui.monospace("send_fd2(id, data)");
                            ui.label("Send CAN FD on channel 2 (up to 64 bytes).");
                            ui.end_row();

                            ui.monospace("sleep_ms(milliseconds)");
                            ui.label(
                                "Pause for the given time; Stop Script interrupts the wait.",
                            );
                            ui.end_row();
                        });

                    ui.add_space(8.0);
                    ui.label("For send functions, id is an integer CAN ID; values above 0x7FF use extended format.");
                    ui.label("data must be a Python list of byte values from 0 to 255.");
                    ui.label("Start hardware measurement before running a script.");

                    ui.separator();
                    ui.heading("CAN message handlers");
                    ui.label("The native bus module is available as `bus` (or `import bus`).");
                    ui.label("Register callbacks with an exact ID or '*' for all CAN IDs:");
                    ui.code(
                        "@bus.on_message(0x100)\ndef on_status(message):\n    if message.dlc > 0:\n        first_byte = message.data[0]",
                    );
                    ui.label("Handlers receive message.id, message.dlc, message.data, and message.channel; message.byte(index) returns one payload byte.");
                    ui.label("After setup, scripts with handlers listen until Stop Script. Handlers are receive-only; CAN transmit functions are disabled inside them.");
                    ui.add_space(4.0);
                    ui.label("Wait synchronously for a CAN message ID within a timeout (in ms); returns 1 when received or -1 on timeout/error:");
                    ui.code(
                        "@bus.wait_for_message(0x100, 1000)\ndef on_wait(result):\n    if result == 1:\n        send_can1(0x200, [0x01])",
                    );

                    ui.separator();
                    ui.heading("Useful Python built-ins");
                    egui::Grid::new("python_script_help_builtins")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.monospace("range([start,] stop[, step])");
                            ui.label("Generate values for loops.");
                            ui.end_row();

                            ui.monospace("len(items), enumerate(items)");
                            ui.label("Get a sequence length or iterate with indexes.");
                            ui.end_row();

                            ui.monospace("min(items), max(items), sum(items)");
                            ui.label("Calculate simple values from a sequence.");
                            ui.end_row();

                            ui.monospace("abs(value), round(value)");
                            ui.label("Absolute value and rounding.");
                            ui.end_row();

                            ui.monospace("int(value), float(value), str(value), bool(value)");
                            ui.label("Convert between common Python types.");
                            ui.end_row();

                            ui.monospace("sorted(items), zip(a, b)");
                            ui.label("Sort values or iterate over sequences together.");
                            ui.end_row();

                            ui.monospace("list(items), tuple(items)");
                            ui.label("Create common sequence types.");
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    ui.label("Variables, if/else, for/while loops, functions, and list comprehensions are also supported.");
                    ui.separator();
                    ui.heading("Standard library and local helpers");
                    ui.label("The embedded Python standard library is available, including json, struct, time, and math. sleep_ms() is interruptible by Stop Script; time.sleep() is not.");
                    ui.label("Imports search the loaded script's folder and ./scripts/libs (relative to the app's working directory). Put shared .py helpers in scripts/libs.");
                    ui.label("C-extension packages (such as numpy or cantools C backends) are not supported by the embedded VM.");

                    ui.separator();
                    ui.heading("Native CAN utilities");
                    ui.label("Import can_utils for CRC and integer byte-packing helpers. CRC defaults: CRC-8/SMBUS (poly 0x07, init 0), CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF), and CRC-32/ISO-HDLC.");
                    ui.code(
                        "import can_utils\ncrc = can_utils.crc8([0x12, 0x34])\npayload = can_utils.pack_u16(0x1234, \"little\")\nvalue = can_utils.unpack_u16(payload, \"little\")",
                    );
                    ui.label("can_utils also provides crc16(data), crc32(data), pack_u32(value, byteorder), and unpack_u32(data, byteorder). byteorder is 'little' or 'big'.");

                    ui.separator();
                    ui.label("Receive-only example (transforms the payload locally; does not transmit):");
                    ui.code(
                        "@bus.on_message(0x100)\ndef on_status(message):\n    if message.dlc >= 2:\n        transformed_data = [message.data[1], message.data[0]]",
                    );
                });
        });
    script.show_help_window = is_open;
}

fn load_scripts_with_dialog(script: &mut ScriptController) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("Python CAN Script", &["py"])
        .pick_files()
    else {
        return;
    };

    script.load_from_paths(paths);
}

fn save_active_script_with_dialog(script: &mut ScriptController) {
    let Some(active) = script.active_script_mut() else {
        return;
    };

    let Some(path) = rfd::FileDialog::new()
        .set_file_name(&active.name)
        .add_filter("Python CAN Script", &["py"])
        .save_file()
    else {
        return;
    };

    if fs::write(&path, &active.code).is_ok() {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            active.name = name.to_string();
        }
        active.path = Some(path);
    }
}
