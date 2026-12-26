// Soul-SG V1-11-R-SG — Native Rust Backend (Tauri 2)
// Developer: Shravan Ghogare
// Platform: Windows Desktop ONLY
// Strictly isolated data directory: com.soulsg.desktop.rust / Music\Soul-SG-V1-11-R-SG

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod connect;
mod discord;
mod downloads;
mod history_db;
mod local_playlists;
mod lyrics;
mod playback_cache;
mod playlist_import;
mod tray;
mod updates;
mod yt_auth;
mod ytmusic;

use discord::{DiscordIpc, DiscordNowPlaying};
use downloads::{DownloadSessionStore, ListedDownloadFile, ReadLyricsResult};
use lyrics::{HttpRequest, HttpResponse, LyricsCancelRegistry, LyricsError};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::http::{header, Response, StatusCode};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

const EDITION: &str = "V1-11-R-SG";
const APP_DISPLAY_NAME: &str = "Soul-SG";
const SEMVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const ISOLATED_MEDIA_FOLDER: &str = "Soul-SG-V1-11-R-SG";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopSettings {
    close_to_tray: bool,
    bit_perfect_audio: bool,
    bit_perfect_device_id: Option<String>,
    bit_perfect_auto_external_only: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            bit_perfect_audio: false,
            bit_perfect_device_id: None,
            bit_perfect_auto_external_only: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowStatePayload {
    maximized: bool,
    fullscreen: bool,
}

struct AppState {
    data_dir: PathBuf,
    downloads_location: downloads::DownloadsLocationManager,
    desktop_settings: Mutex<DesktopSettings>,
    config: Mutex<Value>,
    playback: Mutex<Value>,
    quitting: Mutex<bool>,
    lyrics_cancel: LyricsCancelRegistry,
    download_sessions: DownloadSessionStore,
    discord: DiscordIpc,
    tray: tray::TrayManager,
    imported_playlists: playlist_import::ImportedPlaylistStore,
    local_playlists: local_playlists::LocalPlaylistStore,
    history_db: Option<history_db::HistoryDb>,
    playback_cache: playback_cache::PlaybackCacheManager,
    update_snapshot: Mutex<updates::UpdateSnapshot>,
}

fn read_json_or_default(path: &Path, default_val: Value) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(default_val)
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_string_pretty(value).map_err(|e| format!("serialize failed: {e}"))?;
    fs::write(&tmp, data).map_err(|e| format!("write tmp failed: {e}"))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename tmp failed: {e}"))?;
    Ok(())
}

fn isolated_media_root(app: &AppHandle) -> PathBuf {
    // Offline Downloads live in the user's actual Windows Downloads known folder
    // under `Downloads\Soul-SG\` so files are immediately visible in File Explorer
    // on any drive (never hardcoded to C:\Users\...).
    if let Some(dl_root) = downloads::windows_downloads_root() {
        return dl_root;
    }
    if let Ok(dl_dir) = app.path().download_dir() {
        return dl_dir.join("Soul-SG");
    }
    let base = app
        .path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("media")
}

fn ensure_folders(media_root: &Path, data_dir: &Path) {
    let _ = fs::create_dir_all(data_dir);
    let _ = fs::create_dir_all(media_root);
    let _ = fs::create_dir_all(media_root.join("lyrics"));
    let _ = fs::create_dir_all(media_root.join("thumbnails"));
}

fn emit_window_state(window: &WebviewWindow) {
    let payload = WindowStatePayload {
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
    };
    let _ = window.emit("bitchord-desktop:window-state", payload);
}

// ---- Desktop Settings & Paths ----

#[tauri::command]
fn desktop_settings_get(state: State<'_, AppState>) -> DesktopSettings {
    state.desktop_settings.lock().unwrap().clone()
}

#[tauri::command]
fn desktop_settings_set(state: State<'_, AppState>, change: Value) -> DesktopSettings {
    let mut s = state.desktop_settings.lock().unwrap();
    if let Some(obj) = change.as_object() {
        if let Some(v) = obj.get("closeToTray").and_then(|v| v.as_bool()) {
            s.close_to_tray = v;
        }
        if let Some(v) = obj.get("bitPerfectAudio").and_then(|v| v.as_bool()) {
            s.bit_perfect_audio = v;
        }
        if obj.contains_key("bitPerfectDeviceId") {
            s.bit_perfect_device_id = obj
                .get("bitPerfectDeviceId")
                .and_then(|v| v.as_str())
                .map(|str| str.to_string());
        }
        if let Some(v) = obj
            .get("bitPerfectAutoExternalOnly")
            .and_then(|v| v.as_bool())
        {
            s.bit_perfect_auto_external_only = v;
        }
    }
    let val = serde_json::to_value(&*s).unwrap_or_else(|_| json!({}));
    let _ = write_json_atomic(&state.data_dir.join("desktop-settings.json"), &val);
    s.clone()
}

#[tauri::command]
fn app_get_root(state: State<'_, AppState>) -> String {
    let root = state.downloads_location.root();
    if state.downloads_location.is_available().is_ok() {
        ensure_folders(&root, &state.data_dir);
    }
    root.to_string_lossy().to_string()
}

// ---- Config & Playback Persistence ----

#[tauri::command]
fn config_get(state: State<'_, AppState>) -> Value {
    state.config.lock().unwrap().clone()
}

#[tauri::command]
fn config_set(state: State<'_, AppState>, patch: Value) -> Value {
    let mut cfg = state.config.lock().unwrap();
    if let (Some(base), Some(updates)) = (cfg.as_object_mut(), patch.as_object()) {
        for (k, v) in updates {
            base.insert(k.clone(), v.clone());
        }
    }
    let snapshot = cfg.clone();
    let _ = write_json_atomic(&state.data_dir.join("config.json"), &snapshot);
    snapshot
}

#[tauri::command]
fn playback_get(state: State<'_, AppState>) -> Value {
    state.playback.lock().unwrap().clone()
}

#[tauri::command]
fn playback_set(app_state: State<'_, AppState>, state: Value) -> Value {
    let mut pb = app_state.playback.lock().unwrap();
    *pb = state.clone();
    let _ = write_json_atomic(&app_state.data_dir.join("playback.json"), &pb);
    state
}

#[tauri::command]
fn playback_save_now(app_state: State<'_, AppState>, state: Value) {
    let mut pb = app_state.playback.lock().unwrap();
    *pb = state;
    let _ = write_json_atomic(&app_state.data_dir.join("playback.json"), &pb);
}

// ---- Downloads (Exact app/src/desktop.ts Contracts + Configurable Location) ----

#[tauri::command]
fn downloads_save(
    state: State<'_, AppState>,
    name: String,
    extension: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    let root = state.downloads_location.is_available()?;
    state.downloads_location.check_space_for_download(bytes.len() as u64)?;
    downloads::save_audio(&root, &name, &extension, &bytes)
}

