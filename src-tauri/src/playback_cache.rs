// Soul-SG V1-11-R-SG — Persistent Rust-Managed Playback Cache & Drive Discovery
// Completely separate from Offline Downloads (Downloads\Soul-SG).
//   - Fixed cache-size limit range: 500 MB – 5 GB (step 100 MB, default 1 GB).
//   - Atomic manifest updates (<cache_dir>\manifest.json) and config (<app_data>\cache-config.json).
//   - Chunked temp-file writes (.part) -> flush -> sync_all -> close -> audio validation -> rename.
//   - LRU eviction protects actively playing and in-flight tracks.
//   - Safe cache folder migration verifies byte-for-byte before switching config or cleaning old dir.
//   - Drive discovery uses Win32 APIs (no hardcoded drive letters).

use crate::downloads::{audio_mime_for_ext, detect_audio_ext_from_header, validate_audio_magic};
use crate::lyrics::IpFamily;
use crate::ytmusic::{is_allowed_yt_url, pooled_yt_client};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MB_BYTES: u64 = 1_000_000;
pub const CACHE_MIN_LIMIT_MB: u64 = 500;
pub const CACHE_MAX_LIMIT_MB: u64 = 5_000;
pub const CACHE_STEP_MB: u64 = 100;
pub const CACHE_DEFAULT_LIMIT_MB: u64 = 1_000;
const MIN_FREE_SPACE_BYTES: u64 = 100 * MB_BYTES;
const MIGRATION_FREE_BUFFER_BYTES: u64 = 50 * MB_BYTES;
const COPY_BUF_BYTES: usize = 256 * 1024;
const ALLOWED_CACHE_EXTS: &[&str] = &["m4a", "webm", "opus", "ogg", "mp3", "flac", "wav", "aac", "mp4"];

static CACHE_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn clamp_limit_mb(mb: u64) -> u64 {
    mb.clamp(CACHE_MIN_LIMIT_MB, CACHE_MAX_LIMIT_MB)
}

pub fn limit_bytes_for_mb(mb: u64) -> u64 {
    clamp_limit_mb(mb).saturating_mul(MB_BYTES)
}

fn sanitize_track_id(track_id: &str) -> Result<String, String> {
    let trimmed = track_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("Invalid cache track ID".into());
    }
    let clean: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        return Err("Invalid cache track ID".into());
    }
    Ok(clean)
}

fn normalize_ext(ext: &str) -> String {
    ext.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn drive_root_of(path: &Path) -> Option<String> {
    let s = path.to_string_lossy();
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some(format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()));
    }
    None
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let base = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        base.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
    };
    let na = norm(a);
    let nb = norm(b);
    if na == nb {
        return true;
    }
    let sep_a = format!("{na}\\");
    let sep_b = format!("{nb}\\");
    na.starts_with(&sep_b) || nb.starts_with(&sep_a)
}

fn verify_files_equal(src: &Path, dst: &Path) -> Result<u64, String> {
    let mut fs_src = File::open(src).map_err(|e| format!("open source failed: {e}"))?;
    let mut fs_dst = File::open(dst).map_err(|e| format!("open copy failed: {e}"))?;
    let len_src = fs_src.metadata().map_err(|e| e.to_string())?.len();
    let len_dst = fs_dst.metadata().map_err(|e| e.to_string())?.len();
    if len_src != len_dst {
        return Err(format!("size mismatch: source {len_src} B vs copy {len_dst} B"));
    }
    let mut buf_a = vec![0u8; COPY_BUF_BYTES];
    let mut buf_b = vec![0u8; COPY_BUF_BYTES];
    loop {
        let n_a = fs_src.read(&mut buf_a).map_err(|e| e.to_string())?;
        if n_a == 0 {
            break;
        }
        let mut read_b = 0usize;
        while read_b < n_a {
            let k = fs_dst.read(&mut buf_b[read_b..n_a]).map_err(|e| e.to_string())?;
            if k == 0 {
                return Err("unexpected EOF while verifying copy".into());
            }
            read_b += k;
        }
        if buf_a[..n_a] != buf_b[..n_a] {
            return Err("byte verification mismatch after copy".into());
        }
    }
    Ok(len_src)
}

pub fn copy_file_verified(src: &Path, dst: &Path) -> Result<u64, String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let tmp = dst.with_extension(format!(
        "{}.{}.part",
        dst.extension().and_then(|e| e.to_str()).unwrap_or("tmp"),
        CACHE_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut reader = File::open(src).map_err(|e| format!("open source failed: {e}"))?;
        let mut writer = File::create(&tmp).map_err(|e| format!("create temp copy failed: {e}"))?;
        let mut buf = vec![0u8; COPY_BUF_BYTES];
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("read failed: {e}"))?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("write failed: {e}"))?;
        }
        writer
            .flush()
            .and_then(|_| writer.sync_all())
            .map_err(|e| format!("flush/sync failed: {e}"))?;
    }
    if let Err(e) = verify_files_equal(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    fs::rename(&tmp, dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename failed: {e}")
    })?;
    Ok(fs::metadata(dst).map(|m| m.len()).unwrap_or(0))
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let data = serde_json::to_vec_pretty(value).map_err(|e| format!("serialize failed: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = File::create(&tmp).map_err(|e| format!("create tmp failed: {e}"))?;
        f.write_all(&data)
            .and_then(|_| f.flush())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("write/sync tmp failed: {e}"))?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename tmp failed: {e}")
    })?;
    Ok(())
}

fn probe_writable(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| {
        format!("Cannot access or create folder ({e}). Check permissions or choose another location.")
    })?;
    let probe = dir.join(format!(
        ".soulsg-cache-probe-{}-{}.tmp",
        std::process::id(),
        CACHE_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut f = File::create(&probe).map_err(|e| {
            format!("Folder is not writable ({e}). Choose a writable drive or folder.")
        })?;
        f.write_all(b"ok")
            .and_then(|_| f.flush())
            .map_err(|e| format!("Write test failed ({e})."))?;
    }
    let _ = fs::remove_file(&probe);
    Ok(())
}

// ---- Win32 Drive Enumeration & Space Query ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInfo {
    pub root: String,
    pub label: String,
    pub file_system: String,
    pub drive_type: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub writable: bool,
    pub suggested_path: String,
}

#[cfg(windows)]
pub fn disk_space_for(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut probe = path.to_path_buf();
    while !probe.exists() {
        let Some(parent) = probe.parent() else {
            break;
        };
        if parent == probe {
            break;
        }
        probe = parent.to_path_buf();
    }
    let target = if probe.as_os_str().is_empty() {
        path
    } else {
        probe.as_path()
    };
    let wide: Vec<u16> = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            Some(&mut total),
            Some(&mut total_free),
        )
    };
    if ok.is_ok() && total > 0 {
        Some((total, free_avail))
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn disk_space_for(_path: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(windows)]
pub fn list_drives() -> Vec<DriveInfo> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;
    const DRIVE_RAMDISK: u32 = 6;

    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for i in 0..26u32 {
        if (mask & (1 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root_str = format!("{letter}:\\");
        let wide: Vec<u16> = OsString::from(&root_str)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        let drive_type = match dtype {
            DRIVE_FIXED => "Fixed",
            DRIVE_REMOVABLE => "Removable",
            DRIVE_REMOTE => "Network",
            DRIVE_RAMDISK => "RAM Disk",
            DRIVE_CDROM => continue, // Skip empty/read-only optical drives
            _ => "Other",
        };

        let mut label_buf = [0u16; 260];
        let mut fs_buf = [0u16; 64];
        let mut serial = 0u32;
        let mut max_comp = 0u32;
        let mut flags = 0u32;
        let vol_ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                Some(&mut label_buf),
                Some(&mut serial),
                Some(&mut max_comp),
                Some(&mut flags),
                Some(&mut fs_buf),
            )
        }
        .is_ok();
        if !vol_ok {
            continue;
        }
        let label = OsString::from_wide(
            &label_buf[..label_buf.iter().position(|&c| c == 0).unwrap_or(0)],
        )
        .to_string_lossy()
        .to_string();
        let file_system =
            OsString::from_wide(&fs_buf[..fs_buf.iter().position(|&c| c == 0).unwrap_or(0)])
                .to_string_lossy()
                .to_string();

        let Some((total_bytes, free_bytes)) = disk_space_for(Path::new(&root_str)) else {
            continue;
        };

        // FILE_READ_ONLY_VOLUME = 0x00080000
        let readonly_flag = (flags & 0x0008_0000) != 0;
        let writable = !readonly_flag && free_bytes > 0;
        drives.push(DriveInfo {
            root: root_str.clone(),
            label,
            file_system,
            drive_type: drive_type.to_string(),
            total_bytes,
            free_bytes,
            writable,
            suggested_path: format!("{root_str}Soul-SG-Cache"),
        });
    }
    drives
}

#[cfg(not(windows))]
pub fn list_drives() -> Vec<DriveInfo> {
    Vec::new()
}

