mod app;
mod applog;
mod commands;
mod idle;
mod errors;
mod library_commands;
mod log_commands;
mod maintenance;
mod menu;
mod metadata_commands;
mod photo_commands;
mod photos;
mod settings;
pub mod shell_thumb;
mod update;
mod window;

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};

use app::AppState;
use settings::Settings;
use crate::app::lock;

pub fn run() {
    applog::install_panic_hook();
    applog::info(&format!("start {}", env!("CARGO_PKG_VERSION")));
    let built = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("vrcphoto", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(photos::handle_request(app, request).await);
            });
        })
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            app::show_main(app);
        }))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--tray"])))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() != "main" {
                    return;
                }
                let st = window.app_handle().state::<AppState>();
                if st.exit_requested.load(Ordering::SeqCst) {
                    return;
                }
                let (minimize, choice_made) = {
                    let s = lock(&st.settings);
                    (s.minimize_to_tray, s.tray_choice_made)
                };
                api.prevent_close();
                if !choice_made {
                    // Never stay resident without having asked: the UI shows the choice dialog.
                    let _ = window.emit("ask-tray", ());
                } else if minimize {
                    let _ = window.hide();
                } else {
                    // The tray icon / settings window would otherwise keep the process alive.
                    app::exit_app(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::import_now,
            commands::reimport_all,
            commands::vacuum,
            commands::get_settings,
            commands::save_settings,
            commands::default_noise_patterns,
            commands::pick_folder,
            commands::answer_tray_choice,
            commands::backup_now,
            commands::check_update,
            commands::apply_update,
            commands::autostart_get,
            commands::copy_text,
            commands::open_url,
            commands::about_info,
            commands::open_licenses,
            log_commands::recent_players,
            log_commands::search_players,
            log_commands::encounters,
            log_commands::visits,
            log_commands::visit_players,
            log_commands::visit_urls,
            log_commands::search_urls,
            log_commands::search_raw_events,
            log_commands::search_avatars,
            log_commands::search_notifications,
            log_commands::notification_kinds,
            log_commands::search_moderation,
            photo_commands::rescan_photos,
            photo_commands::photos,
            photo_commands::photo_days,
            photo_commands::photos_for_visit,
            photo_commands::photo_detail,
            photo_commands::set_photo_favorite,
            photo_commands::reveal_photo,
            photo_commands::open_photo,
            photo_commands::photo_file_info,
            photo_commands::copy_photo_image,
            library_commands::list_tags,
            library_commands::create_tag,
            library_commands::update_tag,
            library_commands::delete_tag,
            library_commands::set_player_tags,
            library_commands::set_player_memo,
            library_commands::player_profile,
            library_commands::players_by_tag,
            library_commands::player_marks,
            library_commands::visit_player_badges,
            library_commands::worlds,
            library_commands::set_world_note,
            library_commands::timeline_day,
            library_commands::activity,
            library_commands::adjacent_active_day,
            library_commands::latest_active_day,
            library_commands::on_this_day,
            library_commands::stats,
            library_commands::years,
            library_commands::albums,
            library_commands::create_album,
            library_commands::update_album,
            library_commands::delete_album,
            library_commands::album_add_photos,
            library_commands::album_remove_photos,
            library_commands::album_reorder,
            library_commands::album_photos,
            library_commands::albums_of_photo,
            library_commands::create_album_from_visit,
            library_commands::export_album_html,
            library_commands::export_day_html,
            library_commands::open_world_page,
            library_commands::open_user_page,
            library_commands::open_instance,
            metadata_commands::metadata_plan,
            metadata_commands::metadata_run,
            metadata_commands::metadata_cancel,
            metadata_commands::photo_meta_status,
        ])
        .setup(|tauri_app| {
            let handle = tauri_app.handle().clone();
            let loaded = Settings::load_or_create();
            tauri_app.manage(AppState::new(loaded.settings, loaded.writable));
            if let Some(msg) = loaded.warning {
                applog::error(&format!("settings: {msg}"));
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                handle.dialog().message(msg).title("Yorimichi").kind(MessageDialogKind::Warning).show(|_| {});
            }

            // Opening also runs the one-time data fixes (db::ensure_created).
            if let Err(e) = app::reopen_query_db(&handle) {
                applog::error(&format!("database: {e}"));
                app::set_status(&handle, format!("データベースを開けません: {e}"));
            }
            app::update_title(&handle);

            // Created here rather than in tauri.conf.json, to show it only once its page has loaded
            // and to keep the page from leaving the app (window.rs).
            let tray_start = std::env::args().any(|a| a.eq_ignore_ascii_case("--tray"));
            let main = window::create(
                &handle,
                window::Spec {
                    label: "main",
                    url: "index.html",
                    title: "Yorimichi",
                    size: (1200.0, 750.0),
                    min_size: None,
                    show: !tray_start,
                },
            )?;
            main.set_menu(menu::build_window_menu(&handle)?)?;
            menu::build_tray(&handle)?;
            app::apply_theme(&handle);
            // Global listener: receives both window-menu and tray-menu events (tray registers none itself, to avoid double handling).
            handle.on_menu_event(|app, event| menu::handle_menu(app, event.id().as_ref()));

            app::restart_timer(&handle);

            // Refresh the registered exe path (move / update) when autostart is enabled. Only the
            // installed build does this, so a dev run does not point the entry at its own exe.
            let al = handle.autolaunch();
            if update::is_installed() && al.is_enabled().unwrap_or(false) {
                let _ = al.enable();
            }

            tauri::async_runtime::spawn(app::run_import(handle.clone(), false));
            maintenance::start(&handle);
            update::start(&handle);
            photos::start_pregen_delayed(&handle);
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match built {
        Ok(app) => app,
        // The main window is made in setup, so a missing WebView2 runtime ends up here too.
        Err(e) => applog::fatal(&format!(
            "Yorimichi を起動できませんでした。\n\n{e}\n\nMicrosoft Edge WebView2 ランタイムが入っているか確かめてください。"
        )),
    };
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            close_query_db(app);
            applog::info("exit");
        }
    });
}

/// `app.exit` ends the process without dropping managed state, so close the query
/// connections here; closing the last connection lets SQLite fold the WAL back and delete it.
pub(crate) fn close_query_db(app: &AppHandle) {
    let st = app.state::<AppState>();
    // The photo-lookup connection goes first, so the main one is the last open here.
    drop(lock(&st.photo_query).take());
    let Some(conn) = lock(&st.query).take() else {
        return;
    };
    // While an import holds the write lock the checkpoint would wait out the busy timeout.
    if !st.importing.load(Ordering::SeqCst) {
        use yorimichi_core::data::db;
        let min_mb = lock(&st.settings).auto_vacuum_min_db_mb;
        let auto = lock(&st.settings).auto_vacuum;
        if auto {
            let size = db::file_size_bytes(&conn).unwrap_or(0);
            let reclaimable = db::reclaimable_bytes(&conn).unwrap_or(0);
            if maintenance::should_vacuum(size, reclaimable, min_mb) {
                let _ = db::vacuum(&conn);
            }
        }
        let _ = db::checkpoint_truncate(&conn);
    }
    drop(conn);
}