#[tauri::command]
fn downloads_begin(
    state: State<'_, AppState>,
    name: String,
    extension: String,
) -> Result<String, String> {
    let root = state.downloads_location.is_available()?;
    state.downloads_location.check_space_for_download(0)?;
    let res = state.download_sessions.begin(&root, &name, &extension);
    match &res {
        Ok(sid) => eprintln!("[downloads] BEGIN {sid} (.{extension}) -> {}", root.display()),
        Err(e) => eprintln!("[downloads] BEGIN ERR (.{extension}): {e}"),
    }
    res
}

#[tauri::command]
fn downloads_append_chunk(
    state: State<'_, AppState>,
    session_id: String,
    chunk_base64: String,
) -> Result<u64, String> {
    let bytes = BASE64
        .decode(chunk_base64.as_bytes())
        .map_err(|e| format!("Invalid base64 chunk: {e}"))?;
    state.download_sessions.append(&session_id, &bytes)
}

#[tauri::command]
fn downloads_commit(
    state: State<'_, AppState>,
    session_id: String,
    expected_bytes: Option<u64>,
) -> Result<String, String> {
    let res = state.download_sessions.commit(&session_id, expected_bytes);
    match &res {
        Ok(path) => eprintln!("[downloads] COMMIT OK {session_id} -> {path}"),
        Err(e) => eprintln!("[downloads] COMMIT ERR {session_id}: {e}"),
    }
    res
}

#[tauri::command]
fn downloads_abort(state: State<'_, AppState>, session_id: String) -> bool {
    let ok = state.download_sessions.abort(&session_id);
    if ok {
        eprintln!("[downloads] ABORT {session_id}");
    }
    ok
}

#[tauri::command]
fn downloads_save_lyrics(
    state: State<'_, AppState>,
    name: String,
    extension: String,
    content: String,
) -> Result<String, String> {
    let root = state.downloads_location.is_available()?;
    let res = downloads::save_lyrics(&root, &name, &extension, &content);
    match &res {
        Ok(p) => eprintln!("[downloads] LYRICS SAVED (.{extension}) -> {p}"),
        Err(e) => eprintln!("[downloads] LYRICS ERR (.{extension}): {e}"),
    }
    res
}

#[tauri::command]
fn downloads_save_thumbnail(
    state: State<'_, AppState>,
    name: String,
    extension: String,
    bytes_base64: String,
) -> Result<String, String> {
    let root = state.downloads_location.is_available()?;
    let bytes = BASE64
        .decode(bytes_base64.as_bytes())
        .map_err(|e| format!("Invalid thumbnail base64: {e}"))?;
    let res = downloads::save_thumbnail(&root, &name, &extension, &bytes);
    match &res {
        Ok(p) => eprintln!("[downloads] THUMBNAIL SAVED (.{extension}) -> {p}"),
        Err(e) => eprintln!("[downloads] THUMBNAIL ERR (.{extension}): {e}"),
    }
    res
}

#[tauri::command]
async fn downloads_fetch_cover(url: String) -> Result<Value, String> {
    let cover = downloads::fetch_cover_image(&url).await?;
    Ok(json!({
        "mime": cover.mime,
        "bytesBase64": BASE64.encode(&cover.bytes),
    }))
}

#[tauri::command]
fn downloads_read_lyrics(state: State<'_, AppState>, path: String) -> Option<ReadLyricsResult> {
    let root = state.downloads_location.root();
    downloads::read_lyrics_for_path(&root, &path)
}

#[tauri::command]
fn downloads_exists(state: State<'_, AppState>, path: String) -> bool {
    let root = state.downloads_location.root();
    downloads::resolve_inside_dir(&root, &path)
        .map(|p| p.exists())
        .unwrap_or(false)
}

#[tauri::command]
fn downloads_list(state: State<'_, AppState>) -> Vec<ListedDownloadFile> {
    let root = state.downloads_location.root();
    downloads::list_downloads(&root)
}

#[tauri::command]
fn downloads_remove(state: State<'_, AppState>, path: String) -> bool {
    let root = state.downloads_location.root();
    downloads::remove_download_with_sidecars(&root, &path)
}

#[tauri::command]
fn downloads_reveal(app: AppHandle, state: State<'_, AppState>, path: Option<String>) -> bool {
    let root = state.downloads_location.root();
    if state.downloads_location.is_available().is_ok() {
        let _ = fs::create_dir_all(&root);
    }
    if let Some(p) = path {
        if let Ok(resolved) = downloads::resolve_inside_dir(&root, &p) {
            if resolved.is_file() {
                #[cfg(windows)]
                {
                    let arg = format!("/select,\"{}\"", resolved.to_string_lossy());
                    use std::os::windows::process::CommandExt;
                    use std::process::Command;
                    if Command::new("explorer.exe").raw_arg(&arg).spawn().is_ok() {
                        return true;
                    }
                }
                return app
                    .opener()
                    .open_path(resolved.to_string_lossy().to_string(), None::<&str>)
                    .is_ok();
            }
        }
    }
    app.opener()
        .open_path(root.to_string_lossy().to_string(), None::<&str>)
        .is_ok()
}

#[tauri::command]
fn downloads_stats(state: State<'_, AppState>) -> downloads::DownloadsStats {
    let root = state.downloads_location.root();
    downloads::downloads_stats(&root)
}

#[tauri::command]
fn downloads_location_status(state: State<'_, AppState>) -> downloads::DownloadsLocationStatus {
    state.downloads_location.status()
}

#[tauri::command]
fn downloads_pick_folder(initial_dir: Option<String>) -> Result<Option<String>, String> {
    playback_cache::pick_folder_native_with_title(
        initial_dir.as_deref(),
        "Select Soul-SG Downloads Folder",
    )
}

#[tauri::command]
fn downloads_check_space(state: State<'_, AppState>, required_bytes: u64) -> Result<(), String> {
    state.downloads_location.check_space_for_download(required_bytes)
}

#[tauri::command]
async fn downloads_set_location(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
    migrate_existing: bool,
) -> Result<downloads::ChangeDownloadsDirResult, String> {
    let mgr = state.downloads_location.clone();
    let cache_mgr = state.playback_cache.clone();
    let cache_dir = cache_mgr.cache_dir();
    let emit_app = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        mgr.set_or_migrate_dir(&dir, migrate_existing, cache_dir.as_deref(), |progress| {
            let _ = emit_app.emit_to("main", "soulsg-downloads:migration-progress", progress);
        })
    })
    .await
    .map_err(|e| format!("Download migration task failed: {e}"))??;
    cache_mgr.update_downloads_root(&state.downloads_location.root());
    if let Some(ref hdb) = state.history_db {
        hdb.update_downloads_root(state.downloads_location.root());
    }
    let _ = app.emit_to("main", "soulsg-downloads:location-updated", &result.status);
    Ok(result)
}

// ---- Persistent Playback Cache & Drive Discovery ----