/// Opens the native Windows folder picker (`IFileOpenDialog` with `FOS_PICKFOLDERS`).
#[cfg(windows)]
pub fn pick_folder_native_with_title(
    initial_dir: Option<&str>,
    dialog_title: &str,
) -> Result<Option<String>, String> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, IShellItem, SIGDN_FILESYSPATH,
    };

    let init_owned = initial_dir.map(|s| s.to_string());
    let title_owned = dialog_title.to_string();
    let handle = std::thread::spawn(move || -> Result<Option<String>, String> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            let result = (|| -> Result<Option<String>, String> {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| format!("Could not open folder picker: {e}"))?;
                let opts = dialog.GetOptions().map_err(|e| e.to_string())?;
                dialog
                    .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                    .map_err(|e| e.to_string())?;
                let title: Vec<u16> = title_owned
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
                if let Some(ref init) = init_owned {
                    let wide: Vec<u16> = std::ffi::OsStr::new(init)
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .collect();
                    if let Ok(item) =
                        SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                    {
                        let _ = dialog.SetFolder(&item);
                    }
                }
                match dialog.Show(None) {
                    Ok(()) => {
                        let item = dialog.GetResult().map_err(|e| e.to_string())?;
                        let pwstr = item
                            .GetDisplayName(SIGDN_FILESYSPATH)
                            .map_err(|e| e.to_string())?;
                        let mut len = 0usize;
                        while *pwstr.0.add(len) != 0 {
                            len += 1;
                        }
                        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(
                            pwstr.0, len,
                        ))
                        .to_string_lossy()
                        .to_string();
                        CoTaskMemFree(Some(pwstr.0 as *const _));
                        Ok(Some(path))
                    }
                    Err(_) => Ok(None), // User cancelled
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
        .map_err(|_| "Folder picker thread panicked".to_string())?
}

#[cfg(not(windows))]
pub fn pick_folder_native_with_title(
    _initial_dir: Option<&str>,
    _dialog_title: &str,
) -> Result<Option<String>, String> {
    Ok(None)
}

pub fn pick_folder_native(initial_dir: Option<&str>) -> Result<Option<String>, String> {
    pick_folder_native_with_title(initial_dir, "Select Soul-SG Playback Cache Folder")
}

// ---- Data Models ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheConfig {
    #[serde(default)]
    pub setup_completed: bool,
    #[serde(default)]
    pub setup_dismissed: bool,
    #[serde(default)]
    pub cache_dir: Option<String>,
    #[serde(default = "default_limit_mb")]
    pub limit_mb: u64,
}

