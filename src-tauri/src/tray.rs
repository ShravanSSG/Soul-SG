// Soul-SG V1-11-R-SG — Custom System Tray Popup State & Bounds Logic
// Mirrors desktop/src/tray.ts contracts so app/src/desktopPlaybackSync.ts works unchanged.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

pub const TRAY_POPUP_WIDTH: f64 = 268.0;
pub const TRAY_POPUP_DEFAULT_HEIGHT: f64 = 290.0;
pub const TRAY_POPUP_MIN_HEIGHT: i32 = 160;
pub const TRAY_POPUP_MAX_HEIGHT: i32 = 440;
pub const TRAY_POPUP_GAP: f64 = 8.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrayPlaybackState {
    pub has_track: bool,
    pub playing: bool,
    pub has_next: bool,
    pub shuffle: bool,
    pub repeat: String, // "off" | "all" | "one"
    pub muted: bool,
    pub can_rate: bool,
    pub can_radio: bool,
    pub radio_active: bool,
    pub liked: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub artwork_url: Option<String>,
}

impl Default for TrayPlaybackState {
    fn default() -> Self {
        Self {
            has_track: false,
            playing: false,
            has_next: false,
            shuffle: false,
            repeat: "off".to_string(),
            muted: false,
            can_rate: false,
            can_radio: false,
            radio_active: false,
            liked: false,
            title: None,
            artist: None,
            artwork_url: None,
        }
    }
}

