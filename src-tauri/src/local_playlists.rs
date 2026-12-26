// Soul-SG — Native Local User-Created Playlist Store (Login-Free)
// Completely separate from Imported YouTube Music playlists (`imported-playlists.json`).
//   - Stored atomically at `<app_data_dir>\local-playlists.json` (temp -> flush -> sync_all -> rename).
//   - Stores lightweight track references and metadata ONLY (never copies audio or expiring stream URLs).
//   - Removing a track or deleting a playlist NEVER deletes downloads, lyrics, thumbnails, or cache files.

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const STORAGE_FILE: &str = "local-playlists.json";
const MAX_PLAYLIST_NAME_LEN: usize = 120;
const MAX_PLAYLIST_TRACKS: usize = 10_000;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPlaylistError {
    pub code: String,
    pub message: String,
}

impl LocalPlaylistError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPlaylistArtistRef {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPlaylistAlbumRef {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPlaylistTrack {
    /// Canonical deduplication key (e.g. `yt:<videoId>`, `disk:<file>`, `src:<addon>::<id>`).
    pub track_key: String,
    /// Origin/provider hint (`youtube`, `local_download`, `addon`, or `other`).
    #[serde(default = "default_source")]
    pub source: String,
    pub video_id: String,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<LocalPlaylistArtistRef>,
    #[serde(default)]
    pub album: Option<LocalPlaylistAlbumRef>,
    #[serde(default)]
    pub duration_sec: Option<u64>,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub added_at_ms: u64,
}

fn default_source() -> String {
    "youtube".to_string()
}

fn default_kind() -> String {
    "local".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPlaylist {
    pub id: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    pub name: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub tracks: Vec<LocalPlaylistTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddTrackResult {
    pub playlist: LocalPlaylist,
    pub added: bool,
    pub duplicate: bool,
}

pub fn validate_playlist_name(raw: &str) -> Result<String, LocalPlaylistError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(LocalPlaylistError::new(
            "empty_name",
            "Enter a playlist name.",
        ));
    }
    if trimmed.chars().count() > MAX_PLAYLIST_NAME_LEN {
        return Err(LocalPlaylistError::new(
            "name_too_long",
            format!("Playlist name must be {MAX_PLAYLIST_NAME_LEN} characters or fewer."),
        ));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(LocalPlaylistError::new(
            "invalid_name",
            "Playlist name contains invalid control characters.",
        ));
    }
    Ok(trimmed.to_string())
}

/// Computes a stable canonical track key and provider source without relying on title/artist.
pub fn canonical_track_key(video_id: &str) -> (String, String) {
    let id = video_id.trim();
    if id.starts_with("disk:") {
        (id.to_string(), "local_download".to_string())
    } else if id.starts_with("src:") {
        (id.to_string(), "addon".to_string())
    } else {
        (format!("yt:{id}"), "youtube".to_string())
    }
}

fn sanitize_thumbnail(raw: Option<String>) -> Option<String> {
    let s = raw?.trim().to_string();
    if s.is_empty() {
        return None;
    }
    // Never persist ephemeral googlevideo media URLs as artwork.
    let lower = s.to_ascii_lowercase();
    if lower.contains("googlevideo.com") {
        return None;
    }
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("bitchord-cover://")
        || lower.starts_with("bitchord-local://")
    {
        return Some(s);
    }
    None
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), LocalPlaylistError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            LocalPlaylistError::new("io_error", format!("Could not create app data folder: {e}"))
        })?;
    }
    let data = serde_json::to_vec_pretty(value).map_err(|e| {
        LocalPlaylistError::new("serialize_error", format!("Could not serialize playlists: {e}"))
    })?;
    let tmp = path.with_extension(format!(
        "json.{}.tmp",
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut f = File::create(&tmp).map_err(|e| {
            LocalPlaylistError::new("io_error", format!("Could not write temporary playlist file: {e}"))
        })?;
        f.write_all(&data)
            .and_then(|_| f.flush())
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                LocalPlaylistError::new("io_error", format!("Could not save playlists safely: {e}"))
            })?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        LocalPlaylistError::new("io_error", format!("Could not commit playlist file: {e}"))
    })?;
    Ok(())
}

#[derive(Clone)]
pub struct LocalPlaylistStore {
    file_path: PathBuf,
    items: Arc<Mutex<Vec<LocalPlaylist>>>,
}

impl LocalPlaylistStore {
    pub fn load(data_dir: &Path) -> Self {
        let file_path = data_dir.join(STORAGE_FILE);
        let items: Vec<LocalPlaylist> = fs::read_to_string(&file_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<LocalPlaylist>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !p.id.trim().is_empty() && !p.name.trim().is_empty())
            .collect();
        Self {
            file_path,
            items: Arc::new(Mutex::new(items)),
        }
    }

