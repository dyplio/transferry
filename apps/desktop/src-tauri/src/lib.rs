mod activity;
mod edits;
mod error;
mod files;
mod local;
#[cfg(target_os = "macos")]
mod menu;
mod secrets;
mod servers;
mod sessions;
mod settings;
mod transfers;

use activity::ActivityLog;
use edits::Edits;
use files::Deletions;
use secrets::Secrets;
use sessions::Sessions;
use settings::SettingsStore;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Sessions::default())
        .manage(ActivityLog::default())
        .manage(Secrets::default())
        .manage(Deletions::default())
        .manage(Edits::default())
        .setup(|app| {
            app.manage(SettingsStore::load(app.handle()));
            Ok(())
        });
    // Windows and Linux keep their windows without a menu bar and open the settings with Ctrl+, in the page.
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu::app_menu).on_menu_event(menu::on_menu_event);
    builder
        .invoke_handler(tauri::generate_handler![
            sessions::connect,
            sessions::disconnect,
            sessions::open_tab,
            sessions::close_tab,
            sessions::list_directory,
            local::list_local_directory,
            servers::list_servers,
            servers::save_servers,
            servers::list_ssh_config_hosts,
            secrets::save_secret,
            secrets::forget_secrets,
            files::create_remote_directory,
            files::create_remote_file,
            files::rename_remote,
            files::move_remote,
            files::delete_remote,
            files::cancel_deletion,
            files::create_local_directory,
            files::create_local_file,
            files::rename_local,
            files::move_local,
            files::trash_local,
            files::delete_local,
            transfers::upload,
            transfers::download,
            transfers::retry_transfer,
            transfers::pause_transfer,
            transfers::resume_transfer,
            transfers::pause_all_transfers,
            transfers::resume_all_transfers,
            transfers::cancel_transfer,
            transfers::cancel_all_transfers,
            edits::open_remote_file,
            edits::list_edits,
            edits::resolve_edit_conflict,
            edits::retry_edit_upload,
            edits::stop_editing,
            activity::activity_log,
            activity::clear_activity_log,
            settings::get_settings,
            settings::update_settings,
            settings::open_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Transferry");
}