#[tauri::command]
fn cache_status(state: State<'_, AppState>) -> playback_cache::CacheStatus {
    state.playback_cache.status()
}

#[tauri::command]
fn cache_list_drives() -> Vec<playback_cache::DriveInfo> {
    playback_cache::list_drives()
}

#[tauri::command]
fn cache_pick_folder(initial_dir: Option<String>) -> Result<Option<String>, String> {
    playback_cache::pick_folder_native(initial_dir.as_deref())
}

#[tauri::command]
fn cache_dismiss_setup(state: State<'_, AppState>) -> playback_cache::CacheStatus {
    state.playback_cache.dismiss_setup()
}

#[tauri::command]
async fn cache_set_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
) -> Result<playback_cache::ChangeCacheDirResult, String> {
    let mgr = state.playback_cache.clone();
    let emit_app = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        mgr.set_or_migrate_cache_dir(&dir, |progress| {
            let _ = emit_app.emit_to("main", "soulsg-cache:migration-progress", progress);
        })
    })
    .await
    .map_err(|e| format!("Cache migration task failed: {e}"))??;
    let _ = app.emit_to("main", "soulsg-cache:updated", &result.status);
    Ok(result)
}

#[tauri::command]
fn cache_set_limit_mb(app: AppHandle, state: State<'_, AppState>, limit_mb: u64) -> Result<playback_cache::CacheStatus, String> {
    let status = state.playback_cache.set_limit_mb(limit_mb)?;
    let _ = app.emit_to("main", "soulsg-cache:updated", &status);
    Ok(status)
}

#[tauri::command]
fn cache_lookup(state: State<'_, AppState>, track_id: String) -> Option<playback_cache::CachedTrackHit> {
    state.playback_cache.lookup(&track_id)
}

#[tauri::command]
fn cache_mark_active(state: State<'_, AppState>, track_id: String, active: bool) {
    state.playback_cache.mark_active(&track_id, active);
}

#[tauri::command]
fn cache_begin(
    state: State<'_, AppState>,
    track_id: String,
    ext: String,
    title: String,
    artist: String,
    expected_bytes: Option<u64>,
) -> Result<Option<String>, String> {
    state
        .playback_cache
        .begin_write(&track_id, &ext, &title, &artist, expected_bytes)
}

#[tauri::command]
fn cache_append_chunk(
    state: State<'_, AppState>,
    session_id: String,
    chunk_base64: String,
) -> Result<u64, String> {
    let bytes = BASE64
        .decode(chunk_base64.as_bytes())
        .map_err(|e| format!("Invalid cache base64 chunk: {e}"))?;
    state.playback_cache.append_write(&session_id, &bytes)
}

#[tauri::command]
fn cache_commit(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    expected_bytes: Option<u64>,
) -> Result<Option<playback_cache::CacheEntry>, String> {
    let entry = state.playback_cache.commit_write(&session_id, expected_bytes)?;
    if entry.is_some() {
        let status = state.playback_cache.status();
        let _ = app.emit_to("main", "soulsg-cache:updated", &status);
    }
    Ok(entry)
}

#[tauri::command]
fn cache_abort(state: State<'_, AppState>, session_id: String) -> bool {
    state.playback_cache.abort_write(&session_id)
}

#[tauri::command]
fn cache_clear(app: AppHandle, state: State<'_, AppState>) -> Result<playback_cache::ClearCacheResult, String> {
    let res = state.playback_cache.clear_cache()?;
    let status = state.playback_cache.status();
    let _ = app.emit_to("main", "soulsg-cache:updated", &status);
    Ok(res)
}

#[tauri::command]
async fn cache_download_url(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
    url: String,
    ext: String,
    title: String,
    artist: String,
    expected_bytes: Option<u64>,
) -> Result<Option<playback_cache::CacheEntry>, String> {
    let mgr = state.playback_cache.clone();
    let family = state.lyrics_cancel.family_hint().preferred();
    let entry = mgr
        .cache_from_url(&track_id, &url, &ext, &title, &artist, expected_bytes, family)
        .await?;
    if entry.is_some() {
        let status = state.playback_cache.status();
        let _ = app.emit_to("main", "soulsg-cache:updated", &status);
    }
    Ok(entry)
}

#[tauri::command]
fn playback_diag(event: String, track_id: String, detail: Option<String>) {
    let allowed = matches!(
        event.as_str(),
        "offline_download_hit"
            | "playback_cache_hit"
            | "remote_stream"
            | "remote_stream_selected"
            | "cache_schedule_requested"
            | "cache_schedule_skipped"
            | "cache_write_started"
            | "cache_write_progress"
            | "cache_write_completed"
            | "cache_write_failed"
            | "cache_manifest_saved"
            | "cache_manifest_loaded"
            | "cache_lookup_hit"
            | "cache_lookup_miss"
            | "cache_file_opened"
            | "cache_file_open_failed"
    );
    if allowed {
        playback_cache::log_cache_diag(&event, &track_id, detail.as_deref().unwrap_or(""));
    }
}

// ---- Window Controls & External Links ----

#[tauri::command]
fn window_minimize(window: WebviewWindow) {
    let _ = window.minimize();
}

#[tauri::command]
fn window_maximize(window: WebviewWindow) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
    emit_window_state(&window);
}

#[tauri::command]
fn window_close(window: WebviewWindow) {
    let _ = window.close();
}

#[tauri::command]
fn window_state(window: WebviewWindow) -> WindowStatePayload {
    WindowStatePayload {
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
    }
}

#[tauri::command]
fn window_set_fullscreen(window: WebviewWindow, on: bool) -> bool {
    let _ = window.set_fullscreen(on);
    emit_window_state(&window);
    window.is_fullscreen().unwrap_or(false)
}

#[tauri::command]
fn open_external(app: AppHandle, url: String) {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        let _ = app.opener().open_url(trimmed, None::<&str>);
    }
}

// ---- Tray & Thumbar ----

#[tauri::command]
fn playback_update_thumbar(_state: Value) {
    // Pending Win32 ITaskbarList3 implementation.
}

fn is_main_window_visible(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
        .unwrap_or(false)
}

fn push_tray_state(app: &AppHandle) {
    let state = app.state::<AppState>();
    let payload = state.tray.popup_payload(is_main_window_visible(app));
    if let Some(popup) = app.get_webview_window("tray") {
        let _ = popup.emit("bitchord-tray:state", payload);
    }
}

