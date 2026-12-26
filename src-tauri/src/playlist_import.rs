// Soul-SG V1-11-R-SG — Anonymous YouTube Music Playlist Importer
// Reuses `ytmusic::yt_fetch_anonymous` directly:
//   - No Google sign-in, OAuth tokens, SAPISID cookies, or browser profiles.
//   - Strict HTTPS YouTube playlist URL validation.
//   - Handles pagination (modern continuationItemRenderer + legacy continuations),
//     loop detection, max-page/max-track caps, and atomic local snapshot persistence.

use crate::lyrics::{HttpRequest, LyricsCancelRegistry, LyricsError};
use crate::ytmusic::yt_fetch_anonymous;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

const YTMUSIC_BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
const WEB_REMIX_VERSION: &str = "1.20251006.03.00";
const MAX_PLAYLIST_PAGES: usize = 20;
const MAX_PLAYLIST_TRACKS: usize = 2_000;
const ALLOWED_PLAYLIST_HOSTS: &[&str] = &[
    "music.youtube.com",
    "www.youtube.com",
    "youtube.com",
];
const PERSONAL_PRIVATE_IDS: &[&str] = &["LM", "LL", "WL", "SE", "SS"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistImportError {
    pub code: String,
    pub message: String,
}

impl PlaylistImportError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPlaylistUrl {
    pub playlist_id: String,
    pub browse_id: String,
    pub source_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedArtistRef {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedAlbumRef {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedTrack {
    pub video_id: String,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<ImportedArtistRef>,
    #[serde(default)]
    pub album: Option<ImportedAlbumRef>,
    #[serde(default)]
    pub duration_sec: Option<u32>,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedPlaylistPreview {
    pub source_playlist_id: String,
    pub source_url: String,
    pub title: String,
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub meta: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub track_count: usize,
    pub tracks: Vec<ImportedTrack>,
    #[serde(default)]
    pub unavailable_count: usize,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedPlaylist {
    pub id: String,
    pub source_playlist_id: String,
    pub source_url: String,
    pub title: String,
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub meta: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub track_count: usize,
    pub tracks: Vec<ImportedTrack>,
    #[serde(default)]
    pub unavailable_count: usize,
    #[serde(default)]
    pub truncated: bool,
    pub imported_at: u64,
    pub snapshot: bool,
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_valid_playlist_id(raw: &str) -> bool {
    let len = raw.len();
    (2..=128).contains(&len)
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_valid_https_image_url(raw: &str) -> bool {
    let Ok(u) = Url::parse(raw.trim()) else {
        return false;
    };
    u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.host_str().is_some()
}

/// Strictly validates and normalizes a public/unlisted YouTube Music playlist URL.
pub fn parse_youtube_playlist_url(raw: &str) -> Result<ParsedPlaylistUrl, PlaylistImportError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PlaylistImportError::new(
            "invalid_url",
            "Paste a YouTube Music playlist URL first.",
        ));
    }

    let parsed = Url::parse(trimmed).map_err(|_| {
        PlaylistImportError::new(
            "invalid_url",
            "That doesn’t look like a valid URL. Use https://music.youtube.com/playlist?list=…",
        )
    })?;

    if parsed.scheme() != "https" {
        return Err(PlaylistImportError::new(
            "invalid_scheme",
            "Only HTTPS YouTube Music and YouTube playlist links are supported.",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return Err(PlaylistImportError::new(
            "invalid_url",
            "Playlist URLs cannot contain credentials or custom ports.",
        ));
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if !ALLOWED_PLAYLIST_HOSTS.contains(&host.as_str()) {
        return Err(PlaylistImportError::new(
            "unsupported_host",
            "Only music.youtube.com, www.youtube.com, and youtube.com playlist links are supported.",
        ));
    }
    if parsed.path() != "/playlist" {
        return Err(PlaylistImportError::new(
            "invalid_playlist_path",
            "Use a playlist link ending in /playlist?list=PLAYLIST_ID.",
        ));
    }

    let mut found_list: Option<String> = None;
    for (k, v) in parsed.query_pairs() {
        if k == "list" {
            if found_list.is_some() {
                return Err(PlaylistImportError::new(
                    "missing_playlist_id",
                    "The playlist URL contains multiple list parameters.",
                ));
            }
            found_list = Some(v.trim().to_string());
        }
    }

    let Some(raw_id) = found_list.filter(|s| !s.is_empty()) else {
        return Err(PlaylistImportError::new(
            "missing_playlist_id",
            "The link is missing a playlist ID (?list=PLAYLIST_ID).",
        ));
    };

    let normalized = raw_id
        .strip_prefix("VL")
        .filter(|s| !s.is_empty())
        .unwrap_or(&raw_id);

    if !is_valid_playlist_id(normalized) {
        return Err(PlaylistImportError::new(
            "invalid_playlist_id",
            "The playlist ID contains unexpected characters or has an invalid length.",
        ));
    }

    if PERSONAL_PRIVATE_IDS.contains(&normalized.to_ascii_uppercase().as_str()) {
        return Err(PlaylistImportError::new(
            "private_playlist",
            "Personal playlists (such as Liked Music or Watch Later) are private and require Google sign-in, which isn’t supported by anonymous import.",
        ));
    }

    let playlist_id = normalized.to_string();
    Ok(ParsedPlaylistUrl {
        browse_id: format!("VL{playlist_id}"),
        source_url: format!("https://music.youtube.com/playlist?list={playlist_id}"),
        playlist_id,
    })
}

// ---- JSON Parsing Helpers ----

fn runs_text(node: Option<&Value>) -> String {
    let Some(n) = node else {
        return String::new();
    };
    if let Some(runs) = n.get("runs").and_then(|v| v.as_array()) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect::<String>();
    }
    if let Some(s) = n.get("simpleText").and_then(|v| v.as_str()) {
        return s.to_string();
    }
    if let Some(s) = n.get("content").and_then(|v| v.as_str()) {
        return s.to_string();
    }
    String::new()
}

fn find_first<'a>(root: &'a Value, key: &str, depth: usize) -> Option<&'a Value> {
    if depth > 18 {
        return None;
    }
    match root {
        Value::Object(map) => {
            if let Some(v) = map.get(key) {
                return Some(v);
            }
            for v in map.values() {
                if let Some(found) = find_first(v, key, depth + 1) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_first(item, key, depth + 1) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn largest_https_thumbnail(node: Option<&Value>) -> Option<String> {
    let arr = node?
        .get("musicThumbnailRenderer")
        .or(node)
        .and_then(|v| v.get("thumbnail"))
        .and_then(|v| v.get("thumbnails"))
        .and_then(|v| v.as_array())
        .or_else(|| node?.get("thumbnails").and_then(|v| v.as_array()))?;

    arr.iter()
        .filter_map(|t| {
            let url = t.get("url").and_then(|v| v.as_str())?.trim();
            if !is_valid_https_image_url(url) {
                return None;
            }
            let width = t.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            Some((width, url.to_string()))
        })
        .max_by_key(|(w, _)| *w)
        .map(|(_, url)| url)
}

fn parse_duration_sec(text: &str) -> Option<u32> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    let parts: Vec<u32> = cleaned
        .split(':')
        .map(|p| p.trim().parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    match parts.as_slice() {
        [m, s] if *s < 60 => Some(m.saturating_mul(60).saturating_add(*s)),
        [h, m, s] if *m < 60 && *s < 60 => Some(
            h.saturating_mul(3600)
                .saturating_add(m.saturating_mul(60))
                .saturating_add(*s),
        ),
        _ => None,
    }
}

fn is_separator_or_noise(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t == "•" || t == "·" || t == "," || t == "&" {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    lower.ends_with(" plays")
        || lower.ends_with(" views")
        || lower.ends_with(" play")
        || lower.ends_with(" view")
        || lower.ends_with(" songs")
        || lower.ends_with(" tracks")
        || parse_duration_sec(t).is_some()
        || matches!(lower.as_str(), "song" | "video" | "episode" | "single" | "ep" | "album")
}

fn run_page_type(run: &Value) -> Option<&str> {
    run.get("navigationEndpoint")?
        .get("browseEndpoint")?
        .get("browseEndpointContextSupportedConfigs")?
        .get("browseEndpointContextMusicConfig")?
        .get("pageType")?
        .as_str()
}

fn run_browse_id(run: &Value) -> Option<String> {
    run.get("navigationEndpoint")?
        .get("browseEndpoint")?
        .get("browseId")?
        .as_str()
        .map(|s| s.to_string())
}

fn is_explicit_badge(item: &Value) -> bool {
    item.get("badges")
        .and_then(|v| v.as_array())
        .map(|badges| {
            badges.iter().any(|b| {
                b.get("musicInlineBadgeRenderer")
                    .and_then(|r| r.get("icon"))
                    .and_then(|i| i.get("iconType"))
                    .and_then(|t| t.as_str())
                    == Some("MUSIC_EXPLICIT_BADGE")
            })
        })
        .unwrap_or(false)
}

fn extract_video_id(item: &Value) -> Option<String> {
    let from_pid = item
        .get("playlistItemData")
        .and_then(|v| v.get("videoId"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if from_pid.is_some() {
        return from_pid;
    }
    let from_flex = item
        .get("flexColumns")
        .and_then(|v| v.as_array())
        .and_then(|cols| cols.first())
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(|rs| rs.as_array())
        .and_then(|rs| {
            rs.iter().find_map(|r| {
                r.get("navigationEndpoint")?
                    .get("watchEndpoint")?
                    .get("videoId")?
                    .as_str()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
        });
    if from_flex.is_some() {
        return from_flex;
    }
    item.get("overlay")
        .and_then(|o| find_first(o, "videoId", 0))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub enum ParsedRow {
    Track(ImportedTrack),
    Unavailable,
    Ignored,
}

pub fn parse_track_item(wrapper: &Value) -> ParsedRow {
    let Some(item) = wrapper.get("musicResponsiveListItemRenderer") else {
        return ParsedRow::Ignored;
    };
    let Some(video_id) = extract_video_id(item) else {
        return ParsedRow::Unavailable;
    };

    let cols = item.get("flexColumns").and_then(|v| v.as_array());
    let title = cols
        .and_then(|c| c.first())
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .map(|r| runs_text(r.get("text")).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown Title".into());

    let mut artists: Vec<ImportedArtistRef> = Vec::new();
    let mut album: Option<ImportedAlbumRef> = None;
    let mut fallback_artists: Vec<ImportedArtistRef> = Vec::new();

    if let Some(artist_runs) = cols
        .and_then(|c| c.get(1))
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(|rs| rs.as_array())
    {
        for run in artist_runs {
            let name = run
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim();
            if is_separator_or_noise(name) {
                continue;
            }
            match run_page_type(run) {
                Some("MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL") => {
                    artists.push(ImportedArtistRef {
                        id: run_browse_id(run),
                        name: name.to_string(),
                    });
                }
                Some("MUSIC_PAGE_TYPE_ALBUM") => {
                    if album.is_none() {
                        album = Some(ImportedAlbumRef {
                            id: run_browse_id(run),
                            name: name.to_string(),
                        });
                    }
                }
                _ => {
                    // Only capture first plain non-noise segment before any album column
                    if artists.is_empty() && fallback_artists.is_empty() {
                        fallback_artists.push(ImportedArtistRef {
                            id: run_browse_id(run),
                            name: name.to_string(),
                        });
                    }
                }
            }
        }
    }

    if artists.is_empty() {
        artists = fallback_artists;
    }

    if album.is_none() {
        if let Some(album_runs) = cols
            .and_then(|c| c.get(2))
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|r| r.get("text"))
            .and_then(|t| t.get("runs"))
            .and_then(|rs| rs.as_array())
        {
            if let Some(run) = album_runs.iter().find(|r| {
                let txt = r.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
                !is_separator_or_noise(txt)
            }) {
                let name = run.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
                if !name.is_empty() {
                    album = Some(ImportedAlbumRef {
                        id: run_browse_id(run),
                        name: name.to_string(),
                    });
                }
            }
        }
    }

    let duration_sec = item
        .get("fixedColumns")
        .and_then(|v| v.as_array())
        .and_then(|fc| fc.first())
        .and_then(|c| c.get("musicResponsiveListItemFixedColumnRenderer"))
        .map(|r| runs_text(r.get("text")))
        .and_then(|s| parse_duration_sec(&s));

    let thumbnail = largest_https_thumbnail(item.get("thumbnail"));
    let explicit = is_explicit_badge(item);

    ParsedRow::Track(ImportedTrack {
        video_id,
        title,
        artists,
        album,
        duration_sec,
        explicit,
        thumbnail,
    })
}

fn extract_alert_text(doc: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(alerts) = doc.get("alerts").and_then(|v| v.as_array()) {
        for alert in alerts {
            if let Some(r) = alert
                .get("alertRenderer")
                .or_else(|| alert.get("alertWithButtonRenderer"))
            {
                let t = runs_text(r.get("text"));
                if !t.is_empty() {
                    parts.push(t);
                }
            }
        }
    }
    parts.join(" ")
}

fn extract_creator(header: &Value) -> Option<String> {
    if let Some(s) = header
        .get("facepile")
        .and_then(|f| f.get("avatarStackViewModel"))
        .and_then(|a| a.get("text"))
        .and_then(|t| t.get("content"))
        .and_then(|c| c.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    let strap = runs_text(header.get("straplineTextOne"));
    if !strap.trim().is_empty() {
        return Some(strap.trim().to_string());
    }
    if let Some(runs) = header
        .get("subtitle")
        .and_then(|s| s.get("runs"))
        .and_then(|r| r.as_array())
    {
        for run in runs {
            let txt = run.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
            if txt.is_empty() || txt == "•" || txt == "·" {
                continue;
            }
            let lower = txt.to_ascii_lowercase();
            if matches!(lower.as_str(), "playlist" | "chart" | "auto-playlist") {
                continue;
            }
            if txt.len() == 4 && txt.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if run_page_type(run).is_some() {
                return Some(txt.to_string());
            }
        }
    }
    None
}

fn extract_continuation_token(items: &[Value], container: &Value) -> Option<String> {
    for item in items.iter().rev() {
        if let Some(ci) = item.get("continuationItemRenderer") {
            if let Some(tok) = find_first(ci, "token", 0).and_then(|v| v.as_str()) {
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
        }
    }
    container
        .get("continuations")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("nextContinuationData"))
        .and_then(|d| d.get("continuation"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

#[derive(Debug)]
pub struct ParsedFirstPage {
    pub title: String,
    pub creator: Option<String>,
    pub description: Option<String>,
    pub subtitle: Option<String>,
    pub meta: Option<String>,
    pub thumbnail: Option<String>,
    pub tracks: Vec<ImportedTrack>,
    pub unavailable_count: usize,
    pub continuation: Option<String>,
}

pub fn parse_first_page(doc: &Value) -> Result<ParsedFirstPage, PlaylistImportError> {
    let alert_text = extract_alert_text(doc);
    let alert_lower = alert_text.to_ascii_lowercase();

    let header = find_first(doc, "musicResponsiveHeaderRenderer", 0)
        .or_else(|| find_first(doc, "musicDetailHeaderRenderer", 0))
        .or_else(|| {
            find_first(doc, "musicEditablePlaylistDetailHeaderRenderer", 0)
                .and_then(|e| e.get("header"))
                .and_then(|h| h.get("musicDetailHeaderRenderer"))
        });

    let shelf = find_first(doc, "musicPlaylistShelfRenderer", 0);

    if header.is_none() && shelf.is_none() {
        if alert_lower.contains("private")
            || alert_lower.contains("sign in")
            || alert_lower.contains("permission")
        {
            return Err(PlaylistImportError::new(
                "private_playlist",
                "This playlist is private and requires Google sign-in, which isn’t supported by anonymous import.",
            ));
        }
        return Err(PlaylistImportError::new(
            "unavailable",
            "This playlist is unavailable, deleted, or private. Anonymous import supports public playlists and link-accessible unlisted playlists.",
        ));
    }

    if alert_lower.contains("private") && shelf.is_none() {
        return Err(PlaylistImportError::new(
            "private_playlist",
            "This playlist is private and requires Google sign-in, which isn’t supported by anonymous import.",
        ));
    }

    let (title, creator, description, subtitle, meta, thumbnail) = if let Some(h) = header {
        let title = runs_text(h.get("title")).trim().to_string();
        let desc = runs_text(h.get("description")).trim().to_string();
        let sub = runs_text(h.get("subtitle")).trim().to_string();
        let second = runs_text(h.get("secondSubtitle")).trim().to_string();
        (
            if title.is_empty() {
                "Untitled Playlist".to_string()
            } else {
                title
            },
            extract_creator(h),
            if desc.is_empty() { None } else { Some(desc) },
            if sub.is_empty() { None } else { Some(sub) },
            if second.is_empty() { None } else { Some(second) },
            largest_https_thumbnail(h.get("thumbnail")),
        )
    } else {
        ("Untitled Playlist".to_string(), None, None, None, None, None)
    };

    let mut tracks = Vec::new();
    let mut unavailable_count = 0usize;
    let mut continuation = None;

    if let Some(sh) = shelf {
        if let Some(contents) = sh.get("contents").and_then(|v| v.as_array()) {
            for row in contents {
                match parse_track_item(row) {
                    ParsedRow::Track(t) => tracks.push(t),
                    ParsedRow::Unavailable => unavailable_count += 1,
                    ParsedRow::Ignored => {}
                }
            }
            continuation = extract_continuation_token(contents, sh);
        }
    }

    Ok(ParsedFirstPage {
        title,
        creator,
        description,
        subtitle,
        meta,
        thumbnail,
        tracks,
        unavailable_count,
        continuation,
    })
}

pub struct ParsedContinuationPage {
    pub tracks: Vec<ImportedTrack>,
    pub unavailable_count: usize,
    pub continuation: Option<String>,
}

pub fn parse_continuation_page(doc: &Value) -> ParsedContinuationPage {
    let mut tracks = Vec::new();
    let mut unavailable_count = 0usize;
    let mut continuation = None;

    if let Some(actions) = doc.get("onResponseReceivedActions").and_then(|v| v.as_array()) {
        for action in actions {
            if let Some(items) = action
                .get("appendContinuationItemsAction")
                .and_then(|a| a.get("continuationItems"))
                .and_then(|v| v.as_array())
            {
                for row in items {
                    match parse_track_item(row) {
                        ParsedRow::Track(t) => tracks.push(t),
                        ParsedRow::Unavailable => unavailable_count += 1,
                        ParsedRow::Ignored => {}
                    }
                }
                if continuation.is_none() {
                    continuation = extract_continuation_token(items, action);
                }
            }
        }
    }

    if tracks.is_empty() && continuation.is_none() {
        if let Some(shc) = doc
            .get("continuationContents")
            .and_then(|c| c.get("musicPlaylistShelfContinuation"))
        {
            if let Some(contents) = shc.get("contents").and_then(|v| v.as_array()) {
                for row in contents {
                    match parse_track_item(row) {
                        ParsedRow::Track(t) => tracks.push(t),
                        ParsedRow::Unavailable => unavailable_count += 1,
                        ParsedRow::Ignored => {}
                    }
                }
                continuation = extract_continuation_token(contents, shc);
            }
        }
    }

    ParsedContinuationPage {
        tracks,
        unavailable_count,
        continuation,
    }
}

fn map_fetch_error(err: LyricsError) -> PlaylistImportError {
    match err.code.as_str() {
        "timeout" => PlaylistImportError::new(
            "timeout",
            "YouTube Music took too long to respond. Check your connection and try again.",
        ),
        "cancelled" => PlaylistImportError::new("cancelled", "Playlist preview cancelled."),
        "forbidden" => PlaylistImportError::new(
            "forbidden",
            "The playlist request was blocked by the host allow-list.",
        ),
        _ => PlaylistImportError::new(
            "network",
            "Couldn’t reach YouTube Music right now. Check your internet connection and try again.",
        ),
    }
}

async fn browse_anonymous(
    body: Value,
    registry: &LyricsCancelRegistry,
    request_id: Option<String>,
) -> Result<Value, PlaylistImportError> {
    let req = HttpRequest {
        url: YTMUSIC_BROWSE_URL.to_string(),
        method: Some("POST".to_string()),
        headers: None,
        body: Some(body.to_string()),
        body_encoding: Some("text".to_string()),
    };
    let resp = yt_fetch_anonymous(req, registry, request_id)
        .await
        .map_err(map_fetch_error)?;

    match resp.status {
        200..=299 => serde_json::from_str::<Value>(&resp.body).map_err(|_| {
            PlaylistImportError::new(
                "invalid_response",
                "YouTube Music returned an unreadable response. Please try again.",
            )
        }),
        429 => Err(PlaylistImportError::new(
            "rate_limited",
            "YouTube Music is temporarily rate-limiting requests. Wait a moment and try again.",
        )),
        401 | 403 => Err(PlaylistImportError::new(
            "private_playlist",
            "This playlist is private or requires Google sign-in, which isn’t supported by anonymous import.",
        )),
        404 => Err(PlaylistImportError::new(
            "unavailable",
            "This playlist wasn’t found. It may have been deleted or the URL may be incorrect.",
        )),
        status => Err(PlaylistImportError::new(
            "upstream_error",
            format!("YouTube Music returned HTTP {status}. Please try again."),
        )),
    }
}

fn browse_context() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": WEB_REMIX_VERSION,
            "hl": "en",
            "gl": "US"
        }
    })
}

/// Fetches a public or link-accessible unlisted YouTube Music playlist anonymously,
/// following continuation pages up to `MAX_PLAYLIST_PAGES` / `MAX_PLAYLIST_TRACKS`.
pub async fn preview_playlist(
    raw_url: &str,
    registry: &LyricsCancelRegistry,
    request_id: Option<String>,
) -> Result<ImportedPlaylistPreview, PlaylistImportError> {
    let parsed = parse_youtube_playlist_url(raw_url)?;
    let first_doc = browse_anonymous(
        json!({
            "context": browse_context(),
            "browseId": parsed.browse_id
        }),
        registry,
        request_id.clone(),
    )
    .await?;

    let first = parse_first_page(&first_doc)?;
    let mut tracks = first.tracks;
    let mut unavailable_count = first.unavailable_count;
    let mut next_token = first.continuation;
    let mut seen_tokens: HashSet<String> = HashSet::new();
    let mut truncated = false;
    let mut pages = 1usize;

    if tracks.len() > MAX_PLAYLIST_TRACKS {
        tracks.truncate(MAX_PLAYLIST_TRACKS);
        truncated = true;
        next_token = None;
    }

    while let Some(tok) = next_token {
        if pages >= MAX_PLAYLIST_PAGES || tracks.len() >= MAX_PLAYLIST_TRACKS {
            truncated = true;
            break;
        }
        if !seen_tokens.insert(tok.clone()) {
            break;
        }
        pages += 1;
        let cont_doc = match browse_anonymous(
            json!({
                "context": browse_context(),
                "continuation": tok
            }),
            registry,
            request_id.clone(),
        )
        .await
        {
            Ok(doc) => doc,
            Err(err) if err.code == "cancelled" => return Err(err),
            Err(_) if !tracks.is_empty() => {
                // Keep already-fetched tracks and mark snapshot truncated instead of losing everything.
                truncated = true;
                break;
            }
            Err(err) => return Err(err),
        };

        let page = parse_continuation_page(&cont_doc);
        unavailable_count += page.unavailable_count;
        if page.tracks.is_empty() && page.continuation.is_none() {
            break;
        }
        let remaining = MAX_PLAYLIST_TRACKS.saturating_sub(tracks.len());
        if page.tracks.len() > remaining {
            tracks.extend(page.tracks.into_iter().take(remaining));
            truncated = true;
            break;
        }
        tracks.extend(page.tracks);
        next_token = page.continuation;
    }

    let track_count = tracks.len();
    Ok(ImportedPlaylistPreview {
        source_playlist_id: parsed.playlist_id,
        source_url: parsed.source_url,
        title: first.title,
        creator: first.creator,
        description: first.description,
        subtitle: first.subtitle,
        meta: first.meta,
        thumbnail: first.thumbnail,
        track_count,
        tracks,
        unavailable_count,
        truncated,
    })
}

// ---- Persistent Local Snapshot Store ----

pub struct ImportedPlaylistStore {
    path: PathBuf,
    playlists: Mutex<Vec<ImportedPlaylist>>,
}

impl ImportedPlaylistStore {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("imported-playlists.json");
        let playlists = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<ImportedPlaylist>>(&s).ok())
            .unwrap_or_default();
        Self {
            path,
            playlists: Mutex::new(playlists),
        }
    }

    fn persist_locked(&self, items: &[ImportedPlaylist]) -> Result<(), PlaylistImportError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|_| {
                PlaylistImportError::new(
                    "storage_failed",
                    "Couldn’t create the local library folder to save this playlist.",
                )
            })?;
        }
        let json = serde_json::to_vec_pretty(items).map_err(|_| {
            PlaylistImportError::new("storage_failed", "Couldn’t serialize playlist data.")
        })?;
        let tmp = self.path.with_extension("json.tmp");
        {
            let mut f = File::create(&tmp).map_err(|_| {
                PlaylistImportError::new(
                    "storage_failed",
                    "Couldn’t write the playlist file. Check disk space and folder permissions.",
                )
            })?;
            f.write_all(&json).and_then(|_| f.flush()).and_then(|_| f.sync_all()).map_err(|_| {
                let _ = fs::remove_file(&tmp);
                PlaylistImportError::new(
                    "storage_failed",
                    "Couldn’t finish saving the playlist file. Please try again.",
                )
            })?;
        }
        if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
        fs::rename(&tmp, &self.path).map_err(|_| {
            let _ = fs::remove_file(&tmp);
            PlaylistImportError::new(
                "storage_failed",
                "Couldn’t finalize the saved playlist file. Please try again.",
            )
        })?;
        Ok(())
    }

    pub fn list(&self) -> Vec<ImportedPlaylist> {
        self.playlists.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<ImportedPlaylist> {
        self.playlists
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    pub fn save_preview(
        &self,
        preview: ImportedPlaylistPreview,
    ) -> Result<ImportedPlaylist, PlaylistImportError> {
        // Re-validate source URL & playlist ID on write so the store never persists tampered data.
        let parsed = parse_youtube_playlist_url(&preview.source_url)?;
        if parsed.playlist_id != preview.source_playlist_id {
            return Err(PlaylistImportError::new(
                "invalid_playlist_id",
                "Playlist ID did not match the supplied source URL.",
            ));
        }

        let clean_tracks: Vec<ImportedTrack> = preview
            .tracks
            .into_iter()
            .filter(|t| !t.video_id.trim().is_empty())
            .take(MAX_PLAYLIST_TRACKS)
            .map(|mut t| {
                t.video_id = t.video_id.trim().to_string();
                if t.title.trim().is_empty() {
                    t.title = "Unknown Title".to_string();
                } else {
                    t.title = t.title.trim().to_string();
                }
                if let Some(ref thumb) = t.thumbnail {
                    if !is_valid_https_image_url(thumb) {
                        t.thumbnail = None;
                    }
                }
                t
            })
            .collect();

        if clean_tracks.is_empty() {
            return Err(PlaylistImportError::new(
                "empty_playlist",
                "This playlist has no playable tracks to import.",
            ));
        }

        let title = preview.title.trim();
        let thumbnail = preview
            .thumbnail
            .filter(|u| is_valid_https_image_url(u));

        let record = ImportedPlaylist {
            id: format!("local-{}", parsed.playlist_id),
            source_playlist_id: parsed.playlist_id,
            source_url: parsed.source_url,
            title: if title.is_empty() {
                "Untitled Playlist".to_string()
            } else {
                title.to_string()
            },
            creator: preview.creator.filter(|s| !s.trim().is_empty()),
            description: preview.description.filter(|s| !s.trim().is_empty()),
            subtitle: preview.subtitle.filter(|s| !s.trim().is_empty()),
            meta: preview.meta.filter(|s| !s.trim().is_empty()),
            thumbnail,
            track_count: clean_tracks.len(),
            tracks: clean_tracks,
            unavailable_count: preview.unavailable_count,
            truncated: preview.truncated,
            imported_at: now_epoch_ms(),
            snapshot: true,
        };

        let mut guard = self.playlists.lock().unwrap();
        if guard
            .iter()
            .any(|p| p.source_playlist_id == record.source_playlist_id)
        {
            return Err(PlaylistImportError::new(
                "duplicate_playlist",
                format!(
                    "“{}” is already imported in your Soul-SG library.",
                    record.title
                ),
            ));
        }
        guard.insert(0, record.clone());
        if let Err(err) = self.persist_locked(&guard) {
            guard.retain(|p| p.id != record.id);
            return Err(err);
        }
        Ok(record)
    }

    pub fn remove(&self, id: &str) -> Result<bool, PlaylistImportError> {
        let mut guard = self.playlists.lock().unwrap();
        let before = guard.len();
        let snapshot = guard.clone();
        guard.retain(|p| p.id != id);
        if guard.len() == before {
            return Ok(false);
        }
        if let Err(err) = self.persist_locked(&guard) {
            *guard = snapshot;
            return Err(err);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("soulsg-pl-import-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_supported_playlist_urls() {
        for url in [
            "https://music.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m",
            "https://www.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m&si=abc",
            "https://youtube.com/playlist?list=VLPL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m",
        ] {
            let parsed = parse_youtube_playlist_url(url).expect("should parse");
            assert_eq!(parsed.playlist_id, "PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m");
            assert_eq!(parsed.browse_id, "VLPL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m");
            assert_eq!(
                parsed.source_url,
                "https://music.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m"
            );
        }
    }

    #[test]
    fn rejects_invalid_and_disallowed_urls() {
        assert_eq!(
            parse_youtube_playlist_url("").unwrap_err().code,
            "invalid_url"
        );
        assert_eq!(
            parse_youtube_playlist_url("http://music.youtube.com/playlist?list=PL12345")
                .unwrap_err()
                .code,
            "invalid_scheme"
        );
        assert_eq!(
            parse_youtube_playlist_url("javascript:alert(1)")
                .unwrap_err()
                .code,
            "invalid_scheme"
        );
        assert_eq!(
            parse_youtube_playlist_url("https://evil.example/playlist?list=PL12345")
                .unwrap_err()
                .code,
            "unsupported_host"
        );
        assert_eq!(
            parse_youtube_playlist_url("https://music.youtube.com/watch?v=abc&list=PL12345")
                .unwrap_err()
                .code,
            "invalid_playlist_path"
        );
        assert_eq!(
            parse_youtube_playlist_url("https://music.youtube.com/playlist")
                .unwrap_err()
                .code,
            "missing_playlist_id"
        );
        assert_eq!(
            parse_youtube_playlist_url("https://music.youtube.com/playlist?list=../../bad")
                .unwrap_err()
                .code,
            "invalid_playlist_id"
        );
        assert_eq!(
            parse_youtube_playlist_url("https://music.youtube.com/playlist?list=LM")
                .unwrap_err()
                .code,
            "private_playlist"
        );
        assert_eq!(
            parse_youtube_playlist_url("https://music.youtube.com/playlist?list=WL")
                .unwrap_err()
                .code,
            "private_playlist"
        );
    }

    #[test]
    fn parses_header_tracks_and_continuation_token() {
        let doc = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "Late Night Mix" }] },
                                            "facepile": {
                                                "avatarStackViewModel": {
                                                    "text": { "content": "Test Creator" }
                                                }
                                            },
                                            "subtitle": { "runs": [{ "text": "Playlist" }, { "text": " • " }, { "text": "2026" }] },
                                            "secondSubtitle": { "runs": [{ "text": "2 songs" }] },
                                            "thumbnail": {
                                                "musicThumbnailRenderer": {
                                                    "thumbnail": {
                                                        "thumbnails": [
                                                            { "url": "https://yt3.googleusercontent.com/small", "width": 60 },
                                                            { "url": "https://yt3.googleusercontent.com/large", "width": 544 }
                                                        ]
                                                    }
                                                }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicPlaylistShelfRenderer": {
                                    "contents": [
                                        {
                                            "musicResponsiveListItemRenderer": {
                                                "playlistItemData": { "videoId": "vid1" },
                                                "flexColumns": [
                                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song One" }] } } },
                                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                                        { "text": "Artist A", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCa", "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" } } } } },
                                                        { "text": " • " },
                                                        { "text": "Album X", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREx", "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" } } } } }
                                                    ] } } }
                                                ],
                                                "fixedColumns": [
                                                    { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "3:25" }] } } }
                                                ],
                                                "thumbnail": {
                                                    "musicThumbnailRenderer": {
                                                        "thumbnail": { "thumbnails": [{ "url": "https://i.ytimg.com/vi/vid1/hqdefault.jpg", "width": 480 }] }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "musicResponsiveListItemRenderer": {
                                                "flexColumns": [
                                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "[Deleted video]" }] } } }
                                                ]
                                            }
                                        },
                                        {
                                            "musicResponsiveListItemRenderer": {
                                                "playlistItemData": { "videoId": "vid2" },
                                                "flexColumns": [
                                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song Two" }] } } }
                                                ]
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": { "token": "tok-page-2" }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }]
                        }
                    }
                }
            }
        });

        let parsed = parse_first_page(&doc).expect("should parse");
        assert_eq!(parsed.title, "Late Night Mix");
        assert_eq!(parsed.creator.as_deref(), Some("Test Creator"));
        assert_eq!(
            parsed.thumbnail.as_deref(),
            Some("https://yt3.googleusercontent.com/large")
        );
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.unavailable_count, 1);
        assert_eq!(parsed.continuation.as_deref(), Some("tok-page-2"));
        assert_eq!(parsed.tracks[0].video_id, "vid1");
        assert_eq!(parsed.tracks[0].artists[0].name, "Artist A");
        assert_eq!(parsed.tracks[0].album.as_ref().unwrap().name, "Album X");
        assert_eq!(parsed.tracks[0].duration_sec, Some(205));
        assert_eq!(parsed.tracks[1].video_id, "vid2");
        assert!(parsed.tracks[1].artists.is_empty());
    }

    #[test]
    fn parses_private_and_missing_responses() {
        let missing = json!({
            "responseContext": {},
            "microformat": { "microformatDataRenderer": { "noindex": true } }
        });
        assert_eq!(parse_first_page(&missing).unwrap_err().code, "unavailable");

        let private_doc = json!({
            "alerts": [{
                "alertRenderer": {
                    "text": { "runs": [{ "text": "This playlist is private." }] }
                }
            }]
        });
        assert_eq!(
            parse_first_page(&private_doc).unwrap_err().code,
            "private_playlist"
        );
    }

    #[test]
    fn parses_continuation_page_tracks() {
        let doc = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": [
                        {
                            "musicResponsiveListItemRenderer": {
                                "playlistItemData": { "videoId": "vid3" },
                                "flexColumns": [
                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song Three" }] } } }
                                ]
                            }
                        },
                        {
                            "continuationItemRenderer": {
                                "continuationEndpoint": {
                                    "continuationCommand": { "token": "tok-page-3" }
                                }
                            }
                        }
                    ]
                }
            }]
        });
        let page = parse_continuation_page(&doc);
        assert_eq!(page.tracks.len(), 1);
        assert_eq!(page.tracks[0].video_id, "vid3");
        assert_eq!(page.continuation.as_deref(), Some("tok-page-3"));
    }

    #[test]
    fn store_persists_prevents_duplicates_and_removes() {
        let dir = temp_dir("store");
        let store = ImportedPlaylistStore::load(&dir);

        let preview = ImportedPlaylistPreview {
            source_playlist_id: "PLabc12345".into(),
            source_url: "https://music.youtube.com/playlist?list=PLabc12345".into(),
            title: "Road Trip".into(),
            creator: Some("Alex".into()),
            description: None,
            subtitle: Some("Playlist".into()),
            meta: Some("2 songs".into()),
            thumbnail: Some("https://yt3.googleusercontent.com/cover".into()),
            track_count: 2,
            tracks: vec![
                ImportedTrack {
                    video_id: "a1".into(),
                    title: "First".into(),
                    artists: vec![ImportedArtistRef { id: None, name: "Band".into() }],
                    album: None,
                    duration_sec: Some(180),
                    explicit: false,
                    thumbnail: Some("http://insecure.example/x.jpg".into()),
                },
                ImportedTrack {
                    video_id: "b2".into(),
                    title: "Second".into(),
                    artists: vec![],
                    album: None,
                    duration_sec: None,
                    explicit: false,
                    thumbnail: None,
                },
            ],
            unavailable_count: 0,
            truncated: false,
        };

        let saved = store.save_preview(preview.clone()).expect("save should succeed");
        assert_eq!(saved.id, "local-PLabc12345");
        assert!(saved.snapshot);
        assert_eq!(saved.tracks[0].video_id, "a1");
        assert_eq!(saved.tracks[1].video_id, "b2");
        assert!(saved.tracks[0].thumbnail.is_none()); // insecure http thumbnail dropped

        // Duplicate prevention
        let dup = store.save_preview(preview).unwrap_err();
        assert_eq!(dup.code, "duplicate_playlist");

        // Reload from disk verifies persistence
        let reloaded = ImportedPlaylistStore::load(&dir);
        let list = reloaded.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Road Trip");
        assert_eq!(list[0].tracks.len(), 2);

        // Remove persists
        assert!(reloaded.remove("local-PLabc12345").unwrap());
        let after_remove = ImportedPlaylistStore::load(&dir);
        assert!(after_remove.list().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_rejects_empty_playlist() {
        let dir = temp_dir("empty");
        let store = ImportedPlaylistStore::load(&dir);
        let preview = ImportedPlaylistPreview {
            source_playlist_id: "PLempty123".into(),
            source_url: "https://music.youtube.com/playlist?list=PLempty123".into(),
            title: "Empty".into(),
            creator: None,
            description: None,
            subtitle: None,
            meta: None,
            thumbnail: None,
            track_count: 0,
            tracks: vec![],
            unavailable_count: 0,
            truncated: false,
        };
        assert_eq!(store.save_preview(preview).unwrap_err().code, "empty_playlist");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn live_anonymous_preview_single_and_paginated() {
        let cancel = LyricsCancelRegistry::default();

        // 1. Public chart playlist (99 tracks, single page)
        let chart = preview_playlist(
            "https://music.youtube.com/playlist?list=PL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m",
            &cancel,
            None,
        )
        .await
        .expect("chart playlist preview should succeed anonymously");
        assert!(!chart.title.is_empty());
        assert!(chart.tracks.len() >= 50, "expected chart tracks, got {}", chart.tracks.len());
        assert!(chart.creator.is_some());
        assert!(chart.thumbnail.is_some());

        // 2. Public paginated playlist (180 tracks, 2 pages via continuation)
        let multi = preview_playlist(
            "https://music.youtube.com/playlist?list=PLiy0XOfUv4hHOC8nCojwvnOW2vpCrj8gM",
            &cancel,
            None,
        )
        .await
        .expect("paginated playlist preview should succeed anonymously");
        assert!(
            multi.tracks.len() > 100,
            "expected >100 tracks across pages, got {}",
            multi.tracks.len()
        );

        // 3. Missing/deleted/private playlist ID
        let err = preview_playlist(
            "https://music.youtube.com/playlist?list=PL00000000000000000000000000000000",
            &cancel,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.code == "unavailable" || err.code == "private_playlist");
    }
}