fn clean_text(raw: Option<&Value>) -> Option<String> {
    raw.and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn clean_artwork_url(raw: Option<&Value>) -> Option<String> {
    let value = clean_text(raw)?;
    if value.starts_with("https://") || value.starts_with("http://") {
        Some(value)
    } else {
        None
    }
}

pub fn normalize_tray_state(raw: &Value) -> Option<TrayPlaybackState> {
    let obj = raw.as_object()?;
    let repeat = match obj.get("repeat").and_then(|v| v.as_str()) {
        Some("one") => "one",
        Some("all") => "all",
        _ => "off",
    }
    .to_string();

    Some(TrayPlaybackState {
        has_track: obj.get("hasTrack").and_then(|v| v.as_bool()).unwrap_or(false),
        playing: obj.get("playing").and_then(|v| v.as_bool()).unwrap_or(false),
        has_next: obj.get("hasNext").and_then(|v| v.as_bool()).unwrap_or(false),
        shuffle: obj.get("shuffle").and_then(|v| v.as_bool()).unwrap_or(false),
        repeat,
        muted: obj.get("muted").and_then(|v| v.as_bool()).unwrap_or(false),
        can_rate: obj.get("canRate").and_then(|v| v.as_bool()).unwrap_or(false),
        can_radio: obj.get("canRadio").and_then(|v| v.as_bool()).unwrap_or(false),
        radio_active: obj.get("radioActive").and_then(|v| v.as_bool()).unwrap_or(false),
        liked: obj.get("liked").and_then(|v| v.as_bool()).unwrap_or(false),
        title: clean_text(obj.get("title")),
        artist: clean_text(obj.get("artist")),
        artwork_url: clean_artwork_url(obj.get("artworkUrl")),
    })
}

fn truncate_text(text: &str, max_len: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_len {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_len.saturating_sub(1)).collect();
    format!("{}…", prefix.trim_end())
}

pub fn format_tray_tooltip(state: &TrayPlaybackState) -> String {
    if !state.has_track {
        return "Soul-SG".to_string();
    }
    let Some(title) = state.title.as_deref() else {
        return "Soul-SG".to_string();
    };
    let summary = match state.artist.as_deref() {
        Some(artist) => format!("{title} — {artist}"),
        None => title.to_string(),
    };
    format!("{} • Soul-SG", truncate_text(&summary, 96))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupPoint {
    pub x: f64,
    pub y: f64,
}

/// Computes the popup top-left coordinates in logical pixels so it anchors
/// cleanly beside the tray icon and stays inside the monitor work area.
#[allow(clippy::too_many_arguments)]
pub fn compute_tray_popup_position(
    tray_x: f64,
    tray_y: f64,
    tray_w: f64,
    tray_h: f64,
    work_x: f64,
    work_y: f64,
    work_w: f64,
    work_h: f64,
    width: f64,
    height: f64,
) -> PopupPoint {
    let has_bounds = tray_w > 0.0 && tray_h > 0.0;
    let anchor_x = if has_bounds { tray_x + tray_w / 2.0 } else { tray_x };
    let anchor_y = if has_bounds { tray_y + tray_h / 2.0 } else { tray_y };

    let min_x = work_x + 6.0;
    let max_x = (work_x + work_w - width - 6.0).max(min_x);
    let x = (anchor_x - width / 2.0).round().clamp(min_x, max_x);

    let on_top_edge = anchor_y < work_y + work_h / 2.0;
    let raw_y = if on_top_edge {
        let base = if has_bounds { tray_y + tray_h } else { tray_y };
        base.max(work_y) + TRAY_POPUP_GAP
    } else {
        let base = if has_bounds { tray_y } else { tray_y };
        base.min(work_y + work_h) - height - TRAY_POPUP_GAP
    };

    let min_y = work_y + 4.0;
    let max_y = (work_y + work_h - height - 4.0).max(min_y);
    let y = raw_y.round().clamp(min_y, max_y);

    PopupPoint { x, y }
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub struct TrayManager {
    pub playback: Mutex<TrayPlaybackState>,
    pub popup_height: AtomicI32,
    pub last_shown_ms: AtomicU64,
    next_rpc_id: AtomicU64,
    pending_rpc: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
}

impl Default for TrayManager {
    fn default() -> Self {
        Self {
            playback: Mutex::new(TrayPlaybackState::default()),
            popup_height: AtomicI32::new(TRAY_POPUP_DEFAULT_HEIGHT as i32),
            last_shown_ms: AtomicU64::new(0),
            next_rpc_id: AtomicU64::new(1),
            pending_rpc: Mutex::new(HashMap::new()),
        }
    }
}

impl TrayManager {
    pub fn popup_payload(&self, window_visible: bool) -> Value {
        let state = self.playback.lock().unwrap().clone();
        let mut val = serde_json::to_value(state).unwrap_or_else(|_| json!({}));
        if let Some(obj) = val.as_object_mut() {
            obj.insert("windowVisible".to_string(), json!(window_visible));
        }
        val
    }

    pub fn update_playback(&self, raw: &Value) -> Option<TrayPlaybackState> {
        let next = normalize_tray_state(raw)?;
        let mut guard = self.playback.lock().unwrap();
        if *guard == next {
            return None;
        }
        *guard = next.clone();
        Some(next)
    }

    pub fn set_popup_height(&self, height: f64) -> Option<i32> {
        if !height.is_finite() {
            return None;
        }
        let clamped = (height.round() as i32).clamp(TRAY_POPUP_MIN_HEIGHT, TRAY_POPUP_MAX_HEIGHT);
        let prev = self.popup_height.swap(clamped, Ordering::Relaxed);
        if prev == clamped {
            None
        } else {
            Some(clamped)
        }
    }

    pub fn register_rpc(&self) -> (u64, oneshot::Receiver<Value>) {
        let id = self.next_rpc_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending_rpc.lock().unwrap().insert(id, tx);
        (id, rx)
    }

    pub fn resolve_rpc(&self, result: Value) -> bool {
        let Some(id) = result.get("id").and_then(|v| v.as_u64()) else {
            return false;
        };
        let tx = self.pending_rpc.lock().unwrap().remove(&id);
        if let Some(sender) = tx {
            let _ = sender.send(result);
            true
        } else {
            false
        }
    }

    pub fn cancel_rpc(&self, id: u64) {
        self.pending_rpc.lock().unwrap().remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_state_and_formats_tooltip() {
        let raw = json!({
            "hasTrack": true,
            "playing": true,
            "hasNext": true,
            "shuffle": true,
            "repeat": "one",
            "muted": false,
            "canRate": true,
            "canRadio": true,
            "radioActive": false,
            "liked": true,
            "title": "  Bangles  ",
            "artist": "Sanju Rathod",
            "artworkUrl": "javascript:alert(1)"
        });
        let st = normalize_tray_state(&raw).unwrap();
        assert_eq!(st.title.as_deref(), Some("Bangles"));
        assert_eq!(st.repeat, "one");
        assert!(st.liked);
        assert!(st.artwork_url.is_none()); // rejects non-http(s) URLs
        assert_eq!(format_tray_tooltip(&st), "Bangles — Sanju Rathod • Soul-SG");
        assert_eq!(format_tray_tooltip(&TrayPlaybackState::default()), "Soul-SG");
    }

    #[test]
    fn popup_clamps_to_bottom_and_top_work_areas() {
        // Bottom taskbar on 1440x900 with 48px taskbar (work area 1440x852)
        let p_bottom = compute_tray_popup_position(
            1200.0, 856.0, 24.0, 24.0,
            0.0, 0.0, 1440.0, 852.0,
            268.0, 290.0,
        );
        assert_eq!(p_bottom.x, 1078.0);
        assert_eq!(p_bottom.y, 554.0);

        // Top taskbar
        let p_top = compute_tray_popup_position(
            1420.0, 8.0, 24.0, 24.0,
            0.0, 48.0, 1440.0, 852.0,
            268.0, 290.0,
        );
        assert_eq!(p_top.x, 1166.0); // clamped to work_w - width - 6
        assert_eq!(p_top.y, 56.0);   // below top work area + gap
    }

    #[test]
    fn rpc_roundtrip_matches_id() {
        let mgr = TrayManager::default();
        let (id, mut rx) = mgr.register_rpc();
        assert!(mgr.resolve_rpc(json!({ "id": id, "ok": true, "playlists": [] })));
        let res = rx.try_recv().unwrap();
        assert_eq!(res.get("ok").and_then(|v| v.as_bool()), Some(true));
        assert!(!mgr.resolve_rpc(json!({ "id": id, "ok": false })));
    }
}