fn position_tray_popup(app: &AppHandle, popup: &WebviewWindow, click_x: f64, click_y: f64, tray_w: f64, tray_h: f64) {
    let scale = popup.scale_factor().unwrap_or(1.0);
    let lx = click_x / scale;
    let ly = click_y / scale;
    let lw = tray_w / scale;
    let lh = tray_h / scale;

    let (work_x, work_y, work_w, work_h) = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let wa = m.work_area();
            let ms = m.scale_factor();
            (
                wa.position.x as f64 / ms,
                wa.position.y as f64 / ms,
                wa.size.width as f64 / ms,
                wa.size.height as f64 / ms,
            )
        })
        .unwrap_or((0.0, 0.0, 1440.0, 852.0));

    let height = app.state::<AppState>().tray.popup_height.load(std::sync::atomic::Ordering::Relaxed) as f64;
    let pos = tray::compute_tray_popup_position(
        lx,
        ly,
        lw,
        lh,
        work_x,
        work_y,
        work_w,
        work_h,
        tray::TRAY_POPUP_WIDTH,
        height,
    );
    let _ = popup.set_size(LogicalSize::new(tray::TRAY_POPUP_WIDTH, height));
    let _ = popup.set_position(LogicalPosition::new(pos.x, pos.y));
}

fn hide_tray_popup(app: &AppHandle) {
    if let Some(popup) = app.get_webview_window("tray") {
        let _ = popup.hide();
        let _ = popup.emit("bitchord-tray:reset", json!({}));
    }
}

fn toggle_tray_popup(app: &AppHandle, click_x: f64, click_y: f64, tray_w: f64, tray_h: f64) {
    let Some(popup) = app.get_webview_window("tray") else {
        return;
    };
    if popup.is_visible().unwrap_or(false) {
        hide_tray_popup(app);
        return;
    }
    push_tray_state(app);
    position_tray_popup(app, &popup, click_x, click_y, tray_w, tray_h);
    app.state::<AppState>()
        .tray
        .last_shown_ms
        .store(tray::now_epoch_ms(), std::sync::atomic::Ordering::Relaxed);
    let _ = popup.show();
    let _ = popup.emit("bitchord-tray:shown", json!({}));
    let _ = popup.set_focus();
}

#[tauri::command]
fn playback_update_tray(app: AppHandle, app_state: State<'_, AppState>, state: Value) {
    if let Some(next) = app_state.tray.update_playback(&state) {
        if let Some(icon) = app.tray_by_id("soulsg-tray") {
            let _ = icon.set_tooltip(Some(tray::format_tray_tooltip(&next)));
        }
        push_tray_state(&app);
    }
}

#[tauri::command]
fn tray_get_state(app: AppHandle, state: State<'_, AppState>) -> Value {
    state.tray.popup_payload(is_main_window_visible(&app))
}

#[tauri::command]
async fn tray_get_playlists(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    if app.get_webview_window("main").is_none() {
        return Ok(json!({ "ok": false, "playlists": [], "error": "Soul-SG window is not ready" }));
    }
    let (id, rx) = state.tray.register_rpc();
    let _ = app.emit_to("main", "bitchord-playback:tray-rpc", json!({ "id": id, "type": "getPlaylists" }));
    match tokio::time::timeout(std::time::Duration::from_secs(12), rx).await {
        Ok(Ok(val)) => Ok(val),
        _ => {
            state.tray.cancel_rpc(id);
            Ok(json!({ "ok": false, "playlists": [], "error": "Timed out" }))
        }
    }
}

#[tauri::command]
async fn tray_add_to_playlist(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<Value, String> {
    if playlist_id.trim().is_empty() {
        return Ok(json!({ "ok": false, "error": "Invalid playlist" }));
    }
    if app.get_webview_window("main").is_none() {
        return Ok(json!({ "ok": false, "error": "Soul-SG window is not ready" }));
    }
    let (id, rx) = state.tray.register_rpc();
    let _ = app.emit_to(
        "main",
        "bitchord-playback:tray-rpc",
        json!({ "id": id, "type": "addToPlaylist", "playlistId": playlist_id }),
    );
    match tokio::time::timeout(std::time::Duration::from_secs(12), rx).await {
        Ok(Ok(val)) => Ok(val),
        _ => {
            state.tray.cancel_rpc(id);
            Ok(json!({ "ok": false, "error": "Timed out" }))
        }
    }
}

#[tauri::command]
fn tray_send_rpc_result(state: State<'_, AppState>, result: Value) {
    state.tray.resolve_rpc(result);
}

#[tauri::command]
fn tray_action(app: AppHandle, action: String) {
    match action.as_str() {
        "togglePlay" | "previous" | "next" | "toggleShuffle" | "cycleRepeat" | "repeatOff"
        | "repeatAll" | "repeatOne" | "toggleMute" | "toggleLike" | "startRadio" => {
            let _ = app.emit_to("main", "bitchord-playback:tray-action", action);
        }
        "openArtist" | "openSong" => {
            hide_tray_popup(&app);
            show_main_window(&app);
            let _ = app.emit_to("main", "bitchord-playback:tray-action", action);
        }
        "show" => {
            hide_tray_popup(&app);
            show_main_window(&app);
            push_tray_state(&app);
        }
        "hide" => {
            hide_tray_popup(&app);
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.hide();
            }
            push_tray_state(&app);
        }
        "quit" => {
            hide_tray_popup(&app);
            *app.state::<AppState>().quitting.lock().unwrap() = true;
            app.state::<AppState>().discord.disconnect();
            app.exit(0);
        }
        _ => {}
    }
}

#[tauri::command]
fn tray_resize(app: AppHandle, state: State<'_, AppState>, height: f64) {
    if let Some(clamped) = state.tray.set_popup_height(height) {
        if let Some(popup) = app.get_webview_window("tray") {
            let _ = popup.set_size(LogicalSize::new(tray::TRAY_POPUP_WIDTH, clamped as f64));
        }
    }
}

#[tauri::command]
fn tray_dismiss(app: AppHandle) {
    hide_tray_popup(&app);
}

// ---- Connect, Updates, Exclusive Audio ----

#[tauri::command]
fn connect_snapshot() -> connect::ConnectSnapshot {
    connect::ConnectSnapshot::pending()
}

#[tauri::command]
fn update_snapshot(state: State<'_, AppState>) -> updates::UpdateSnapshot {
    state.update_snapshot.lock().unwrap().clone()
}

#[tauri::command]
async fn update_check(app: AppHandle, state: State<'_, AppState>) -> Result<updates::UpdateSnapshot, String> {
    let snap = updates::check_latest_release(SEMVER_VERSION).await;
    *state.update_snapshot.lock().unwrap() = snap.clone();
    let _ = app.emit("bitchord-update:event", &snap);
    Ok(snap)
}

#[tauri::command]
fn update_open_release(app: AppHandle) {
    let _ = app.opener().open_url(updates::RELEASES_PAGE, None::<&str>);
}

#[tauri::command]
fn exclusive_supported() -> bool {
    false
}

#[tauri::command]
fn exclusive_capabilities() -> audio::ExclusiveCapabilities {
    audio::capabilities()
}

#[tauri::command]
fn exclusive_devices() -> Vec<audio::ExclusiveOutputDevice> {
    audio::list_render_devices()
}

#[tauri::command]
fn exclusive_state() -> Value {
    audio::empty_state()
}

// ---- Native Rust Lyrics Commands ----