fn default_limit_mb() -> u64 {
    CACHE_DEFAULT_LIMIT_MB
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            setup_completed: false,
            setup_dismissed: false,
            cache_dir: None,
            limit_mb: CACHE_DEFAULT_LIMIT_MB,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEntry {
    pub track_id: String,
    pub file_name: String,
    pub file_size: u64,
    pub ext: String,
    pub mime: String,
    pub title: String,
    pub artist: String,
    pub created_at_ms: u64,
    pub last_accessed_ms: u64,
    pub validated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStatus {
    pub setup_completed: bool,
    pub setup_dismissed: bool,
    pub configured: bool,
    pub cache_dir: Option<String>,
    pub drive_root: Option<String>,
    pub drive_available: bool,
    pub drive_total_bytes: u64,
    pub drive_free_bytes: u64,
    pub used_bytes: u64,
    pub entry_count: usize,
    pub limit_mb: u64,
    pub min_limit_mb: u64,
    pub max_limit_mb: u64,
    pub step_mb: u64,
    pub limit_bytes: u64,
    pub low_space_warning: Option<String>,
    pub unavailable_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTrackHit {
    pub track_id: String,
    pub file_name: String,
    pub path: String,
    pub url: String,
    pub ext: String,
    pub mime: String,
    pub file_size: u64,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearCacheResult {
    pub removed_count: usize,
    pub freed_bytes: u64,
    pub skipped_active: usize,
    pub failed_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeCacheDirResult {
    pub status: CacheStatus,
    pub migrated_count: usize,
    pub migrated_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationProgress {
    pub stage: String,
    pub current: usize,
    pub total: usize,
    pub file_name: String,
}

struct ActiveCacheWrite {
    track_id: String,
    dir: PathBuf,
    temp_path: PathBuf,
    ext: String,
    mime: String,
    title: String,
    artist: String,
    file: Option<File>,
    bytes_written: u64,
}

struct InnerState {
    config: CacheConfig,
    entries: HashMap<String, CacheEntry>,
    active_tracks: HashMap<String, usize>,
    in_flight_writes: HashMap<String, ActiveCacheWrite>,
    in_flight_track_ids: HashSet<String>,
    manifest_dirty: bool,
    last_manifest_flush_ms: u64,
}

#[derive(Clone)]
pub struct PlaybackCacheManager {
    config_path: PathBuf,
    downloads_root: Arc<Mutex<PathBuf>>,
    inner: Arc<Mutex<InnerState>>,
}

pub fn cache_track_url(file_name: &str) -> String {
    let encoded = encode_uri_component(file_name);
    #[cfg(windows)]
    {
        // Tauri 2 on Windows (default http scheme) serves registered custom protocols at
        // `http://<scheme>.localhost/<path>`. Direct `<scheme>://` URLs fail in WebView2.
        format!("http://bitchord-cache.localhost/{encoded}")
    }
    #[cfg(not(windows))]
    {
        format!("bitchord-cache://track/{encoded}")
    }
}

/// Emits a structured playback/cache diagnostic line matching the required event vocabulary.
/// Never logs cookies, credentials, or authorization headers.
pub fn log_cache_diag(event: &str, track_id: &str, detail: &str) {
    let tid = if track_id.trim().is_empty() { "-" } else { track_id.trim() };
    if detail.is_empty() {
        eprintln!("[playback-diag] {event} track={tid}");
    } else {
        eprintln!("[playback-diag] {event} track={tid} {detail}");
    }
}

impl PlaybackCacheManager {
    pub fn load(data_dir: &Path, downloads_root: &Path) -> Self {
        let config_path = data_dir.join("cache-config.json");
        let mut config = fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str::<CacheConfig>(&s).ok())
            .unwrap_or_default();

        // Always clamp legacy/edited limits strictly into [500 MB, 5 GB].
        let clamped = clamp_limit_mb(config.limit_mb);
        let needs_save = clamped != config.limit_mb;
        config.limit_mb = clamped;
        if needs_save {
            let _ = write_json_atomic(&config_path, &config);
        }

        let mut entries = HashMap::new();
        if let Some(ref dir_str) = config.cache_dir {
            let dir = PathBuf::from(dir_str);
            if dir.exists() {
                cleanup_abandoned_parts(&dir);
                entries = load_manifest_reconciled(&dir);
            }
        }

        let mgr = Self {
            config_path,
            downloads_root: Arc::new(Mutex::new(downloads_root.to_path_buf())),
            inner: Arc::new(Mutex::new(InnerState {
                config,
                entries,
                active_tracks: HashMap::new(),
                in_flight_writes: HashMap::new(),
                in_flight_track_ids: HashSet::new(),
                manifest_dirty: false,
                last_manifest_flush_ms: now_ms(),
            })),
        };
        let _ = mgr.enforce_limit();
        mgr
    }

    pub fn update_downloads_root(&self, new_root: &Path) {
        *self.downloads_root.lock().unwrap() = new_root.to_path_buf();
    }

    pub fn flush_manifest_if_dirty(&self) {
        let (dir_opt, snapshot) = {
            let mut guard = self.inner.lock().unwrap();
            if !guard.manifest_dirty {
                return;
            }
            let Some(ref dir_str) = guard.config.cache_dir else {
                guard.manifest_dirty = false;
                return;
            };
            let dir = PathBuf::from(dir_str);
            if !dir.exists() {
                return;
            }
            guard.manifest_dirty = false;
            guard.last_manifest_flush_ms = now_ms();
            let list: Vec<CacheEntry> = guard.entries.values().cloned().collect();
            (Some(dir), list)
        };
        if let Some(dir) = dir_opt {
            let mut list = snapshot;
            list.sort_by_key(|e| e.created_at_ms);
            let manifest_path = dir.join("manifest.json");
            match write_json_atomic(&manifest_path, &list) {
                Ok(()) => log_cache_diag(
                    "cache_manifest_saved",
                    "-",
                    &format!("count={} path={}", list.len(), manifest_path.display()),
                ),
                Err(e) => log_cache_diag(
                    "cache_write_failed",
                    "-",
                    &format!("manifest_save_failed={e} path={}", manifest_path.display()),
                ),
            }
        }
    }

    pub fn config_snapshot(&self) -> CacheConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn cache_dir(&self) -> Option<PathBuf> {
        self.inner
            .lock()
            .unwrap()
            .config
            .cache_dir
            .as_ref()
            .map(PathBuf::from)
    }

    pub fn status(&self) -> CacheStatus {
        let guard = self.inner.lock().unwrap();
        let cfg = &guard.config;
        let limit_mb = clamp_limit_mb(cfg.limit_mb);
        let limit_bytes = limit_bytes_for_mb(limit_mb);
        let used_bytes: u64 = guard.entries.values().map(|e| e.file_size).sum();
        let entry_count = guard.entries.len();

        let (drive_root, drive_available, drive_total_bytes, drive_free_bytes, unavailable_warning, low_space_warning) =
            if let Some(ref dir_str) = cfg.cache_dir {
                let p = Path::new(dir_str);
                let root = drive_root_of(p);
                if p.exists() || root.as_ref().is_some_and(|r| Path::new(r).exists()) {
                    if let Some((total, free)) = disk_space_for(p) {
                        let low = if free < limit_bytes.saturating_sub(used_bytes) {
                            Some(format!(
                                "Selected drive ({}) has less free space than your configured cache limit. New cache writes will pause if space gets low.",
                                root.clone().unwrap_or_else(|| dir_str.clone())
                            ))
                        } else {
                            None
                        };
                        (root, true, total, free, None, low)
                    } else {
                        (
                            root.clone(),
                            false,
                            0,
                            0,
                            Some(format!(
                                "The configured cache folder ({dir_str}) is currently unavailable. Streaming continues normally without cache."
                            )),
                            None,
                        )
                    }
                } else {
                    (
                        root.clone(),
                        false,
                        0,
                        0,
                        Some(format!(
                            "The configured cache drive ({}) is disconnected or unavailable. Choose another folder or reconnect the drive — Soul-SG will not silently switch to C:.",
                            root.unwrap_or_else(|| dir_str.clone())
                        )),
                        None,
                    )
                }
            } else {
                (None, false, 0, 0, None, None)
            };

        CacheStatus {
            setup_completed: cfg.setup_completed,
            setup_dismissed: cfg.setup_dismissed,
            configured: cfg.cache_dir.is_some(),
            cache_dir: cfg.cache_dir.clone(),
            drive_root,
            drive_available,
            drive_total_bytes,
            drive_free_bytes,
            used_bytes,
            entry_count,
            limit_mb,
            min_limit_mb: CACHE_MIN_LIMIT_MB,
            max_limit_mb: CACHE_MAX_LIMIT_MB,
            step_mb: CACHE_STEP_MB,
            limit_bytes,
            low_space_warning,
            unavailable_warning,
        }
    }

    pub fn dismiss_setup(&self) -> CacheStatus {
        {
            let mut guard = self.inner.lock().unwrap();
            guard.config.setup_dismissed = true;
            let _ = write_json_atomic(&self.config_path, &guard.config);
        }
        self.status()
    }

    pub fn validate_candidate_dir(&self, raw_dir: &str) -> Result<PathBuf, String> {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() {
            return Err("Choose a cache folder path first.".into());
        }
        let mut p = PathBuf::from(trimmed);
        if !p.is_absolute() {
            return Err("Cache folder path must be an absolute path.".into());
        }
        // If user selected a bare drive root like `G:\`, automatically use `G:\Soul-SG-Cache`.
        if let Some(root) = drive_root_of(&p) {
            let norm_p = p.to_string_lossy().to_ascii_uppercase();
            let norm_r = root.to_ascii_uppercase();
            if norm_p.trim_end_matches('\\') == norm_r.trim_end_matches('\\') {
                p = PathBuf::from(format!("{root}Soul-SG-Cache"));
            }
        }
        let dl_root = self.downloads_root.lock().unwrap().clone();
        if paths_overlap(&p, &dl_root) {
            return Err(
                "Playback Cache must be stored separately from Offline Downloads."
                    .into(),
            );
        }
        probe_writable(&p)?;
        if let Some((_total, free)) = disk_space_for(&p) {
            if free < MIN_FREE_SPACE_BYTES {
                return Err(format!(
                    "Selected drive only has {} MB free. Choose a location with at least 100 MB free.",
                    free / MB_BYTES
                ));
            }
        }
        Ok(p)
    }

    /// Configures the cache directory (first-time setup or initial selection) or
    /// safely migrates existing valid cached entries to a new directory.
    pub fn set_or_migrate_cache_dir<F>(
        &self,
        raw_dir: &str,
        mut on_progress: F,
    ) -> Result<ChangeCacheDirResult, String>
    where
        F: FnMut(MigrationProgress),
    {
        let target_dir = self.validate_candidate_dir(raw_dir)?;

        let (old_dir_opt, old_entries, limit_mb) = {
            let guard = self.inner.lock().unwrap();
            let old = guard.config.cache_dir.as_ref().map(PathBuf::from);
            let entries: Vec<CacheEntry> = guard.entries.values().cloned().collect();
            (old, entries, clamp_limit_mb(guard.config.limit_mb))
        };

        // Selecting the exact same directory simply confirms setup.
        if let Some(ref old_dir) = old_dir_opt {
            if paths_overlap(old_dir, &target_dir)
                && old_dir.to_string_lossy().eq_ignore_ascii_case(&target_dir.to_string_lossy())
            {
                let mut guard = self.inner.lock().unwrap();
                guard.config.setup_completed = true;
                guard.config.setup_dismissed = false;
                write_json_atomic(&self.config_path, &guard.config)?;
                drop(guard);
                return Ok(ChangeCacheDirResult {
                    status: self.status(),
                    migrated_count: 0,
                    migrated_bytes: 0,
                });
            }
        }

        // Migrate existing valid entries if an old dir exists and is accessible.
        let mut migrated_entries: HashMap<String, CacheEntry> = HashMap::new();
        let mut migrated_count = 0usize;
        let mut migrated_bytes = 0u64;

        if let Some(ref old_dir) = old_dir_opt {
            if old_dir.exists() && !old_entries.is_empty() {
                let required: u64 = old_entries.iter().map(|e| e.file_size).sum();
                if let Some((_total, free)) = disk_space_for(&target_dir) {
                    if free < required.saturating_add(MIGRATION_FREE_BUFFER_BYTES) {
                        return Err(format!(
                            "Not enough free space on the target drive to migrate {} MB of cached audio.",
                            (required / MB_BYTES).max(1)
                        ));
                    }
                }
                let total = old_entries.len();
                let mut copied_paths: Vec<PathBuf> = Vec::new();
                for (idx, entry) in old_entries.iter().enumerate() {
                    let src = old_dir.join(&entry.file_name);
                    if !src.is_file() {
                        continue;
                    }
                    on_progress(MigrationProgress {
                        stage: "migrating".into(),
                        current: idx + 1,
                        total,
                        file_name: entry.file_name.clone(),
                    });
                    let dst = target_dir.join(&entry.file_name);
                    match copy_file_verified(&src, &dst) {
                        Ok(size) => {
                            let mut next = entry.clone();
                            next.file_size = size;
                            migrated_entries.insert(next.track_id.clone(), next);
                            copied_paths.push(dst);
                            migrated_count += 1;
                            migrated_bytes = migrated_bytes.saturating_add(size);
                        }
                        Err(e) => {
                            // Roll back target copies; retain old working config & files!
                            for cp in copied_paths {
                                let _ = fs::remove_file(cp);
                            }
                            return Err(format!(
                                "Cache migration failed while copying '{}': {e}. Your previous cache folder is unchanged.",
                                entry.title
                            ));
                        }
                    }
                }
            }
        }

        // Write target manifest atomically BEFORE switching config!
        let mut manifest_list: Vec<CacheEntry> = migrated_entries.values().cloned().collect();
        manifest_list.sort_by_key(|e| e.created_at_ms);
        write_json_atomic(&target_dir.join("manifest.json"), &manifest_list)?;

        // Commit config switch ONLY after target manifest succeeded.
        {
            let mut guard = self.inner.lock().unwrap();
            guard.config.cache_dir = Some(target_dir.to_string_lossy().to_string());
            guard.config.setup_completed = true;
            guard.config.setup_dismissed = false;
            guard.config.limit_mb = limit_mb;
            write_json_atomic(&self.config_path, &guard.config)?;
            guard.entries = migrated_entries;
        }

        // Clean up old cache files ONLY after successful switch & verification.
        if let Some(old_dir) = old_dir_opt {
            if old_dir.exists() && !old_dir.to_string_lossy().eq_ignore_ascii_case(&target_dir.to_string_lossy()) {
                for entry in old_entries {
                    let _ = fs::remove_file(old_dir.join(&entry.file_name));
                }
                let _ = fs::remove_file(old_dir.join("manifest.json"));
                cleanup_abandoned_parts(&old_dir);
                let _ = fs::remove_dir(&old_dir);
            }
        }

        let _ = self.enforce_limit();
        Ok(ChangeCacheDirResult {
            status: self.status(),
            migrated_count,
            migrated_bytes,
        })
    }

    /// Sets the cache size limit strictly clamped to [500 MB, 5 GB] and immediately
    /// triggers LRU eviction if current usage exceeds the new limit.
    pub fn set_limit_mb(&self, requested_mb: u64) -> Result<CacheStatus, String> {
        let clamped = clamp_limit_mb(requested_mb);
        {
            let mut guard = self.inner.lock().unwrap();
            guard.config.limit_mb = clamped;
            write_json_atomic(&self.config_path, &guard.config)?;
        }
        self.enforce_limit()?;
        Ok(self.status())
    }

    pub fn mark_active(&self, track_id: &str, active: bool) {
        let Ok(clean) = sanitize_track_id(track_id) else {
            return;
        };
        let mut guard = self.inner.lock().unwrap();
        if active {
            *guard.active_tracks.entry(clean).or_insert(0) += 1;
        } else if let Some(count) = guard.active_tracks.get_mut(&clean) {
            if *count <= 1 {
                guard.active_tracks.remove(&clean);
            } else {
                *count -= 1;
            }
        }
    }

    /// Looks up a complete, validated cached audio file for `track_id` and updates `last_accessed_ms`
    /// in memory without blocking playback startup on a synchronous manifest fsync.
    pub fn lookup(&self, track_id: &str) -> Option<CachedTrackHit> {
        let clean = match sanitize_track_id(track_id) {
            Ok(id) => id,
            Err(_) => {
                log_cache_diag("cache_lookup_miss", track_id, "reason=invalid_track_id");
                return None;
            }
        };
        let (dir, entry, should_flush) = {
            let mut guard = self.inner.lock().unwrap();
            let Some(ref dir_str) = guard.config.cache_dir else {
                log_cache_diag("cache_lookup_miss", &clean, "reason=not_configured");
                return None;
            };
            let dir = PathBuf::from(dir_str);
            if !dir.exists() {
                log_cache_diag(
                    "cache_lookup_miss",
                    &clean,
                    &format!("reason=cache_dir_unavailable path={}", dir.display()),
                );
                return None;
            }
            let Some(entry) = guard.entries.get(&clean).cloned() else {
                log_cache_diag(
                    "cache_lookup_miss",
                    &clean,
                    &format!("reason=not_in_manifest path={}", dir.display()),
                );
                return None;
            };
            let full = dir.join(&entry.file_name);
            let meta = fs::metadata(&full).ok();
            let invalid_reason = if !entry.validated {
                Some("entry_not_validated".to_string())
            } else {
                match meta.as_ref() {
                    None => Some("file_missing".to_string()),
                    Some(m) if !m.is_file() => Some("not_a_file".to_string()),
                    Some(m) if m.len() < 12 => Some(format!("file_too_small:{}B", m.len())),
                    Some(m) if m.len() != entry.file_size => {
                        Some(format!("size_mismatch:disk={}B,manifest={}B", m.len(), entry.file_size))
                    }
                    Some(_) => validate_audio_magic(&full, &entry.ext)
                        .err()
                        .map(|e| format!("magic_invalid:{e}")),
                }
            };
            if let Some(reason) = invalid_reason {
                guard.entries.remove(&clean);
                let _ = fs::remove_file(&full);
                guard.manifest_dirty = true;
                persist_manifest_locked(&dir, &guard.entries);
                guard.manifest_dirty = false;
                guard.last_manifest_flush_ms = now_ms();
                log_cache_diag(
                    "cache_lookup_miss",
                    &clean,
                    &format!("reason={reason} path={}", full.display()),
                );
                log_cache_diag("cache_write_failed", &clean, "corrupt_or_missing_entry_evicted");
                return None;
            }
            let ts = now_ms();
            if let Some(mut_entry) = guard.entries.get_mut(&clean) {
                mut_entry.last_accessed_ms = ts;
            }
            guard.manifest_dirty = true;
            // Flush LRU timestamps at most every 30s in the background, never blocking the hit path.
            let should_flush = ts.saturating_sub(guard.last_manifest_flush_ms) >= 30_000;
            if should_flush {
                guard.last_manifest_flush_ms = ts;
            }
            (dir, entry, should_flush)
        };
        if should_flush {
            let mgr = self.clone();
            std::thread::spawn(move || mgr.flush_manifest_if_dirty());
        }
        let full = dir.join(&entry.file_name);
        let url = cache_track_url(&entry.file_name);
        log_cache_diag(
            "cache_lookup_hit",
            &entry.track_id,
            &format!("size={}B ext={} path={} url={url}", entry.file_size, entry.ext, full.display()),
        );
        log_cache_diag(
            "playback_cache_hit",
            &entry.track_id,
            &format!("size={}B ext={} path={}", entry.file_size, entry.ext, full.display()),
        );
        Some(CachedTrackHit {
            track_id: entry.track_id,
            file_name: entry.file_name.clone(),
            path: full.to_string_lossy().to_string(),
            url,
            ext: entry.ext,
            mime: entry.mime,
            file_size: entry.file_size,
            title: entry.title,
            artist: entry.artist,
        })
    }

    /// Streams a resolved `googlevideo.com` audio URL directly into the playback cache on disk
    /// using the shared connection-pooled HTTP client (no duplicate `/player` call, no base64 IPC).
    pub async fn cache_from_url(
        &self,
        track_id: &str,
        raw_url: &str,
        ext_hint: &str,
        title: &str,
        artist: &str,
        expected_bytes: Option<u64>,
        family: IpFamily,
    ) -> Result<Option<CacheEntry>, String> {
        let clean_id = sanitize_track_id(track_id)?;
        let parsed = url::Url::parse(raw_url).map_err(|_| "Invalid cache URL".to_string())?;
        if !is_allowed_yt_url(&parsed, "GET") {
            log_cache_diag("cache_write_failed", &clean_id, "disallowed_url");
            return Err("Cache URL is not on the allowed YouTube media list".into());
        }
        let initial_ext = {
            let e = normalize_ext(ext_hint);
            if ALLOWED_CACHE_EXTS.contains(&e.as_str()) {
                e
            } else {
                "m4a".to_string()
            }
        };

        // Atomically reserve in_flight slot.
        let (dir, temp_path, limit_bytes) = {
            let mut guard = self.inner.lock().unwrap();
            let Some(ref dir_str) = guard.config.cache_dir else {
                return Ok(None);
            };
            let dir = PathBuf::from(dir_str);
            if !dir.exists() {
                log_cache_diag("cache_write_failed", &clean_id, "cache_dir_unavailable");
                return Ok(None);
            }
            let limit_bytes = limit_bytes_for_mb(guard.config.limit_mb);
            if let Some(exp) = expected_bytes {
                if exp == 0 || exp > limit_bytes {
                    return Ok(None);
                }
            }
            if let Some((_total, free)) = disk_space_for(&dir) {
                let need = expected_bytes.unwrap_or(0).saturating_add(MIN_FREE_SPACE_BYTES);
                if free < need {
                    log_cache_diag("cache_write_failed", &clean_id, "insufficient_free_space");
                    return Ok(None);
                }
            }
            if guard.entries.contains_key(&clean_id) || guard.in_flight_track_ids.contains(&clean_id)
            {
                return Ok(None);
            }
            let sid = format!("u-{}-{}", std::process::id(), CACHE_SEQ.fetch_add(1, Ordering::Relaxed));
            let temp_path = dir.join(format!("{clean_id}.{sid}.part"));
            guard.in_flight_track_ids.insert(clean_id.clone());
            (dir, temp_path, limit_bytes)
        };

        struct InFlightGuard {
            mgr: PlaybackCacheManager,
            track_id: String,
            temp_path: PathBuf,
            keep_temp: bool,
        }
        impl Drop for InFlightGuard {
            fn drop(&mut self) {
                self.mgr
                    .inner
                    .lock()
                    .unwrap()
                    .in_flight_track_ids
                    .remove(&self.track_id);
                if !self.keep_temp {
                    let _ = fs::remove_file(&self.temp_path);
                }
            }
        }
        let mut inflight = InFlightGuard {
            mgr: self.clone(),
            track_id: clean_id.clone(),
            temp_path: temp_path.clone(),
            keep_temp: false,
        };

        log_cache_diag(
            "cache_write_started",
            &clean_id,
            &format!(
                "source=direct_url ext={initial_ext} expected={}B path={}",
                expected_bytes.unwrap_or(0),
                temp_path.display()
            ),
        );

        let is_visionos = parsed
            .query_pairs()
            .any(|(k, v)| k == "c" && v.eq_ignore_ascii_case("VISIONOS"));
        let client = pooled_yt_client(family).map_err(|e| {
            log_cache_diag("cache_write_failed", &clean_id, &e.message);
            e.message
        })?;

        let mut file = File::create(&temp_path).map_err(|e| {
            let msg = format!("create temp failed: {e}");
            log_cache_diag("cache_write_failed", &clean_id, &msg);
            msg
        })?;
        // Download in 256 KiB Range chunks with resume-safe retries: googlevideo aggressively
        // throttles un-ranged GETs and drops oversized chunks mid-body on congested links.
        // Smaller Range chunks match player segment sizes and resume cleanly from `bytes_written`.
        const CHUNK_BYTES: u64 = 256 * 1024;
        const MAX_CHUNK_RETRIES: u32 = 3;
        const MAX_TOTAL_RESUMES: u32 = 12;
        let mut bytes_written = 0u64;
        let mut chunk_retries = 0u32;
        let mut total_resumes = 0u32;
        let mut total_bytes: Option<u64> = expected_bytes.filter(|&n| n > 0);
        let mut header_sample: Vec<u8> = Vec::with_capacity(16);

        if let Some(tot) = total_bytes {
            if tot > limit_bytes {
                log_cache_diag("cache_write_failed", &clean_id, "exceeds_cache_limit");
                return Ok(None);
            }
        }

        loop {
            let start = bytes_written;
            let end = match total_bytes {
                Some(tot) => (start + CHUNK_BYTES - 1).min(tot.saturating_sub(1)),
                None => start + CHUNK_BYTES - 1,
            };
            let mut req = client
                .get(parsed.clone())
                .header("Range", format!("bytes={start}-{end}"))
                .header("Accept-Encoding", "identity")
                .timeout(std::time::Duration::from_secs(45));
            if !is_visionos {
                req = req
                    .header("Origin", "https://www.youtube.com")
                    .header("Referer", "https://www.youtube.com/");
            }
            let mut resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    let msg = format!("download error at byte {start}: {}", e.without_url());
                    if chunk_retries < MAX_CHUNK_RETRIES {
                        chunk_retries += 1;
                        log_cache_diag(
                            "cache_write_progress",
                            &clean_id,
                            &format!("retry={chunk_retries}/{MAX_CHUNK_RETRIES} offset={bytes_written} err={msg}"),
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(600 * chunk_retries as u64)).await;
                        continue;
                    }
                    log_cache_diag("cache_write_failed", &clean_id, &msg);
                    return Err(msg);
                }
            };
            let status = resp.status().as_u16();
            if status != 200 && status != 206 {
                let msg = format!("HTTP {status} at byte {start}");
                log_cache_diag("cache_write_failed", &clean_id, &msg);
                return Err(msg);
            }
            if total_bytes.is_none() {
                if let Some(cr) = resp.headers().get("content-range").and_then(|v| v.to_str().ok()) {
                    if let Some((_, total_str)) = cr.rsplit_once('/') {
                        if let Ok(t) = total_str.trim().parse::<u64>() {
                            if t > 0 {
                                if t > limit_bytes {
                                    log_cache_diag("cache_write_failed", &clean_id, "exceeds_cache_limit");
                                    return Ok(None);
                                }
                                total_bytes = Some(t);
                            }
                        }
                    }
                } else if let Some(cl) = resp.content_length() {
                    if status == 200 && cl > 0 {
                        if cl > limit_bytes {
                            log_cache_diag("cache_write_failed", &clean_id, "exceeds_cache_limit");
                            return Ok(None);
                        }
                        total_bytes = Some(cl);
                    }
                }
            }
            let mut part_len = 0u64;
            let mut read_err: Option<String> = None;
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        if chunk.is_empty() {
                            continue;
                        }
                        if header_sample.len() < 16 {
                            let take = (16 - header_sample.len()).min(chunk.len());
                            header_sample.extend_from_slice(&chunk[..take]);
                        }
                        bytes_written = bytes_written.saturating_add(chunk.len() as u64);
                        part_len = part_len.saturating_add(chunk.len() as u64);
                        if bytes_written > limit_bytes {
                            log_cache_diag("cache_write_failed", &clean_id, "exceeds_cache_limit");
                            return Ok(None);
                        }
                        file.write_all(&chunk).map_err(|e| {
                            let msg = format!("disk write failed: {e}");
                            log_cache_diag("cache_write_failed", &clean_id, &msg);
                            msg
                        })?;
                    }
                    Ok(None) => break,
                    Err(e) => {
                        read_err = Some(format!(
                            "stream read failed at byte {bytes_written}: {}",
                            e.without_url()
                        ));
                        break;
                    }
                }
            }
            if part_len > 0 {
                log_cache_diag(
                    "cache_write_progress",
                    &clean_id,
                    &format!(
                        "bytes={bytes_written}/{} path={}",
                        total_bytes.unwrap_or(0),
                        temp_path.display()
                    ),
                );
            }
            if let Some(msg) = read_err {
                // If this request returned a non-range 200 or we exhausted retries without progress, fail cleanly.
                if status == 200 && bytes_written > 0 && part_len == 0 {
                    log_cache_diag("cache_write_failed", &clean_id, &msg);
                    return Err(msg);
                }
                if part_len > 0 && total_resumes < MAX_TOTAL_RESUMES {
                    // Forward progress was persisted to `file`; reset retry budget and resume at `bytes_written`.
                    chunk_retries = 0;
                    total_resumes += 1;
                    log_cache_diag(
                        "cache_write_progress",
                        &clean_id,
                        &format!("resuming_at={bytes_written} resume={total_resumes}/{MAX_TOTAL_RESUMES} after_err={msg}"),
                    );
                    continue;
                }
                if chunk_retries < MAX_CHUNK_RETRIES {
                    chunk_retries += 1;
                    log_cache_diag(
                        "cache_write_progress",
                        &clean_id,
                        &format!("retry={chunk_retries}/{MAX_CHUNK_RETRIES} offset={bytes_written} err={msg}"),
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(600 * chunk_retries as u64)).await;
                    continue;
                }
                log_cache_diag("cache_write_failed", &clean_id, &msg);
                return Err(msg);
            }
            chunk_retries = 0;
            if status == 200 || part_len == 0 {
                break;
            }
            if let Some(tot) = total_bytes {
                if bytes_written >= tot {
                    break;
                }
            } else if part_len < CHUNK_BYTES {
                break;
            }
        }
        let content_length = total_bytes;
        file.flush()
            .and_then(|_| file.sync_all())
            .map_err(|e| {
                let msg = format!("flush/sync failed: {e}");
                log_cache_diag("cache_write_failed", &clean_id, &msg);
                msg
            })?;
        drop(file);

        if bytes_written == 0 {
            log_cache_diag("cache_write_failed", &clean_id, "zero_bytes");
            return Err("Cache download produced 0 bytes".into());
        }
        if let Some(cl) = content_length {
            if cl > 0 && bytes_written != cl {
                let msg = format!("incomplete write: got {bytes_written} of {cl} bytes");
                log_cache_diag("cache_write_failed", &clean_id, &msg);
                return Err(msg);
            }
        }
        let detected_ext = detect_audio_ext_from_header(&header_sample)
            .filter(|e| ALLOWED_CACHE_EXTS.contains(e))
            .unwrap_or(&initial_ext)
            .to_string();
        if let Err(e) = validate_audio_magic(&temp_path, &detected_ext) {
            log_cache_diag("cache_write_failed", &clean_id, &e);
            return Err(format!("Cached audio validation failed: {e}"));
        }

        // Enforce LRU room & commit atomically.
        let mut guard = self.inner.lock().unwrap();
        let g = &mut *guard;
        let cur_limit = limit_bytes_for_mb(g.config.limit_mb);
        if bytes_written > cur_limit {
            return Ok(None);
        }
        // Temporarily avoid blocking our own final commit check via in_flight_track_ids.
        evict_until_fit_locked(
            &dir,
            &mut g.entries,
            &g.active_tracks,
            &g.in_flight_track_ids,
            cur_limit.saturating_sub(bytes_written),
        );
        let current_used: u64 = g.entries.values().map(|e| e.file_size).sum();
        if current_used.saturating_add(bytes_written) > cur_limit {
            log_cache_diag("cache_write_failed", &clean_id, "active_tracks_fill_limit");
            return Ok(None);
        }
        let final_name = format!("{clean_id}.{detected_ext}");
        let final_path = dir.join(&final_name);
        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
        }
        if let Err(e) = fs::rename(&temp_path, &final_path) {
            let msg = format!("rename failed: {e}");
            log_cache_diag("cache_write_failed", &clean_id, &msg);
            return Err(msg);
        }
        inflight.keep_temp = true;
        let ts = now_ms();
        let entry = CacheEntry {
            track_id: clean_id.clone(),
            file_name: final_name,
            file_size: bytes_written,
            ext: detected_ext.clone(),
            mime: audio_mime_for_ext(&detected_ext).to_string(),
            title: title.trim().to_string(),
            artist: artist.trim().to_string(),
            created_at_ms: ts,
            last_accessed_ms: ts,
            validated: true,
        };
        g.entries.insert(clean_id.clone(), entry.clone());
        g.manifest_dirty = false;
        g.last_manifest_flush_ms = ts;
        persist_manifest_locked(&dir, &g.entries);
        drop(guard);
        log_cache_diag(
            "cache_write_completed",
            &clean_id,
            &format!("size={}B ext={detected_ext} path={}", bytes_written, final_path.display()),
        );
        Ok(Some(entry))
    }

    /// Strictly validates a requested cache file name for `bitchord-cache://` streaming.
    pub fn resolve_cached_file(&self, file_name: &str) -> Result<PathBuf, String> {
        let guard = self.inner.lock().unwrap();
        let dir = PathBuf::from(
            guard
                .config
                .cache_dir
                .as_ref()
                .ok_or_else(|| "Cache not configured".to_string())?,
        );
        let tracked = guard.entries.values().any(|e| e.file_name == file_name);
        if !tracked {
            return Err("Requested file is not in playback cache manifest".into());
        }
        crate::downloads::resolve_inside_dir(&dir, file_name)
    }

    /// Starts a chunked write session for automatic background caching.
    /// Returns `Ok(None)` when caching should be skipped (unconfigured, disconnected,
    /// already cached, already writing, or insufficient space).
    pub fn begin_write(
        &self,
        track_id: &str,
        ext: &str,
        title: &str,
        artist: &str,
        expected_bytes: Option<u64>,
    ) -> Result<Option<String>, String> {
        let clean_id = sanitize_track_id(track_id)?;
        let clean_ext = normalize_ext(ext);
        if !ALLOWED_CACHE_EXTS.contains(&clean_ext.as_str()) {
            return Ok(None);
        }

        let mut guard = self.inner.lock().unwrap();
        let Some(ref dir_str) = guard.config.cache_dir else {
            return Ok(None);
        };
        let dir = PathBuf::from(dir_str);
        if !dir.exists() {
            return Ok(None);
        }
        let limit_bytes = limit_bytes_for_mb(guard.config.limit_mb);
        if let Some(exp) = expected_bytes {
            if exp == 0 || exp > limit_bytes {
                return Ok(None); // Skip caching tracks larger than configured limit
            }
        }
        if let Some((_total, free)) = disk_space_for(&dir) {
            let need = expected_bytes.unwrap_or(0).saturating_add(MIN_FREE_SPACE_BYTES);
            if free < need {
                return Ok(None);
            }
        }
        if guard.entries.contains_key(&clean_id) || guard.in_flight_track_ids.contains(&clean_id) {
            log_cache_diag("cache_schedule_skipped", &clean_id, "reason=already_cached_or_in_flight");
            return Ok(None);
        }

        let session_id = format!("c-{}-{}", std::process::id(), CACHE_SEQ.fetch_add(1, Ordering::Relaxed));
        let temp_path = dir.join(format!("{clean_id}.{session_id}.part"));
        let file = File::create(&temp_path).map_err(|e| format!("cache create failed: {e}"))?;
        let mime = audio_mime_for_ext(&clean_ext).to_string();

        guard.in_flight_track_ids.insert(clean_id.clone());
        log_cache_diag(
            "cache_write_started",
            &clean_id,
            &format!(
                "source=chunked_ipc ext={clean_ext} expected={}B path={}",
                expected_bytes.unwrap_or(0),
                temp_path.display()
            ),
        );
        guard.in_flight_writes.insert(
            session_id.clone(),
            ActiveCacheWrite {
                track_id: clean_id,
                dir,
                temp_path,
                ext: clean_ext,
                mime,
                title: title.trim().to_string(),
                artist: artist.trim().to_string(),
                file: Some(file),
                bytes_written: 0,
            },
        );
        Ok(Some(session_id))
    }

    pub fn append_write(&self, session_id: &str, chunk: &[u8]) -> Result<u64, String> {
        let mut guard = self.inner.lock().unwrap();
        let limit_bytes = limit_bytes_for_mb(guard.config.limit_mb);
        let entry = guard
            .in_flight_writes
            .get_mut(session_id)
            .ok_or_else(|| "Unknown or closed cache session".to_string())?;
        let next = entry.bytes_written.saturating_add(chunk.len() as u64);
        if next > limit_bytes {
            return Err("Track exceeds configured cache size limit".into());
        }
        let file = entry
            .file
            .as_mut()
            .ok_or_else(|| "Cache write handle closed".to_string())?;
        file.write_all(chunk)
            .map_err(|e| format!("cache write failed: {e}"))?;
        entry.bytes_written = next;
        Ok(next)
    }

    pub fn commit_write(
        &self,
        session_id: &str,
        expected_bytes: Option<u64>,
    ) -> Result<Option<CacheEntry>, String> {
        let mut write_entry = {
            let mut guard = self.inner.lock().unwrap();
            let entry = guard
                .in_flight_writes
                .remove(session_id)
                .ok_or_else(|| "Unknown or finalized cache session".to_string())?;
            guard.in_flight_track_ids.remove(&entry.track_id);
            entry
        };

        if let Some(mut f) = write_entry.file.take() {
            if let Err(e) = f.flush().and_then(|_| f.sync_all()) {
                drop(f);
                let _ = fs::remove_file(&write_entry.temp_path);
                return Err(format!("cache flush/sync failed: {e}"));
            }
            drop(f);
        }

        if write_entry.bytes_written == 0 {
            let _ = fs::remove_file(&write_entry.temp_path);
            return Ok(None);
        }
        if let Some(exp) = expected_bytes {
            if exp != write_entry.bytes_written {
                let _ = fs::remove_file(&write_entry.temp_path);
                return Err("Incomplete cache write".into());
            }
        }
        if let Err(e) = validate_audio_magic(&write_entry.temp_path, &write_entry.ext) {
            let _ = fs::remove_file(&write_entry.temp_path);
            log_cache_diag("cache_write_failed", &write_entry.track_id, &e);
            return Err(format!("Cached audio validation failed: {e}"));
        }

        // Enforce LRU room BEFORE finalizing the new entry.
        {
            let mut guard = self.inner.lock().unwrap();
            let g = &mut *guard;
            let limit_bytes = limit_bytes_for_mb(g.config.limit_mb);
            if write_entry.bytes_written > limit_bytes {
                let _ = fs::remove_file(&write_entry.temp_path);
                return Ok(None);
            }
            evict_until_fit_locked(
                &write_entry.dir,
                &mut g.entries,
                &g.active_tracks,
                &g.in_flight_track_ids,
                limit_bytes.saturating_sub(write_entry.bytes_written),
            );
            let current_used: u64 = g.entries.values().map(|e| e.file_size).sum();
            if current_used.saturating_add(write_entry.bytes_written) > limit_bytes {
                // Active/pinned tracks consume too much room right now; skip safely without exceeding limit.
                let _ = fs::remove_file(&write_entry.temp_path);
                return Ok(None);
            }

            let final_name = format!("{}.{}", write_entry.track_id, write_entry.ext);
            let final_path = write_entry.dir.join(&final_name);
            if final_path.exists() {
                let _ = fs::remove_file(&final_path);
            }
            if let Err(e) = fs::rename(&write_entry.temp_path, &final_path) {
                let _ = fs::remove_file(&write_entry.temp_path);
                return Err(format!("cache rename failed: {e}"));
            }
            let ts = now_ms();
            let entry = CacheEntry {
                track_id: write_entry.track_id.clone(),
                file_name: final_name,
                file_size: write_entry.bytes_written,
                ext: write_entry.ext,
                mime: write_entry.mime,
                title: write_entry.title,
                artist: write_entry.artist,
                created_at_ms: ts,
                last_accessed_ms: ts,
                validated: true,
            };
            guard.entries.insert(entry.track_id.clone(), entry.clone());
            guard.manifest_dirty = false;
            guard.last_manifest_flush_ms = ts;
            persist_manifest_locked(&write_entry.dir, &guard.entries);
        log_cache_diag(
            "cache_write_completed",
            &entry.track_id,
            &format!("size={}B ext={} path={}", entry.file_size, entry.ext, final_path.display()),
        );
            Ok(Some(entry))
        }
    }

    pub fn abort_write(&self, session_id: &str) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if let Some(mut entry) = guard.in_flight_writes.remove(session_id) {
            guard.in_flight_track_ids.remove(&entry.track_id);
            drop(entry.file.take());
            let _ = fs::remove_file(&entry.temp_path);
            true
        } else {
            false
        }
    }

    pub fn enforce_limit(&self) -> Result<usize, String> {
        let mut guard = self.inner.lock().unwrap();
        let g = &mut *guard;
        let Some(ref dir_str) = g.config.cache_dir else {
            return Ok(0);
        };
        let dir = PathBuf::from(dir_str);
        if !dir.exists() {
            return Ok(0);
        }
        let limit_bytes = limit_bytes_for_mb(g.config.limit_mb);
        let removed = evict_until_fit_locked(
            &dir,
            &mut g.entries,
            &g.active_tracks,
            &g.in_flight_track_ids,
            limit_bytes,
        );
        if removed > 0 {
            persist_manifest_locked(&dir, &g.entries);
        }
        Ok(removed)
    }

    /// Removes ONLY playback-cache audio files and manifest entries (never downloads,
    /// playlists, settings, or legacy files). Skips active playing tracks safely.
    pub fn clear_cache(&self) -> Result<ClearCacheResult, String> {
        let mut guard = self.inner.lock().unwrap();
        let Some(ref dir_str) = guard.config.cache_dir else {
            return Ok(ClearCacheResult {
                removed_count: 0,
                freed_bytes: 0,
                skipped_active: 0,
                failed_count: 0,
            });
        };
        let dir = PathBuf::from(dir_str);
        let ids: Vec<String> = guard.entries.keys().cloned().collect();
        let mut removed_count = 0usize;
        let mut freed_bytes = 0u64;
        let mut skipped_active = 0usize;
        let mut failed_count = 0usize;

        for id in ids {
            if guard.active_tracks.contains_key(&id) || guard.in_flight_track_ids.contains(&id) {
                skipped_active += 1;
                continue;
            }
            if let Some(entry) = guard.entries.get(&id).cloned() {
                let target = dir.join(&entry.file_name);
                if target.exists() {
                    match fs::remove_file(&target) {
                        Ok(()) => {
                            guard.entries.remove(&id);
                            removed_count += 1;
                            freed_bytes = freed_bytes.saturating_add(entry.file_size);
                        }
                        Err(_) => failed_count += 1,
                    }
                } else {
                    guard.entries.remove(&id);
                    removed_count += 1;
                }
            }
        }
        if dir.exists() {
            cleanup_abandoned_parts(&dir);
            persist_manifest_locked(&dir, &guard.entries);
        }
        Ok(ClearCacheResult {
            removed_count,
            freed_bytes,
            skipped_active,
            failed_count,
        })
    }
}

