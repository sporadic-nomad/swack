pub mod agent_user_service;
pub mod app_state;
pub mod channel_service;
pub mod codex_adapter;
pub mod commands;
pub mod database;
pub mod domain;
pub mod events;
pub mod repositories;
pub mod runtime;
pub mod turn_context;

use tauri::Manager;
use tracing_subscriber::{fmt, EnvFilter};

fn initialize_logging() {
    let _ = fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .try_init();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    initialize_logging();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let initialized_database =
                tauri::async_runtime::block_on(database::open_app_database(app.handle()))
                    .expect("failed to initialize Swack's local database");
            let startup_recovery = initialized_database.startup_recovery;
            let general_codex_working_directory =
                initialized_database.general_codex_working_directory;
            let app_state = tauri::async_runtime::block_on(app_state::AppState::initialize());
            let codex_adapter = codex_adapter::CodexAdapter::new(
                app_state.clone(),
                general_codex_working_directory,
            );
            let runtime_manager = runtime::RuntimeManager::new(
                initialized_database.pool.clone(),
                std::sync::Arc::new(codex_adapter.clone()),
                std::sync::Arc::new(app.handle().clone()),
            );

            app.manage(initialized_database.pool);
            app.manage(app_state);
            app.manage(runtime_manager);
            app.manage(codex_adapter);
            channel_service::ChannelService::publish_startup_recovery_after_commit(
                app.handle(),
                app.state::<runtime::RuntimeManager>().inner(),
                startup_recovery,
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_codex_availability,
            commands::recheck_codex_availability,
            commands::create_agent_user,
            commands::list_agent_users,
            commands::create_channel,
            commands::create_direct_message,
            commands::list_channels,
            commands::list_channel_events,
            commands::get_agent_session,
            commands::invite_agent_to_channel,
            commands::post_channel_message,
            commands::retry_agent_job
        ])
        .build(tauri::generate_context!())
        .expect("error while building Swack application");

    app.run(|app_handle, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            // Shutdown is idempotent because Tauri can emit both events. It
            // cancels/reaps each registered adapter child before the process
            // exits, while durable recovery remains responsible for its
            // unfinished starting/running rows.
            tauri::async_runtime::block_on(
                app_handle.state::<runtime::RuntimeManager>().shutdown(),
            );
        }
    });
}
