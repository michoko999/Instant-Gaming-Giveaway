// Pas de fenêtre de console en version publiée.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod automation;
mod backup;
mod checker;
mod closing;
mod commands;
mod lock;
mod model;
mod session;
mod sources;
mod state;
mod store;
mod update;

use tauri_plugin_dialog::DialogExt;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use crate::lock::DataLock;
use crate::state::{AppPaths, AppState};
use crate::store::Store;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let paths = AppPaths::resolve(app.handle());
            // Avant de toucher aux données : une seule application par dossier.
            let data_lock = match lock::acquire(&paths.data) {
                DataLock::Free(file) => file,
                DataLock::Taken => {
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(lock::already_open(&store::saved_language(&paths.data)))
                        .title("Giveaway IG")
                        .show(move |_| handle.exit(0));
                    return Ok(());
                }
            };
            update::cleanup();
            update::cleanup_downloads(&paths.data);
            paths.apply_pending_reset();
            // Nouvelle version : copie des données avant de les lire (et peut-être de les convertir).
            let version = env!("CARGO_PKG_VERSION");
            backup::before_upgrade(&paths.data, version);
            let mut store = Store::load(&paths.data);
            if store.damaged.is_empty() {
                backup::weekly(&paths.data, version, chrono::Utc::now());
            }
            if store.meta.app_version.as_deref() != Some(version) {
                store.meta.app_version = Some(version.to_string());
                let _ = store.save_meta();
            }
            let webview_dir = paths.webview.clone();
            app.manage(AppState::new(paths, store, data_lock));

            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                // Couleur du ciel : pas d'éclair blanc avant l'affichage de l'interface.
                .background_color(tauri::window::Color(7, 10, 28, 255))
                .title("Giveaway IG")
                .inner_size(1280.0, 860.0)
                .min_inner_size(720.0, 520.0)
                // Petit écran ou affichage agrandi (125 %, 150 %) : la fenêtre s'y adapte.
                .prevent_overflow()
                .center()
                .theme(Some(tauri::Theme::Dark))
                .data_directory(webview_dir)
                .additional_browser_args(automation::BROWSER_ARGS)
                .build()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::CloseRequested { api, .. } if closing::must_ask(window) => {
                    api.prevent_close();
                    closing::ask(window);
                }
                // Fermer la fenêtre principale ferme aussi la fenêtre Instant Gaming et quitte
                // l'application.
                WindowEvent::Destroyed => {
                    // Fermée pendant une vérification de la liste : ce qui a déjà été lu est gardé.
                    if let Some(state) = window.try_state::<AppState>() {
                        state.save_before_exit();
                    }
                    window.app_handle().exit(0);
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_overview,
            commands::list_backups,
            commands::restore_backup,
            commands::problem_report,
            commands::save_settings,
            commands::add_source,
            commands::remove_source,
            commands::sync_lists,
            commands::check_giveaways,
            commands::cancel_check,
            commands::list_giveaways,
            commands::set_ignored,
            commands::import_list,
            commands::add_links,
            commands::get_history,
            commands::export_history,
            commands::start_session,
            commands::session_control,
            commands::open_login,
            commands::verify_login,
            commands::logout,
            commands::add_account,
            commands::switch_account,
            commands::remove_account,
            commands::ack_wins,
            commands::dismiss_month,
            commands::mark_giveaways_seen,
            commands::notify,
            commands::open_giveaway,
            commands::show_ig_window,
            commands::open_external,
            commands::open_data_dir,
            commands::check_update,
            commands::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("erreur au lancement de Giveaway IG");
}
