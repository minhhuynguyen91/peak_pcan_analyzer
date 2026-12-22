use eframe::egui;

pub(super) fn render_code_editor(code: &mut String, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut layouter = |ui: &egui::Ui, string: &str, wrap_width: f32| {
                let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
                let mut layout_job = egui_extras::syntax_highlighting::highlight(
                    ui.ctx(),
                    ui.style(),
                    &theme,
                    string,
                    "py",
                );
                layout_job.wrap.max_width = wrap_width;
                ui.fonts(|fonts| fonts.layout_job(layout_job))
            };

            ui.add_sized(
                ui.available_size(),
                egui::TextEdit::multiline(code)
                    .font(egui::TextStyle::Monospace)
                    .code_editor()
                    .layouter(&mut layouter),
            );
        });
    });
}
