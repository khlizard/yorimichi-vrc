//! Shared state and the long-running operations (import, vacuum, export, timer, window helpers).

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::Local;
use rusqlite::Connection;
use serde::Serialize;
use tauri::menu::CheckMenuItem;
use tauri::{AppHandle, Emitter, Manager, Theme};
use tauri_plugin_dialog::DialogExt;
use yorimichi_core::data::db;
use yorimichi_core::data::import::ImportService;
use yorimichi_core::export;
use yorimichi_core::parsing::ParseOptions;

use crate::errors::user_message;
use crate::maintenance::should_vacuum;
use crate::photos::{self, PhotosChanged};
use crate::settings::{settings_dir, Settings, ThemeSetting};

const PRUNE_INTERVAL: Duration = Duration::from_secs(3600);

/// Locks `m`, carrying on with the data when another thread panicked while holding it: one
/// failed command must not make every later one fail too.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    /// Connection used by the query commands (None if the DB could not be opened).
    pub query: Mutex<Option<Connection>>,
    /// Second connection for photo lookups, so thumbnails are not held up by a long query on `query`.
    pub photo_query: Mutex<Option<Connection>>,
    pub importing: AtomicBool,
    pub next_prune_at: Mutex<Option<Instant>>,
    pub exit_requested: AtomicBool,
    pub status: Mutex<String>,
    pub timer_generation: AtomicU64,
    /// Downloaded Velopack update waiting for the user to restart.
    pub pending_update: Mutex<Option<velopack::UpdateInfo>>,
    pub next_photo_scan_at: Mutex<Option<Instant>>,
    /// Bounds concurrent thumbnail generation.
    pub thumb_gate: tokio::sync::Semaphore,
    /// Thumbnail keys that failed to generate this session (not retried).
    pub thumb_failed: Mutex<HashSet<String>>,
    pub thumb_generation: AtomicU64,
    /// Set when a shell thumbnail request hydrated an online-only file; disables that path for the session.
    pub shell_thumb_disabled: AtomicBool,
    /// Check items of the window menu's 表示 > テーマ submenu (kept in sync with `settings.theme`).
    pub theme_items: Mutex<Vec<(ThemeSetting, CheckMenuItem<tauri::Wry>)>>,
    /// Asks a running metadata write/remove batch to stop after the current file.
    pub metadata_cancel: AtomicBool,
    /// Held across a whole settings change (see [`update_settings`]), so two changes made at
    /// once cannot overwrite each other.
    pub settings_save: Mutex<()>,
    /// False when the settings file existed but could not be read (locked, no access): saving
    /// would replace what the user had with the defaults, so this session does not save.
    pub settings_writable: AtomicBool,
}

