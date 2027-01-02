use std::fs;

use eframe::egui::{self, Color32, RichText};

use crate::script_engine::{ScriptController, ScriptStatus};
use crate::ui::theme::AppColors;

pub(super) fn render_toolbar(
    script: &mut ScriptController,
    hw_running: bool,
    is_simulation: bool,
    active_running: bool,
    trigger_start: &mut bool,
    trigger_stop: &mut bool,
    dark_mode: bool,
    ctx: &egui::Context,
) {
    egui::TopBottomPanel::top("script_toolbar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let can_run = if is_simulation {
                !active_running
            } else {
                hw_running && !active_running
            };
            let run_btn =
                egui::Button::new(RichText::new("▶ Run Script").strong().color(if can_run {
                    Color32::WHITE
                } else {
                    Color32::GRAY
                }))
                .fill(if can_run {
                    AppColors::start_green(dark_mode)
                } else if dark_mode {
                    Color32::from_rgb(45, 55, 48)
                } else {
                    Color32::from_rgb(208, 211, 217)
                });

            let hover_tip = if is_simulation && !hw_running {
                "Start simulation before running scripts"
            } else if is_simulation {
                "Run active script in simulation"
            } else {
                "Run active script"
            };
            let disabled_tip = "Start hardware measurement first";
            if ui
                .add_enabled(can_run, run_btn)
                .on_hover_text(hover_tip)
                .on_disabled_hover_text(disabled_tip)
                .clicked()
                && can_run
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
            let failed = matches!(active.status(), ScriptStatus::Failed(_));
            if let Ok(status) = active.last_status.lock() {
                let color = if failed {
                    AppColors::stop_coral(dark_mode)
                } else {
                    AppColors::dbc_name(dark_mode)
                };
                ui.label(RichText::new(format!("[{}] Status: {status}", active.name)).color(color));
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
    egui::Window::new("📖 Python Script Help")
        .open(&mut is_open)
        .resizable(true)
        .default_width(600.0)
        .default_height(560.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;

                    // --- 1. QUICK START / IMPORTANT RULES ---
                    egui::Frame::group(ui.style())
                        .fill(ui.visuals().faint_bg_color)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                egui::RichText::new("⚡ Quick Notes")
                                    .strong()
                                    .color(ui.visuals().warn_fg_color),
                            );
                            ui.label("• Start hardware measurement before running a script.");
                            ui.label("• CAN IDs > 0x7FF automatically use Extended Format.");
                            ui.label("• Payloads must be Python lists of bytes (0–255).");
                        });

                    // --- 2. TRANSMIT & TIMING COMMANDS ---
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.heading("1. Transmit & Timing");
                        ui.label(
                            egui::RichText::new("Built-in functions exposed directly to your script:")
                                .weak(),
                        );
                        ui.add_space(4.0);

                        egui::Grid::new("help_can_commands")
                            .num_columns(2)
                            .spacing([16.0, 6.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.monospace("send_can1(id, data)");
                                ui.label("Send Classic CAN on Ch 1 (up to 8 bytes).");
                                ui.end_row();

                                ui.monospace("send_can2(id, data)");
                                ui.label("Send Classic CAN on Ch 2 (up to 8 bytes).");
                                ui.end_row();

                                ui.monospace("send_fd1(id, data)");
                                ui.label("Send CAN FD on Ch 1 (up to 64 bytes).");
                                ui.end_row();

                                ui.monospace("send_fd2(id, data)");
                                ui.label("Send CAN FD on Ch 2 (up to 64 bytes).");
                                ui.end_row();

                                ui.monospace("@send_can_cyclic(ch, id, data, interval_ms=100)");
                                ui.label("Cyclic Classic CAN TX decorator (up to 8 B).");
                                ui.end_row();

                                ui.monospace("@send_can_fd_cyclic(ch, id, data, interval_ms=100)");
                                ui.label("Cyclic CAN FD TX decorator (up to 64 B).");
                                ui.end_row();

                                ui.monospace("send_isotp1 / send_isotp2");
                                ui.label("send_isotp1(tx_id, rx_id, data) — Classic ISO-TP TX (up to 4095 B).");
                                ui.end_row();

                                ui.monospace("send_isotp_fd1 / send_isotp_fd2");
                                ui.label("send_isotp_fd1(tx_id, rx_id, data) — CAN FD ISO-TP TX.");
                                ui.end_row();

                                ui.monospace("request_isotp1 / request_isotp2");
                                ui.label("request_isotp1(tx_id, rx_id, data, timeout_ms=1000) -> bytes.");
                                ui.end_row();

                                ui.monospace("request_isotp_fd1 / request_isotp_fd2");
                                ui.label("CAN FD ISO-TP TX + reassembled multi-frame RX response.");
                                ui.end_row();

                                ui.monospace("sleep_ms(ms)");
                                ui.label("Interruptible pause (stops cleanly on Stop Script).");
                                ui.end_row();
                            });

                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("ISO-TP Example (ISO 15765-2)").strong());
                        ui.label("Automatically handles Single/Multi-frame segmentation, Flow Control (0x30), and UDS 0x78 Response Pending:");
                        render_code_block(
                            ui,
                            "# Send UDS request and read multi-frame VIN response on Ch 1\n\
                             resp = request_isotp1(0x7E0, 0x7E8, [0x22, 0xF1, 0x90], timeout_ms=1500)\n\
                             if resp[0] == 0x62:\n    \
                                 vin = \"\".join(chr(b) for b in resp[3:])\n\n\
                             # Fire-and-forget multi-frame ISO-TP over CAN FD on Ch 2\n\
                             send_isotp_fd2(0x7E0, 0x7E8, [0x2E, 0xF1, 0x90] + [0x30] * 17)",
                        );

                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("Cyclic TX Decorators").strong());
                        ui.label("Runs periodically until stopped. Callback may take 0 args or `(data)` and optionally return an updated byte list:");
                        render_code_block(
                            ui,
                            "@send_can_cyclic(1, 0x100, [0x00, 0x01], interval_ms=50)\n\
                             def heartbeat(data):\n    \
                                 return [(data[0] + 1) & 0xFF, data[1]]\n\n\
                             @send_can_fd_cyclic(2, 0x200, [0xAA] * 12)\n\
                             def fd_keepalive():\n    \
                                 pass",
                        );
                    });

                    // --- 3. RECEIVING MESSAGES ---
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.heading("2. Receiving CAN Messages");
                        ui.label("Use the native `bus` module to listen asynchronously or wait synchronously.");
                        ui.add_space(4.0);

                        ui.label(egui::RichText::new("Event Listener (Async)").strong());
                        ui.label("Trigger on a specific ID or '*' for all IDs. Pass optional `channel=1` or `2` to filter by bus (omit to match both). Scripts with handlers keep running until stopped. (Note: CAN/ISO-TP transmit is disabled inside handlers).");
                        render_code_block(
                            ui,
                            "@bus.on_message(0x100, channel=1)\n\
                             def on_status(msg):\n    \
                                 # Available: msg.id, msg.dlc, msg.data, msg.channel, msg.byte(idx)\n    \
                                 if msg.dlc >= 2:\n        \
                                     swapped = [msg.data[1], msg.data[0]]",
                        );

                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("Synchronous Wait").strong());
                        ui.label("Blocks up to timeout (ms) on an optional `channel` (1 or 2). Passes 1 on receipt, or -1 on timeout/error:");
                        render_code_block(
                            ui,
                            "@bus.wait_for_message(0x100, 1000, channel=1)\n\
                             def on_wait(result):\n    \
                                 if result == 1:\n        \
                                     send_can1(0x200, [0x01])",
                        );
                    });

                    // --- 4. NATIVE CAN UTILITIES ---
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.heading("3. Native CAN Utilities (can_utils)");
                        ui.label("Import `can_utils` for fast byte-packing, CRC checks, AES-128/256, and SHA-256:");
                        ui.add_space(4.0);

                        egui::Grid::new("help_can_utils")
                            .num_columns(2)
                            .spacing([16.0, 6.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.monospace("crc8(data)");
                                ui.label("CRC-8/SMBUS (poly 0x07, init 0x00)");
                                ui.end_row();

                                ui.monospace("crc16(data)");
                                ui.label("CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF)");
                                ui.end_row();

                                ui.monospace("crc32(data)");
                                ui.label("CRC-32/ISO-HDLC");
                                ui.end_row();

                                ui.monospace("pack_u16 / pack_u32");
                                ui.label("pack_u16(val, 'little'|'big') -> byte list");
                                ui.end_row();

                                ui.monospace("unpack_u16 / unpack_u32");
                                ui.label("unpack_u16(data, 'little'|'big') -> int");
                                ui.end_row();

                                ui.monospace("aes128_ecb_encrypt / decrypt");
                                ui.label("(key_16B, data_16B_mult) -> raw AES-128-ECB bytes");
                                ui.end_row();

                                ui.monospace("aes128_cbc_encrypt / decrypt");
                                ui.label("(key_16B, iv_16B, data) -> PKCS#7 padded AES-128-CBC");
                                ui.end_row();

                                ui.monospace("aes128_cmac(key, data)");
                                ui.label("(key_16B, data) -> 16-byte MAC (SecOC / UDS 0x27)");
                                ui.end_row();

                                ui.monospace("aes256_ecb_encrypt / decrypt");
                                ui.label("(key_32B, data_16B_mult) -> raw AES-256-ECB bytes");
                                ui.end_row();

                                ui.monospace("aes256_cbc_encrypt / decrypt");
                                ui.label("(key_32B, iv_16B, data) -> PKCS#7 padded AES-256-CBC");
                                ui.end_row();

                                ui.monospace("aes256_cmac(key, data)");
                                ui.label("(key_32B, data) -> 16-byte AES-256-CMAC");
                                ui.end_row();

                                ui.monospace("sha256(data)");
                                ui.label("(data) -> 32-byte SHA-256 digest");
                                ui.end_row();

                                ui.monospace("hmac_sha256(key, data)");
                                ui.label("(key, data) -> 32-byte HMAC-SHA256 tag");
                                ui.end_row();
                            });

                        ui.add_space(4.0);
                        render_code_block(
                            ui,
                            "import can_utils\n\n\
                             # UDS 0x27 Seed-and-Key (AES-128-ECB) & SecOC CMAC\n\
                             key128 = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,\n\
                                       0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F]\n\
                             seed = [0x11, 0x22, 0x33, 0x44] + [0x00] * 12\n\
                             uds_key = can_utils.aes128_ecb_encrypt(key128, seed)\n\
                             mac = can_utils.aes128_cmac(key128, [0x12, 0x34])[:4]\n\n\
                             # SHA-256 & HMAC-SHA256\n\
                             digest = can_utils.sha256([0xDE, 0xAD, 0xBE, 0xEF])\n\
                             hmac_tag = can_utils.hmac_sha256(key128, [0x12, 0x34])",
                        );
                    });

                    // --- 5. ENVIRONMENT & IMPORTS ---
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.heading("4. Environment & Libraries");
                        ui.label("• Standard Library: Includes `json`, `struct`, `time`, and `math`. Prefer `sleep_ms()` over `time.sleep()` so scripts can be interrupted.");
                        ui.label("• Custom Modules: Place shared `.py` files in `./scripts/libs` or the same folder as your script.");
                        ui.label("• Env Vars: `get_env(name)` reads a value and `set_env(name, value)` updates it. Float/Int writes are clamped to the variable's optional Min/Max bounds.");
                        ui.label("• `@bus.on_env_var(name)` reacts to changes (including Reset on Restart); the handler receives `(name, value)` and runs before `main_loop()`.");
                        ui.label("• Env Vars with Reset on Restart enabled return to their configured Initial value when a measurement or virtual simulation starts.");
                        render_code_block(
                            ui,
                            "set_env(\"target_speed\", 42.5)\n\
                             print(get_env(\"target_speed\"))\n\n\
                             @bus.on_env_var(\"target_speed\")\n\
                             def target_speed_changed(name, value):\n    \
                                 print(name, \"changed to\", value)\n\n\
                             def main_loop():\n    \
                                 pass",
                        );
                        ui.label(
                            egui::RichText::new("• Limitation: C-extension packages (e.g., numpy, cantools) are not supported.")
                                .italics()
                                .weak(),
                        );
                    });

                    // --- 6. COLLAPSIBLE PYTHON BASICS ---
                    egui::CollapsingHeader::new("🐍 Supported Python Built-ins")
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::Grid::new("python_script_help_builtins")
                                .num_columns(2)
                                .spacing([16.0, 6.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    ui.monospace("range, len, enumerate");
                                    ui.label("Iteration and sequence indexing.");
                                    ui.end_row();

                                    ui.monospace("min, max, sum, abs, round");
                                    ui.label("Basic math and aggregations.");
                                    ui.end_row();

                                    ui.monospace("int, float, str, bool, list, tuple");
                                    ui.label("Type conversions and collections.");
                                    ui.end_row();

                                    ui.monospace("sorted, zip");
                                    ui.label("Sorting and pairing sequences.");
                                    ui.end_row();
                                });
                            ui.add_space(4.0);
                            ui.label("Standard control flow (`if/else`, `for/while`, functions, list comprehensions) is fully supported.");
                        });
                });
        });
    script.show_help_window = is_open;
}

fn render_code_block(ui: &mut egui::Ui, code: &str) {
    egui::Frame::group(ui.style())
        .fill(ui.visuals().extreme_bg_color)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(code).monospace()).selectable(true));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if ui
                        .small_button("📋 Copy")
                        .on_hover_text("Copy snippet")
                        .clicked()
                    {
                        ui.ctx().copy_text(code.to_owned());
                    }
                });
            });
        });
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
