// Soul-SG — Persistent SQLite Listening History Engine (Windows built-in winsqlite3.dll 3.51.x)
// Zero new external crates: links directly against Windows SDK `winsqlite3.lib`.
//   - Versioned migrations via `PRAGMA user_version` (currently v1).
//   - WAL mode, busy_timeout, parameterized statements, safe Drop guards, no unwrap in handlers.
//   - Recording threshold: >= 30s OR >= 50% of track duration (whichever comes first).
//   - Deduped `history_entries` table + lightweight `play_events` table for exact stats.
//   - Soft-delete with ~6s undo window, background auto-cleanup, Private Mode persistence.
//   - Never touches downloads, LRC, thumbnails, or Playback Cache files.

use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PLAY_THRESHOLD_MS: u64 = 30_000;
pub const UNDO_WINDOW_MS: u64 = 6_500;
pub const DEFAULT_PAGE_LIMIT: usize = 30;
pub const MAX_PAGE_LIMIT: usize = 100;
const SCHEMA_VERSION: i64 = 2;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn qualifies_as_play(listened_ms: u64, duration_ms: u64) -> bool {
    if listened_ms >= PLAY_THRESHOLD_MS {
        return true;
    }
    if duration_ms > 0 && listened_ms.saturating_mul(2) >= duration_ms {
        return true;
    }
    false
}

pub fn normalize_cleanup_days(days: i64) -> i64 {
    match days {
        30 | 60 | 90 | 365 => days,
        _ => 0, // Off
    }
}

pub fn normalize_source(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "library" => "library",
        "playlist" => "playlist",
        "album" => "album",
        "artist" => "artist",
        "search" => "search",
        "queue" => "queue",
        _ => "library",
    }
}

// ---- Minimal safe winsqlite3 FFI wrapper ----

#[cfg(windows)]
mod sqlite_ffi {
    use super::*;

    const SQLITE_OK: c_int = 0;
    const SQLITE_ROW: c_int = 100;
    const SQLITE_DONE: c_int = 101;
    const SQLITE_NULL: c_int = 5;
    const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
    const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
    const SQLITE_OPEN_FULLMUTEX: c_int = 0x0001_0000;

    fn sqlite_transient() -> Option<unsafe extern "C" fn(*mut c_void)> {
        unsafe { std::mem::transmute::<isize, Option<unsafe extern "C" fn(*mut c_void)>>(-1) }
    }

    #[repr(C)]
    struct Sqlite3 {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct Sqlite3Stmt {
        _private: [u8; 0],
    }

    #[link(name = "winsqlite3")]
    extern "C" {
        fn sqlite3_open_v2(
            filename: *const c_char,
            pp_db: *mut *mut Sqlite3,
            flags: c_int,
            z_vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut Sqlite3) -> c_int;
        fn sqlite3_exec(
            db: *mut Sqlite3,
            sql: *const c_char,
            callback: Option<unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int>,
            arg: *mut c_void,
            errmsg: *mut *mut c_char,
        ) -> c_int;
        fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
        fn sqlite3_free(ptr: *mut c_void);
        fn sqlite3_prepare_v2(
            db: *mut Sqlite3,
            z_sql: *const c_char,
            n_byte: c_int,
            pp_stmt: *mut *mut Sqlite3Stmt,
            pz_tail: *mut *const c_char,
        ) -> c_int;
        fn sqlite3_finalize(p_stmt: *mut Sqlite3Stmt) -> c_int;
        fn sqlite3_step(p_stmt: *mut Sqlite3Stmt) -> c_int;
        fn sqlite3_bind_text(
            p_stmt: *mut Sqlite3Stmt,
            col: c_int,
            text: *const c_char,
            len: c_int,
            destructor: Option<unsafe extern "C" fn(*mut c_void)>,
        ) -> c_int;
        fn sqlite3_bind_int64(p_stmt: *mut Sqlite3Stmt, col: c_int, val: i64) -> c_int;
        fn sqlite3_bind_null(p_stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
        fn sqlite3_column_type(p_stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
        fn sqlite3_column_int64(p_stmt: *mut Sqlite3Stmt, col: c_int) -> i64;
        fn sqlite3_column_text(p_stmt: *mut Sqlite3Stmt, col: c_int) -> *const u8;
        fn sqlite3_column_bytes(p_stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
        fn sqlite3_changes(db: *mut Sqlite3) -> c_int;
        fn sqlite3_last_insert_rowid(db: *mut Sqlite3) -> i64;
    }

    pub struct Conn(*mut Sqlite3);
    // Safe because connections are always opened with SQLITE_OPEN_FULLMUTEX and guarded by a Mutex.
    unsafe impl Send for Conn {}

    impl Drop for Conn {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = sqlite3_close(self.0);
                }
                self.0 = ptr::null_mut();
            }
        }
    }

    pub struct Stmt<'a> {
        conn: &'a Conn,
        raw: *mut Sqlite3Stmt,
    }

    impl Drop for Stmt<'_> {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    let _ = sqlite3_finalize(self.raw);
                }
                self.raw = ptr::null_mut();
            }
        }
    }

    impl Conn {
        pub fn open(path: &Path) -> Result<Self, String> {
            let path_str = path.to_string_lossy();
            let c_path = CString::new(path_str.as_bytes())
                .map_err(|_| "History database path contains invalid null byte".to_string())?;
            let mut raw: *mut Sqlite3 = ptr::null_mut();
            let rc = unsafe {
                sqlite3_open_v2(
                    c_path.as_ptr(),
                    &mut raw,
                    SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_FULLMUTEX,
                    ptr::null(),
                )
            };
            if rc != SQLITE_OK || raw.is_null() {
                let msg = if !raw.is_null() {
                    let err = unsafe { CStr::from_ptr(sqlite3_errmsg(raw)) }
                        .to_string_lossy()
                        .to_string();
                    unsafe {
                        let _ = sqlite3_close(raw);
                    }
                    err
                } else {
                    format!("sqlite3_open_v2 failed (code {rc})")
                };
                return Err(format!("Could not open history database: {msg}"));
            }
            Ok(Self(raw))
        }

        pub fn last_error(&self) -> String {
            unsafe {
                let p = sqlite3_errmsg(self.0);
                if p.is_null() {
                    "unknown SQLite error".into()
                } else {
                    CStr::from_ptr(p).to_string_lossy().to_string()
                }
            }
        }

        pub fn exec(&self, sql: &str) -> Result<(), String> {
            let c_sql = CString::new(sql).map_err(|_| "SQL contains null byte".to_string())?;
            let mut errmsg: *mut c_char = ptr::null_mut();
            let rc = unsafe { sqlite3_exec(self.0, c_sql.as_ptr(), None, ptr::null_mut(), &mut errmsg) };
            if rc != SQLITE_OK {
                let msg = if !errmsg.is_null() {
                    let s = unsafe { CStr::from_ptr(errmsg) }.to_string_lossy().to_string();
                    unsafe { sqlite3_free(errmsg as *mut c_void) };
                    s
                } else {
                    self.last_error()
                };
                return Err(format!("SQLite error: {msg}"));
            }
            Ok(())
        }

        pub fn prepare(&self, sql: &str) -> Result<Stmt<'_>, String> {
            let c_sql = CString::new(sql).map_err(|_| "SQL contains null byte".to_string())?;
            let mut raw: *mut Sqlite3Stmt = ptr::null_mut();
            let rc = unsafe {
                sqlite3_prepare_v2(self.0, c_sql.as_ptr(), -1, &mut raw, ptr::null_mut())
            };
            if rc != SQLITE_OK || raw.is_null() {
                return Err(format!("SQLite prepare failed: {}", self.last_error()));
            }
            Ok(Stmt { conn: self, raw })
        }

        pub fn changes(&self) -> usize {
            unsafe { sqlite3_changes(self.0).max(0) as usize }
        }

        pub fn last_insert_rowid(&self) -> i64 {
            unsafe { sqlite3_last_insert_rowid(self.0) }
        }
    }

    impl Stmt<'_> {
        pub fn bind_text(&mut self, idx: c_int, val: &str) -> Result<(), String> {
            let rc = unsafe {
                sqlite3_bind_text(
                    self.raw,
                    idx,
                    val.as_ptr() as *const c_char,
                    val.len() as c_int,
                    sqlite_transient(),
                )
            };
            if rc != SQLITE_OK {
                return Err(format!("SQLite bind_text failed: {}", self.conn.last_error()));
            }
            Ok(())
        }

        pub fn bind_opt_text(&mut self, idx: c_int, val: Option<&str>) -> Result<(), String> {
            match val {
                Some(s) => self.bind_text(idx, s),
                None => self.bind_null(idx),
            }
        }

        pub fn bind_int64(&mut self, idx: c_int, val: i64) -> Result<(), String> {
            let rc = unsafe { sqlite3_bind_int64(self.raw, idx, val) };
            if rc != SQLITE_OK {
                return Err(format!("SQLite bind_int64 failed: {}", self.conn.last_error()));
            }
            Ok(())
        }

        pub fn bind_null(&mut self, idx: c_int) -> Result<(), String> {
            let rc = unsafe { sqlite3_bind_null(self.raw, idx) };
            if rc != SQLITE_OK {
                return Err(format!("SQLite bind_null failed: {}", self.conn.last_error()));
            }
            Ok(())
        }

        pub fn step(&mut self) -> Result<bool, String> {
            let rc = unsafe { sqlite3_step(self.raw) };
            match rc {
                SQLITE_ROW => Ok(true),
                SQLITE_DONE => Ok(false),
                _ => Err(format!("SQLite step failed: {}", self.conn.last_error())),
            }
        }

        pub fn col_i64(&self, col: c_int) -> i64 {
            unsafe { sqlite3_column_int64(self.raw, col) }
        }

        pub fn col_text(&self, col: c_int) -> String {
            self.col_opt_text(col).unwrap_or_default()
        }

        pub fn col_opt_text(&self, col: c_int) -> Option<String> {
            unsafe {
                if sqlite3_column_type(self.raw, col) == SQLITE_NULL {
                    return None;
                }
                let ptr = sqlite3_column_text(self.raw, col);
                let len = sqlite3_column_bytes(self.raw, col);
                if ptr.is_null() || len < 0 {
                    return None;
                }
                let slice = std::slice::from_raw_parts(ptr, len as usize);
                Some(String::from_utf8_lossy(slice).to_string())
            }
        }
    }
}

// ---- Public DTOs ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryError {
    pub code: String,
    pub message: String,
}

impl HistoryError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryArtistRef {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRecordPayload {
    pub track_id: String,
    pub video_id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub artists: Vec<HistoryArtistRef>,
    #[serde(default)]
    pub album_name: Option<String>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default = "default_item_kind")]
    pub item_kind: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub listened_ms: u64,
    pub completed: bool,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
}