impl AppState {
    pub fn new(settings: Settings, settings_writable: bool) -> Self {
        Self {
            settings: Mutex::new(settings),
            query: Mutex::new(None),
            photo_query: Mutex::new(None),
            importing: AtomicBool::new(false),
            next_prune_at: Mutex::new(None),
            exit_requested: AtomicBool::new(false),
            status: Mutex::new(String::new()),
            timer_generation: AtomicU64::new(0),
            pending_update: Mutex::new(None),
            next_photo_scan_at: Mutex::new(None),
            thumb_gate: tokio::sync::Semaphore::new(3),
            thumb_failed: Mutex::new(HashSet::new()),
            thumb_generation: AtomicU64::new(0),
            shell_thumb_disabled: AtomicBool::new(false),
            theme_items: Mutex::new(Vec::new()),
            metadata_cancel: AtomicBool::new(false),
            settings_save: Mutex::new(()),
            settings_writable: AtomicBool::new(settings_writable),
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StatusDto {
    pub status: String,
    pub importing: bool,
    pub db_path: String,
    pub db_size_bytes: i64,
    pub reclaimable_bytes: i64,
    pub vacuum_recommended: bool,
    pub version: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ImportFinished {
    changed: bool,
    automatic: bool,
}

/// Changes the settings: `f` edits a copy, the copy is written outside the settings lock, and
/// only a saved copy replaces the settings in memory, so memory and file never disagree.
/// Returns the new settings.
pub fn update_settings(app: &AppHandle, f: impl FnOnce(&mut Settings)) -> Result<Settings, String> {
    let st = app.state::<AppState>();
    let _one_at_a_time = lock(&st.settings_save);
    if !st.settings_writable.load(Ordering::SeqCst) {
        return Err("設定ファイルを読めなかったため、この起動中は設定を保存しません。".into());
    }
    let mut next = lock(&st.settings).clone();
    f(&mut next);
    next.save()?;
    *lock(&st.settings) = next.clone();
    Ok(next)
}

/// Shown when a query command runs while the database could not be opened.
const NO_DB: &str = "データベースを開けません。設定の DB パスを確認してください。";

/// Locks the query connection and runs `f` on it; the error text is the user-facing one.
///
/// The commands are async, so this runs on a runtime worker: `block_in_place` lets the runtime
/// move its other tasks (photo requests, timers) elsewhere while the query and the lock wait.
pub fn with_query_conn<T>(
    state: &AppState,
    f: impl FnOnce(&Connection) -> yorimichi_core::Result<T>,
) -> Result<T, String> {
    blocking(|| {
        let guard = lock(&state.query);
        let conn = guard.as_ref().ok_or_else(|| NO_DB.to_string())?;
        f(conn).map_err(|e| user_message(&e))
    })
}

/// Like [`with_query_conn`] on the connection kept for photo lookups (thumbnails, the context
/// menu's metadata status), so those never wait behind a long query on the main connection.
pub fn with_photo_conn<T>(
    state: &AppState,
    f: impl FnOnce(&Connection) -> yorimichi_core::Result<T>,
) -> Result<T, String> {
    blocking(|| {
        let guard = lock(&state.photo_query);
        let conn = guard.as_ref().ok_or_else(|| NO_DB.to_string())?;
        f(conn).map_err(|e| user_message(&e))
    })
}

/// Runs blocking work on the current thread, telling a multi-thread runtime to hand its other
/// tasks to other workers first. Outside such a runtime (tests) it simply runs `f`.
fn blocking<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => tokio::task::block_in_place(f),
        _ => f(),
    }
}

/// Collapses the result of `spawn_blocking(|| -> Result<T, String>)`: a task that panicked or was
/// cancelled becomes an error string, like the task's own error.
pub fn flatten_join<T>(r: tauri::Result<Result<T, String>>) -> Result<T, String> {
    r.map_err(|e| e.to_string())?
}

/// Opens (creating the parent directory and schema if needed) a database connection.
pub fn open_db(path: &Path) -> yorimichi_core::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let conn = db::open(path)?;
    db::ensure_created(&conn)?;
    Ok(conn)
}

/// Shows a failure in the status bar and records it in the log.
pub fn report_error(app: &AppHandle, text: String) {
    crate::applog::error(&text);
    set_status(app, text);
}

pub fn set_status(app: &AppHandle, msg: impl Into<String>) {
    let msg = msg.into();
    *lock(&app.state::<AppState>().status) = msg.clone();
    let _ = app.emit("status", msg);
}

fn set_importing(app: &AppHandle, value: bool) {
    app.state::<AppState>().importing.store(value, Ordering::SeqCst);
    let _ = app.emit("importing", value);
}

pub fn release_importing(app: &AppHandle) {
    set_importing(app, false);
}

/// (size, reclaimable) in bytes from the query connection; zeros when it is unavailable.
pub fn db_sizes(app: &AppHandle) -> (i64, i64) {
    let st = app.state::<AppState>();
    let guard = lock(&st.query);
    match guard.as_ref() {
        Some(conn) => (
            db::file_size_bytes(conn).unwrap_or(0),
            db::reclaimable_bytes(conn).unwrap_or(0),
        ),
        None => (0, 0),
    }
}

/// Takes the importing flag; false if an import/vacuum is already running.
pub fn try_begin(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    if st.importing.swap(true, Ordering::SeqCst) {
        return false;
    }
    let _ = app.emit("importing", true);
    true
}

pub fn reset_prune(app: &AppHandle) {
    *lock(&app.state::<AppState>().next_prune_at) = None;
}

pub fn status_dto(app: &AppHandle) -> StatusDto {
    let st = app.state::<AppState>();
    let db_path = lock(&st.settings).resolved_db_path().display().to_string();
    let status = lock(&st.status).clone();
    let min_mb = lock(&st.settings).auto_vacuum_min_db_mb;
    let (db_size_bytes, reclaimable_bytes) = db_sizes(app);
    StatusDto {
        status,
        importing: st.importing.load(Ordering::SeqCst),
        db_path,
        db_size_bytes,
        reclaimable_bytes,
        vacuum_recommended: should_vacuum(db_size_bytes, reclaimable_bytes, min_mb),
        version: app.package_info().version.to_string(),
    }
}

/// The title carries no path: a default path contains the Windows user name, and titles end up
/// in screenshots. The settings window shows which database file is in use.
pub fn update_title(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title("Yorimichi");
    }
}

