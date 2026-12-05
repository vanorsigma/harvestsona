use tauri::{AppHandle, Emitter};
use tauri_plugin_log::log::debug;

#[tauri::command]
pub async fn push_sync_completed(app: AppHandle) -> Result<(), String> {
    debug!("push_sync_completed: emitting push-sync-completed");
    let _ = app.emit("push-sync-completed", true);
    debug!("push_sync_completed: returned");
    Ok(())
}