fn default_item_kind() -> String {
    "song".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntryDto {
    pub id: i64,
    pub track_id: String,
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub artists: Vec<HistoryArtistRef>,
    pub album_name: Option<String>,
    pub album_id: Option<String>,
    pub thumbnail: Option<String>,
    pub item_kind: String,
    pub played_at: i64,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub completed: bool,
    pub play_count: i64,
    pub source: String,
    pub source_id: Option<String>,
    pub listened_ms: i64,
    pub unavailable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCursor {
    pub played_at: i64,
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPageDto {
    pub items: Vec<HistoryEntryDto>,
    pub next_cursor: Option<HistoryCursor>,
    pub has_more: bool,
    pub total_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySettingsDto {
    pub private_mode: bool,
    pub auto_cleanup_days: i64,
    pub reduce_animations: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumePointDto {
    pub track_id: String,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub completed: bool,
    pub should_resume: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordPlayResultDto {
    pub recorded: bool,
    pub reason: Option<String>,
    pub entry_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryFilterCountsDto {
    pub all: i64,
    pub songs: i64,
    pub albums: i64,
    pub artists: i64,
    pub playlists: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningSessionResultDto {
    pub recorded: bool,
    pub reason: Option<String>,
    pub delta_ms: i64,
    pub total_listened_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyListeningPointDto {
    pub day_key: String,
    pub listened_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopTrackStatDto {
    pub rank: usize,
    pub track_id: String,
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub thumbnail: Option<String>,
    pub play_count: i64,
    pub listened_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopArtistStatDto {
    pub rank: usize,
    pub artist: String,
    pub play_count: i64,
    pub listened_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopGenreStatDto {
    pub rank: usize,
    pub genre: String,
    pub play_count: i64,
    pub listened_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryStatsDto {
    pub range: String,
    pub lifetime_listened_ms: i64,
    pub period_listened_ms: i64,
    pub qualifying_plays: i64,
    pub most_played_artist: Option<String>,
    pub daily_streak: i64,
    pub daily_series: Vec<DailyListeningPointDto>,
    pub top_tracks: Vec<TopTrackStatDto>,
    pub top_artists: Vec<TopArtistStatDto>,
    pub top_genres: Vec<TopGenreStatDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryExportEventDto {
    pub track_id: String,
    pub played_at: i64,
    pub listened_ms: i64,
    pub source: String,
    pub source_id: Option<String>,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryExportPayload {
    pub schema_version: i64,
    pub exported_at_ms: i64,
    pub lifetime_listened_ms: i64,
    pub settings: Option<HistorySettingsDto>,
    pub history_entries: Vec<HistoryEntryDto>,
    #[serde(default)]
    pub play_events: Vec<HistoryExportEventDto>,
    #[serde(default)]
    pub daily_listening: Vec<DailyListeningPointDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryImportPreviewDto {
    pub path: String,
    pub format: String,
    pub entry_count: usize,
    pub play_event_count: usize,
    pub lifetime_listened_ms: i64,
    pub duplicate_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryImportResultDto {
    pub imported_entries: usize,
    pub skipped_duplicates: usize,
    pub imported_events: usize,
    pub lifetime_listened_ms: i64,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryExportResultDto {
    pub path: String,
    pub format: String,
    pub entry_count: usize,
}

/// Pure calendar helper: parses `YYYY-MM-DD` and shifts by `delta_days` (handles leap years accurately).
fn parse_day_key(day_key: &str) -> Option<(i32, u32, u32)> {
    let mut it = day_key.trim().split('-');
    let y: i32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

fn shift_day_key(day_key: &str, delta_days: i64) -> Option<String> {
    let (y, m, d) = parse_day_key(day_key)?;
    let shifted = days_from_civil(y, m, d) + delta_days;
    let (ny, nm, nd) = civil_from_days(shifted);
    Some(format!("{ny:04}-{nm:02}-{nd:02}"))
}

fn csv_escape(val: &str) -> String {
    if val.contains(',') || val.contains('"') || val.contains('\n') || val.contains('\r') {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    let _ = chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    fields.push(cur);
    fields
}

fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('%');
    for ch in raw.to_lowercase().chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

// ---- Manager ----

#[cfg(windows)]
#[derive(Clone)]
pub struct HistoryDb {
    conn: Arc<Mutex<sqlite_ffi::Conn>>,
    downloads_root: Arc<Mutex<PathBuf>>,
    db_path: PathBuf,
}

#[cfg(windows)]
impl HistoryDb {
    pub fn open(data_dir: &Path, downloads_root: PathBuf) -> Result<Self, HistoryError> {
        fs::create_dir_all(data_dir).map_err(|e| {
            HistoryError::new("io_error", format!("Could not create app data folder: {e}"))
        })?;
        let db_path = data_dir.join("history.db");
        let conn = sqlite_ffi::Conn::open(&db_path)
            .map_err(|e| HistoryError::new("db_open_failed", e))?;
        Self::init_pragmas_and_migrate(&conn)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            downloads_root: Arc::new(Mutex::new(downloads_root)),
            db_path,
        };
        // Purge expired soft-deleted rows immediately on startup.
        let _ = db.purge_expired_soft_deletes();
        Ok(db)
    }

    pub fn update_downloads_root(&self, next_root: PathBuf) {
        if let Ok(mut guard) = self.downloads_root.lock() {
            *guard = next_root;
        }
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn init_pragmas_and_migrate(conn: &sqlite_ffi::Conn) -> Result<(), HistoryError> {
        conn.exec("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;")
            .map_err(|e| HistoryError::new("db_pragma_failed", e))?;

        let version = {
            let mut stmt = conn
                .prepare("PRAGMA user_version;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            if stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
                stmt.col_i64(0)
            } else {
                0
            }
        };

        if version < 1 {
            conn.exec(
                "BEGIN IMMEDIATE;
                 CREATE TABLE IF NOT EXISTS history_entries (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     track_id TEXT NOT NULL UNIQUE,
                     video_id TEXT NOT NULL,
                     title TEXT NOT NULL,
                     artist TEXT NOT NULL,
                     artists_json TEXT NOT NULL DEFAULT '[]',
                     album_name TEXT,
                     album_id TEXT,
                     thumbnail TEXT,
                     item_kind TEXT NOT NULL DEFAULT 'song',
                     played_at INTEGER NOT NULL,
                     position_ms INTEGER NOT NULL DEFAULT 0,
                     duration_ms INTEGER NOT NULL DEFAULT 0,
                     completed INTEGER NOT NULL DEFAULT 0,
                     play_count INTEGER NOT NULL DEFAULT 1,
                     source TEXT NOT NULL DEFAULT 'library',
                     source_id TEXT,
                     listened_ms INTEGER NOT NULL DEFAULT 0,
                     deleted_at INTEGER
                 );
                 CREATE INDEX IF NOT EXISTS idx_history_played_at ON history_entries(played_at DESC, id DESC);
                 CREATE INDEX IF NOT EXISTS idx_history_track_id ON history_entries(track_id);
                 CREATE INDEX IF NOT EXISTS idx_history_deleted_at ON history_entries(deleted_at);

                 CREATE TABLE IF NOT EXISTS play_events (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     track_id TEXT NOT NULL,
                     played_at INTEGER NOT NULL,
                     listened_ms INTEGER NOT NULL DEFAULT 0,
                     source TEXT NOT NULL DEFAULT 'library',
                     source_id TEXT,
                     genre TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_play_events_played_at ON play_events(played_at DESC);
                 CREATE INDEX IF NOT EXISTS idx_play_events_track_id ON play_events(track_id);

                 CREATE TABLE IF NOT EXISTS history_settings (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );
                 INSERT OR IGNORE INTO history_settings (key, value) VALUES ('private_mode', 'false');
                 INSERT OR IGNORE INTO history_settings (key, value) VALUES ('auto_cleanup_days', '0');
                 INSERT OR IGNORE INTO history_settings (key, value) VALUES ('reduce_animations', 'false');
                 PRAGMA user_version = 1;
                 COMMIT;",
            )
            .map_err(|e| HistoryError::new("migration_failed", e))?;
        }
        if version < 2 {
            let ts = now_ms();
            let mig_sql = format!(
                "BEGIN IMMEDIATE;
                 CREATE TABLE IF NOT EXISTS listening_totals (
                     id INTEGER PRIMARY KEY CHECK (id = 1),
                     total_listened_ms INTEGER NOT NULL DEFAULT 0,
                     updated_at INTEGER NOT NULL DEFAULT 0
                 );
                 -- Seed ONLY from genuine play_events.listened_ms (never duration * play_count).
                 INSERT OR IGNORE INTO listening_totals (id, total_listened_ms, updated_at)
                 VALUES (1, COALESCE((SELECT SUM(listened_ms) FROM play_events WHERE listened_ms > 0), 0), {ts});

                 CREATE TABLE IF NOT EXISTS listening_sessions (
                     session_id TEXT PRIMARY KEY,
                     track_id TEXT NOT NULL,
                     listened_ms INTEGER NOT NULL DEFAULT 0,
                     started_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL,
                     ended INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE INDEX IF NOT EXISTS idx_listening_sessions_track ON listening_sessions(track_id);

                 CREATE TABLE IF NOT EXISTS listening_daily (
                     day_key TEXT PRIMARY KEY,
                     listened_ms INTEGER NOT NULL DEFAULT 0,
                     updated_at INTEGER NOT NULL
                 );
                 PRAGMA user_version = 2;
                 COMMIT;"
            );
            conn.exec(&mig_sql)
                .map_err(|e| HistoryError::new("migration_v2_failed", e))?;
        }
        debug_assert!(SCHEMA_VERSION == 2);
        Ok(())
    }

    fn get_setting_raw(conn: &sqlite_ffi::Conn, key: &str) -> Result<Option<String>, HistoryError> {
        let mut stmt = conn
            .prepare("SELECT value FROM history_settings WHERE key = ?1;")
            .map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_text(1, key).map_err(|e| HistoryError::new("db_error", e))?;
        if stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            Ok(stmt.col_opt_text(0))
        } else {
            Ok(None)
        }
    }

    fn set_setting_raw(conn: &sqlite_ffi::Conn, key: &str, value: &str) -> Result<(), HistoryError> {
        let mut stmt = conn
            .prepare("INSERT INTO history_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value;")
            .map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_text(1, key).map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_text(2, value).map_err(|e| HistoryError::new("db_error", e))?;
        let _ = stmt.step().map_err(|e| HistoryError::new("db_error", e))?;
        Ok(())
    }

    pub fn get_settings(&self) -> Result<HistorySettingsDto, HistoryError> {
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let private_mode = Self::get_setting_raw(&conn, "private_mode")?
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        let auto_cleanup_days = Self::get_setting_raw(&conn, "auto_cleanup_days")?
            .and_then(|v| v.parse::<i64>().ok())
            .map(normalize_cleanup_days)
            .unwrap_or(0);
        let reduce_animations = Self::get_setting_raw(&conn, "reduce_animations")?
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        Ok(HistorySettingsDto {
            private_mode,
            auto_cleanup_days,
            reduce_animations,
        })
    }

    pub fn set_private_mode(&self, enabled: bool) -> Result<HistorySettingsDto, HistoryError> {
        {
            let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
            Self::set_setting_raw(&conn, "private_mode", if enabled { "true" } else { "false" })?;
        }
        self.get_settings()
    }

    pub fn set_auto_cleanup_days(&self, days: i64) -> Result<HistorySettingsDto, HistoryError> {
        let norm = normalize_cleanup_days(days);
        {
            let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
            Self::set_setting_raw(&conn, "auto_cleanup_days", &norm.to_string())?;
        }
        self.get_settings()
    }

    pub fn set_reduce_animations(&self, enabled: bool) -> Result<HistorySettingsDto, HistoryError> {
        {
            let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
            Self::set_setting_raw(&conn, "reduce_animations", if enabled { "true" } else { "false" })?;
        }
        self.get_settings()
    }

    /// Records a play ONLY if Private Mode is off AND `listened_ms >= 30s OR >= 50% of duration`.
    /// Deduplicates `history_entries` (updating `played_at`, `play_count`, `position_ms`, `listened_ms`)
    /// and appends a lightweight row to `play_events` for accurate stats.
    pub fn record_play(&self, payload: HistoryRecordPayload) -> Result<RecordPlayResultDto, HistoryError> {
        let track_id = payload.track_id.trim();
        if track_id.is_empty() {
            return Err(HistoryError::new("invalid_track", "trackId cannot be empty."));
        }
        if !qualifies_as_play(payload.listened_ms, payload.duration_ms) {
            return Ok(RecordPlayResultDto {
                recorded: false,
                reason: Some("below_threshold".into()),
                entry_id: None,
            });
        }
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let private_mode = Self::get_setting_raw(&conn, "private_mode")?
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        if private_mode {
            return Ok(RecordPlayResultDto {
                recorded: false,
                reason: Some("private_mode".into()),
                entry_id: None,
            });
        }

        let ts = now_ms();
        let source = normalize_source(&payload.source);
        let artists_json = serde_json::to_string(&payload.artists).unwrap_or_else(|_| "[]".into());
        let item_kind = if payload.item_kind.trim().is_empty() {
            "song"
        } else {
            payload.item_kind.trim()
        };
        let sanitized_thumb = payload
            .thumbnail
            .as_deref()
            .filter(|u| !u.to_ascii_lowercase().contains("googlevideo.com"));

        conn.exec("BEGIN IMMEDIATE;").map_err(|e| HistoryError::new("db_error", e))?;
        let result = (|| -> Result<i64, HistoryError> {
            let mut upsert = conn
                .prepare(
                    "INSERT INTO history_entries (
                        track_id, video_id, title, artist, artists_json, album_name, album_id,
                        thumbnail, item_kind, played_at, position_ms, duration_ms, completed,
                        play_count, source, source_id, listened_ms, deleted_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 1, ?14, ?15, ?16, NULL)
                    ON CONFLICT(track_id) DO UPDATE SET
                        video_id = excluded.video_id,
                        title = excluded.title,
                        artist = excluded.artist,
                        artists_json = excluded.artists_json,
                        album_name = COALESCE(excluded.album_name, history_entries.album_name),
                        album_id = COALESCE(excluded.album_id, history_entries.album_id),
                        thumbnail = COALESCE(excluded.thumbnail, history_entries.thumbnail),
                        item_kind = excluded.item_kind,
                        played_at = excluded.played_at,
                        position_ms = excluded.position_ms,
                        duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE history_entries.duration_ms END,
                        completed = excluded.completed,
                        play_count = history_entries.play_count + 1,
                        source = excluded.source,
                        source_id = excluded.source_id,
                        listened_ms = history_entries.listened_ms + excluded.listened_ms,
                        deleted_at = NULL;",
                )
                .map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(1, track_id).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(2, payload.video_id.trim()).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(3, payload.title.trim()).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(4, payload.artist.trim()).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(5, &artists_json).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_opt_text(6, payload.album_name.as_deref()).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_opt_text(7, payload.album_id.as_deref()).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_opt_text(8, sanitized_thumb).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(9, item_kind).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_int64(10, ts).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_int64(11, payload.position_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_int64(12, payload.duration_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_int64(13, if payload.completed { 1 } else { 0 }).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_text(14, source).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_opt_text(15, payload.source_id.as_deref()).map_err(|e| HistoryError::new("db_error", e))?;
            upsert.bind_int64(16, payload.listened_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
            let _ = upsert.step().map_err(|e| HistoryError::new("db_error", e))?;
            drop(upsert);

            let mut ev = conn
                .prepare("INSERT INTO play_events (track_id, played_at, listened_ms, source, source_id, genre) VALUES (?1, ?2, ?3, ?4, ?5, ?6);")
                .map_err(|e| HistoryError::new("db_error", e))?;
            ev.bind_text(1, track_id).map_err(|e| HistoryError::new("db_error", e))?;
            ev.bind_int64(2, ts).map_err(|e| HistoryError::new("db_error", e))?;
            ev.bind_int64(3, payload.listened_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
            ev.bind_text(4, source).map_err(|e| HistoryError::new("db_error", e))?;
            ev.bind_opt_text(5, payload.source_id.as_deref()).map_err(|e| HistoryError::new("db_error", e))?;
            ev.bind_opt_text(6, payload.genre.as_deref()).map_err(|e| HistoryError::new("db_error", e))?;
            let _ = ev.step().map_err(|e| HistoryError::new("db_error", e))?;
            drop(ev);

            let mut id_stmt = conn
                .prepare("SELECT id FROM history_entries WHERE track_id = ?1;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            id_stmt.bind_text(1, track_id).map_err(|e| HistoryError::new("db_error", e))?;
            if id_stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
                Ok(id_stmt.col_i64(0))
            } else {
                Ok(conn.last_insert_rowid())
            }
        })();

        match result {
            Ok(id) => {
                conn.exec("COMMIT;").map_err(|e| HistoryError::new("db_error", e))?;
                Ok(RecordPlayResultDto {
                    recorded: true,
                    reason: None,
                    entry_id: Some(id),
                })
            }
            Err(err) => {
                let _ = conn.exec("ROLLBACK;");
                Err(err)
            }
        }
    }

    /// Updates saved playback position, duration, completion flag, and adds incremental listening time.
    /// Does not create a new history row for tracks skipped before the 30s / 50% threshold.
    pub fn save_position(
        &self,
        track_id: &str,
        position_ms: u64,
        duration_ms: u64,
        completed: bool,
        listened_delta_ms: u64,
    ) -> Result<bool, HistoryError> {
        let tid = track_id.trim();
        if tid.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let private_mode = Self::get_setting_raw(&conn, "private_mode")?
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        if private_mode {
            return Ok(false);
        }
        let mut stmt = conn
            .prepare(
                "UPDATE history_entries SET
                    position_ms = ?2,
                    duration_ms = CASE WHEN ?3 > 0 THEN ?3 ELSE duration_ms END,
                    completed = ?4,
                    listened_ms = listened_ms + ?5
                 WHERE track_id = ?1 AND deleted_at IS NULL;",
            )
            .map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_text(1, tid).map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_int64(2, position_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_int64(3, duration_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_int64(4, if completed { 1 } else { 0 }).map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_int64(5, listened_delta_ms as i64).map_err(|e| HistoryError::new("db_error", e))?;
        let _ = stmt.step().map_err(|e| HistoryError::new("db_error", e))?;
        Ok(conn.changes() > 0)
    }

    pub fn flush(&self) -> Result<(), HistoryError> {
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let _ = conn.exec("PRAGMA wal_checkpoint(PASSIVE);");
        Ok(())
    }

    pub fn list(
        &self,
        cursor: Option<HistoryCursor>,
        limit: Option<usize>,
        filter: Option<&str>,
        search_query: Option<&str>,
    ) -> Result<HistoryPageDto, HistoryError> {
        let _ = self.purge_expired_soft_deletes();
        let page_limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT);
        let dl_root = self.downloads_root.lock().map(|g| g.clone()).unwrap_or_default();
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;

        let q_trim = search_query.map(str::trim).filter(|s| !s.is_empty());
        let like_pattern = q_trim.map(escape_like_pattern);
        let filter_norm = filter.map(|f| f.trim().to_ascii_lowercase());
        let kind_filter = match filter_norm.as_deref() {
            Some("songs") | Some("song") => Some("song"),
            Some("albums") | Some("album") => Some("album"),
            Some("artists") | Some("artist") => Some("artist"),
            Some("playlists") | Some("playlist") => Some("playlist"),
            _ => None,
        };

        let mut base_where: Vec<&str> = vec!["deleted_at IS NULL"];
        if like_pattern.is_some() {
            base_where.push("(LOWER(title) LIKE ?3 ESCAPE '\\' OR LOWER(artist) LIKE ?3 ESCAPE '\\' OR LOWER(COALESCE(album_name, '')) LIKE ?3 ESCAPE '\\')");
        }
        if kind_filter == Some("song") {
            base_where.push("item_kind = 'song'");
        } else if kind_filter == Some("album") {
            base_where.push("album_name IS NOT NULL AND TRIM(album_name) != ''");
        } else if kind_filter == Some("artist") {
            base_where.push("TRIM(artist) != ''");
        } else if kind_filter == Some("playlist") {
            base_where.push("source = 'playlist'");
        }

        let mut where_parts = base_where.clone();
        if cursor.is_some() {
            where_parts.push("(played_at < ?1 OR (played_at = ?1 AND id < ?2))");
        }

        let sql = format!(
            "SELECT id, track_id, video_id, title, artist, artists_json, album_name, album_id,
                    thumbnail, item_kind, played_at, position_ms, duration_ms, completed,
                    play_count, source, source_id, listened_ms
             FROM history_entries
             WHERE {}
             ORDER BY played_at DESC, id DESC
             LIMIT ?4;",
            where_parts.join(" AND ")
        );

        let mut stmt = conn.prepare(&sql).map_err(|e| HistoryError::new("db_error", e))?;
        if let Some(ref c) = cursor {
            stmt.bind_int64(1, c.played_at).map_err(|e| HistoryError::new("db_error", e))?;
            stmt.bind_int64(2, c.id).map_err(|e| HistoryError::new("db_error", e))?;
        }
        if let Some(ref pat) = like_pattern {
            stmt.bind_text(3, pat).map_err(|e| HistoryError::new("db_error", e))?;
        }
        stmt.bind_int64(4, (page_limit + 1) as i64).map_err(|e| HistoryError::new("db_error", e))?;

        let mut items = Vec::new();
        while stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            let video_id = stmt.col_text(2);
            let unavailable = if let Some(file_name) = video_id.strip_prefix("disk:") {
                !dl_root.join(file_name).is_file()
            } else {
                false
            };
            let artists_json = stmt.col_text(5);
            let artists: Vec<HistoryArtistRef> = serde_json::from_str(&artists_json).unwrap_or_default();
            items.push(HistoryEntryDto {
                id: stmt.col_i64(0),
                track_id: stmt.col_text(1),
                video_id,
                title: stmt.col_text(3),
                artist: stmt.col_text(4),
                artists,
                album_name: stmt.col_opt_text(6),
                album_id: stmt.col_opt_text(7),
                thumbnail: stmt.col_opt_text(8),
                item_kind: stmt.col_text(9),
                played_at: stmt.col_i64(10),
                position_ms: stmt.col_i64(11),
                duration_ms: stmt.col_i64(12),
                completed: stmt.col_i64(13) != 0,
                play_count: stmt.col_i64(14),
                source: stmt.col_text(15),
                source_id: stmt.col_opt_text(16),
                listened_ms: stmt.col_i64(17),
                unavailable,
            });
        }
        drop(stmt);

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|last| HistoryCursor {
                played_at: last.played_at,
                id: last.id,
            })
        } else {
            None
        };

        let count_sql = format!(
            "SELECT COUNT(*) FROM history_entries WHERE {};",
            base_where.join(" AND ")
        );
        let mut count_stmt = conn
            .prepare(&count_sql)
            .map_err(|e| HistoryError::new("db_error", e))?;
        if let Some(ref pat) = like_pattern {
            count_stmt.bind_text(3, pat).map_err(|e| HistoryError::new("db_error", e))?;
        }
        let total_count = if count_stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            count_stmt.col_i64(0)
        } else {
            0
        };

        Ok(HistoryPageDto {
            items,
            next_cursor,
            has_more,
            total_count,
        })
    }

    /// Returns accurate entry counts per filter chip using parameterized SQL queries.
    pub fn get_filter_counts(&self, search_query: Option<&str>) -> Result<HistoryFilterCountsDto, HistoryError> {
        let _ = self.purge_expired_soft_deletes();
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let q_trim = search_query.map(str::trim).filter(|s| !s.is_empty());
        let like_pattern = q_trim.map(escape_like_pattern);
        let search_clause = if like_pattern.is_some() {
            " AND (LOWER(title) LIKE ?1 ESCAPE '\\' OR LOWER(artist) LIKE ?1 ESCAPE '\\' OR LOWER(COALESCE(album_name, '')) LIKE ?1 ESCAPE '\\')"
        } else {
            ""
        };
        let sql = format!(
            "SELECT
                COUNT(*),
                SUM(CASE WHEN item_kind = 'song' THEN 1 ELSE 0 END),
                COUNT(DISTINCT CASE WHEN album_name IS NOT NULL AND TRIM(album_name) != '' THEN LOWER(TRIM(album_name)) END),
                COUNT(DISTINCT CASE WHEN TRIM(artist) != '' THEN LOWER(TRIM(artist)) END),
                COUNT(DISTINCT CASE WHEN source = 'playlist' AND source_id IS NOT NULL AND TRIM(source_id) != '' THEN source_id END)
             FROM history_entries
             WHERE deleted_at IS NULL{search_clause};"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| HistoryError::new("db_error", e))?;
        if let Some(ref pat) = like_pattern {
            stmt.bind_text(1, pat).map_err(|e| HistoryError::new("db_error", e))?;
        }
        if stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            Ok(HistoryFilterCountsDto {
                all: stmt.col_i64(0),
                songs: stmt.col_i64(1),
                albums: stmt.col_i64(2),
                artists: stmt.col_i64(3),
                playlists: stmt.col_i64(4),
            })
        } else {
            Ok(HistoryFilterCountsDto {
                all: 0,
                songs: 0,
                albums: 0,
                artists: 0,
                playlists: 0,
            })
        }
    }

    /// Returns the most recently played unfinished, resumable, and currently available track.
    pub fn get_continue_listening(&self) -> Result<Option<HistoryEntryDto>, HistoryError> {
        let _ = self.purge_expired_soft_deletes();
        let dl_root = self.downloads_root.lock().map(|g| g.clone()).unwrap_or_default();
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, track_id, video_id, title, artist, artists_json, album_name, album_id,
                        thumbnail, item_kind, played_at, position_ms, duration_ms, completed,
                        play_count, source, source_id, listened_ms
                 FROM history_entries
                 WHERE deleted_at IS NULL
                   AND completed = 0
                   AND position_ms > 10000
                   AND (duration_ms <= 0 OR position_ms < duration_ms - 10000)
                 ORDER BY played_at DESC, id DESC
                 LIMIT 10;",
            )
            .map_err(|e| HistoryError::new("db_error", e))?;
        while stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            let video_id = stmt.col_text(2);
            let unavailable = if let Some(file_name) = video_id.strip_prefix("disk:") {
                !dl_root.join(file_name).is_file()
            } else {
                false
            };
            if unavailable {
                continue;
            }
            let artists_json = stmt.col_text(5);
            let artists: Vec<HistoryArtistRef> = serde_json::from_str(&artists_json).unwrap_or_default();
            return Ok(Some(HistoryEntryDto {
                id: stmt.col_i64(0),
                track_id: stmt.col_text(1),
                video_id,
                title: stmt.col_text(3),
                artist: stmt.col_text(4),
                artists,
                album_name: stmt.col_opt_text(6),
                album_id: stmt.col_opt_text(7),
                thumbnail: stmt.col_opt_text(8),
                item_kind: stmt.col_text(9),
                played_at: stmt.col_i64(10),
                position_ms: stmt.col_i64(11),
                duration_ms: stmt.col_i64(12),
                completed: stmt.col_i64(13) != 0,
                play_count: stmt.col_i64(14),
                source: stmt.col_text(15),
                source_id: stmt.col_opt_text(16),
                listened_ms: stmt.col_i64(17),
                unavailable: false,
            }));
        }
        Ok(None)
    }

    pub fn remove_soft(&self, ids: &[i64]) -> Result<usize, HistoryError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let ts = now_ms();
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        conn.exec("BEGIN IMMEDIATE;").map_err(|e| HistoryError::new("db_error", e))?;
        let mut total = 0usize;
        for &id in ids {
            let mut stmt = conn
                .prepare("UPDATE history_entries SET deleted_at = ?1 WHERE id = ?2 AND deleted_at IS NULL;")
                .map_err(|e| {
                    let _ = conn.exec("ROLLBACK;");
                    HistoryError::new("db_error", e)
                })?;
            stmt.bind_int64(1, ts).map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
            stmt.bind_int64(2, id).map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
            let _ = stmt.step().map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
            total += conn.changes();
        }
        conn.exec("COMMIT;").map_err(|e| HistoryError::new("db_error", e))?;
        Ok(total)
    }

    pub fn undo_remove(&self, ids: &[i64]) -> Result<usize, HistoryError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        conn.exec("BEGIN IMMEDIATE;").map_err(|e| HistoryError::new("db_error", e))?;
        let mut total = 0usize;
        for &id in ids {
            let mut stmt = conn
                .prepare("UPDATE history_entries SET deleted_at = NULL WHERE id = ?1 AND deleted_at IS NOT NULL;")
                .map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
            stmt.bind_int64(1, id).map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
            let _ = stmt.step().map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
            total += conn.changes();
        }
        conn.exec("COMMIT;").map_err(|e| HistoryError::new("db_error", e))?;
        Ok(total)
    }

    pub fn purge_expired_soft_deletes(&self) -> Result<usize, HistoryError> {
        let cutoff = now_ms() - UNDO_WINDOW_MS as i64;
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let mut stmt = conn
            .prepare("DELETE FROM history_entries WHERE deleted_at IS NOT NULL AND deleted_at <= ?1;")
            .map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_int64(1, cutoff).map_err(|e| HistoryError::new("db_error", e))?;
        let _ = stmt.step().map_err(|e| HistoryError::new("db_error", e))?;
        Ok(conn.changes())
    }

    pub fn clear_all(&self, reset_lifetime: bool) -> Result<(), HistoryError> {
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        if reset_lifetime {
            let ts = now_ms();
            conn.exec(&format!(
                "BEGIN IMMEDIATE;
                 DELETE FROM history_entries;
                 DELETE FROM play_events;
                 DELETE FROM listening_sessions;
                 DELETE FROM listening_daily;
                 UPDATE listening_totals SET total_listened_ms = 0, updated_at = {ts} WHERE id = 1;
                 COMMIT;"
            ))
            .map_err(|e| HistoryError::new("db_error", e))?;
        } else {
            conn.exec(
                "BEGIN IMMEDIATE;
                 DELETE FROM history_entries;
                 DELETE FROM play_events;
                 DELETE FROM listening_sessions;
                 COMMIT;",
            )
            .map_err(|e| HistoryError::new("db_error", e))?;
        }
        Ok(())
    }

    pub fn get_lifetime_total_ms(&self) -> Result<i64, HistoryError> {
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let mut stmt = conn
            .prepare("SELECT total_listened_ms FROM listening_totals WHERE id = 1;")
            .map_err(|e| HistoryError::new("db_error", e))?;
        if stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            Ok(stmt.col_i64(0).max(0))
        } else {
            Ok(0)
        }
    }

    /// Idempotently records actual real-world listening time for a playback session.
    /// Increments `listening_totals` and `listening_daily[day_key]` ONLY by the new delta.
    /// Enforces Private Mode independently in the backend.
    pub fn update_listening_session(
        &self,
        session_id: &str,
        track_id: &str,
        day_key: &str,
        cumulative_ms: u64,
        ended: bool,
    ) -> Result<ListeningSessionResultDto, HistoryError> {
        let sid = session_id.trim();
        let tid = track_id.trim();
        if sid.is_empty() || tid.is_empty() {
            return Err(HistoryError::new("invalid_session", "sessionId and trackId are required."));
        }
        let dk = if parse_day_key(day_key).is_some() {
            day_key.trim().to_string()
        } else {
            return Err(HistoryError::new("invalid_day", "dayKey must be YYYY-MM-DD."));
        };

        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let private_mode = Self::get_setting_raw(&conn, "private_mode")?
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        let current_total = {
            let mut s = conn
                .prepare("SELECT total_listened_ms FROM listening_totals WHERE id = 1;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            if s.step().map_err(|e| HistoryError::new("db_error", e))? { s.col_i64(0).max(0) } else { 0 }
        };
        if private_mode {
            return Ok(ListeningSessionResultDto {
                recorded: false,
                reason: Some("private_mode".into()),
                delta_ms: 0,
                total_listened_ms: current_total,
            });
        }

        let cum_i64 = cumulative_ms as i64;
        let ts = now_ms();
        conn.exec("BEGIN IMMEDIATE;").map_err(|e| HistoryError::new("db_error", e))?;
        let outcome = (|| -> Result<(i64, i64), HistoryError> {
            let prev_ms = {
                let mut q = conn
                    .prepare("SELECT listened_ms FROM listening_sessions WHERE session_id = ?1;")
                    .map_err(|e| HistoryError::new("db_error", e))?;
                q.bind_text(1, sid).map_err(|e| HistoryError::new("db_error", e))?;
                if q.step().map_err(|e| HistoryError::new("db_error", e))? {
                    q.col_i64(0).max(0)
                } else {
                    0
                }
            };
            let delta = (cum_i64 - prev_ms).max(0);
            let next_cum = prev_ms.max(cum_i64);

            let mut up_sess = conn
                .prepare(
                    "INSERT INTO listening_sessions (session_id, track_id, listened_ms, started_at, updated_at, ended)
                     VALUES (?1, ?2, ?3, ?4, ?4, ?5)
                     ON CONFLICT(session_id) DO UPDATE SET
                         listened_ms = MAX(listening_sessions.listened_ms, excluded.listened_ms),
                         updated_at = excluded.updated_at,
                         ended = CASE WHEN excluded.ended = 1 THEN 1 ELSE listening_sessions.ended END;",
                )
                .map_err(|e| HistoryError::new("db_error", e))?;
            up_sess.bind_text(1, sid).map_err(|e| HistoryError::new("db_error", e))?;
            up_sess.bind_text(2, tid).map_err(|e| HistoryError::new("db_error", e))?;
            up_sess.bind_int64(3, next_cum).map_err(|e| HistoryError::new("db_error", e))?;
            up_sess.bind_int64(4, ts).map_err(|e| HistoryError::new("db_error", e))?;
            up_sess.bind_int64(5, if ended { 1 } else { 0 }).map_err(|e| HistoryError::new("db_error", e))?;
            let _ = up_sess.step().map_err(|e| HistoryError::new("db_error", e))?;
            drop(up_sess);

            if delta > 0 {
                let mut up_total = conn
                    .prepare(
                        "INSERT INTO listening_totals (id, total_listened_ms, updated_at) VALUES (1, ?1, ?2)
                         ON CONFLICT(id) DO UPDATE SET
                             total_listened_ms = listening_totals.total_listened_ms + ?1,
                             updated_at = ?2;",
                    )
                    .map_err(|e| HistoryError::new("db_error", e))?;
                up_total.bind_int64(1, delta).map_err(|e| HistoryError::new("db_error", e))?;
                up_total.bind_int64(2, ts).map_err(|e| HistoryError::new("db_error", e))?;
                let _ = up_total.step().map_err(|e| HistoryError::new("db_error", e))?;
                drop(up_total);

                let mut up_day = conn
                    .prepare(
                        "INSERT INTO listening_daily (day_key, listened_ms, updated_at) VALUES (?1, ?2, ?3)
                         ON CONFLICT(day_key) DO UPDATE SET
                             listened_ms = listening_daily.listened_ms + excluded.listened_ms,
                             updated_at = excluded.updated_at;",
                    )
                    .map_err(|e| HistoryError::new("db_error", e))?;
                up_day.bind_text(1, &dk).map_err(|e| HistoryError::new("db_error", e))?;
                up_day.bind_int64(2, delta).map_err(|e| HistoryError::new("db_error", e))?;
                up_day.bind_int64(3, ts).map_err(|e| HistoryError::new("db_error", e))?;
                let _ = up_day.step().map_err(|e| HistoryError::new("db_error", e))?;
                drop(up_day);
            }

            let mut total_q = conn
                .prepare("SELECT total_listened_ms FROM listening_totals WHERE id = 1;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            let new_total = if total_q.step().map_err(|e| HistoryError::new("db_error", e))? {
                total_q.col_i64(0).max(0)
            } else {
                0
            };
            Ok((delta, new_total))
        })();

        match outcome {
            Ok((delta_ms, total_listened_ms)) => {
                conn.exec("COMMIT;").map_err(|e| HistoryError::new("db_error", e))?;
                Ok(ListeningSessionResultDto {
                    recorded: delta_ms > 0,
                    reason: if delta_ms > 0 { None } else { Some("no_delta".into()) },
                    delta_ms,
                    total_listened_ms,
                })
            }
            Err(e) => {
                let _ = conn.exec("ROLLBACK;");
                Err(e)
            }
        }
    }

    pub fn get_stats(&self, range: &str, today_day_key: &str) -> Result<HistoryStatsDto, HistoryError> {
        let range_norm = match range.trim().to_ascii_lowercase().as_str() {
            "7d" | "week" => "7d",
            "30d" | "month" => "30d",
            _ => "all",
        };
        let days_back: i64 = match range_norm {
            "7d" => 7,
            "30d" => 30,
            _ => 30, // chart shows last 30 days on All Time view while stats reflect all time
        };
        let chart_days: Vec<String> = (-(days_back - 1)..=0)
            .filter_map(|offset| shift_day_key(today_day_key, offset))
            .collect();
        let cutoff_ms: i64 = match range_norm {
            "7d" => now_ms() - 7 * 86_400_000,
            "30d" => now_ms() - 30 * 86_400_000,
            _ => 0,
        };

        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let lifetime_listened_ms = {
            let mut s = conn
                .prepare("SELECT total_listened_ms FROM listening_totals WHERE id = 1;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            if s.step().map_err(|e| HistoryError::new("db_error", e))? { s.col_i64(0).max(0) } else { 0 }
        };

        // Daily series + streak from `listening_daily`
        let mut day_map = std::collections::HashMap::<String, i64>::new();
        {
            let mut s = conn
                .prepare("SELECT day_key, listened_ms FROM listening_daily WHERE listened_ms > 0;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                day_map.insert(s.col_text(0), s.col_i64(1).max(0));
            }
        }

        let daily_series: Vec<DailyListeningPointDto> = chart_days
            .iter()
            .map(|dk| DailyListeningPointDto {
                day_key: dk.clone(),
                listened_ms: *day_map.get(dk).unwrap_or(&0),
            })
            .collect();

        let period_listened_ms = if range_norm == "all" {
            lifetime_listened_ms
        } else {
            daily_series.iter().map(|p| p.listened_ms).sum()
        };

        // Compute consecutive local day streak ending today (or yesterday if today has no listening yet).
        let mut daily_streak = 0i64;
        if parse_day_key(today_day_key).is_some() {
            let mut offset = if day_map.contains_key(today_day_key) { 0i64 } else { -1i64 };
            loop {
                let Some(dk) = shift_day_key(today_day_key, offset) else { break };
                if day_map.get(&dk).copied().unwrap_or(0) > 0 {
                    daily_streak += 1;
                    offset -= 1;
                } else {
                    break;
                }
            }
        }

        // Qualifying plays in range
        let qualifying_plays = {
            let mut s = conn
                .prepare("SELECT COUNT(*) FROM play_events WHERE played_at >= ?1;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            s.bind_int64(1, cutoff_ms).map_err(|e| HistoryError::new("db_error", e))?;
            if s.step().map_err(|e| HistoryError::new("db_error", e))? { s.col_i64(0).max(0) } else { 0 }
        };

        // Top Tracks (from actual play_events joined with history_entries)
        let mut top_tracks = Vec::new();
        {
            let mut s = conn
                .prepare(
                    "SELECT pe.track_id, COALESCE(he.video_id, pe.track_id), COALESCE(he.title, pe.track_id),
                            COALESCE(he.artist, ''), he.thumbnail, COUNT(*) as plays, SUM(pe.listened_ms) as ms
                     FROM play_events pe
                     LEFT JOIN history_entries he ON he.track_id = pe.track_id
                     WHERE pe.played_at >= ?1
                     GROUP BY pe.track_id
                     ORDER BY plays DESC, ms DESC
                     LIMIT 10;",
                )
                .map_err(|e| HistoryError::new("db_error", e))?;
            s.bind_int64(1, cutoff_ms).map_err(|e| HistoryError::new("db_error", e))?;
            let mut rank = 1usize;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                top_tracks.push(TopTrackStatDto {
                    rank,
                    track_id: s.col_text(0),
                    video_id: s.col_text(1),
                    title: s.col_text(2),
                    artist: s.col_text(3),
                    thumbnail: s.col_opt_text(4),
                    play_count: s.col_i64(5),
                    listened_ms: s.col_i64(6).max(0),
                });
                rank += 1;
            }
        }

        // Top Artists (only non-empty real artist names)
        let mut top_artists = Vec::new();
        {
            let mut s = conn
                .prepare(
                    "SELECT TRIM(he.artist) as artist_name, COUNT(*) as plays, SUM(pe.listened_ms) as ms
                     FROM play_events pe
                     INNER JOIN history_entries he ON he.track_id = pe.track_id
                     WHERE pe.played_at >= ?1 AND TRIM(he.artist) != ''
                     GROUP BY LOWER(TRIM(he.artist))
                     ORDER BY plays DESC, ms DESC
                     LIMIT 10;",
                )
                .map_err(|e| HistoryError::new("db_error", e))?;
            s.bind_int64(1, cutoff_ms).map_err(|e| HistoryError::new("db_error", e))?;
            let mut rank = 1usize;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                top_artists.push(TopArtistStatDto {
                    rank,
                    artist: s.col_text(0),
                    play_count: s.col_i64(1),
                    listened_ms: s.col_i64(2).max(0),
                });
                rank += 1;
            }
        }
        let most_played_artist = top_artists.first().map(|a| a.artist.clone());

        // Top Genres (only real non-empty genres; never guessed)
        let mut top_genres = Vec::new();
        {
            let mut s = conn
                .prepare(
                    "SELECT TRIM(genre) as g, COUNT(*) as plays, SUM(listened_ms) as ms
                     FROM play_events
                     WHERE played_at >= ?1 AND genre IS NOT NULL AND TRIM(genre) != ''
                     GROUP BY LOWER(TRIM(genre))
                     ORDER BY plays DESC, ms DESC
                     LIMIT 10;",
                )
                .map_err(|e| HistoryError::new("db_error", e))?;
            s.bind_int64(1, cutoff_ms).map_err(|e| HistoryError::new("db_error", e))?;
            let mut rank = 1usize;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                top_genres.push(TopGenreStatDto {
                    rank,
                    genre: s.col_text(0),
                    play_count: s.col_i64(1),
                    listened_ms: s.col_i64(2).max(0),
                });
                rank += 1;
            }
        }

        Ok(HistoryStatsDto {
            range: range_norm.to_string(),
            lifetime_listened_ms,
            period_listened_ms,
            qualifying_plays,
            most_played_artist,
            daily_streak,
            daily_series,
            top_tracks,
            top_artists,
            top_genres,
        })
    }

    pub fn build_export_payload(&self) -> Result<HistoryExportPayload, HistoryError> {
        let settings = self.get_settings()?;
        let lifetime_listened_ms = self.get_lifetime_total_ms()?;
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;

        let mut history_entries = Vec::new();
        {
            let mut s = conn
                .prepare(
                    "SELECT id, track_id, video_id, title, artist, artists_json, album_name, album_id,
                            thumbnail, item_kind, played_at, position_ms, duration_ms, completed,
                            play_count, source, source_id, listened_ms
                     FROM history_entries
                     WHERE deleted_at IS NULL
                     ORDER BY played_at DESC, id DESC;",
                )
                .map_err(|e| HistoryError::new("db_error", e))?;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                let artists_json = s.col_text(5);
                let artists: Vec<HistoryArtistRef> = serde_json::from_str(&artists_json).unwrap_or_default();
                history_entries.push(HistoryEntryDto {
                    id: s.col_i64(0),
                    track_id: s.col_text(1),
                    video_id: s.col_text(2),
                    title: s.col_text(3),
                    artist: s.col_text(4),
                    artists,
                    album_name: s.col_opt_text(6),
                    album_id: s.col_opt_text(7),
                    thumbnail: s.col_opt_text(8),
                    item_kind: s.col_text(9),
                    played_at: s.col_i64(10),
                    position_ms: s.col_i64(11),
                    duration_ms: s.col_i64(12),
                    completed: s.col_i64(13) != 0,
                    play_count: s.col_i64(14),
                    source: s.col_text(15),
                    source_id: s.col_opt_text(16),
                    listened_ms: s.col_i64(17),
                    unavailable: false,
                });
            }
        }

        let mut play_events = Vec::new();
        {
            let mut s = conn
                .prepare("SELECT track_id, played_at, listened_ms, source, source_id, genre FROM play_events ORDER BY played_at ASC;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                play_events.push(HistoryExportEventDto {
                    track_id: s.col_text(0),
                    played_at: s.col_i64(1),
                    listened_ms: s.col_i64(2),
                    source: s.col_text(3),
                    source_id: s.col_opt_text(4),
                    genre: s.col_opt_text(5),
                });
            }
        }

        let mut daily_listening = Vec::new();
        {
            let mut s = conn
                .prepare("SELECT day_key, listened_ms FROM listening_daily ORDER BY day_key ASC;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            while s.step().map_err(|e| HistoryError::new("db_error", e))? {
                daily_listening.push(DailyListeningPointDto {
                    day_key: s.col_text(0),
                    listened_ms: s.col_i64(1).max(0),
                });
            }
        }

        Ok(HistoryExportPayload {
            schema_version: SCHEMA_VERSION,
            exported_at_ms: now_ms(),
            lifetime_listened_ms,
            settings: Some(settings),
            history_entries,
            play_events,
            daily_listening,
        })
    }

    pub fn export_to_path(&self, path: &Path, format: &str) -> Result<HistoryExportResultDto, HistoryError> {
        let payload = self.build_export_payload()?;
        let fmt = format.trim().to_ascii_lowercase();
        let entry_count = payload.history_entries.len();
        let content = if fmt == "csv" {
            let mut lines = Vec::with_capacity(entry_count + 1);
            lines.push("trackId,videoId,title,artist,albumName,playedAt,positionMs,durationMs,completed,playCount,source,sourceId,listenedMs".to_string());
            for e in &payload.history_entries {
                lines.push(
                    [
                        csv_escape(&e.track_id),
                        csv_escape(&e.video_id),
                        csv_escape(&e.title),
                        csv_escape(&e.artist),
                        csv_escape(e.album_name.as_deref().unwrap_or("")),
                        e.played_at.to_string(),
                        e.position_ms.to_string(),
                        e.duration_ms.to_string(),
                        if e.completed { "true".into() } else { "false".into() },
                        e.play_count.to_string(),
                        csv_escape(&e.source),
                        csv_escape(e.source_id.as_deref().unwrap_or("")),
                        e.listened_ms.to_string(),
                    ]
                    .join(","),
                );
            }
            lines.join("\n")
        } else {
            serde_json::to_string_pretty(&payload)
                .map_err(|e| HistoryError::new("serialize_error", format!("Export serialization failed: {e}")))?
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("soulsg.tmp");
        fs::write(&tmp, content.as_bytes())
            .map_err(|e| HistoryError::new("io_error", format!("Failed to write export file: {e}")))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)
            .map_err(|e| HistoryError::new("io_error", format!("Failed to finalize export file: {e}")))?;
        Ok(HistoryExportResultDto {
            path: path.to_string_lossy().to_string(),
            format: if fmt == "csv" { "csv".into() } else { "json".into() },
            entry_count,
        })
    }

    fn parse_import_file(path: &Path) -> Result<(String, HistoryExportPayload), HistoryError> {
        let raw = fs::read_to_string(path)
            .map_err(|e| HistoryError::new("io_error", format!("Could not read import file: {e}")))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(HistoryError::new("invalid_file", "Import file is empty."));
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "csv" || (!trimmed.starts_with('{') && trimmed.contains(',')) {
            let mut lines = trimmed.lines().filter(|l| !l.trim().is_empty());
            let header = lines
                .next()
                .ok_or_else(|| HistoryError::new("invalid_csv", "CSV file is missing a header row."))?;
            let cols: Vec<String> = parse_csv_line(header).into_iter().map(|s| s.trim().to_ascii_lowercase()).collect();
            let col_idx = |name: &str| cols.iter().position(|c| c == name);
            let Some(i_track) = col_idx("trackid") else {
                return Err(HistoryError::new("invalid_csv", "CSV missing required 'trackId' column."));
            };
            let i_video = col_idx("videoid").unwrap_or(i_track);
            let i_title = col_idx("title");
            let i_artist = col_idx("artist");
            let i_album = col_idx("albumname");
            let i_played = col_idx("playedat");
            let i_pos = col_idx("positionms");
            let i_dur = col_idx("durationms");
            let i_comp = col_idx("completed");
            let i_count = col_idx("playcount");
            let i_src = col_idx("source");
            let i_src_id = col_idx("sourceid");
            let i_listened = col_idx("listenedms");

            let mut entries = Vec::new();
            let mut sum_listened = 0i64;
            for line in lines {
                let row = parse_csv_line(line);
                let get = |idx: Option<usize>| idx.and_then(|i| row.get(i)).map(|s| s.as_str()).unwrap_or("");
                let track_id = row.get(i_track).map(|s| s.trim()).unwrap_or("");
                if track_id.is_empty() {
                    continue;
                }
                let listened_ms = get(i_listened).parse::<i64>().unwrap_or(0).max(0);
                sum_listened += listened_ms;
                entries.push(HistoryEntryDto {
                    id: 0,
                    track_id: track_id.to_string(),
                    video_id: row.get(i_video).map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(track_id).to_string(),
                    title: get(i_title).to_string(),
                    artist: get(i_artist).to_string(),
                    artists: Vec::new(),
                    album_name: {
                        let a = get(i_album).trim();
                        if a.is_empty() { None } else { Some(a.to_string()) }
                    },
                    album_id: None,
                    thumbnail: None,
                    item_kind: "song".into(),
                    played_at: get(i_played).parse::<i64>().unwrap_or_else(|_| now_ms()),
                    position_ms: get(i_pos).parse::<i64>().unwrap_or(0).max(0),
                    duration_ms: get(i_dur).parse::<i64>().unwrap_or(0).max(0),
                    completed: matches!(get(i_comp).trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
                    play_count: get(i_count).parse::<i64>().unwrap_or(1).max(1),
                    source: normalize_source(get(i_src)).to_string(),
                    source_id: {
                        let sid = get(i_src_id).trim();
                        if sid.is_empty() { None } else { Some(sid.to_string()) }
                    },
                    listened_ms,
                    unavailable: false,
                });
            }
            return Ok((
                "csv".into(),
                HistoryExportPayload {
                    schema_version: 2,
                    exported_at_ms: now_ms(),
                    lifetime_listened_ms: sum_listened,
                    settings: None,
                    history_entries: entries,
                    play_events: Vec::new(),
                    daily_listening: Vec::new(),
                },
            ));
        }

        let payload: HistoryExportPayload = serde_json::from_str(trimmed)
            .map_err(|e| HistoryError::new("invalid_json", format!("Invalid History JSON file: {e}")))?;
        if payload.schema_version < 1 || payload.schema_version > 10 {
            return Err(HistoryError::new("unsupported_schema", "Unsupported History export schema version."));
        }
        Ok(("json".into(), payload))
    }

    pub fn preview_import_path(&self, path: &Path) -> Result<HistoryImportPreviewDto, HistoryError> {
        let (format, payload) = Self::parse_import_file(path)?;
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let mut duplicates = 0usize;
        for entry in &payload.history_entries {
            let mut s = conn
                .prepare("SELECT 1 FROM history_entries WHERE track_id = ?1 LIMIT 1;")
                .map_err(|e| HistoryError::new("db_error", e))?;
            s.bind_text(1, entry.track_id.trim()).map_err(|e| HistoryError::new("db_error", e))?;
            if s.step().map_err(|e| HistoryError::new("db_error", e))? {
                duplicates += 1;
            }
        }
        Ok(HistoryImportPreviewDto {
            path: path.to_string_lossy().to_string(),
            format,
            entry_count: payload.history_entries.len(),
            play_event_count: payload.play_events.len(),
            lifetime_listened_ms: payload.lifetime_listened_ms.max(0),
            duplicate_entries: duplicates,
        })
    }

    pub fn commit_import_path(&self, path: &Path, replace: bool) -> Result<HistoryImportResultDto, HistoryError> {
        let (_fmt, payload) = Self::parse_import_file(path)?;
        let mut backup_path = None;
        if replace {
            let bak = self.db_path.with_extension("db.pre-import.bak");
            if self.db_path.exists() {
                fs::copy(&self.db_path, &bak)
                    .map_err(|e| HistoryError::new("backup_failed", format!("Could not back up history.db: {e}")))?;
                backup_path = Some(bak.to_string_lossy().to_string());
            }
        }

        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        conn.exec("BEGIN IMMEDIATE;").map_err(|e| HistoryError::new("db_error", e))?;
        let res = (|| -> Result<(usize, usize, usize, i64), HistoryError> {
            if replace {
                conn.exec("DELETE FROM history_entries; DELETE FROM play_events; DELETE FROM listening_sessions; DELETE FROM listening_daily;")
                    .map_err(|e| HistoryError::new("db_error", e))?;
            }
            let mut imported_entries = 0usize;
            let mut skipped_duplicates = 0usize;
            for e in &payload.history_entries {
                let tid = e.track_id.trim();
                if tid.is_empty() {
                    continue;
                }
                let artists_json = serde_json::to_string(&e.artists).unwrap_or_else(|_| "[]".into());
                let mut s = conn
                    .prepare(
                        "INSERT OR IGNORE INTO history_entries (
                            track_id, video_id, title, artist, artists_json, album_name, album_id,
                            thumbnail, item_kind, played_at, position_ms, duration_ms, completed,
                            play_count, source, source_id, listened_ms, deleted_at
                        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, NULL);",
                    )
                    .map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(1, tid).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(2, e.video_id.trim()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(3, e.title.trim()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(4, e.artist.trim()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(5, &artists_json).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_opt_text(6, e.album_name.as_deref()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_opt_text(7, e.album_id.as_deref()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_opt_text(8, e.thumbnail.as_deref()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(9, if e.item_kind.is_empty() { "song" } else { &e.item_kind }).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(10, e.played_at).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(11, e.position_ms.max(0)).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(12, e.duration_ms.max(0)).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(13, if e.completed { 1 } else { 0 }).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(14, e.play_count.max(1)).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(15, normalize_source(&e.source)).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_opt_text(16, e.source_id.as_deref()).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(17, e.listened_ms.max(0)).map_err(|err| HistoryError::new("db_error", err))?;
                let _ = s.step().map_err(|err| HistoryError::new("db_error", err))?;
                if conn.changes() > 0 {
                    imported_entries += 1;
                } else {
                    skipped_duplicates += 1;
                }
            }

            let mut imported_events = 0usize;
            for ev in &payload.play_events {
                // Prevent duplicate play events using (track_id, played_at).
                let mut exists = conn
                    .prepare("SELECT 1 FROM play_events WHERE track_id = ?1 AND played_at = ?2 LIMIT 1;")
                    .map_err(|err| HistoryError::new("db_error", err))?;
                exists.bind_text(1, ev.track_id.trim()).map_err(|err| HistoryError::new("db_error", err))?;
                exists.bind_int64(2, ev.played_at).map_err(|err| HistoryError::new("db_error", err))?;
                let already = exists.step().map_err(|err| HistoryError::new("db_error", err))?;
                drop(exists);
                if already {
                    continue;
                }
                let mut ins = conn
                    .prepare("INSERT INTO play_events (track_id, played_at, listened_ms, source, source_id, genre) VALUES (?1, ?2, ?3, ?4, ?5, ?6);")
                    .map_err(|err| HistoryError::new("db_error", err))?;
                ins.bind_text(1, ev.track_id.trim()).map_err(|err| HistoryError::new("db_error", err))?;
                ins.bind_int64(2, ev.played_at).map_err(|err| HistoryError::new("db_error", err))?;
                ins.bind_int64(3, ev.listened_ms.max(0)).map_err(|err| HistoryError::new("db_error", err))?;
                ins.bind_text(4, normalize_source(&ev.source)).map_err(|err| HistoryError::new("db_error", err))?;
                ins.bind_opt_text(5, ev.source_id.as_deref()).map_err(|err| HistoryError::new("db_error", err))?;
                ins.bind_opt_text(6, ev.genre.as_deref()).map_err(|err| HistoryError::new("db_error", err))?;
                let _ = ins.step().map_err(|err| HistoryError::new("db_error", err))?;
                imported_events += 1;
            }

            let ts = now_ms();
            for day in &payload.daily_listening {
                if parse_day_key(&day.day_key).is_none() || day.listened_ms <= 0 {
                    continue;
                }
                let mut s = conn
                    .prepare(
                        "INSERT INTO listening_daily (day_key, listened_ms, updated_at) VALUES (?1, ?2, ?3)
                         ON CONFLICT(day_key) DO UPDATE SET
                             listened_ms = MAX(listening_daily.listened_ms, excluded.listened_ms),
                             updated_at = excluded.updated_at;",
                    )
                    .map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_text(1, &day.day_key).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(2, day.listened_ms).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(3, ts).map_err(|err| HistoryError::new("db_error", err))?;
                let _ = s.step().map_err(|err| HistoryError::new("db_error", err))?;
            }

            // Lifetime total uses MAX on merge (and exact imported total on replace) so re-import never double-counts!
            let target_total = payload.lifetime_listened_ms.max(0);
            if replace {
                let mut s = conn
                    .prepare("INSERT INTO listening_totals (id, total_listened_ms, updated_at) VALUES (1, ?1, ?2) ON CONFLICT(id) DO UPDATE SET total_listened_ms = excluded.total_listened_ms, updated_at = excluded.updated_at;")
                    .map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(1, target_total).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(2, ts).map_err(|err| HistoryError::new("db_error", err))?;
                let _ = s.step().map_err(|err| HistoryError::new("db_error", err))?;
            } else {
                let mut s = conn
                    .prepare("INSERT INTO listening_totals (id, total_listened_ms, updated_at) VALUES (1, ?1, ?2) ON CONFLICT(id) DO UPDATE SET total_listened_ms = MAX(listening_totals.total_listened_ms, excluded.total_listened_ms), updated_at = excluded.updated_at;")
                    .map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(1, target_total).map_err(|err| HistoryError::new("db_error", err))?;
                s.bind_int64(2, ts).map_err(|err| HistoryError::new("db_error", err))?;
                let _ = s.step().map_err(|err| HistoryError::new("db_error", err))?;
            }

            let mut tq = conn
                .prepare("SELECT total_listened_ms FROM listening_totals WHERE id = 1;")
                .map_err(|err| HistoryError::new("db_error", err))?;
            let final_total = if tq.step().map_err(|err| HistoryError::new("db_error", err))? {
                tq.col_i64(0).max(0)
            } else {
                0
            };
            Ok((imported_entries, skipped_duplicates, imported_events, final_total))
        })();

        match res {
            Ok((imported_entries, skipped_duplicates, imported_events, lifetime_listened_ms)) => {
                conn.exec("COMMIT;").map_err(|e| HistoryError::new("db_error", e))?;
                Ok(HistoryImportResultDto {
                    imported_entries,
                    skipped_duplicates,
                    imported_events,
                    lifetime_listened_ms,
                    backup_path,
                })
            }
            Err(e) => {
                let _ = conn.exec("ROLLBACK;");
                Err(e)
            }
        }
    }

    pub fn get_resume_point(&self, track_id: &str) -> Result<Option<ResumePointDto>, HistoryError> {
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        let mut stmt = conn
            .prepare("SELECT track_id, position_ms, duration_ms, completed FROM history_entries WHERE track_id = ?1 AND deleted_at IS NULL;")
            .map_err(|e| HistoryError::new("db_error", e))?;
        stmt.bind_text(1, track_id.trim()).map_err(|e| HistoryError::new("db_error", e))?;
        if stmt.step().map_err(|e| HistoryError::new("db_error", e))? {
            let pos = stmt.col_i64(1);
            let dur = stmt.col_i64(2);
            let completed = stmt.col_i64(3) != 0;
            let near_end = dur > 0 && pos >= dur - 10_000;
            let should_resume = !completed && pos > 10_000 && !near_end;
            Ok(Some(ResumePointDto {
                track_id: stmt.col_text(0),
                position_ms: pos,
                duration_ms: dur,
                completed,
                should_resume,
            }))
        } else {
            Ok(None)
        }
    }

    /// Removes entries and play events older than the configured `auto_cleanup_days`.
    pub fn run_auto_cleanup(&self) -> Result<usize, HistoryError> {
        let days = self.get_settings()?.auto_cleanup_days;
        if days <= 0 {
            return Ok(0);
        }
        let cutoff = now_ms() - days.saturating_mul(86_400_000);
        let conn = self.conn.lock().map_err(|_| HistoryError::new("lock_error", "History DB lock poisoned"))?;
        conn.exec("BEGIN IMMEDIATE;").map_err(|e| HistoryError::new("db_error", e))?;
        let mut s1 = conn
            .prepare("DELETE FROM history_entries WHERE played_at < ?1;")
            .map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
        s1.bind_int64(1, cutoff).map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
        let _ = s1.step().map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
        let removed = conn.changes();
        drop(s1);
        let mut s2 = conn
            .prepare("DELETE FROM play_events WHERE played_at < ?1;")
            .map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
        s2.bind_int64(1, cutoff).map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
        let _ = s2.step().map_err(|e| { let _ = conn.exec("ROLLBACK;"); HistoryError::new("db_error", e) })?;
        drop(s2);
        conn.exec("COMMIT;").map_err(|e| HistoryError::new("db_error", e))?;
        Ok(removed)
    }
}

// ---- Native Windows Save/Open File Dialogs for History Export/Import ----

#[cfg(windows)]
pub fn pick_export_path_native(format: &str) -> Result<Option<PathBuf>, HistoryError> {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
        SIGDN_FILESYSPATH,
    };

    let is_csv = format.trim().eq_ignore_ascii_case("csv");
    let handle = std::thread::spawn(move || -> Result<Option<PathBuf>, HistoryError> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            let result = (|| -> Result<Option<PathBuf>, HistoryError> {
                let dialog: IFileSaveDialog =
                    CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| HistoryError::new("dialog_error", format!("Could not open save dialog: {e}")))?;
                let opts = dialog.GetOptions().map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                dialog
                    .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)
                    .map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                let title: Vec<u16> = "Export Soul-SG Listening History\0".encode_utf16().collect();
                let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
                let fname: Vec<u16> = if is_csv {
                    "soulsg-history.csv\0".encode_utf16().collect()
                } else {
                    "soulsg-history.json\0".encode_utf16().collect()
                };
                let _ = dialog.SetFileName(PCWSTR(fname.as_ptr()));
                let ext: Vec<u16> = if is_csv { "csv\0".encode_utf16().collect() } else { "json\0".encode_utf16().collect() };
                let _ = dialog.SetDefaultExtension(PCWSTR(ext.as_ptr()));
                let label: Vec<u16> = if is_csv {
                    "CSV File (*.csv)\0".encode_utf16().collect()
                } else {
                    "JSON File (*.json)\0".encode_utf16().collect()
                };
                let spec: Vec<u16> = if is_csv { "*.csv\0".encode_utf16().collect() } else { "*.json\0".encode_utf16().collect() };
                let filters = [COMDLG_FILTERSPEC {
                    pszName: PCWSTR(label.as_ptr()),
                    pszSpec: PCWSTR(spec.as_ptr()),
                }];
                let _ = dialog.SetFileTypes(&filters);
                match dialog.Show(None) {
                    Ok(()) => {
                        let item = dialog.GetResult().map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                        let mut len = 0usize;
                        while *pwstr.0.add(len) != 0 {
                            len += 1;
                        }
                        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(pwstr.0, len));
                        CoTaskMemFree(Some(pwstr.0 as *const _));
                        Ok(Some(PathBuf::from(path)))
                    }
                    Err(_) => Ok(None),
                }
            })();
            if should_uninit {
                CoUninitialize();
            }
            result
        }
    });
    handle
        .join()
        .map_err(|_| HistoryError::new("dialog_error", "Save dialog thread panicked"))?
}

#[cfg(windows)]
pub fn pick_import_path_native() -> Result<Option<PathBuf>, HistoryError> {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
    };

    let handle = std::thread::spawn(move || -> Result<Option<PathBuf>, HistoryError> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            let result = (|| -> Result<Option<PathBuf>, HistoryError> {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| HistoryError::new("dialog_error", format!("Could not open file picker: {e}")))?;
                let opts = dialog.GetOptions().map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                dialog
                    .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST)
                    .map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                let title: Vec<u16> = "Import Soul-SG Listening History\0".encode_utf16().collect();
                let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
                let l1: Vec<u16> = "History Files (*.json;*.csv)\0".encode_utf16().collect();
                let s1: Vec<u16> = "*.json;*.csv\0".encode_utf16().collect();
                let filters = [COMDLG_FILTERSPEC {
                    pszName: PCWSTR(l1.as_ptr()),
                    pszSpec: PCWSTR(s1.as_ptr()),
                }];
                let _ = dialog.SetFileTypes(&filters);
                match dialog.Show(None) {
                    Ok(()) => {
                        let item = dialog.GetResult().map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| HistoryError::new("dialog_error", e.to_string()))?;
                        let mut len = 0usize;
                        while *pwstr.0.add(len) != 0 {
                            len += 1;
                        }
                        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(pwstr.0, len));
                        CoTaskMemFree(Some(pwstr.0 as *const _));
                        Ok(Some(PathBuf::from(path)))
                    }
                    Err(_) => Ok(None),
                }
            })();
            if should_uninit {
                CoUninitialize();
            }
            result
        }
    });
    handle
        .join()
        .map_err(|_| HistoryError::new("dialog_error", "Open dialog thread panicked"))?
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("soulsg-history-test-{tag}-{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn payload(id: &str, title: &str, listened_ms: u64, duration_ms: u64, pos_ms: u64, completed: bool) -> HistoryRecordPayload {
        HistoryRecordPayload {
            track_id: id.into(),
            video_id: id.into(),
            title: title.into(),
            artist: "Test Artist".into(),
            artists: vec![HistoryArtistRef { name: "Test Artist".into(), id: None }],
            album_name: Some("Test Album".into()),
            album_id: None,
            thumbnail: Some("https://lh3.googleusercontent.com/cover".into()),
            item_kind: "song".into(),
            position_ms: pos_ms,
            duration_ms,
            listened_ms,
            completed,
            source: "search".into(),
            source_id: None,
            genre: Some("Pop".into()),
        }
    }

    #[test]
    fn enforces_30s_or_50pct_threshold_and_skips() {
        assert!(!qualifies_as_play(10_000, 200_000)); // 10s of 200s -> skip
        assert!(!qualifies_as_play(29_999, 200_000)); // just under 30s -> skip
        assert!(qualifies_as_play(30_000, 200_000));  // 30s -> play
        assert!(qualifies_as_play(20_000, 40_000));   // 50% of 40s -> play
        assert!(!qualifies_as_play(19_999, 40_000));  // < 50% of 40s -> skip
    }

    #[test]
    fn deduplicates_records_tracks_play_events_and_handles_soft_delete_undo() {
        let dir = temp_dir("dedupe");
        let db = HistoryDb::open(&dir, dir.clone()).unwrap();

        // Skipped track not recorded
        let skip = db.record_play(payload("skip1", "Skipped", 5_000, 180_000, 5_000, false)).unwrap();
        assert!(!skip.recorded);

        // Record play twice -> single deduped row with play_count=2, two play_events
        let r1 = db.record_play(payload("vid1", "Song One", 35_000, 200_000, 45_000, false)).unwrap();
        assert!(r1.recorded);
        let r2 = db.record_play(payload("vid1", "Song One", 40_000, 200_000, 120_000, false)).unwrap();
        assert!(r2.recorded);
        assert_eq!(r1.entry_id, r2.entry_id);

        let page = db.list(None, Some(30), None, None).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].play_count, 2);
        assert_eq!(page.items[0].listened_ms, 75_000);
        assert_eq!(page.items[0].position_ms, 120_000);

        // Resume point logic
        let rp = db.get_resume_point("vid1").unwrap().unwrap();
        assert!(rp.should_resume);
        assert_eq!(rp.position_ms, 120_000);

        // Soft delete + undo restore
        let id = page.items[0].id;
        assert_eq!(db.remove_soft(&[id]).unwrap(), 1);
        assert_eq!(db.list(None, Some(30), None, None).unwrap().items.len(), 0);
        assert_eq!(db.undo_remove(&[id]).unwrap(), 1);
        assert_eq!(db.list(None, Some(30), None, None).unwrap().items.len(), 1);

        // Private Mode blocks recording
        db.set_private_mode(true).unwrap();
        let priv_res = db.record_play(payload("vid2", "Secret Song", 40_000, 180_000, 40_000, false)).unwrap();
        assert!(!priv_res.recorded);
        assert_eq!(priv_res.reason.as_deref(), Some("private_mode"));
        db.set_private_mode(false).unwrap();

        // Missing local file flagged unavailable without deleting row
        db.record_play(payload("disk:missing.m4a", "Moved Track", 35_000, 120_000, 35_000, false)).unwrap();
        let list2 = db.list(None, Some(30), None, None).unwrap();
        let missing = list2.items.iter().find(|i| i.video_id == "disk:missing.m4a").unwrap();
        assert!(missing.unavailable);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_cleanup_and_cursor_pagination() {
        let dir = temp_dir("cleanup");
        let db = HistoryDb::open(&dir, dir.clone()).unwrap();
        for i in 0..5 {
            db.record_play(payload(&format!("t{i}"), &format!("Track {i}"), 35_000, 200_000, 35_000, true)).unwrap();
        }
        // Page size 2 -> 3 pages, no duplicates
        let p1 = db.list(None, Some(2), None, None).unwrap();
        assert_eq!(p1.items.len(), 2);
        assert!(p1.has_more);
        let p2 = db.list(p1.next_cursor, Some(2), None, None).unwrap();
        assert_eq!(p2.items.len(), 2);
        assert!(p2.has_more);
        let p3 = db.list(p2.next_cursor, Some(2), None, None).unwrap();
        assert_eq!(p3.items.len(), 1);
        assert!(!p3.has_more);

        // Make t0 100 days old and run 90-day cleanup
        {
            let conn = db.conn.lock().unwrap();
            let old_ts = now_ms() - 100 * 86_400_000;
            conn.exec(&format!("UPDATE history_entries SET played_at = {old_ts} WHERE track_id = 't0';")).unwrap();
        }
        db.set_auto_cleanup_days(90).unwrap();
        assert_eq!(db.run_auto_cleanup().unwrap(), 1);
        assert_eq!(db.list(None, Some(30), None, None).unwrap().items.len(), 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_escaping_filter_counts_and_continue_listening() {
        let dir = temp_dir("phase2");
        let db = HistoryDb::open(&dir, dir.clone()).unwrap();

        let mut p1 = payload("s1", "100% Pure Love", 45_000, 200_000, 60_000, false);
        p1.album_name = Some("Midnight".into());
        p1.source = "playlist".into();
        p1.source_id = Some("local:1".into());
        db.record_play(p1).unwrap();

        let mut p2 = payload("s2", "Pure Magic", 45_000, 200_000, 195_000, false); // within 10s of end
        p2.album_name = Some("Daybreak".into());
        p2.artist = "Second Artist".into();
        db.record_play(p2).unwrap();

        let mut p3 = payload("s3", "Done Track", 45_000, 200_000, 200_000, true); // completed
        p3.album_name = None;
        db.record_play(p3).unwrap();

        let mut p4 = payload("disk:gone.m4a", "Gone Local", 45_000, 200_000, 50_000, false); // missing file
        p4.album_name = None;
        db.record_play(p4).unwrap();

        // Literal % search matches only "100% Pure Love"
        let pct_page = db.list(None, Some(30), None, Some("100%")).unwrap();
        assert_eq!(pct_page.items.len(), 1);
        assert_eq!(pct_page.total_count, 1);
        assert_eq!(pct_page.items[0].video_id, "s1");

        // Filter counts match SQL accurately
        let counts = db.get_filter_counts(None).unwrap();
        assert_eq!(counts.all, 4);
        assert_eq!(counts.songs, 4);
        assert_eq!(counts.albums, 2);
        assert_eq!(counts.artists, 2);
        assert_eq!(counts.playlists, 1);

        // Continue listening skips missing disk: file, completed s3, and near-end s2 -> returns s1!
        let cont = db.get_continue_listening().unwrap().unwrap();
        assert_eq!(cont.video_id, "s1");

        // When s1 is marked completed -> None
        db.save_position("s1", 200_000, 200_000, true, 0).unwrap();
        assert!(db.get_continue_listening().unwrap().is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn phase4_lifetime_time_idempotent_short_listens_stats_and_export_import() {
        let dir = temp_dir("phase4");
        let db = HistoryDb::open(&dir, dir.clone()).unwrap();

        // Short listen (12s) increases lifetime total & daily bucket WITHOUT creating a history_entries row!
        let s1 = db.update_listening_session("sess-1", "short-1", "2026-12-21", 12_000, true).unwrap();
        assert!(s1.recorded);
        assert_eq!(s1.delta_ms, 12_000);
        assert_eq!(s1.total_listened_ms, 12_000);
        assert_eq!(db.list(None, Some(30), None, None).unwrap().total_count, 0);

        // Retrying the same cumulative value does NOT double-count!
        let dup = db.update_listening_session("sess-1", "short-1", "2026-12-21", 12_000, true).unwrap();
        assert!(!dup.recorded);
        assert_eq!(dup.delta_ms, 0);
        assert_eq!(dup.total_listened_ms, 12_000);

        // Incremental flush adds only the delta (45_000 - 10_000 = 35_000)
        let a = db.update_listening_session("sess-2", "song-a", "2026-12-20", 10_000, false).unwrap();
        let b = db.update_listening_session("sess-2", "song-a", "2026-12-20", 45_000, true).unwrap();
        assert_eq!(a.delta_ms, 10_000);
        assert_eq!(b.delta_ms, 35_000);
        assert_eq!(b.total_listened_ms, 57_000);

        // Private Mode blocks lifetime accumulation independently in backend
        db.set_private_mode(true).unwrap();
        let priv_s = db.update_listening_session("sess-3", "song-priv", "2026-12-21", 60_000, true).unwrap();
        assert!(!priv_s.recorded);
        assert_eq!(priv_s.total_listened_ms, 57_000);
        db.set_private_mode(false).unwrap();

        // Qualifying play creates stats
        db.record_play(payload("song-a", "Alpha", 45_000, 180_000, 45_000, false)).unwrap();
        let stats = db.get_stats("7d", "2026-12-21").unwrap();
        assert_eq!(stats.lifetime_listened_ms, 57_000);
        assert_eq!(stats.period_listened_ms, 57_000);
        assert_eq!(stats.daily_streak, 2); // 2026-12-20 + 2026-12-21
        assert_eq!(stats.daily_series.len(), 7);
        assert_eq!(stats.qualifying_plays, 1);
        assert_eq!(stats.top_tracks[0].title, "Alpha");
        assert_eq!(stats.most_played_artist.as_deref(), Some("Test Artist"));

        // Auto-cleanup deletes old timeline entries while PRESERVING lifetime total!
        {
            let conn = db.conn.lock().unwrap();
            let old_ts = now_ms() - 120 * 86_400_000;
            conn.exec(&format!("UPDATE history_entries SET played_at = {old_ts}; UPDATE play_events SET played_at = {old_ts};")).unwrap();
        }
        db.set_auto_cleanup_days(90).unwrap();
        assert_eq!(db.run_auto_cleanup().unwrap(), 1);
        assert_eq!(db.list(None, Some(30), None, None).unwrap().total_count, 0);
        assert_eq!(db.get_lifetime_total_ms().unwrap(), 57_000);

        // Export JSON + merge import is idempotent (no double-count of lifetime total!)
        db.record_play(payload("song-b", "Beta", 35_000, 180_000, 35_000, true)).unwrap();
        let json_path = dir.join("export.json");
        let csv_path = dir.join("export.csv");
        db.export_to_path(&json_path, "json").unwrap();
        db.export_to_path(&csv_path, "csv").unwrap();
        let preview = db.preview_import_path(&json_path).unwrap();
        assert_eq!(preview.entry_count, 1);
        assert_eq!(preview.duplicate_entries, 1);
        let merged = db.commit_import_path(&json_path, false).unwrap();
        assert_eq!(merged.imported_entries, 0);
        assert_eq!(merged.skipped_duplicates, 1);
        assert_eq!(merged.lifetime_listened_ms, 57_000);

        // Invalid JSON rejected safely
        let bad_path = dir.join("bad.json");
        fs::write(&bad_path, "{ not valid json").unwrap();
        assert!(db.preview_import_path(&bad_path).is_err());

        // Clear all preserving vs resetting lifetime total
        db.clear_all(false).unwrap();
        assert_eq!(db.get_lifetime_total_ms().unwrap(), 57_000);
        db.clear_all(true).unwrap();
        assert_eq!(db.get_lifetime_total_ms().unwrap(), 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
