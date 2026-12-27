use crate::dbc::{DbcDatabase, EditableDbcSignal};
use crate::ui::TraceUiState;

pub(super) fn lookup_dbc_in_trace_ui(
    ui_guard: &TraceUiState,
    channel: u8,
    can_id: u32,
    is_extended: bool,
) -> Option<(String, Vec<EditableDbcSignal>)> {
    let primary_dbc = if channel == 1 {
        &ui_guard.dbc_can1
    } else {
        &ui_guard.dbc_can2
    };

    let find_in_db = |db: &DbcDatabase| {
        db.editable_message(can_id, is_extended)
            .or_else(|| db.editable_message(can_id, !is_extended))
    };

    find_in_db(primary_dbc).or_else(|| {
        if channel == 2 && ui_guard.dbc_can2.loaded_file_name.is_none() {
            find_in_db(&ui_guard.dbc_can1)
        } else {
            None
        }
    })
}
