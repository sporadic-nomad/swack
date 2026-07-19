pub mod app_state;
pub mod channel_service;
pub mod codex_adapter;
pub mod commands;
pub mod database;
pub mod domain;
pub mod events;
pub mod repositories;
pub mod runtime;

use tracing_subscriber::{fmt, EnvFilter};

// The existing tutorial command remains until a typed backend command is ready.
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

fn initialize_logging() {
    let _ = fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .try_init();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    initialize_logging();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![greet])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
