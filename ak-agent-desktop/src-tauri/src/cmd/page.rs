use std::sync::Mutex;

use tauri::State;

/// Page requested by a deep link, picked up by the frontend once it's loaded.
#[derive(Default)]
pub(crate) struct PendingPage(pub Mutex<Option<String>>);

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri commands receive managed state by value"
)]
pub(crate) fn take_pending_page(pending: State<'_, PendingPage>) -> Option<String> {
    pending.0.lock().ok()?.take()
}