#[tauri::command]
async fn lyrics_fetch(
    state: State<'_, AppState>,
    request: HttpRequest,
    request_id: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<HttpResponse, LyricsError> {
    lyrics::fetch_lyrics(request, &state.lyrics_cancel, request_id, timeout_ms).await
}

#[tauri::command]
fn lyrics_cancel(state: State<'_, AppState>, request_id: String) -> bool {
    state.lyrics_cancel.cancel(&request_id)
}

#[tauri::command]
fn lyrics_permissions(origins: Vec<String>) -> Value {
    json!({ "granted": lyrics::granted_origins(&origins) })
}

// ---- Native Rust Anonymous YouTube Music Playlist Importer ----

#[tauri::command]
async fn playlist_import_preview(
    state: State<'_, AppState>,
    url: String,
    request_id: Option<String>,
) -> Result<playlist_import::ImportedPlaylistPreview, playlist_import::PlaylistImportError> {
    playlist_import::preview_playlist(&url, &state.lyrics_cancel, request_id).await
}

#[tauri::command]
fn playlist_import_save(
    state: State<'_, AppState>,
    playlist: playlist_import::ImportedPlaylistPreview,
) -> Result<playlist_import::ImportedPlaylist, playlist_import::PlaylistImportError> {
    state.imported_playlists.save_preview(playlist)
}

#[tauri::command]
fn imported_playlists_list(state: State<'_, AppState>) -> Vec<playlist_import::ImportedPlaylist> {
    state.imported_playlists.list()
}

#[tauri::command]
fn imported_playlists_get(
    state: State<'_, AppState>,
    id: String,
) -> Option<playlist_import::ImportedPlaylist> {
    state.imported_playlists.get(&id)
}

#[tauri::command]
fn imported_playlists_remove(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, playlist_import::PlaylistImportError> {
    state.imported_playlists.remove(&id)
}

#[tauri::command]
fn local_playlists_list(state: State<'_, AppState>) -> Vec<local_playlists::LocalPlaylist> {
    state.local_playlists.list()
}

#[tauri::command]
fn local_playlists_get(
    state: State<'_, AppState>,
    id: String,
) -> Option<local_playlists::LocalPlaylist> {
    state.local_playlists.get(&id)
}

#[tauri::command]
fn local_playlists_create(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
) -> Result<local_playlists::LocalPlaylist, local_playlists::LocalPlaylistError> {
    let created = state.local_playlists.create(&name)?;
    let _ = app.emit_to("main", "soulsg-local-playlists:updated", state.local_playlists.list());
    Ok(created)
}

#[tauri::command]
fn local_playlists_add_track(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist_id: String,
    track: local_playlists::LocalPlaylistTrack,
) -> Result<local_playlists::AddTrackResult, local_playlists::LocalPlaylistError> {
    let result = state.local_playlists.add_track(&playlist_id, track)?;
    if result.added {
        let _ = app.emit_to("main", "soulsg-local-playlists:updated", state.local_playlists.list());
    }
    Ok(result)
}

#[tauri::command]
fn local_playlists_remove_track(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist_id: String,
    track_key: String,
) -> Result<local_playlists::LocalPlaylist, local_playlists::LocalPlaylistError> {
    let updated = state.local_playlists.remove_track(&playlist_id, &track_key)?;
    let _ = app.emit_to("main", "soulsg-local-playlists:updated", state.local_playlists.list());
    Ok(updated)
}

#[tauri::command]
fn local_playlists_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<bool, local_playlists::LocalPlaylistError> {
    let removed = state.local_playlists.delete(&playlist_id)?;
    if removed {
        let _ = app.emit_to("main", "soulsg-local-playlists:updated", state.local_playlists.list());
    }
    Ok(removed)
}

// ---- Native SQLite Listening History Commands ----

fn history_handle(state: &State<'_, AppState>) -> Result<history_db::HistoryDb, history_db::HistoryError> {
    state.history_db.clone().ok_or_else(|| {
        history_db::HistoryError::new("db_unavailable", "Listening history database is unavailable.")
    })
}

fn emit_history_updated(app: &AppHandle) {
    let _ = app.emit_to("main", "history://updated", json!({ "ts": tray::now_epoch_ms() }));
}

#[tauri::command]
async fn history_record_play(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: history_db::HistoryRecordPayload,
) -> Result<history_db::RecordPlayResultDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let res = tokio::task::spawn_blocking(move || db.record_play(payload))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))??;
    if res.recorded {
        emit_history_updated(&app);
    }
    Ok(res)
}

#[tauri::command]
async fn history_save_position(
    state: State<'_, AppState>,
    track_id: String,
    position_ms: u64,
    duration_ms: u64,
    completed: bool,
    listened_delta_ms: u64,
) -> Result<bool, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || {
        db.save_position(&track_id, position_ms, duration_ms, completed, listened_delta_ms)
    })
    .await
    .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_flush(state: State<'_, AppState>) -> Result<(), history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.flush())
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_list(
    state: State<'_, AppState>,
    cursor: Option<history_db::HistoryCursor>,
    limit: Option<usize>,
    filter: Option<String>,
    search_query: Option<String>,
) -> Result<history_db::HistoryPageDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || {
        db.list(cursor, limit, filter.as_deref(), search_query.as_deref())
    })
    .await
    .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> Result<usize, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let count = tokio::task::spawn_blocking(move || db.remove_soft(&ids))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))??;
    if count > 0 {
        emit_history_updated(&app);
    }
    Ok(count)
}

#[tauri::command]
async fn history_undo_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> Result<usize, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let count = tokio::task::spawn_blocking(move || db.undo_remove(&ids))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))??;
    if count > 0 {
        emit_history_updated(&app);
    }
    Ok(count)
}

#[tauri::command]
async fn history_clear(
    app: AppHandle,
    state: State<'_, AppState>,
    reset_lifetime: Option<bool>,
) -> Result<(), history_db::HistoryError> {
    let db = history_handle(&state)?;
    let reset = reset_lifetime.unwrap_or(false);
    tokio::task::spawn_blocking(move || db.clear_all(reset))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))??;
    emit_history_updated(&app);
    Ok(())
}

#[tauri::command]
async fn history_get_resume_point(
    state: State<'_, AppState>,
    track_id: String,
) -> Result<Option<history_db::ResumePointDto>, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.get_resume_point(&track_id))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_get_continue_listening(
    state: State<'_, AppState>,
) -> Result<Option<history_db::HistoryEntryDto>, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.get_continue_listening())
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_get_filter_counts(
    state: State<'_, AppState>,
    search_query: Option<String>,
) -> Result<history_db::HistoryFilterCountsDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.get_filter_counts(search_query.as_deref()))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_get_settings(
    state: State<'_, AppState>,
) -> Result<history_db::HistorySettingsDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.get_settings())
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_set_private_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<history_db::HistorySettingsDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let settings = tokio::task::spawn_blocking(move || db.set_private_mode(enabled))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))??;
    emit_history_updated(&app);
    Ok(settings)
}