/// (Re)opens the query connections (the main one and the one for photo lookups) from the current settings.
pub fn reopen_query_db(app: &AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    let path = lock(&st.settings).resolved_db_path();
    match open_db(&path).and_then(|query| Ok((query, open_db(&path)?))) {
        Ok((query, photo_query)) => {
            *lock(&st.query) = Some(query);
            *lock(&st.photo_query) = Some(photo_query);
            Ok(())
        }
        Err(e) => {
            *lock(&st.query) = None;
            *lock(&st.photo_query) = None;
            Err(user_message(&e))
        }
    }
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub(crate) fn native_theme(t: ThemeSetting) -> Option<Theme> {
    match t {
        ThemeSetting::Auto => None,
        ThemeSetting::Light => Some(Theme::Light),
        ThemeSetting::Dark => Some(Theme::Dark),
    }
}

/// Applies `settings.theme` to the native window chrome (main + settings) and the menu checks.
pub fn apply_theme(app: &AppHandle) {
    let st = app.state::<AppState>();
    let theme = lock(&st.settings).theme;
    let native = native_theme(theme);
    // The app-wide call also themes the menu bar; the per-window calls cover the windows that exist now.
    app.set_theme(native);
    for label in ["main", "settings"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.set_theme(native);
        }
    }
    // set_checked waits for the main thread, which may itself be waiting for this lock in a
    // menu handler, so let go of the lock first.
    let items = lock(&st.theme_items).clone();
    for (t, item) in &items {
        let _ = item.set_checked(*t == theme);
    }
}

/// Window-menu choice: saves immediately, applies it and tells every window.
pub fn choose_theme(app: &AppHandle, theme: ThemeSetting) {
    match update_settings(app, |s| s.theme = theme) {
        Ok(saved) => {
            apply_theme(app);
            let _ = app.emit("settings-changed", saved);
        }
        Err(e) => {
            // Put the menu checks back on the theme still in use.
            apply_theme(app);
            set_status(app, format!("設定を保存できません: {e}"));
        }
    }
}

/// Shows (or creates) the settings window.
pub fn open_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        return;
    }
    let built = crate::window::create(
        app,
        crate::window::Spec {
            label: "settings",
            url: "index.html?window=settings",
            title: "設定 — Yorimichi",
            size: (760.0, 780.0),
            min_size: Some((560.0, 480.0)),
            show: true,
        },
    );
    if let Ok(w) = built {
        let _ = w.remove_menu();
    }
}

pub fn exit_app(app: &AppHandle) {
    app.state::<AppState>().exit_requested.store(true, Ordering::SeqCst);
    app.exit(0);
}

/// Import (+ hourly prune).
pub async fn run_import(app: AppHandle, automatic: bool) {
    if !try_begin(&app) {
        return;
    }
    let (folders, db_path, noise, retention, photo_folders) = {
        let s = lock(&app.state::<AppState>().settings).clone();
        (
            s.resolved_log_folders(),
            s.resolved_db_path(),
            s.raw_log_noise_patterns.clone(),
            s.raw_log_retention_days,
            s.resolved_photo_folders(),
        )
    };
    let do_scan = !photo_folders.is_empty() && photos::scan_due(&app, automatic);
    let do_prune = lock(&app.state::<AppState>().next_prune_at).is_none_or(|t| Instant::now() >= t);

    let app2 = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<(bool, PhotosChanged), String> {
        // Import uses its own connection so query commands never collide with it.
        let conn = open_db(&db_path).map_err(|e| user_message(&e))?;
        let svc = ImportService::with_options(&conn, ParseOptions::new(noise.clone()));
        let progress = |m: &str| set_status(&app2, m);
        let imported = svc
            .import_folders(&folders, Some(&progress as &dyn Fn(&str)))
            .map_err(|e| user_message(&e))?
            .imported
            > 0;
        let mut pruned_total = 0;
        if do_prune {
            let pruned = svc.prune(retention, &noise, None).map_err(|e| user_message(&e))?;
            pruned_total = pruned.total();
            if pruned_total > 0 {
                set_status(
                    &app2,
                    format!(
                        "生ログ整理: {} 期限切れ / {} ノイズ を削除",
                        pruned.expired_deleted, pruned.noise_deleted
                    ),
                );
            }
        }
        let photo_changes = photos::scan_step(&app2, &conn, &photo_folders, do_scan, imported);
        Ok((imported || pruned_total > 0, photo_changes))
    })
    .await;

    let mut photo_changes = PhotosChanged::default();
    let changed = match flatten_join(result) {
        Ok((changed, pc)) => {
            photo_changes = pc;
            if do_prune {
                *lock(&app.state::<AppState>().next_prune_at) = Some(Instant::now() + PRUNE_INTERVAL);
            }
            changed
        }
        Err(msg) => {
            report_error(&app, format!("取り込みエラー: {msg}"));
            true
        }
    };
    set_importing(&app, false);
    let _ = app.emit("import-finished", ImportFinished { changed, automatic });
    photos::emit_changed(&app, &photo_changes);
}

