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

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use tauri::Manager;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{fmt, EnvFilter};

const LOG_DIRECTORY_NAME: &str = "logs";
const LOG_FILE_NAME: &str = "swack.log";
const DEFAULT_LOG_FILTER: &str = "swack_lib=debug,tauri=warn,sqlx=warn";

#[derive(Clone)]
struct SharedLogWriter {
    file: Arc<Mutex<File>>,
}

struct SharedLogFile {
    file: Arc<Mutex<File>>,
}

impl<'a> MakeWriter<'a> for SharedLogWriter {
    type Writer = SharedLogFile;

    fn make_writer(&'a self) -> Self::Writer {
        SharedLogFile {
            file: self.file.clone(),
        }
    }
}

impl Write for SharedLogFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file
            .lock()
            .expect("Swack log file lock must not be poisoned")
            .write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file
            .lock()
            .expect("Swack log file lock must not be poisoned")
            .flush()
    }
}

fn default_log_filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER))
}

fn open_log_file(app_data_directory: &Path) -> io::Result<(SharedLogWriter, PathBuf)> {
    let log_directory = app_data_directory.join(LOG_DIRECTORY_NAME);
    fs::create_dir_all(&log_directory)?;
    let log_file_path = log_directory.join(LOG_FILE_NAME);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file_path)?;

    Ok((
        SharedLogWriter {
            file: Arc::new(Mutex::new(file)),
        },
        log_file_path,
    ))
}

fn initialize_file_logging(app_data_directory: &Path) -> Result<PathBuf, io::Error> {
    let (writer, log_file_path) = open_log_file(app_data_directory)?;
    let _ = fmt()
        .with_env_filter(default_log_filter())
        .with_ansi(false)
        .with_writer(writer)
        .try_init();
    Ok(log_file_path)
}

fn initialize_stderr_logging() {
    let _ = fmt().with_env_filter(default_log_filter()).try_init();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data_directory = app
                .path()
                .app_data_dir()
                .expect("failed to resolve Swack's app-data directory for logging");
            match initialize_file_logging(&app_data_directory) {
                Ok(log_file_path) => {
                    tracing::info!(
                        log_file = %log_file_path.display(),
                        "Swack file logging initialized"
                    );
                }
                Err(error) => {
                    initialize_stderr_logging();
                    tracing::warn!(
                        error = %error,
                        "Swack file logging failed; using stderr logging"
                    );
                }
            }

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
            commands::get_agent_user_instructions,
            commands::update_agent_user_instructions,
            commands::delete_agent_user,
            commands::create_channel,
            commands::delete_channel,
            commands::log_delete_confirmation_diagnostic,
            commands::create_direct_message,
            commands::set_direct_message_working_directory,
            commands::list_channels,
            commands::list_channel_events,
            commands::get_channel_unread_count,
            commands::get_agent_session,
            commands::invite_agent_to_channel,
            commands::post_channel_message,
            commands::stop_channel_agents,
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
