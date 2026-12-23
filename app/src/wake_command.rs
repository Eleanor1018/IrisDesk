use crate::{wake, Controller};
use tauri::{AppHandle, Manager};

#[tauri::command]
pub async fn wake_peer(app: AppHandle, peer_id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let controller = app.state::<Controller>();
        if controller
            .current
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|r| !r.task.is_finished())
        {
            return Err("请先结束会话再唤醒设备".into());
        }
        wake::wake(&app, peer_id)
    })
    .await
    .map_err(|_| "无法发送唤醒请求")?
}