pub async fn reimport_all(app: AppHandle) {
    if app.state::<AppState>().importing.load(Ordering::SeqCst) {
        set_status(&app, "ほかの処理の実行中です。終わってから、もう一度「再取り込み」を実行してください。");
        return;
    }
    reset_prune(&app);
    let db_path = lock(&app.state::<AppState>().settings).resolved_db_path();
    let r = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let conn = open_db(&db_path).map_err(|e| user_message(&e))?;
        let svc = ImportService::new(&conn);
        svc.backfill_avatar_events_from_raw_events().map_err(|e| user_message(&e))?;
        svc.mark_all_for_reimport().map_err(|e| user_message(&e))?;
        Ok(())
    })
    .await;
    match flatten_join(r) {
        Ok(()) => run_import(app, false).await,
        Err(msg) => report_error(&app, format!("取り込みエラー: {msg}")),
    }
}

pub async fn vacuum(app: AppHandle) {
    if !try_begin(&app) {
        return;
    }
    let db_path = lock(&app.state::<AppState>().settings).resolved_db_path();
    set_status(&app, "DB 最適化中 (VACUUM)…");
    let r = tauri::async_runtime::spawn_blocking(move || -> Result<(i64, i64), String> {
        let conn = open_db(&db_path).map_err(|e| user_message(&e))?;
        let before = db::file_size_bytes(&conn).map_err(|e| user_message(&e))?;
        db::vacuum(&conn).map_err(|e| user_message(&e))?;
        let after = db::file_size_bytes(&conn).map_err(|e| user_message(&e))?;
        Ok((before, after))
    })
    .await;
    match flatten_join(r) {
        Ok((b, a)) => set_status(&app, format!("DB 最適化完了: {} MB → {} MB", b / 1024 / 1024, a / 1024 / 1024)),
        Err(msg) => report_error(&app, format!("DB 最適化エラー: {msg}")),
    }
    set_importing(&app, false);
}

/// Folder the "save HTML" dialogs open in: where the last export went, else Documents.
pub fn export_start_dir(s: &Settings) -> std::path::PathBuf {
    s.last_viewer_export_folder
        .as_deref()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(dirs::document_dir)
        .unwrap_or_else(settings_dir)
}

/// Asks where to save an HTML export (the dialog opens in [`export_start_dir`]) and remembers the
/// chosen folder as `last_viewer_export_folder`. `None` when the dialog was cancelled.
pub async fn pick_html_save_path(app: &AppHandle, title: &'static str, file_name: String) -> Option<std::path::PathBuf> {
    let start_dir = export_start_dir(&lock(&app.state::<AppState>().settings));
    let app_dlg = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut b = app_dlg
            .dialog()
            .file()
            .set_title(title)
            .add_filter("HTML ファイル", &["html"])
            .set_file_name(file_name);
        if start_dir.is_dir() {
            b = b.set_directory(start_dir);
        }
        b.blocking_save_file()
    })
    .await
    .ok()
    .flatten();
    let path = picked.and_then(|p| p.into_path().ok())?;
    if let Some(folder) = path.parent() {
        let folder = folder.display().to_string();
        let _ = update_settings(app, |s| s.last_viewer_export_folder = Some(folder));
    }
    Some(path)
}

pub async fn export_viewer(app: AppHandle) {
    let db_path = lock(&app.state::<AppState>().settings).resolved_db_path();
    let Some(path) = pick_html_save_path(&app, "閲覧用 HTML を書き出す", "yorimichi-viewer.html".to_string()).await else {
        return;
    };
    let out = path.clone();
    let r = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let conn = open_db(&db_path).map_err(|e| user_message(&e))?;
        export::export(&conn, &out, Local::now().naive_local()).map_err(|e| user_message(&e))
    })
    .await;
    match flatten_join(r) {
        Ok(()) => set_status(&app, format!("閲覧用 HTML を書き出しました: {}", path.display())),
        Err(msg) => report_error(&app, format!("閲覧用 HTML の書き出しエラー: {msg}")),
    }
}

/// Restarts the auto-import timer from the current settings (<= 0 minutes: no timer).
pub fn restart_timer(app: &AppHandle) {
    let st = app.state::<AppState>();
    let generation = st.timer_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let minutes = lock(&st.settings).auto_import_interval_minutes;
    if minutes <= 0 {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(minutes as u64 * 60)).await;
            if app.state::<AppState>().timer_generation.load(Ordering::SeqCst) != generation {
                break;
            }
            run_import(app.clone(), true).await;
        }
    });
}