#[tauri::command]
async fn history_set_autocleanup(
    state: State<'_, AppState>,
    days: i64,
) -> Result<history_db::HistorySettingsDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.set_auto_cleanup_days(days))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_set_reduce_animations(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<history_db::HistorySettingsDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.set_reduce_animations(enabled))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_get_lifetime_total(
    state: State<'_, AppState>,
) -> Result<i64, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.get_lifetime_total_ms())
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_update_listening_session(
    state: State<'_, AppState>,
    session_id: String,
    track_id: String,
    day_key: String,
    cumulative_ms: u64,
    ended: bool,
) -> Result<history_db::ListeningSessionResultDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || {
        db.update_listening_session(&session_id, &track_id, &day_key, cumulative_ms, ended)
    })
    .await
    .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_stats(
    state: State<'_, AppState>,
    range: String,
    today_day_key: String,
) -> Result<history_db::HistoryStatsDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    tokio::task::spawn_blocking(move || db.get_stats(&range, &today_day_key))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_export(
    state: State<'_, AppState>,
    format: String,
) -> Result<Option<history_db::HistoryExportResultDto>, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let fmt = format.clone();
    let Some(path) = history_db::pick_export_path_native(&fmt)? else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || db.export_to_path(&path, &format).map(Some))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_import_pick_and_preview(
    state: State<'_, AppState>,
) -> Result<Option<history_db::HistoryImportPreviewDto>, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let Some(path) = history_db::pick_import_path_native()? else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || db.preview_import_path(&path).map(Some))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))?
}

#[tauri::command]
async fn history_import_commit(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    replace: bool,
) -> Result<history_db::HistoryImportResultDto, history_db::HistoryError> {
    let db = history_handle(&state)?;
    let pb = PathBuf::from(path);
    let res = tokio::task::spawn_blocking(move || db.commit_import_path(&pb, replace))
        .await
        .map_err(|e| history_db::HistoryError::new("task_failed", format!("History task failed: {e}")))??;
    emit_history_updated(&app);
    Ok(res)
}

// ---- Native Rust YouTube Music Anonymous Proxy Command ----

#[tauri::command]
async fn yt_fetch(
    state: State<'_, AppState>,
    request: HttpRequest,
    request_id: Option<String>,
) -> Result<HttpResponse, LyricsError> {
    ytmusic::yt_fetch_anonymous(request, &state.lyrics_cancel, request_id).await
}

// ---- Bridge Relay (Protocol v1) ----

fn bridge_ok(id: Value, result: Value) -> Value {
    json!({
        "channel": "bitchord-bridge",
        "protocol": 1,
        "direction": "to-page",
        "id": id,
        "ok": true,
        "result": result
    })
}

