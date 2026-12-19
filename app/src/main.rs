#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod native;
mod direct;
fn main() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("could not start IrisDesk");
}