fn evict_until_fit_locked(
    dir: &Path,
    entries: &mut HashMap<String, CacheEntry>,
    active_tracks: &HashMap<String, usize>,
    in_flight_track_ids: &HashSet<String>,
    target_max_bytes: u64,
) -> usize {
    let mut used: u64 = entries.values().map(|e| e.file_size).sum();
    if used <= target_max_bytes {
        return 0;
    }
    let mut candidates: Vec<(String, u64, u64, String)> = entries
        .values()
        .filter(|e| !active_tracks.contains_key(&e.track_id) && !in_flight_track_ids.contains(&e.track_id))
        .map(|e| (e.track_id.clone(), e.last_accessed_ms, e.file_size, e.file_name.clone()))
        .collect();
    // Least recently used first!
    candidates.sort_by_key(|(_, last_used, _, _)| *last_used);

    let mut removed = 0usize;
    for (id, _, size, file_name) in candidates {
        if used <= target_max_bytes {
            break;
        }
        let path = dir.join(&file_name);
        if path.exists() {
            if fs::remove_file(&path).is_err() {
                continue;
            }
        }
        entries.remove(&id);
        used = used.saturating_sub(size);
        removed += 1;
    }
    removed
}

fn persist_manifest_locked(dir: &Path, entries: &HashMap<String, CacheEntry>) {
    let mut list: Vec<&CacheEntry> = entries.values().collect();
    list.sort_by_key(|e| e.created_at_ms);
    let manifest_path = dir.join("manifest.json");
    match write_json_atomic(&manifest_path, &list) {
        Ok(()) => log_cache_diag(
            "cache_manifest_saved",
            "-",
            &format!("count={} path={}", list.len(), manifest_path.display()),
        ),
        Err(e) => log_cache_diag(
            "cache_write_failed",
            "-",
            &format!("manifest_save_failed={e} path={}", manifest_path.display()),
        ),
    }
}

