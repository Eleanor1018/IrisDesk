//! All native callbacks copy borrowed data before returning. No pointers cross IPC.
mod capture;
mod view;
pub use capture::Capture;
#[cfg(debug_assertions)]
pub use iris_link::native::Peer;
pub use iris_link::native::{Frame, Latest};
pub use view::{Feedback, View};

/// Make a pending request discoverable without focusing its Allow button.
pub fn request_attention(app: &tauri::AppHandle) {
    use tauri::Manager;
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let controller = handle.state::<crate::Controller>();
        if controller.status.lock().unwrap().phase != crate::Phase::Approval {
            return;
        }
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    });
}