fn bridge_err(id: Value, code: &str, message: impl Into<String>) -> Value {
    json!({
        "channel": "bitchord-bridge",
        "protocol": 1,
        "direction": "to-page",
        "id": id,
        "ok": false,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn map_error_code(code: &str) -> &'static str {
    match code {
        "forbidden" => "forbidden",
        "permission" => "permission",
        "timeout" | "network" => "network",
        "unauthenticated" => "unauthenticated",
        _ => "internal",
    }
}

#[tauri::command]
async fn bridge_call(_app: AppHandle, state: State<'_, AppState>, request: Value) -> Result<Value, String> {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let protocol = request.get("protocol").and_then(|v| v.as_u64()).unwrap_or(0);
    if protocol != 1 {
        return Ok(bridge_err(
            id,
            "protocol",
            format!("The page speaks bridge protocol {protocol}; Soul-SG {EDITION} speaks 1."),
        ));
    }
    let method = request
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "ping" => Ok(bridge_ok(
            id,
            json!({
                "protocol": 1,
                "version": EDITION,
                "browser": "chromium",
                "capabilities": ["lyrics", "yt", "discord"]
            }),
        )),
        "lyrics.permissions" => {
            let origins: Vec<String> = params
                .get("origins")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            Ok(bridge_ok(
                id,
                json!({ "granted": lyrics::granted_origins(&origins) }),
            ))
        }
        "lyrics.requestPermissions" => Ok(bridge_ok(id, json!({}))),
        "lyrics.cancel" => {
            let target_id = params
                .get("requestId")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let cancelled = !target_id.is_empty() && state.lyrics_cancel.cancel(target_id);
            Ok(bridge_ok(id, json!({ "cancelled": cancelled })))
        }
        "lyrics.fetch" => {
            let req: HttpRequest = match serde_json::from_value(params) {
                Ok(r) => r,
                Err(e) => {
                    return Ok(bridge_err(
                        id,
                        "internal",
                        format!("Invalid lyrics.fetch params: {e}"),
                    ))
                }
            };
            let req_id = id.as_str().map(|s| s.to_string());
            match lyrics::fetch_lyrics(req, &state.lyrics_cancel, req_id, None).await {
                Ok(resp) => Ok(bridge_ok(
                    id,
                    serde_json::to_value(resp).unwrap_or_else(|_| json!({})),
                )),
                Err(err) => Ok(bridge_err(id, map_error_code(&err.code), err.message)),
            }
        }
        "yt.fetch" => {
            let wants_auth = params.get("auth").and_then(|v| v.as_bool()).unwrap_or(false);
            let req: HttpRequest = match serde_json::from_value(params) {
                Ok(r) => r,
                Err(e) => return Ok(bridge_err(id, "internal", format!("Invalid yt.fetch params: {e}"))),
            };
            let req_id = id.as_str().map(|s| s.to_string());
            if wants_auth {
                return Ok(bridge_err(
                    id,
                    "unauthenticated",
                    "YouTube Music account sign-in is not available in this version yet.",
                ));
            }
            match ytmusic::yt_fetch_anonymous(req, &state.lyrics_cancel, req_id).await {
                Ok(resp) => Ok(bridge_ok(
                    id,
                    serde_json::to_value(resp).unwrap_or_else(|_| json!({})),
                )),
                Err(err) => Ok(bridge_err(id, map_error_code(&err.code), err.message)),
            }
        }
        "discord.state" => Ok(bridge_ok(
            id,
            serde_json::to_value(state.discord.state()).unwrap_or_else(|_| json!({})),
        )),
        "discord.setEnabled" => {
            let enabled = params
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let st = state.discord.set_enabled(enabled);
            Ok(bridge_ok(
                id,
                serde_json::to_value(st).unwrap_or_else(|_| json!({})),
            ))
        }
        "discord.disconnect" => {
            state.discord.disconnect();
            Ok(bridge_ok(
                id,
                serde_json::to_value(state.discord.state()).unwrap_or_else(|_| json!({})),
            ))
        }
        "discord.presence" => {
            let track: Option<DiscordNowPlaying> = params
                .get("track")
                .and_then(|v| if v.is_null() { None } else { serde_json::from_value(v.clone()).ok() });
            match state.discord.set_presence(track.as_ref()) {
                Ok(()) => Ok(bridge_ok(id, json!({}))),
                Err(e) => Ok(bridge_err(id, "network", e)),
            }
        }
        _ => Ok(bridge_err(
            id,
            "unsupported",
            format!("Bridge method '{method}' is pending later Rust migration in {EDITION}."),
        )),
    }
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn setup_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // Create the custom frameless glass tray popup window hidden until right-click.
    let _ = WebviewWindowBuilder::new(app, "tray", WebviewUrl::App("tray.html".into()))
        .title("Soul-SG Tray")
        .inner_size(tray::TRAY_POPUP_WIDTH, tray::TRAY_POPUP_DEFAULT_HEIGHT)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .visible(false)
        .build();

    let mut builder = TrayIconBuilder::with_id("soulsg-tray")
        .tooltip(format!("{APP_DISPLAY_NAME} ({EDITION})"))
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray_icon, event| {
            if let TrayIconEvent::Click {
                button,
                button_state: MouseButtonState::Up,
                position,
                rect,
                ..
            } = event
            {
                let app = tray_icon.app_handle();
                match button {
                    MouseButton::Left => {
                        hide_tray_popup(app);
                        show_main_window(app);
                        push_tray_state(app);
                    }
                    MouseButton::Right => {
                        let (tx, ty, tw, th) = match (rect.position, rect.size) {
                            (tauri::Position::Physical(p), tauri::Size::Physical(s)) => {
                                (p.x as f64, p.y as f64, s.width as f64, s.height as f64)
                            }
                            (tauri::Position::Logical(p), tauri::Size::Logical(s)) => {
                                (p.x, p.y, s.width, s.height)
                            }
                            _ => (position.x, position.y, 0.0, 0.0),
                        };
                        toggle_tray_popup(app, tx, ty, tw, th);
                    }
                    _ => {}
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

fn serve_audio_file_range(resolved: &Path, range_hdr: Option<&str>) -> Response<Vec<u8>> {
    match downloads::read_audio_range(resolved, range_hdr) {
        Ok(res) => {
            let mut b = Response::builder()
                .status(StatusCode::from_u16(res.status).unwrap_or(StatusCode::OK))
                .header(header::CONTENT_TYPE, res.content_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, res.body.len().to_string())
                .header("Access-Control-Allow-Origin", "*")
                .header(
                    "Access-Control-Expose-Headers",
                    "Content-Length, Content-Range, Content-Type, Accept-Ranges",
                );
            if let Some(cr) = res.content_range {
                b = b.header(header::CONTENT_RANGE, cr);
            }
            b.body(res.body).unwrap()
        }
        Err(_) => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap(),
    }
}

fn handle_local_protocol(ctx: tauri::UriSchemeContext<'_, tauri::Wry>, request: tauri::http::Request<Vec<u8>>) -> Response<Vec<u8>> {
    let state = ctx.app_handle().state::<AppState>();
    let root = state.downloads_location.root();
    let raw_path = request.uri().path().trim_start_matches('/');
    let decoded = downloads::percent_decode_path(raw_path);
    let Ok(resolved) = downloads::resolve_inside_dir(&root, &decoded) else {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Vec::new())
            .unwrap();
    };
    let range_hdr = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    serve_audio_file_range(&resolved, range_hdr)
}

fn handle_cache_protocol(ctx: tauri::UriSchemeContext<'_, tauri::Wry>, request: tauri::http::Request<Vec<u8>>) -> Response<Vec<u8>> {
    if request.method() == tauri::http::Method::OPTIONS {
        return Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
            .header("Access-Control-Allow-Headers", "Range, Content-Type")
            .header(
                "Access-Control-Expose-Headers",
                "Content-Length, Content-Range, Content-Type, Accept-Ranges",
            )
            .body(Vec::new())
            .unwrap();
    }
    let state = ctx.app_handle().state::<AppState>();
    let raw_path = request.uri().path().trim_start_matches('/');
    let decoded = downloads::percent_decode_path(raw_path);
    let track_label = Path::new(&decoded)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&decoded);
    let resolved = match state.playback_cache.resolve_cached_file(&decoded) {
        Ok(p) => p,
        Err(reason) => {
            playback_cache::log_cache_diag(
                "cache_file_open_failed",
                track_label,
                &format!("reason={reason} file={decoded}"),
            );
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .header("Access-Control-Allow-Origin", "*")
                .body(Vec::new())
                .unwrap();
        }
    };
    if request.method() == tauri::http::Method::HEAD {
        let meta_len = fs::metadata(&resolved).map(|m| m.len()).unwrap_or(0);
        let ext = resolved.extension().and_then(|e| e.to_str()).unwrap_or("");
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, downloads::audio_mime_for_ext(ext))
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, meta_len.to_string())
            .header("Access-Control-Allow-Origin", "*")
            .header(
                "Access-Control-Expose-Headers",
                "Content-Length, Content-Range, Content-Type, Accept-Ranges",
            )
            .body(Vec::new())
            .unwrap();
    }
    let range_hdr = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let resp = serve_audio_file_range(&resolved, range_hdr);
    let status = resp.status().as_u16();
    if status == 200 || status == 206 {
        playback_cache::log_cache_diag(
            "cache_file_opened",
            track_label,
            &format!("status={status} range={} path={}", range_hdr.unwrap_or("none"), resolved.display()),
        );
        resp
    } else {
        playback_cache::log_cache_diag(
            "cache_file_open_failed",
            track_label,
            &format!("status={status} range={} path={}", range_hdr.unwrap_or("none"), resolved.display()),
        );
        Response::builder()
            .status(resp.status())
            .header("Access-Control-Allow-Origin", "*")
            .body(Vec::new())
            .unwrap()
    }
}

fn handle_cover_protocol(ctx: tauri::UriSchemeContext<'_, tauri::Wry>, request: tauri::http::Request<Vec<u8>>) -> Response<Vec<u8>> {
    let state = ctx.app_handle().state::<AppState>();
    let root = state.downloads_location.root();
    let raw_path = request.uri().path().trim_start_matches('/');
    let decoded = downloads::percent_decode_path(raw_path);
    match downloads::read_cover_for_file(&root, &decoded) {
        Some(cover) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, cover.mime)
            .header(header::CONTENT_LENGTH, cover.bytes.len().to_string())
            .header(header::CACHE_CONTROL, "public, max-age=86400")
            .header("Access-Control-Allow-Origin", "*")
            .body(cover.bytes)
            .unwrap(),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header("Access-Control-Allow-Origin", "*")
            .body(Vec::new())
            .unwrap(),
    }
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .register_uri_scheme_protocol("bitchord-local", handle_local_protocol)
        .register_uri_scheme_protocol("bitchord-cache", handle_cache_protocol)
        .register_uri_scheme_protocol("bitchord-cover", handle_cover_protocol)
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| PathBuf::from("."));
            let default_media_root = isolated_media_root(app.handle());
            let downloads_location =
                downloads::DownloadsLocationManager::load(&data_dir, default_media_root.clone());
            let active_media_root = downloads_location.root();
            if downloads_location.is_available().is_ok() {
                ensure_folders(&active_media_root, &data_dir);
                downloads::cleanup_abandoned_download_parts(&active_media_root);
            } else {
                let _ = fs::create_dir_all(&data_dir);
                if let Some(warn) = downloads_location.status().unavailable_warning {
                    eprintln!("[downloads] WARNING: {warn}");
                }
            }
            // Safely migrate any valid legacy LocalAppData downloads into the default Downloads\Soul-SG\ folder.
            if active_media_root == default_media_root {
                if let Ok(local_data) = app.path().app_local_data_dir() {
                    let legacy_root = local_data.join("media");
                    if legacy_root != default_media_root {
                        let count = downloads::migrate_legacy_downloads(&legacy_root, &default_media_root);
                        if count > 0 {
                            eprintln!("[downloads] migrated {count} legacy file(s) -> {}", default_media_root.display());
                        }
                    }
                }
            }

            let desktop_settings: DesktopSettings =
                fs::read_to_string(data_dir.join("desktop-settings.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
            let config = read_json_or_default(&data_dir.join("config.json"), json!({}));
            let playback = read_json_or_default(&data_dir.join("playback.json"), Value::Null);

            let imported_playlists = playlist_import::ImportedPlaylistStore::load(&data_dir);
            let local_playlists = local_playlists::LocalPlaylistStore::load(&data_dir);
            let history_db = match history_db::HistoryDb::open(&data_dir, active_media_root.clone()) {
                Ok(db) => {
                    let cleanup_db = db.clone();
                    std::thread::spawn(move || {
                        if let Ok(removed) = cleanup_db.run_auto_cleanup() {
                            if removed > 0 {
                                eprintln!("[history] auto-cleanup removed {removed} expired row(s)");
                            }
                        }
                    });
                    Some(db)
                }
                Err(err) => {
                    eprintln!("[history] ERROR opening history.db: {} ({})", err.message, err.code);
                    None
                }
            };
            let playback_cache =
                playback_cache::PlaybackCacheManager::load(&data_dir, &active_media_root);
            app.manage(AppState {
                data_dir,
                downloads_location,
                desktop_settings: Mutex::new(desktop_settings),
                config: Mutex::new(config),
                playback: Mutex::new(playback),
                quitting: Mutex::new(false),
                lyrics_cancel: LyricsCancelRegistry::default(),
                download_sessions: DownloadSessionStore::default(),
                discord: DiscordIpc::default(),
                tray: tray::TrayManager::default(),
                imported_playlists,
                local_playlists,
                history_db,
                playback_cache,
                update_snapshot: Mutex::new(updates::UpdateSnapshot::initial(SEMVER_VERSION)),
            });

            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title(APP_DISPLAY_NAME)
                .inner_size(1280.0, 820.0)
                .min_inner_size(760.0, 560.0)
                .center()
                .decorations(false)
                .resizable(true)
                .visible(true)
                .initialization_script(include_str!("bridge_init.js"))
                .build()?;

            let _ = setup_tray(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                let state = window.app_handle().state::<AppState>();
                let quitting = *state.quitting.lock().unwrap();
                if window.label() == "tray" {
                    if !quitting {
                        api.prevent_close();
                        hide_tray_popup(window.app_handle());
                    }
                    return;
                }
                let close_to_tray = state.desktop_settings.lock().unwrap().close_to_tray;
                if !quitting && close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                    push_tray_state(window.app_handle());
                }
            }
            WindowEvent::Focused(false) => {
                if window.label() == "tray" {
                    let last = window
                        .app_handle()
                        .state::<AppState>()
                        .tray
                        .last_shown_ms
                        .load(std::sync::atomic::Ordering::Relaxed);
                    if tray::now_epoch_ms().saturating_sub(last) > 180 {
                        hide_tray_popup(window.app_handle());
                    }
                }
            }
            WindowEvent::Resized(_) => {
                if window.label() == "main" {
                    if let Some(win) = window.app_handle().get_webview_window(window.label()) {
                        emit_window_state(&win);
                    }
                    push_tray_state(window.app_handle());
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            desktop_settings_get,
            desktop_settings_set,
            app_get_root,
            config_get,
            config_set,
            playback_get,
            playback_set,
            playback_save_now,
            downloads_save,
            downloads_begin,
            downloads_append_chunk,
            downloads_commit,
            downloads_abort,
            downloads_save_lyrics,
            downloads_save_thumbnail,
            downloads_fetch_cover,
            downloads_read_lyrics,
            downloads_exists,
            downloads_list,
            downloads_remove,
            downloads_reveal,
            downloads_stats,
            downloads_location_status,
            downloads_pick_folder,
            downloads_check_space,
            downloads_set_location,
            cache_status,
            cache_list_drives,
            cache_pick_folder,
            cache_dismiss_setup,
            cache_set_dir,
            cache_set_limit_mb,
            cache_lookup,
            cache_mark_active,
            cache_begin,
            cache_append_chunk,
            cache_commit,
            cache_abort,
            cache_clear,
            cache_download_url,
            playback_diag,
            window_minimize,
            window_maximize,
            window_close,
            window_state,
            window_set_fullscreen,
            open_external,
            playback_update_thumbar,
            playback_update_tray,
            tray_get_state,
            tray_get_playlists,
            tray_add_to_playlist,
            tray_send_rpc_result,
            tray_action,
            tray_resize,
            tray_dismiss,
            connect_snapshot,
            update_snapshot,
            update_check,
            update_open_release,
            exclusive_supported,
            exclusive_capabilities,
            exclusive_state,
            exclusive_devices,
            lyrics_fetch,
            lyrics_cancel,
            lyrics_permissions,
            yt_fetch,
            playlist_import_preview,
            playlist_import_save,
            imported_playlists_list,
            imported_playlists_get,
            imported_playlists_remove,
            local_playlists_list,
            local_playlists_get,
            local_playlists_create,
            local_playlists_add_track,
            local_playlists_remove_track,
            local_playlists_delete,
            history_record_play,
            history_save_position,
            history_flush,
            history_list,
            history_remove,
            history_undo_remove,
            history_clear,
            history_get_resume_point,
            history_get_continue_listening,
            history_get_filter_counts,
            history_get_settings,
            history_set_private_mode,
            history_set_autocleanup,
            history_set_reduce_animations,
            history_get_lifetime_total,
            history_update_listening_session,
            history_stats,
            history_export,
            history_import_pick_and_preview,
            history_import_commit,
            bridge_call,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Soul-SG Tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::ExitRequested { .. } = event {
            let st = app_handle.state::<AppState>();
            if let Some(ref hdb) = st.history_db {
                let _ = hdb.flush();
            }
            st.playback_cache.flush_manifest_if_dirty();
            st.discord.disconnect();
        }
    });
}
