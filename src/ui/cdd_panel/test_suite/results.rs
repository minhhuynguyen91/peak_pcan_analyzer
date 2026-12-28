use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::cdd::uds_test::{hex_pdu, TestStepStatus, UdsTestResult};
use crate::ui::theme::AppColors;

pub(super) fn render(ui: &mut egui::Ui, results: &[UdsTestResult]) {
    ui.add_space(6.0);
    ui.separator();
    let passed = results.iter().filter(|r| r.is_pass()).count();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("PR / NRC Execution Results").strong());
        ui.separator();
        ui.label(
            egui::RichText::new(format!("{passed}/{} passed", results.len()))
                .size(11.0)
                .color(if passed == results.len() {
                    AppColors::PASS_GREEN
                } else {
                    AppColors::STOP_CORAL
                }),
        );
    });

    ui.push_id("uds_test_results_table", |ui| {
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(28.0))
            .column(Column::initial(220.0).at_least(120.0).clip(true))
            .column(Column::exact(76.0))
            .column(Column::initial(130.0).at_least(80.0).clip(true))
            .column(Column::remainder().at_least(100.0).clip(true))
            .column(Column::exact(54.0))
            .column(Column::exact(96.0))
            .header(20.0, |mut row| {
                row.col(|ui| {
                    ui.strong("#");
                });
                row.col(|ui| {
                    ui.strong("Test Case (PR / NRC)");
                });
                row.col(|ui| {
                    ui.strong("Expect");
                });
                row.col(|ui| {
                    ui.strong("TX PDU");
                });
                row.col(|ui| {
                    ui.strong("RX PDU");
                });
                row.col(|ui| {
                    ui.strong("ms");
                });
                row.col(|ui| {
                    ui.strong("Status");
                });
            })
            .body(|mut body| {
                for (idx, result) in results.iter().enumerate() {
                    body.row(24.0, |mut row| {
                        row.col(|ui| {
                            ui.label(format!("{}", idx + 1));
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&result.step.service_name).truncate());
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(result.step.expect_label())
                                    .monospace()
                                    .size(10.0),
                            );
                        });
                        row.col(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(hex_pdu(&result.tx_pdu))
                                        .monospace()
                                        .size(10.0),
                                )
                                .truncate(),
                            );
                        });
                        row.col(|ui| {
                            let rx_text = result
                                .rx_pdu
                                .as_deref()
                                .map(hex_pdu)
                                .unwrap_or_else(|| "—".to_string());
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(rx_text)
                                        .monospace()
                                        .size(10.0),
                                )
                                .truncate(),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:.1}", result.duration_ms))
                                    .monospace()
                                    .size(10.0),
                            );
                        });
                        row.col(|ui| {
                            let (text, color) = match &result.status {
                                TestStepStatus::Pass => {
                                    ("PASS".to_string(), AppColors::PASS_GREEN)
                                }
                                TestStepStatus::FailNrc(nrc, _) => {
                                    (format!("NRC 0x{nrc:02X}"), AppColors::STOP_CORAL)
                                }
                                TestStepStatus::Timeout => {
                                    ("TIMEOUT".to_string(), AppColors::STOP_CORAL)
                                }
                                TestStepStatus::Error(_) => {
                                    ("ERROR".to_string(), AppColors::STOP_CORAL)
                                }
                            };
                            ui.label(egui::RichText::new(text).color(color));
                        });
                    });
                }
            });
    });
}