fn load_manifest_reconciled(dir: &Path) -> HashMap<String, CacheEntry> {
    let manifest_path = dir.join("manifest.json");
    let raw: Vec<CacheEntry> = fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let raw_count = raw.len();
    let mut map = HashMap::new();
    let mut changed = false;
    for mut entry in raw {
        let p = dir.join(&entry.file_name);
        if let Ok(meta) = fs::metadata(&p) {
            if meta.is_file()
                && meta.len() >= 12
                && entry.validated
                && validate_audio_magic(&p, &entry.ext).is_ok()
            {
                if entry.file_size != meta.len() {
                    entry.file_size = meta.len();
                    changed = true;
                }
                map.insert(entry.track_id.clone(), entry);
                continue;
            }
        }
        changed = true;
    }
    if changed {
        persist_manifest_locked(dir, &map);
    }
    log_cache_diag(
        "cache_manifest_loaded",
        "-",
        &format!(
            "loaded={} raw={} reconciled={} path={}",
            map.len(),
            raw_count,
            changed,
            manifest_path.display()
        ),
    );
    map
}

fn cleanup_abandoned_parts(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("part") {
            let _ = fs::remove_file(&p);
        }
    }
}

fn encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_m4a_bytes(total: usize) -> Vec<u8> {
        let mut buf = vec![0u8; total.max(32)];
        buf[0..4].copy_from_slice(&[0, 0, 0, 24]);
        buf[4..8].copy_from_slice(b"ftyp");
        buf[8..12].copy_from_slice(b"M4A ");
        buf
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("soulsg-cache-test-{tag}-{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn clamps_cache_limit_to_fixed_500mb_5gb_range() {
        assert_eq!(clamp_limit_mb(0), 500);
        assert_eq!(clamp_limit_mb(499), 500);
        assert_eq!(clamp_limit_mb(500), 500);
        assert_eq!(clamp_limit_mb(1_000), 1_000);
        assert_eq!(clamp_limit_mb(5_000), 5_000);
        assert_eq!(clamp_limit_mb(99_999), 5_000);
    }

    #[test]
    fn clamps_legacy_limit_over_5gb_on_load() {
        let app_dir = temp_dir("legacy-limit-app");
        let dl_dir = temp_dir("legacy-limit-dl");
        let cache_dir = temp_dir("legacy-limit-cache");
        write_json_atomic(
            &app_dir.join("cache-config.json"),
            &CacheConfig {
                setup_completed: true,
                setup_dismissed: false,
                cache_dir: Some(cache_dir.to_string_lossy().to_string()),
                limit_mb: 12_000,
            },
        )
        .unwrap();
        let mgr = PlaybackCacheManager::load(&app_dir, &dl_dir);
        assert_eq!(mgr.status().limit_mb, 5_000);
        let _ = fs::remove_dir_all(&app_dir);
        let _ = fs::remove_dir_all(&dl_dir);
        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn writes_validates_hits_persists_and_clears_cache_only() {
        let app_dir = temp_dir("rw-app");
        let dl_dir = temp_dir("rw-dl");
        let cache_dir = temp_dir("rw-cache");
        let dl_song = dl_dir.join("keep-me.m4a");
        fs::write(&dl_song, valid_m4a_bytes(2048)).unwrap();

        let mgr = PlaybackCacheManager::load(&app_dir, &dl_dir);
        mgr.set_or_migrate_cache_dir(&cache_dir.to_string_lossy(), |_| {})
            .unwrap();

        // Reject overlapping Downloads directory
        assert!(mgr.validate_candidate_dir(&dl_dir.to_string_lossy()).is_err());

        // Write valid cached song
        let sid = mgr
            .begin_write("vid123", "m4a", "Track One", "Artist", Some(4096))
            .unwrap()
            .expect("should start write");
        // Duplicate write prevention
        assert!(mgr
            .begin_write("vid123", "m4a", "Track One", "Artist", Some(4096))
            .unwrap()
            .is_none());
        mgr.append_write(&sid, &valid_m4a_bytes(4096)).unwrap();
        let saved = mgr.commit_write(&sid, Some(4096)).unwrap().unwrap();
        assert_eq!(saved.file_size, 4096);

        // Hit works & persists across restart
        let reloaded = PlaybackCacheManager::load(&app_dir, &dl_dir);
        let hit = reloaded.lookup("vid123").expect("should hit after reload");
        #[cfg(windows)]
        assert!(hit.url.starts_with("http://bitchord-cache.localhost/"));
        #[cfg(not(windows))]
        assert!(hit.url.starts_with("bitchord-cache://track/"));
        assert!(Path::new(&hit.path).is_file());

        // Corrupt/non-audio bytes rejected
        let bad_sid = reloaded
            .begin_write("badvid", "m4a", "Bad", "Artist", Some(32))
            .unwrap()
            .unwrap();
        reloaded.append_write(&bad_sid, b"<html>not audio at all 123456789").unwrap();
        assert!(reloaded.commit_write(&bad_sid, Some(32)).is_err());
        assert!(reloaded.lookup("badvid").is_none());

        // Active track protected from Clear Cache
        reloaded.mark_active("vid123", true);
        let clr1 = reloaded.clear_cache().unwrap();
        assert_eq!(clr1.skipped_active, 1);
        assert!(reloaded.lookup("vid123").is_some());

        // Release active pin and clear cache — downloads remain untouched!
        reloaded.mark_active("vid123", false);
        let clr2 = reloaded.clear_cache().unwrap();
        assert_eq!(clr2.removed_count, 1);
        assert_eq!(clr2.freed_bytes, 4096);
        assert_eq!(reloaded.status().used_bytes, 0);
        assert!(dl_song.is_file());

        let _ = fs::remove_dir_all(&app_dir);
        let _ = fs::remove_dir_all(&dl_dir);
        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn lru_eviction_skips_active_and_respects_order() {
        let dir = temp_dir("lru");
        let mut entries = HashMap::new();
        for (id, ts, size) in [
            ("old", 100u64, 300u64),
            ("active_oldest", 50u64, 300u64),
            ("mid", 200u64, 300u64),
            ("new", 300u64, 300u64),
        ] {
            let fnm = format!("{id}.m4a");
            fs::write(dir.join(&fnm), valid_m4a_bytes(size as usize)).unwrap();
            entries.insert(
                id.to_string(),
                CacheEntry {
                    track_id: id.to_string(),
                    file_name: fnm,
                    file_size: size,
                    ext: "m4a".into(),
                    mime: "audio/mp4".into(),
                    title: id.into(),
                    artist: "A".into(),
                    created_at_ms: ts,
                    last_accessed_ms: ts,
                    validated: true,
                },
            );
        }
        let mut active = HashMap::new();
        active.insert("active_oldest".to_string(), 1);
        let inflight = HashSet::new();

        // Total 1200 -> target 600: must evict `old` (100) and `mid` (200), keeping `active_oldest` (50) and `new` (300)!
        let removed = evict_until_fit_locked(&dir, &mut entries, &active, &inflight, 600);
        assert_eq!(removed, 2);
        assert!(entries.contains_key("active_oldest"));
        assert!(entries.contains_key("new"));
        assert!(!entries.contains_key("old"));
        assert!(!entries.contains_key("mid"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_cache_directory_preserving_entries() {
        let app_dir = temp_dir("mig-app");
        let dl_dir = temp_dir("mig-dl");
        let dir1 = temp_dir("mig-1");
        let dir2 = temp_dir("mig-2");

        let mgr = PlaybackCacheManager::load(&app_dir, &dl_dir);
        mgr.set_or_migrate_cache_dir(&dir1.to_string_lossy(), |_| {})
            .unwrap();
        let sid = mgr
            .begin_write("m1", "m4a", "Song", "Art", Some(8192))
            .unwrap()
            .unwrap();
        mgr.append_write(&sid, &valid_m4a_bytes(8192)).unwrap();
        mgr.commit_write(&sid, Some(8192)).unwrap();

        // Also verify corrupted-on-disk files are rejected on lookup and reload.
        let sid_corrupt = mgr
            .begin_write("corrupt1", "m4a", "Corrupt", "Art", Some(1024))
            .unwrap()
            .unwrap();
        mgr.append_write(&sid_corrupt, &valid_m4a_bytes(1024)).unwrap();
        mgr.commit_write(&sid_corrupt, Some(1024)).unwrap();
        assert!(mgr.lookup("corrupt1").is_some());
        // Overwrite with garbage of the exact same byte length
        fs::write(dir1.join("corrupt1.m4a"), vec![b'<'; 1024]).unwrap();
        assert!(mgr.lookup("corrupt1").is_none());

        let res = mgr
            .set_or_migrate_cache_dir(&dir2.to_string_lossy(), |_| {})
            .unwrap();
        assert_eq!(res.migrated_count, 1);
        assert_eq!(res.migrated_bytes, 8192);
        assert!(dir2.join("m1.m4a").is_file());
        assert!(!dir1.join("m1.m4a").exists());

        let reloaded = PlaybackCacheManager::load(&app_dir, &dl_dir);
        assert_eq!(reloaded.status().cache_dir.as_deref(), Some(dir2.to_string_lossy().as_ref()));
        assert!(reloaded.lookup("m1").is_some());

        let _ = fs::remove_dir_all(&app_dir);
        let _ = fs::remove_dir_all(&dl_dir);
        let _ = fs::remove_dir_all(&dir1);
        let _ = fs::remove_dir_all(&dir2);
    }

    #[tokio::test]
    #[ignore = "live end-to-end cache_from_url download, hit, restart persistence, and local read"]
    async fn live_cache_download_hit_and_restart_persistence() {
        use crate::downloads::{read_audio_range, save_audio, save_lyrics, save_thumbnail, read_cover_for_file, read_lyrics_for_path, list_downloads, fetch_cover_image};
        use crate::lyrics::{HttpRequest, LyricsCancelRegistry};
        use crate::ytmusic::yt_fetch_anonymous;
        use std::time::Instant;

        let tag = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = PathBuf::from(format!(r"G:\_soulsg_e2e_verify_{tag}"));
        let app_dir = root.join("app");
        let dl_dir = root.join("dl-custom-g");
        let cache_dir = root.join("cache");
        fs::create_dir_all(&app_dir).unwrap();
        fs::create_dir_all(&dl_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        // A. Resolve a live YouTube track (Blinding Lights, 4NRXx6U8ABQ)
        let reg = LyricsCancelRegistry::default();
        let sw = yt_fetch_anonymous(
            HttpRequest {
                url: "https://www.youtube.com/sw.js_data".into(),
                method: Some("GET".into()),
                headers: None,
                body: None,
                body_encoding: None,
            },
            &reg,
            Some("e2e-sw".into()),
        )
        .await
        .unwrap();
        let vd = sw
            .body
            .split('"')
            .find(|s| (s.starts_with("Cgt") || s.starts_with("Cg")) && s.len() > 20)
            .map(|s| s.to_string())
            .unwrap_or_default();
        let t_player = Instant::now();
        let mut client_json = serde_json::json!({
            "clientName": "VISIONOS",
            "clientVersion": "0.1",
            "hl": "en",
            "gl": "US"
        });
        if !vd.is_empty() {
            client_json["visitorData"] = serde_json::Value::String(vd);
        }
        let body = serde_json::json!({
            "videoId": "4NRXx6U8ABQ",
            "contentCheckOk": true,
            "racyCheckOk": true,
            "context": {
                "client": client_json
            }
        });
        let pr = yt_fetch_anonymous(
            HttpRequest {
                url: "https://www.youtube.com/youtubei/v1/player?prettyPrint=false".into(),
                method: Some("POST".into()),
                headers: None,
                body: Some(body.to_string()),
                body_encoding: Some("text".into()),
            },
            &reg,
            Some("e2e-player".into()),
        )
        .await
        .unwrap();
        let player_ms = t_player.elapsed().as_millis();
        let parsed: serde_json::Value = serde_json::from_str(&pr.body).unwrap();
        let audio_fmt = parsed["streamingData"]["adaptiveFormats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["mimeType"].as_str().is_some_and(|m| m.starts_with("audio/mp4")) && f["url"].as_str().is_some())
            .unwrap();
        let stream_url = audio_fmt["url"].as_str().unwrap().to_string();
        let expected_len = audio_fmt["contentLength"].as_str().and_then(|s| s.parse::<u64>().ok());

        // B. Configure cache on G: and stream-cache directly to disk
        let mgr = PlaybackCacheManager::load(&app_dir, &dl_dir);
        mgr.set_or_migrate_cache_dir(&cache_dir.to_string_lossy(), |_| {}).unwrap();
        let t_cache = Instant::now();
        let entry = mgr
            .cache_from_url(
                "4NRXx6U8ABQ",
                &stream_url,
                "m4a",
                "Blinding Lights",
                "The Weeknd",
                expected_len,
                IpFamily::DualStack,
            )
            .await
            .unwrap()
            .expect("cache_from_url should commit entry");
        let cache_dl_ms = t_cache.elapsed().as_millis();
        assert!(entry.file_size > 100_000);
        assert!(entry.validated);

        // C. Second playback -> immediate cache hit (zero network)
        let t_hit = Instant::now();
        let hit = mgr.lookup("4NRXx6U8ABQ").expect("should hit cache");
        let hit_us = t_hit.elapsed().as_micros();
        let range = read_audio_range(Path::new(&hit.path), Some("bytes=0-65535")).unwrap();
        assert_eq!(range.status, 206);
        assert_eq!(&range.body[4..8], b"ftyp");

        // D. Simulated restart -> still hits cache & serves offline
        drop(mgr);
        let reloaded = PlaybackCacheManager::load(&app_dir, &dl_dir);
        let t_restart_hit = Instant::now();
        let hit2 = reloaded.lookup("4NRXx6U8ABQ").expect("should hit cache after restart");
        let restart_hit_us = t_restart_hit.elapsed().as_micros();
        assert_eq!(hit2.file_size, entry.file_size);

        // E. Live download to non-C: drive (G:) with real LRC lyrics & real thumbnail cover
        let lrc_resp = crate::lyrics::fetch_lyrics(
            HttpRequest {
                url: "https://lrclib.net/api/get?track_name=Blinding+Lights&artist_name=The+Weeknd&duration=200".into(),
                method: Some("GET".into()),
                headers: None,
                body: None,
                body_encoding: None,
            },
            &reg,
            Some("e2e-lrc".into()),
            Some(12_000),
        )
        .await
        .unwrap();
        let lrc_json: serde_json::Value = serde_json::from_str(&lrc_resp.body).unwrap();
        let synced_lrc = lrc_json["syncedLyrics"].as_str().unwrap_or("");
        assert!(!synced_lrc.is_empty(), "LRCLIB should return syncedLyrics");

        let thumb_url = parsed["videoDetails"]["thumbnail"]["thumbnails"]
            .as_array()
            .and_then(|arr| arr.last())
            .and_then(|t| t["url"].as_str())
            .unwrap();
        let cover = fetch_cover_image(thumb_url).await.unwrap();
        let cover_ext = if cover.mime == "image/png" { "png" } else { "jpg" };

        let cached_bytes = fs::read(&hit.path).unwrap();
        let dl_path = save_audio(&dl_dir, "The Weeknd - Blinding Lights", "m4a", &cached_bytes).unwrap();
        let lrc_path = save_lyrics(&dl_dir, "The Weeknd - Blinding Lights", "lrc", synced_lrc).unwrap();
        let thumb_path = save_thumbnail(&dl_dir, "The Weeknd - Blinding Lights", cover_ext, &cover.bytes).unwrap();

        let listed = list_downloads(&dl_dir);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].has_cover);
        assert_eq!(listed[0].lyrics_ext.as_deref(), Some("lrc"));
        assert!(read_cover_for_file(&dl_dir, &listed[0].file_name).is_some());
        assert!(read_lyrics_for_path(&dl_dir, &dl_path).is_some());

        // F. Clear Cache MUST preserve Offline Downloads on G:
        let clr = reloaded.clear_cache().unwrap();
        assert_eq!(clr.removed_count, 1);
        assert!(Path::new(&dl_path).is_file());
        assert!(Path::new(&lrc_path).is_file());
        assert!(Path::new(&thumb_path).is_file());

        println!(
            "E2E VERIFIED | player={}ms | cache_write={}ms ({}B .{}) | cache_hit={}us | restart_hit={}us | lrc={}B | cover={}B ({}) | dl_dir={}",
            player_ms,
            cache_dl_ms,
            entry.file_size,
            entry.ext,
            hit_us,
            restart_hit_us,
            synced_lrc.len(),
            cover.bytes.len(),
            cover.mime,
            dl_dir.display()
        );

        let _ = fs::remove_dir_all(&root);
    }
}