    pub fn list(&self) -> Vec<LocalPlaylist> {
        self.items.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<LocalPlaylist> {
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    pub fn create(&self, raw_name: &str) -> Result<LocalPlaylist, LocalPlaylistError> {
        let name = validate_playlist_name(raw_name)?;
        let lower = name.to_lowercase();
        let mut guard = self.items.lock().unwrap();
        if guard.iter().any(|p| p.name.trim().to_lowercase() == lower) {
            return Err(LocalPlaylistError::new(
                "duplicate_name",
                format!("A playlist named “{name}” already exists."),
            ));
        }
        let ts = now_epoch_ms();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let playlist = LocalPlaylist {
            id: format!("local:{ts}-{seq}"),
            kind: "local".to_string(),
            name,
            created_at_ms: ts,
            updated_at_ms: ts,
            tracks: Vec::new(),
        };
        let mut next = guard.clone();
        next.insert(0, playlist.clone());
        write_json_atomic(&self.file_path, &next)?;
        *guard = next;
        Ok(playlist)
    }

    pub fn add_track(
        &self,
        playlist_id: &str,
        mut track: LocalPlaylistTrack,
    ) -> Result<AddTrackResult, LocalPlaylistError> {
        let video_id = track.video_id.trim().to_string();
        if video_id.is_empty() {
            return Err(LocalPlaylistError::new(
                "invalid_track",
                "Cannot add a song without a valid track identifier.",
            ));
        }
        let (computed_key, computed_source) = canonical_track_key(&video_id);
        track.video_id = video_id;
        track.track_key = if track.track_key.trim().is_empty() {
            computed_key
        } else {
            track.track_key.trim().to_string()
        };
        track.source = if track.source.trim().is_empty() {
            computed_source
        } else {
            track.source.trim().to_string()
        };
        track.title = if track.title.trim().is_empty() {
            "Unknown Title".to_string()
        } else {
            track.title.trim().to_string()
        };
        track.thumbnail = sanitize_thumbnail(track.thumbnail);
        track.added_at_ms = now_epoch_ms();

        let mut guard = self.items.lock().unwrap();
        let Some(idx) = guard.iter().position(|p| p.id == playlist_id) else {
            return Err(LocalPlaylistError::new(
                "not_found",
                "That playlist no longer exists.",
            ));
        };
        if guard[idx]
            .tracks
            .iter()
            .any(|existing| existing.track_key == track.track_key)
        {
            return Ok(AddTrackResult {
                playlist: guard[idx].clone(),
                added: false,
                duplicate: true,
            });
        }
        if guard[idx].tracks.len() >= MAX_PLAYLIST_TRACKS {
            return Err(LocalPlaylistError::new(
                "playlist_full",
                "This playlist has reached the maximum track limit.",
            ));
        }
        let mut next = guard.clone();
        next[idx].tracks.push(track);
        next[idx].updated_at_ms = now_epoch_ms();
        let updated = next[idx].clone();
        write_json_atomic(&self.file_path, &next)?;
        *guard = next;
        Ok(AddTrackResult {
            playlist: updated,
            added: true,
            duplicate: false,
        })
    }

    pub fn remove_track(
        &self,
        playlist_id: &str,
        track_key: &str,
    ) -> Result<LocalPlaylist, LocalPlaylistError> {
        let mut guard = self.items.lock().unwrap();
        let Some(idx) = guard.iter().position(|p| p.id == playlist_id) else {
            return Err(LocalPlaylistError::new(
                "not_found",
                "That playlist no longer exists.",
            ));
        };
        let mut next = guard.clone();
        let before = next[idx].tracks.len();
        next[idx].tracks.retain(|t| t.track_key != track_key && t.video_id != track_key);
        if next[idx].tracks.len() != before {
            next[idx].updated_at_ms = now_epoch_ms();
            write_json_atomic(&self.file_path, &next)?;
            *guard = next;
        }
        Ok(guard[idx].clone())
    }

    /// Removes only the playlist's metadata & track references; never touches media files.
    pub fn delete(&self, playlist_id: &str) -> Result<bool, LocalPlaylistError> {
        let mut guard = self.items.lock().unwrap();
        let before = guard.len();
        if !guard.iter().any(|p| p.id == playlist_id) {
            return Ok(false);
        }
        let mut next = guard.clone();
        next.retain(|p| p.id != playlist_id);
        write_json_atomic(&self.file_path, &next)?;
        *guard = next;
        Ok(guard.len() != before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("soulsg-local-pl-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_track(video_id: &str, title: &str, artist: &str) -> LocalPlaylistTrack {
        let (track_key, source) = canonical_track_key(video_id);
        LocalPlaylistTrack {
            track_key,
            source,
            video_id: video_id.to_string(),
            title: title.to_string(),
            artists: vec![LocalPlaylistArtistRef {
                name: artist.to_string(),
                id: None,
            }],
            album: Some(LocalPlaylistAlbumRef {
                name: "Test Album".into(),
                id: None,
            }),
            duration_sec: Some(200),
            explicit: false,
            thumbnail: Some("https://lh3.googleusercontent.com/cover".into()),
            added_at_ms: 0,
        }
    }

    #[test]
    fn creates_validates_names_and_rejects_duplicates() {
        let dir = temp_dir("create");
        let store = LocalPlaylistStore::load(&dir);

        assert_eq!(store.create("   ").unwrap_err().code, "empty_name");
        assert_eq!(store.create("Bad\nName").unwrap_err().code, "invalid_name");

        let pl = store.create("  Chill Vibes  ").unwrap();
        assert_eq!(pl.name, "Chill Vibes");
        assert!(pl.id.starts_with("local:"));
        assert_eq!(pl.kind, "local");
        assert!(pl.tracks.is_empty());

        // Case-insensitive duplicate rejection
        assert_eq!(store.create("chill vibes").unwrap_err().code, "duplicate_name");
        assert_eq!(store.create("CHILL VIBES").unwrap_err().code, "duplicate_name");

        // Reload persists empty playlist
        let reloaded = LocalPlaylistStore::load(&dir);
        assert_eq!(reloaded.list().len(), 1);
        assert_eq!(reloaded.list()[0].name, "Chill Vibes");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_dedupes_by_canonical_key_preserves_order_and_persists_restart() {
        let dir = temp_dir("tracks");
        let store = LocalPlaylistStore::load(&dir);
        let pl = store.create("Favorites").unwrap();

        let r1 = store.add_track(&pl.id, sample_track("vidA", "Same Title", "Same Artist")).unwrap();
        assert!(r1.added && !r1.duplicate);

        // Different videoId with IDENTICAL title/artist MUST be allowed!
        let r2 = store.add_track(&pl.id, sample_track("vidB", "Same Title", "Same Artist")).unwrap();
        assert!(r2.added && !r2.duplicate);

        // Same videoId MUST be rejected as duplicate!
        let dup = store.add_track(&pl.id, sample_track("vidA", "Different Title", "Other")).unwrap();
        assert!(!dup.added && dup.duplicate);
        assert_eq!(dup.playlist.tracks.len(), 2);
        assert_eq!(dup.playlist.tracks[0].video_id, "vidA");
        assert_eq!(dup.playlist.tracks[1].video_id, "vidB");

        // Ephemeral googlevideo URLs are stripped from thumbnail field
        let mut eph = sample_track("vidC", "Song C", "Art");
        eph.thumbnail = Some("https://rr1---sn-abc.googlevideo.com/videoplayback?sig=1".into());
        let r3 = store.add_track(&pl.id, eph).unwrap();
        assert!(r3.playlist.tracks[2].thumbnail.is_none());

        // Restart persistence preserves exact order
        let reloaded = LocalPlaylistStore::load(&dir);
        let got = reloaded.get(&pl.id).unwrap();
        let ids: Vec<&str> = got.tracks.iter().map(|t| t.video_id.as_str()).collect();
        assert_eq!(ids, vec!["vidA", "vidB", "vidC"]);

        // Remove track preserves unrelated media file
        let media_file = dir.join("keep-audio.m4a");
        fs::write(&media_file, b"audio-bytes").unwrap();
        let after_rm = reloaded.remove_track(&pl.id, "yt:vidB").unwrap();
        let ids_after: Vec<&str> = after_rm.tracks.iter().map(|t| t.video_id.as_str()).collect();
        assert_eq!(ids_after, vec!["vidA", "vidC"]);
        assert!(media_file.is_file());

        // Delete playlist removes only metadata, never media file
        assert!(reloaded.delete(&pl.id).unwrap());
        assert!(reloaded.get(&pl.id).is_none());
        assert!(media_file.is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_imported_playlists_file_completely_separate() {
        let dir = temp_dir("separate");
        let imported_path = dir.join("imported-playlists.json");
        fs::write(&imported_path, r#"[{"id":"imp1","title":"Public Import"}]"#).unwrap();

        let store = LocalPlaylistStore::load(&dir);
        let pl = store.create("Personal Mix").unwrap();
        assert!(dir.join(STORAGE_FILE).is_file());
        store.delete(&pl.id).unwrap();

        let raw = fs::read_to_string(&imported_path).unwrap();
        assert!(raw.contains("Public Import"));

        let _ = fs::remove_dir_all(&dir);
    }
}
