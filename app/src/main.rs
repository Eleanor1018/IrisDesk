#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod devices;
mod direct;
mod native;
mod protocol;
fn main() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("could not start IrisDesk");
}
