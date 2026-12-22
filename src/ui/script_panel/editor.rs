use eframe::egui;

pub(super) fn render_code_editor(code: &mut String, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_sized(
                ui.available_size(),
                egui::TextEdit::multiline(code)
                    .font(egui::TextStyle::Monospace)
                    .code_editor(),
            );
        });
    });
}
