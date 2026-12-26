// Soul-SG V1-11-R-SG — Offline Downloads, Embedded Tags/Covers, Sidecar Lyrics & Location Manager
// Preserves exact contracts from desktop/src/downloads.ts and app/src/desktop.ts:
//   - downloads.readLyrics -> { ext: "ttml" | "lrc", content: string } | null
//   - downloads.list       -> ListedDownloadFile[] (with title, artist, album, durationSec, hasCover, coverUrl)
//   - bitchord-local://    -> HTTP Range streaming (seekable, never loads full file into RAM)
//   - bitchord-cover://    -> Serves sidecar thumbnails or embedded MP4 `covr` / FLAC `PICTURE`
//   - DownloadsLocationManager -> persisted custom folder, drive status, SHA-256 verified safe migration

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

pub const MAX_AUDIO_BYTES: usize = 1024 * 1024 * 1024; // 1 GiB
pub const MAX_LYRICS_BYTES: usize = 8 * 1024 * 1024; // 8 MiB
pub const MAX_COVER_BYTES: usize = 16 * 1024 * 1024; // 16 MiB
pub const MAX_RANGE_CHUNK_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB max single range slice
const MAX_METADATA_CHUNK: u64 = 16 * 1024 * 1024; // 16 MiB safety cap for tag scanning
const MIN_DOWNLOAD_FREE_BYTES: u64 = 20 * 1_000_000; // 20 MB floor warning/check
const MIGRATION_FREE_BUFFER_BYTES: u64 = 50 * 1_000_000; // 50 MB buffer
const COPY_BUF_BYTES: usize = 256 * 1024;

const AUDIO_EXTENSIONS: &[&str] = &[
    "flac", "m4a", "mp3", "opus", "ogg", "webm", "wav", "aac", "alac", "mp4",
];
const LYRICS_EXTENSIONS: &[&str] = &["ttml", "lrc"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png"];
const ANIMATED_ART_EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "webm", "ts"];

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_temp_id() -> String {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{seq}", std::process::id())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReadLyricsResult {
    pub ext: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaFileTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub lyrics: Option<String>,
    pub duration_sec: u64,
    pub has_cover: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedCover {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListedDownloadFile {
    pub path: String,
    pub file_name: String,
    pub stem: String,
    pub ext: String,
    pub size_bytes: u64,
    pub mtime_ms: f64,
    pub lyrics_ext: Option<String>,
    pub animated_art_ext: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_sec: u64,
    pub has_cover: bool,
    pub cover_url: Option<String>,
}

/// RFC 3986 percent-decoding that preserves `+` literally (unlike `form_urlencoded`).
pub fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                let decoded = (hi << 4) | lo;
                if decoded != 0 {
                    out.push(decoded);
                }
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn encode_uri_component(input: &str) -> String {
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

/// Sanitizes filenames identically to desktop/src/downloads.ts `cleanFileName`.
/// Handles Unicode safely, strips Windows-invalid chars, and avoids reserved DOS names.
pub fn clean_file_name(name: &str) -> String {
    let mut cleaned = String::new();
    let mut last_was_dash = false;
    for c in name.chars() {
        let invalid = c.is_control()
            || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
        if invalid {
            if !last_was_dash {
                cleaned.push('-');
                last_was_dash = true;
            }
        } else {
            cleaned.push(c);
            last_was_dash = false;
        }
    }
    let trimmed = cleaned
        .trim()
        .trim_end_matches(|c: char| c == '.' || c == ' ')
        .trim();
    let limited: String = trimmed.chars().take(150).collect();
    if limited.is_empty() || is_windows_reserved_name(&limited) {
        "Track".to_string()
    } else {
        limited
    }
}

fn is_windows_reserved_name(s: &str) -> bool {
    let upper = s.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.chars().nth(3).is_some_and(|c| c.is_ascii_digit()))
}

fn normalize_ext(extension: &str) -> String {
    extension
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

pub fn audio_mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "flac" => "audio/flac",
        "m4a" | "mp4" | "alac" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "opus" => "audio/opus",
        "ogg" => "audio/ogg",
        "webm" => "audio/webm",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        _ => "application/octet-stream",
    }
}

fn image_mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        _ => "image/jpeg",
    }
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes[0..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        return Some("image/jpeg");
    }
    None
}

/// Computes SHA-256 hex digest of a file using bounded streaming reads.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("open for sha256 failed: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; COPY_BUF_BYTES];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("read for sha256 failed: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

/// Copies `src` to `dst` via a `.part` temp file, flushes + syncs, verifies SHA-256 equality,
/// and atomically renames into place. Returns `(size_bytes, sha256_hex)`.
pub fn copy_file_sha256_verified(src: &Path, dst: &Path) -> Result<(u64, String), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let tmp = dst.with_extension(format!(
        "{}.{}.part",
        dst.extension().and_then(|e| e.to_str()).unwrap_or("tmp"),
        next_temp_id()
    ));
    let src_hash = {
        let mut reader = File::open(src).map_err(|e| format!("open source failed: {e}"))?;
        let mut writer = File::create(&tmp).map_err(|e| format!("create temp copy failed: {e}"))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; COPY_BUF_BYTES];
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("read failed: {e}"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("write failed: {e}"))?;
        }
        writer
            .flush()
            .and_then(|_| writer.sync_all())
            .map_err(|e| format!("flush/sync failed: {e}"))?;
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            hex.push_str(&format!("{b:02x}"));
        }
        hex
    };
    let dst_hash = match sha256_file(&tmp) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    if dst_hash != src_hash {
        let _ = fs::remove_file(&tmp);
        return Err(format!("SHA-256 mismatch after copy ({src_hash} vs {dst_hash})"));
    }
    let src_len = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    let dst_len = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if src_len != dst_len {
        let _ = fs::remove_file(&tmp);
        return Err(format!("size mismatch after copy ({src_len} vs {dst_len})"));
    }
    if dst.exists() {
        // Never overwrite an unrelated existing file!
        if sha256_file(dst).ok().as_deref() != Some(src_hash.as_str()) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "Destination already contains a different file: {}",
                dst.display()
            ));
        }
        let _ = fs::remove_file(&tmp);
        return Ok((dst_len, src_hash));
    }
    fs::rename(&tmp, dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename failed: {e}")
    })?;
    Ok((dst_len, src_hash))
}

/// Strictly validates that `candidate` resolves inside `root` (blocks `..`,
/// cross-drive absolute paths, and symlink escapes).
pub fn resolve_inside_dir(root: &Path, candidate: &str) -> Result<PathBuf, String> {
    let p = Path::new(candidate);
    if p.is_absolute() {
        let canon_root = fs::canonicalize(root).map_err(|_| "App folder unavailable".to_string())?;
        let canon_p = fs::canonicalize(p).map_err(|_| "Path does not exist".to_string())?;
        if canon_p.starts_with(&canon_root) {
            return Ok(canon_p);
        }
        return Err("Path outside isolated app directory".into());
    }
    for comp in p.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err("Path traversal denied".into());
        }
    }
    let joined = root.join(p);
    if joined.exists() {
        let canon_root = fs::canonicalize(root).map_err(|_| "App folder unavailable".to_string())?;
        let canon_j = fs::canonicalize(&joined).map_err(|_| "Path does not exist".to_string())?;
        if !canon_j.starts_with(&canon_root) {
            return Err("Symlink escape denied".into());
        }
        return Ok(canon_j);
    }
    Ok(joined)
}

/// Validates that a saved audio file is non-empty and begins with plausible audio
/// container magic bytes (rejects HTML/JSON error pages saved with audio extensions).
pub fn validate_audio_magic(path: &Path, ext: &str) -> Result<(), String> {
    let mut file = File::open(path).map_err(|e| format!("open for validation failed: {e}"))?;
    let total = file.metadata().map_err(|e| e.to_string())?.len();
    if total < 12 {
        return Err("Audio file is too small to be valid".into());
    }
    let mut hdr = [0u8; 16];
    let n = file.read(&mut hdr).map_err(|e| e.to_string())?;
    if n < 12 {
        return Err("Audio header could not be read".into());
    }
    // Reject obvious HTML/JSON error payloads regardless of extension.
    let first_non_ws = hdr[..n]
        .iter()
        .copied()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
    if matches!(first_non_ws, Some(b'<') | Some(b'{')) {
        return Err("Server returned a text/HTML error page instead of audio".into());
    }
    let ok = match ext.to_ascii_lowercase().as_str() {
        "m4a" | "mp4" | "alac" => &hdr[4..8] == b"ftyp",
        "webm" => hdr[0..4] == [0x1A, 0x45, 0xDF, 0xA3],
        "flac" => &hdr[0..4] == b"fLaC",
        "ogg" | "opus" => &hdr[0..4] == b"OggS",
        "wav" => &hdr[0..4] == b"RIFF" && &hdr[8..12] == b"WAVE",
        "mp3" => &hdr[0..3] == b"ID3" || (hdr[0] == 0xFF && (hdr[1] & 0xE0) == 0xE0),
        "aac" => (hdr[0] == 0xFF && (hdr[1] & 0xF0) == 0xF0) || &hdr[4..8] == b"ftyp",
        _ => true,
    };
    if !ok {
        return Err(format!("File header does not match .{ext} audio format"));
    }
    Ok(())
}

/// Detects the actual audio container extension from leading magic bytes.
pub fn detect_audio_ext_from_header(hdr: &[u8]) -> Option<&'static str> {
    if hdr.len() >= 4 {
        if &hdr[0..4] == b"fLaC" {
            return Some("flac");
        }
        if &hdr[0..4] == b"OggS" {
            return Some("opus");
        }
        if hdr[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
            return Some("webm");
        }
        if &hdr[0..3] == b"ID3" || (hdr[0] == 0xFF && (hdr[1] & 0xE0) == 0xE0) {
            return Some("mp3");
        }
    }
    if hdr.len() >= 8 && &hdr[4..8] == b"ftyp" {
        return Some("m4a");
    }
    if hdr.len() >= 12 && &hdr[0..4] == b"RIFF" && &hdr[8..12] == b"WAVE" {
        return Some("wav");
    }
    None
}

// ---- Embedded Media Tag & Cover Parser (MP4/M4A & FLAC) ----

fn read_range_at(file: &mut File, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    let mut read = 0usize;
    while read < len {
        let n = file.read(&mut buf[read..])?;
        if n == 0 {
            break;
        }
        read += n;
    }
    buf.truncate(read);
    Ok(buf)
}

fn read_be_u32(b: &[u8], off: usize) -> Option<u32> {
    let slice = b.get(off..off + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_be_u64(b: &[u8], off: usize) -> Option<u64> {
    let slice = b.get(off..off + 8)?;
    Some(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_le_u32(b: &[u8], off: usize) -> Option<u32> {
    let slice = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_vorbis_comment(payload: &[u8], tags: &mut MediaFileTags) {
    if payload.len() < 8 {
        return;
    }
    let Some(vendor_len) = read_le_u32(payload, 0) else {
        return;
    };
    let mut pos = 4usize.saturating_add(vendor_len as usize);
    let Some(count) = read_le_u32(payload, pos) else {
        return;
    };
    pos = pos.saturating_add(4);
    for _ in 0..count {
        let Some(len) = read_le_u32(payload, pos) else {
            break;
        };
        pos = pos.saturating_add(4);
        let end = pos.saturating_add(len as usize);
        let Some(raw_bytes) = payload.get(pos..end) else {
            break;
        };
        pos = end;
        let Ok(raw) = std::str::from_utf8(raw_bytes) else {
            continue;
        };
        let Some((k, v)) = raw.split_once('=') else {
            continue;
        };
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match k.to_ascii_uppercase().as_str() {
            "TITLE" if tags.title.is_none() => tags.title = Some(val.to_string()),
            "ARTIST" if tags.artist.is_none() => tags.artist = Some(val.to_string()),
            "ALBUM" if tags.album.is_none() => tags.album = Some(val.to_string()),
            "LYRICS" | "UNSYNCEDLYRICS" if tags.lyrics.is_none() => {
                tags.lyrics = Some(val.to_string())
            }
            _ => {}
        }
    }
}

fn parse_flac_picture(payload: &[u8]) -> Option<EmbeddedCover> {
    if payload.len() < 32 {
        return None;
    }
    let mut pos = 4usize; // skip picture type
    let mime_len = read_be_u32(payload, pos)? as usize;
    pos = pos.saturating_add(4);
    let mime_bytes = payload.get(pos..pos.saturating_add(mime_len))?;
    let mime_str = std::str::from_utf8(mime_bytes).unwrap_or("image/jpeg");
    pos = pos.saturating_add(mime_len);
    let desc_len = read_be_u32(payload, pos)? as usize;
    pos = pos.saturating_add(4).saturating_add(desc_len).saturating_add(16);
    let data_len = read_be_u32(payload, pos)? as usize;
    pos = pos.saturating_add(4);
    if data_len == 0 {
        return None;
    }
    let bytes = payload.get(pos..pos.saturating_add(data_len))?.to_vec();
    let mime = detect_image_mime(&bytes).unwrap_or_else(|| {
        if mime_str.to_ascii_lowercase().contains("png") {
            "image/png"
        } else {
            "image/jpeg"
        }
    });
    Some(EmbeddedCover { bytes, mime })
}

fn read_flac_tags(file: &mut File, want_cover: bool) -> (MediaFileTags, Option<EmbeddedCover>) {
    let mut tags = MediaFileTags::default();
    let mut cover = None;
    let mut pos = 4u64;
    loop {
        let Ok(hdr) = read_range_at(file, pos, 4) else {
            break;
        };
        if hdr.len() < 4 {
            break;
        }
        let is_last = (hdr[0] & 0x80) != 0;
        let block_type = hdr[0] & 0x7F;
        let len = ((hdr[1] as u64) << 16) | ((hdr[2] as u64) << 8) | (hdr[3] as u64);
        pos += 4;
        if len > MAX_METADATA_CHUNK {
            break;
        }
        match block_type {
            0 if len >= 18 => {
                if let Ok(si) = read_range_at(file, pos, 18) {
                    if si.len() >= 18 {
                        let rate = ((si[10] as u64) << 12)
                            | ((si[11] as u64) << 4)
                            | ((si[12] as u64) >> 4);
                        let total_hi = (si[13] & 0x0F) as u64;
                        let total_lo = u32::from_be_bytes([si[14], si[15], si[16], si[17]]) as u64;
                        let total_samples = (total_hi << 32) | total_lo;
                        if rate > 0 && total_samples > 0 {
                            tags.duration_sec = (total_samples + rate / 2) / rate;
                        }
                    }
                }
            }
            4 => {
                if let Ok(payload) = read_range_at(file, pos, len as usize) {
                    parse_vorbis_comment(&payload, &mut tags);
                }
            }
            6 => {
                tags.has_cover = true;
                if want_cover && cover.is_none() {
                    if let Ok(payload) = read_range_at(file, pos, len as usize) {
                        cover = parse_flac_picture(&payload);
                    }
                }
            }
            _ => {}
        }
        pos = pos.saturating_add(len);
        if is_last {
            break;
        }
    }
    (tags, cover)
}

#[derive(Clone, Copy)]
struct BoxSpan {
    box_type: [u8; 4],
    content: usize,
    end: usize,
}

fn scan_child_boxes(buf: &[u8], start: usize, end: usize) -> Vec<BoxSpan> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 8 <= end {
        let Some(raw_size) = read_be_u32(buf, pos) else {
            break;
        };
        let box_type = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
        let mut header = 8usize;
        let mut size = raw_size as u64;
        if raw_size == 1 {
            let Some(ext_size) = read_be_u64(buf, pos + 8) else {
                break;
            };
            size = ext_size;
            header = 16;
        } else if raw_size == 0 {
            size = (end - pos) as u64;
        }
        if size < header as u64 {
            break;
        }
        let box_end = match (pos as u64).checked_add(size) {
            Some(e) if e <= end as u64 => e as usize,
            _ => break,
        };
        out.push(BoxSpan {
            box_type,
            content: pos + header,
            end: box_end,
        });
        pos = box_end;
    }
    out
}

fn find_top_level_mp4_box(file: &mut File, file_size: u64, target: [u8; 4]) -> Option<(u64, u64)> {
    let mut pos = 0u64;
    while pos + 8 <= file_size {
        let hdr = read_range_at(file, pos, 16).ok()?;
        if hdr.len() < 8 {
            break;
        }
        let raw_size = read_be_u32(&hdr, 0)?;
        let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let mut header = 8u64;
        let mut size = raw_size as u64;
        if raw_size == 1 {
            if hdr.len() < 16 {
                break;
            }
            size = read_be_u64(&hdr, 8)?;
            header = 16;
        } else if raw_size == 0 {
            size = file_size - pos;
        }
        if size < header || pos.saturating_add(size) > file_size {
            break;
        }
        if box_type == target {
            return Some((pos + header, pos + size));
        }
        pos = pos.saturating_add(size);
    }
    None
}

fn parse_mvhd_duration(buf: &[u8], content: usize, end: usize) -> u64 {
    if content + 20 > end {
        return 0;
    }
    let version = buf[content];
    if version == 1 {
        if content + 32 > end {
            return 0;
        }
        let Some(timescale) = read_be_u32(buf, content + 20) else {
            return 0;
        };
        let Some(duration) = read_be_u64(buf, content + 24) else {
            return 0;
        };
        if timescale > 0 && duration > 0 {
            return (duration + (timescale as u64) / 2) / timescale as u64;
        }
        return 0;
    }
    let Some(timescale) = read_be_u32(buf, content + 12) else {
        return 0;
    };
    let Some(duration) = read_be_u32(buf, content + 16) else {
        return 0;
    };
    if timescale > 0 && duration > 0 {
        ((duration as u64) + (timescale as u64) / 2) / timescale as u64
    } else {
        0
    }
}

fn read_mp4_tags(
    file: &mut File,
    file_size: u64,
    want_cover: bool,
) -> (MediaFileTags, Option<EmbeddedCover>) {
    let mut tags = MediaFileTags::default();
    let mut cover = None;
    let Some((moov_content, moov_end)) = find_top_level_mp4_box(file, file_size, *b"moov") else {
        return (tags, cover);
    };
    let moov_len = moov_end.saturating_sub(moov_content);
    if moov_len == 0 || moov_len > MAX_METADATA_CHUNK {
        return (tags, cover);
    }
    let Ok(moov_buf) = read_range_at(file, moov_content, moov_len as usize) else {
        return (tags, cover);
    };
    let children = scan_child_boxes(&moov_buf, 0, moov_buf.len());
    if let Some(mvhd) = children.iter().find(|b| &b.box_type == b"mvhd") {
        tags.duration_sec = parse_mvhd_duration(&moov_buf, mvhd.content, mvhd.end);
    }
    // Check udta -> meta -> ilst
    let Some(udta) = children.iter().find(|b| &b.box_type == b"udta") else {
        return (tags, cover);
    };
    let udta_children = scan_child_boxes(&moov_buf, udta.content, udta.end);
    let Some(meta) = udta_children.iter().find(|b| &b.box_type == b"meta") else {
        return (tags, cover);
    };
    if meta.content + 4 > meta.end {
        return (tags, cover);
    }
    let meta_children = scan_child_boxes(&moov_buf, meta.content + 4, meta.end);
    let Some(ilst) = meta_children.iter().find(|b| &b.box_type == b"ilst") else {
        return (tags, cover);
    };
    for item in scan_child_boxes(&moov_buf, ilst.content, ilst.end) {
        let item_children = scan_child_boxes(&moov_buf, item.content, item.end);
        let Some(data) = item_children.iter().find(|b| &b.box_type == b"data") else {
            continue;
        };
        if data.content + 8 > data.end {
            continue;
        }
        let Some(raw_flag) = read_be_u32(&moov_buf, data.content) else {
            continue;
        };
        let type_flag = raw_flag & 0x00FF_FFFF;
        let payload = &moov_buf[data.content + 8..data.end];
        if payload.is_empty() {
            continue;
        }
        if &item.box_type == b"covr" {
            tags.has_cover = true;
            if want_cover && cover.is_none() {
                let mime = detect_image_mime(payload)
                    .unwrap_or(if type_flag == 14 { "image/png" } else { "image/jpeg" });
                cover = Some(EmbeddedCover {
                    bytes: payload.to_vec(),
                    mime,
                });
            }
            continue;
        }
        if type_flag == 1 || type_flag == 0 {
            let trimmed = String::from_utf8_lossy(payload)
                .trim_end_matches('\0')
                .trim()
                .to_string();
            if trimmed.is_empty() {
                continue;
            }
            match &item.box_type {
                [0xA9, b'n', b'a', b'm'] if tags.title.is_none() => tags.title = Some(trimmed),
                [0xA9, b'A', b'R', b'T'] if tags.artist.is_none() => tags.artist = Some(trimmed),
                [0xA9, b'a', b'l', b'b'] if tags.album.is_none() => tags.album = Some(trimmed),
                [0xA9, b'l', b'y', b'r'] if tags.lyrics.is_none() => tags.lyrics = Some(trimmed),
                _ => {}
            }
        }
    }
    (tags, cover)
}

fn inspect_media_file(path: &Path, want_cover: bool) -> (MediaFileTags, Option<EmbeddedCover>) {
    let Ok(mut file) = File::open(path) else {
        return (MediaFileTags::default(), None);
    };
    let Ok(meta) = file.metadata() else {
        return (MediaFileTags::default(), None);
    };
    let file_size = meta.len();
    let Ok(head) = read_range_at(&mut file, 0, 12) else {
        return (MediaFileTags::default(), None);
    };
    if head.len() < 8 {
        return (MediaFileTags::default(), None);
    }
    if &head[0..4] == b"fLaC" {
        read_flac_tags(&mut file, want_cover)
    } else if &head[4..8] == b"ftyp" {
        read_mp4_tags(&mut file, file_size, want_cover)
    } else {
        (MediaFileTags::default(), None)
    }
}

pub fn read_media_tags(path: &Path) -> MediaFileTags {
    inspect_media_file(path, false).0
}

pub fn read_embedded_cover(path: &Path) -> Option<EmbeddedCover> {
    inspect_media_file(path, true).1
}

/// Resolves cover artwork for `file_name` inside `media_root`: checks sidecar
/// `thumbnails/<stem>.(jpg|jpeg|png)` first, then embedded MP4 `covr` / FLAC `PICTURE`.
pub fn read_cover_for_file(media_root: &Path, file_name: &str) -> Option<EmbeddedCover> {
    let resolved = resolve_inside_dir(media_root, file_name).ok()?;
    if !resolved.is_file() {
        return None;
    }
    let stem = resolved.file_stem()?.to_str()?;
    let thumbs_dir = media_root.join("thumbnails");
    for ext in IMAGE_EXTENSIONS {
        let sidecar = thumbs_dir.join(format!("{stem}.{ext}"));
        if sidecar.is_file() {
            if let Ok(bytes) = fs::read(&sidecar) {
                if !bytes.is_empty() && bytes.len() <= MAX_COVER_BYTES {
                    let mime = detect_image_mime(&bytes).unwrap_or_else(|| image_mime_for_ext(ext));
                    return Some(EmbeddedCover { bytes, mime });
                }
            }
        }
    }
    read_embedded_cover(&resolved)
}

/// Safely fetches an HTTPS artwork image via Rust (bypasses WebView2 CORS/Referer 429s).
pub async fn fetch_cover_image(url_str: &str) -> Result<EmbeddedCover, String> {
    let parsed = url::Url::parse(url_str).map_err(|_| "Invalid artwork URL".to_string())?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Artwork URL must be HTTPS without embedded credentials".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .no_proxy()
        .referer(false)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let resp = client
        .get(parsed)
        .header("Accept", "image/jpeg, image/png, image/*;q=0.8")
        .send()
        .await
        .map_err(|e| format!("Artwork fetch failed: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("Artwork HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Artwork read failed: {}", e.without_url()))?;
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
        return Err("Artwork size invalid".into());
    }
    let mime = detect_image_mime(&bytes)
        .ok_or_else(|| "Unsupported artwork image format (expected JPEG or PNG)".to_string())?;
    Ok(EmbeddedCover {
        bytes: bytes.to_vec(),
        mime,
    })
}

/// Resolves the actual Windows Downloads known folder (`FOLDERID_Downloads\Soul-SG`),
/// respecting user redirection to any drive (never hardcodes `C:\Users\...`).
#[cfg(windows)]
pub fn windows_downloads_root() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    unsafe {
        let pwstr = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let mut len = 0usize;
        while *pwstr.0.add(len) != 0 {
            len += 1;
        }
        let path_str = OsString::from_wide(std::slice::from_raw_parts(pwstr.0, len))
            .to_string_lossy()
            .to_string();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        if path_str.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(path_str).join("Soul-SG"))
        }
    }
}

#[cfg(not(windows))]
pub fn windows_downloads_root() -> Option<PathBuf> {
    None
}

pub fn songs_dir_for(downloads_root: &Path) -> PathBuf {
    downloads_root.to_path_buf()
}

pub fn drive_root_of(path: &Path) -> Option<String> {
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

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let data = serde_json::to_vec_pretty(value).map_err(|e| format!("serialize failed: {e}"))?;
    let tmp = path.with_extension(format!("json.{}.tmp", next_temp_id()));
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
    let probe = dir.join(format!(".soulsg-dl-probe-{}.tmp", next_temp_id()));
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

pub fn cleanup_abandoned_download_parts(downloads_root: &Path) {
    for dir in [
        downloads_root.to_path_buf(),
        downloads_root.join("lyrics"),
        downloads_root.join("thumbnails"),
    ] {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("part") {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

// ---- Download Location Persistence & SHA-256 Safe Migration ----

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsConfig {
    #[serde(default)]
    pub custom_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsLocationStatus {
    pub folder_path: String,
    pub default_path: String,
    pub is_custom: bool,
    pub drive_root: Option<String>,
    pub drive_available: bool,
    pub drive_total_bytes: u64,
    pub drive_free_bytes: u64,
    pub file_count: usize,
    pub total_bytes: u64,
    pub unavailable_warning: Option<String>,
    pub low_space_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsMigrationProgress {
    pub stage: String,
    pub current: usize,
    pub total: usize,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeDownloadsDirResult {
    pub status: DownloadsLocationStatus,
    pub migrated_count: usize,
    pub migrated_bytes: u64,
    pub kept_in_old_location: bool,
    pub file_mapping: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationJournalEntry {
    src: String,
    dst: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationJournal {
    old_dir: String,
    new_dir: String,
    phase: String, // "copying" | "verified" | "committed"
    files: Vec<MigrationJournalEntry>,
}

#[derive(Clone)]
pub struct DownloadsLocationManager {
    config_path: PathBuf,
    journal_path: PathBuf,
    default_root: PathBuf,
    inner: Arc<Mutex<DownloadsConfig>>,
}

impl DownloadsLocationManager {
    pub fn load(data_dir: &Path, default_root: PathBuf) -> Self {
        let config_path = data_dir.join("downloads-config.json");
        let journal_path = data_dir.join("downloads-migration.json");

        // Reconcile any interrupted migration safely before loading config.
        if let Ok(raw) = fs::read_to_string(&journal_path) {
            if let Ok(journal) = serde_json::from_str::<MigrationJournal>(&raw) {
                match journal.phase.as_str() {
                    "committed" => {
                        // Config already switched; safe to finish removing verified originals.
                        for entry in &journal.files {
                            let src = Path::new(&entry.src);
                            let dst = Path::new(&entry.dst);
                            if src.is_file()
                                && dst.is_file()
                                && sha256_file(dst).ok().as_deref() == Some(entry.sha256.as_str())
                            {
                                let _ = fs::remove_file(src);
                            }
                        }
                        let _ = fs::remove_file(&journal_path);
                    }
                    _ => {
                        // Never switch config or delete originals after an interrupted copy.
                        let _ = fs::remove_file(&journal_path);
                    }
                }
            }
        }

        let cfg = fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str::<DownloadsConfig>(&s).ok())
            .unwrap_or_default();

        Self {
            config_path,
            journal_path,
            default_root,
            inner: Arc::new(Mutex::new(cfg)),
        }
    }

    pub fn default_root(&self) -> PathBuf {
        self.default_root.clone()
    }

    /// Returns the currently configured downloads root. NEVER silently falls back
    /// to C:\ when a user-selected custom drive is disconnected.
    pub fn root(&self) -> PathBuf {
        let guard = self.inner.lock().unwrap();
        if let Some(ref custom) = guard.custom_dir {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        self.default_root.clone()
    }

    pub fn is_available(&self) -> Result<PathBuf, String> {
        let dir = self.root();
        let root = drive_root_of(&dir);
        let root_exists = root.as_ref().map(|r| Path::new(r).exists()).unwrap_or(true);
        if !dir.exists() && !root_exists {
            return Err(format!(
                "Downloads drive ({}) is disconnected or unavailable. Reconnect the drive or choose another folder in Settings → Storage & Cache — Soul-SG will not silently fall back to C:.",
                root.unwrap_or_else(|| dir.to_string_lossy().to_string())
            ));
        }
        if crate::playback_cache::disk_space_for(&dir).is_none() {
            return Err(format!(
                "Downloads folder ({}) is currently unavailable. Check the drive or choose another location in Settings → Storage & Cache.",
                dir.display()
            ));
        }
        Ok(dir)
    }

    pub fn check_space_for_download(&self, required_bytes: u64) -> Result<(), String> {
        let dir = self.is_available()?;
        if let Some((_total, free)) = crate::playback_cache::disk_space_for(&dir) {
            let need = required_bytes.saturating_add(MIN_DOWNLOAD_FREE_BYTES);
            if free < need {
                return Err(format!(
                    "Not enough free space in {} ({} MB free, need at least {} MB).",
                    dir.display(),
                    free / 1_000_000,
                    need / 1_000_000
                ));
            }
        }
        Ok(())
    }

    pub fn status(&self) -> DownloadsLocationStatus {
        let (custom_opt, dir) = {
            let guard = self.inner.lock().unwrap();
            let c = guard.custom_dir.clone().filter(|s| !s.trim().is_empty());
            let d = c
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(|| self.default_root.clone());
            (c, d)
        };
        let is_custom = custom_opt.is_some();
        let drive_root = drive_root_of(&dir);
        let root_exists = drive_root
            .as_ref()
            .map(|r| Path::new(r).exists())
            .unwrap_or(true);

        let (drive_available, drive_total_bytes, drive_free_bytes, unavailable_warning, low_space_warning) =
            if dir.exists() || root_exists {
                if let Some((total, free)) = crate::playback_cache::disk_space_for(&dir) {
                    let low = if free < 100 * 1_000_000 {
                        Some(format!(
                            "Low disk space on {} ({} MB free). Downloads may fail if space runs out.",
                            drive_root.clone().unwrap_or_else(|| dir.to_string_lossy().to_string()),
                            free / 1_000_000
                        ))
                    } else {
                        None
                    };
                    (true, total, free, None, low)
                } else {
                    (
                        false,
                        0,
                        0,
                        Some(format!(
                            "Downloads folder ({}) is currently unavailable. Reconnect the drive or pick another folder — Soul-SG will not silently fall back to C:.",
                            dir.display()
                        )),
                        None,
                    )
                }
            } else {
                (
                    false,
                    0,
                    0,
                    Some(format!(
                        "Selected downloads drive ({}) is disconnected or unavailable. Reconnect it or choose another folder — Soul-SG will not silently fall back to C:.",
                        drive_root.clone().unwrap_or_else(|| dir.to_string_lossy().to_string())
                    )),
                    None,
                )
            };

        let (file_count, total_bytes) = if drive_available && dir.exists() {
            let items = list_downloads(&dir);
            (items.len(), items.iter().map(|i| i.size_bytes).sum())
        } else {
            (0, 0)
        };

        DownloadsLocationStatus {
            folder_path: dir.to_string_lossy().to_string(),
            default_path: self.default_root.to_string_lossy().to_string(),
            is_custom,
            drive_root,
            drive_available,
            drive_total_bytes,
            drive_free_bytes,
            file_count,
            total_bytes,
            unavailable_warning,
            low_space_warning,
        }
    }

    pub fn validate_candidate_dir(
        &self,
        raw_dir: &str,
        cache_dir: Option<&Path>,
    ) -> Result<PathBuf, String> {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() {
            return Err("Choose a downloads folder path first.".into());
        }
        let mut p = PathBuf::from(trimmed);
        if !p.is_absolute() {
            return Err("Downloads folder path must be an absolute path.".into());
        }
        if let Some(root) = drive_root_of(&p) {
            let norm_p = p.to_string_lossy().to_ascii_uppercase();
            let norm_r = root.to_ascii_uppercase();
            if norm_p.trim_end_matches('\\') == norm_r.trim_end_matches('\\') {
                p = PathBuf::from(format!("{root}Soul-SG-Downloads"));
            }
        }
        if let Some(cdir) = cache_dir {
            if paths_overlap(&p, cdir) {
                return Err(
                    "Offline Downloads must be stored separately from the Playback Cache folder."
                        .into(),
                );
            }
        }
        probe_writable(&p)?;
        if let Some((_total, free)) = crate::playback_cache::disk_space_for(&p) {
            if free < MIN_DOWNLOAD_FREE_BYTES {
                return Err(format!(
                    "Selected drive only has {} MB free. Choose a location with more free space.",
                    free / 1_000_000
                ));
            }
        }
        Ok(p)
    }

    /// Changes the downloads folder, optionally performing SHA-256 verified migration
    /// of existing downloaded audio, lyrics, and thumbnail files.
    pub fn set_or_migrate_dir<F>(
        &self,
        raw_dir: &str,
        migrate_existing: bool,
        cache_dir: Option<&Path>,
        mut on_progress: F,
    ) -> Result<ChangeDownloadsDirResult, String>
    where
        F: FnMut(DownloadsMigrationProgress),
    {
        let target_dir = self.validate_candidate_dir(raw_dir, cache_dir)?;
        let old_dir = self.root();

        if old_dir
            .to_string_lossy()
            .eq_ignore_ascii_case(&target_dir.to_string_lossy())
        {
            return Ok(ChangeDownloadsDirResult {
                status: self.status(),
                migrated_count: 0,
                migrated_bytes: 0,
                kept_in_old_location: true,
                file_mapping: HashMap::new(),
            });
        }

        let _ = fs::create_dir_all(&target_dir);
        let _ = fs::create_dir_all(target_dir.join("lyrics"));
        let _ = fs::create_dir_all(target_dir.join("thumbnails"));

        let mut migrated_count = 0usize;
        let mut migrated_bytes = 0u64;
        let mut file_mapping = HashMap::new();
        let mut journal_entries: Vec<MigrationJournalEntry> = Vec::new();
        let mut copied_dsts: Vec<PathBuf> = Vec::new();

        if migrate_existing && old_dir.exists() {
            // Collect audio files + sidecars in lyrics/ and thumbnails/.
            let mut to_copy: Vec<(PathBuf, PathBuf, u64, bool /* is_audio */)> = Vec::new();
            if let Ok(rd) = fs::read_dir(&old_dir) {
                for entry in rd.flatten() {
                    let src = entry.path();
                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    if !meta.is_file() || meta.len() == 0 {
                        continue;
                    }
                    let ext = src
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
                        if let Some(name) = src.file_name().map(|n| n.to_os_string()) {
                            to_copy.push((src, target_dir.join(name), meta.len(), true));
                        }
                    }
                }
            }
            for sub in ["lyrics", "thumbnails"] {
                let src_sub = old_dir.join(sub);
                let dst_sub = target_dir.join(sub);
                if let Ok(rd) = fs::read_dir(&src_sub) {
                    for entry in rd.flatten() {
                        let src = entry.path();
                        let Ok(meta) = entry.metadata() else {
                            continue;
                        };
                        if !meta.is_file() || meta.len() == 0 {
                            continue;
                        }
                        if let Some(name) = src.file_name().map(|n| n.to_os_string()) {
                            to_copy.push((src, dst_sub.join(name), meta.len(), false));
                        }
                    }
                }
            }

            let required: u64 = to_copy.iter().map(|(_, _, sz, _)| *sz).sum();
            if let Some((_total, free)) = crate::playback_cache::disk_space_for(&target_dir) {
                if free < required.saturating_add(MIGRATION_FREE_BUFFER_BYTES) {
                    return Err(format!(
                        "Not enough free space in {} to migrate {} MB of downloads (need at least {} MB free).",
                        target_dir.display(),
                        (required / 1_000_000).max(1),
                        (required.saturating_add(MIGRATION_FREE_BUFFER_BYTES) / 1_000_000).max(1)
                    ));
                }
            }

            let total = to_copy.len();
            for (idx, (src, dst, _sz, is_audio)) in to_copy.iter().enumerate() {
                let file_name = src
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                on_progress(DownloadsMigrationProgress {
                    stage: "copying".into(),
                    current: idx + 1,
                    total,
                    file_name,
                });
                let dst_existed = dst.exists();
                match copy_file_sha256_verified(src, dst) {
                    Ok((size, hash)) => {
                        if !dst_existed {
                            copied_dsts.push(dst.clone());
                        }
                        journal_entries.push(MigrationJournalEntry {
                            src: src.to_string_lossy().to_string(),
                            dst: dst.to_string_lossy().to_string(),
                            sha256: hash,
                            size_bytes: size,
                        });
                        if *is_audio {
                            migrated_count += 1;
                            migrated_bytes = migrated_bytes.saturating_add(size);
                            file_mapping.insert(
                                src.to_string_lossy().to_string(),
                                dst.to_string_lossy().to_string(),
                            );
                        }
                    }
                    Err(e) => {
                        // Roll back only files we newly created; leave originals untouched.
                        for cp in copied_dsts {
                            let _ = fs::remove_file(cp);
                        }
                        return Err(format!(
                            "Download migration failed ({e}). Your existing downloads remain untouched in {}.",
                            old_dir.display()
                        ));
                    }
                }
            }

            // Persist verified journal BEFORE updating config.
            let journal = MigrationJournal {
                old_dir: old_dir.to_string_lossy().to_string(),
                new_dir: target_dir.to_string_lossy().to_string(),
                phase: "verified".into(),
                files: journal_entries.clone(),
            };
            write_json_atomic(&self.journal_path, &journal)?;
        }

        // Persist new downloads location config (None if equal to default path).
        let is_default = target_dir
            .to_string_lossy()
            .eq_ignore_ascii_case(&self.default_root.to_string_lossy());
        {
            let mut guard = self.inner.lock().unwrap();
            guard.custom_dir = if is_default {
                None
            } else {
                Some(target_dir.to_string_lossy().to_string())
            };
            if let Err(e) = write_json_atomic(&self.config_path, &*guard) {
                for cp in copied_dsts {
                    let _ = fs::remove_file(cp);
                }
                let _ = fs::remove_file(&self.journal_path);
                return Err(format!("Failed to save downloads location: {e}"));
            }
        }

        if migrate_existing && !journal_entries.is_empty() {
            // Mark journal committed, then delete originals ONLY after SHA-256 verification + config commit.
            let journal = MigrationJournal {
                old_dir: old_dir.to_string_lossy().to_string(),
                new_dir: target_dir.to_string_lossy().to_string(),
                phase: "committed".into(),
                files: journal_entries.clone(),
            };
            let _ = write_json_atomic(&self.journal_path, &journal);
            for entry in &journal_entries {
                let src = Path::new(&entry.src);
                let dst = Path::new(&entry.dst);
                if src.is_file()
                    && dst.is_file()
                    && sha256_file(dst).ok().as_deref() == Some(entry.sha256.as_str())
                {
                    let _ = fs::remove_file(src);
                }
            }
            let _ = fs::remove_file(&self.journal_path);
        }

        Ok(ChangeDownloadsDirResult {
            status: self.status(),
            migrated_count,
            migrated_bytes,
            kept_in_old_location: !migrate_existing,
            file_mapping,
        })
    }
}

/// Safely migrates existing valid downloads from the legacy hidden LocalAppData
/// `media/songs` folder into the visible `Downloads\Soul-SG\` folder.
/// Never deletes a source file until the destination copy is SHA-256 verified.
pub fn migrate_legacy_downloads(legacy_media_root: &Path, downloads_root: &Path) -> usize {
    if !legacy_media_root.exists() {
        return 0;
    }
    let _ = fs::create_dir_all(downloads_root);
    let mut migrated = 0usize;

    let legacy_songs = legacy_media_root.join("songs");
    if let Ok(entries) = fs::read_dir(&legacy_songs) {
        for entry in entries.flatten() {
            let src = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let Some(ext) = src.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let ext_lower = ext.to_ascii_lowercase();
            if !AUDIO_EXTENSIONS.contains(&ext_lower.as_str()) {
                continue;
            }
            let Some(file_name) = src.file_name() else {
                continue;
            };
            let dst = downloads_root.join(file_name);
            if dst.is_file() {
                if let (Ok(sh), Ok(dh)) = (sha256_file(&src), sha256_file(&dst)) {
                    if sh == dh {
                        let _ = fs::remove_file(&src);
                        continue;
                    }
                }
            }
            if let Ok((copied, _hash)) = copy_file_sha256_verified(&src, &dst) {
                if copied == meta.len() {
                    let _ = fs::remove_file(&src);
                    migrated += 1;
                }
            }
        }
    }

    for sub in ["lyrics", "thumbnails"] {
        let src_sub = legacy_media_root.join(sub);
        let dst_sub = downloads_root.join(sub);
        if let Ok(entries) = fs::read_dir(&src_sub) {
            for entry in entries.flatten() {
                let src = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() || meta.len() == 0 {
                    continue;
                }
                let Some(file_name) = src.file_name() else {
                    continue;
                };
                let dst = dst_sub.join(file_name);
                if dst.is_file() {
                    if let (Ok(sh), Ok(dh)) = (sha256_file(&src), sha256_file(&dst)) {
                        if sh == dh {
                            let _ = fs::remove_file(&src);
                            continue;
                        }
                    }
                }
                if let Ok((copied, _hash)) = copy_file_sha256_verified(&src, &dst) {
                    if copied == meta.len() {
                        let _ = fs::remove_file(&src);
                    }
                }
            }
        }
    }
    migrated
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsStats {
    pub folder_path: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub drive_free_bytes: u64,
}

pub fn downloads_stats(downloads_root: &Path) -> DownloadsStats {
    let items = list_downloads(downloads_root);
    let total_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
    let drive_free_bytes = crate::playback_cache::disk_space_for(downloads_root)
        .map(|(_, free)| free)
        .unwrap_or(0);
    DownloadsStats {
        folder_path: downloads_root.to_string_lossy().to_string(),
        file_count: items.len(),
        total_bytes,
        drive_free_bytes,
    }
}

pub fn save_audio(
    media_root: &Path,
    name: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let ext = normalize_ext(extension);
    if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!("Unsupported audio extension: .{ext}"));
    }
    if bytes.is_empty() || bytes.len() > MAX_AUDIO_BYTES {
        return Err("Invalid audio byte length".into());
    }
    let dir = songs_dir_for(media_root);
    fs::create_dir_all(&dir).map_err(|e| format_fs_error("create_dir_all failed", &e))?;
    let base = clean_file_name(name);
    let tmp = dir.join(format!("{base}.{}.part", next_temp_id()));
    {
        let mut f =
            File::create(&tmp).map_err(|e| format_fs_error("create temp file failed", &e))?;
        f.write_all(bytes)
            .map_err(|e| format!("write temp file failed: {e}"))?;
        f.flush().map_err(|e| format!("flush temp file failed: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("sync temp file failed: {e}"))?;
    }
    if let Err(e) = validate_audio_magic(&tmp, &ext) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    finalize_temp_file(&dir, &tmp, &base, &ext, bytes.len() as u64)
}

fn pick_final_path(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut target = dir.join(format!("{base}.{ext}"));
    let mut n = 2u32;
    while target.exists() {
        target = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    target
}

fn finalize_temp_file(
    dir: &Path,
    tmp: &Path,
    base: &str,
    ext: &str,
    expected_bytes: u64,
) -> Result<String, String> {
    let target = pick_final_path(dir, base, ext);
    if let Err(e) = fs::rename(tmp, &target) {
        let _ = fs::remove_file(tmp);
        return Err(format!("atomic rename failed: {e}"));
    }
    let meta = fs::metadata(&target).map_err(|e| format!("post-rename stat failed: {e}"))?;
    if meta.len() == 0 || meta.len() != expected_bytes {
        return Err(format!(
            "size verification mismatch after finalize: expected {expected_bytes}, got {}",
            meta.len()
        ));
    }
    Ok(target.to_string_lossy().to_string())
}

struct ActiveDownload {
    dir: PathBuf,
    temp_path: PathBuf,
    base_name: String,
    ext: String,
    file: Option<File>,
    bytes_written: u64,
}

#[derive(Clone, Default)]
pub struct DownloadSessionStore {
    sessions: Arc<Mutex<HashMap<String, ActiveDownload>>>,
}

fn format_fs_error(stage: &str, err: &std::io::Error) -> String {
    let hint = match err.raw_os_error() {
        Some(2) | Some(5) => {
            " (possible Windows Controlled Folder Access or folder permission block)"
        }
        _ => "",
    };
    format!("{stage}: {err}{hint}")
}

impl DownloadSessionStore {
    pub fn begin(&self, media_root: &Path, name: &str, extension: &str) -> Result<String, String> {
        let ext = normalize_ext(extension);
        if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            return Err(format!("Unsupported audio extension: .{ext}"));
        }
        let dir = songs_dir_for(media_root);
        fs::create_dir_all(&dir).map_err(|e| format_fs_error("create_dir_all failed", &e))?;
        let base_name = clean_file_name(name);
        let session_id = format!("dl-{}", next_temp_id());
        let temp_path = dir.join(format!("{base_name}.{session_id}.part"));
        let file =
            File::create(&temp_path).map_err(|e| format_fs_error("create temp file failed", &e))?;
        let mut map = self.sessions.lock().unwrap();
        map.insert(
            session_id.clone(),
            ActiveDownload {
                dir,
                temp_path,
                base_name,
                ext,
                file: Some(file),
                bytes_written: 0,
            },
        );
        Ok(session_id)
    }

    pub fn append(&self, session_id: &str, chunk: &[u8]) -> Result<u64, String> {
        let mut map = self.sessions.lock().unwrap();
        let entry = map
            .get_mut(session_id)
            .ok_or_else(|| "Unknown or closed download session".to_string())?;
        let next_total = entry.bytes_written.saturating_add(chunk.len() as u64);
        if next_total > MAX_AUDIO_BYTES as u64 {
            return Err(format!(
                "Download exceeds maximum size ({MAX_AUDIO_BYTES} bytes)"
            ));
        }
        let file = entry
            .file
            .as_mut()
            .ok_or_else(|| "Download file handle already closed".to_string())?;
        file.write_all(chunk)
            .map_err(|e| format!("write chunk failed: {e}"))?;
        entry.bytes_written = next_total;
        Ok(next_total)
    }

    pub fn commit(&self, session_id: &str, expected_bytes: Option<u64>) -> Result<String, String> {
        let mut entry = {
            let mut map = self.sessions.lock().unwrap();
            map.remove(session_id)
                .ok_or_else(|| "Unknown or already-finalized download session".to_string())?
        };
        if let Some(mut file) = entry.file.take() {
            if let Err(e) = file.flush().and_then(|_| file.sync_all()) {
                drop(file);
                let _ = fs::remove_file(&entry.temp_path);
                return Err(format!("flush/sync failed: {e}"));
            }
            drop(file);
        }
        if entry.bytes_written == 0 {
            let _ = fs::remove_file(&entry.temp_path);
            return Err("Download produced 0 bytes".into());
        }
        if let Some(expected) = expected_bytes {
            if expected != entry.bytes_written {
                let _ = fs::remove_file(&entry.temp_path);
                return Err(format!(
                    "Incomplete download write: expected {expected} bytes, wrote {}",
                    entry.bytes_written
                ));
            }
        }
        if let Err(e) = validate_audio_magic(&entry.temp_path, &entry.ext) {
            let _ = fs::remove_file(&entry.temp_path);
            return Err(format!("Downloaded file failed audio validation: {e}"));
        }
        finalize_temp_file(
            &entry.dir,
            &entry.temp_path,
            &entry.base_name,
            &entry.ext,
            entry.bytes_written,
        )
    }

    pub fn abort(&self, session_id: &str) -> bool {
        let entry = {
            let mut map = self.sessions.lock().unwrap();
            map.remove(session_id)
        };
        if let Some(mut e) = entry {
            drop(e.file.take());
            let _ = fs::remove_file(&e.temp_path);
            true
        } else {
            false
        }
    }
}

/// Atomically writes sidecar lyrics (`.ttml` or `.lrc`) into `<media_root>\lyrics`.
pub fn save_lyrics(
    media_root: &Path,
    name: &str,
    extension: &str,
    content: &str,
) -> Result<String, String> {
    let ext = normalize_ext(extension);
    if !LYRICS_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!("Unsupported lyrics extension: .{ext}"));
    }
    if content.trim().is_empty() || content.len() > MAX_LYRICS_BYTES {
        return Err("Invalid lyrics content length".into());
    }
    let dir = media_root.join("lyrics");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = clean_file_name(name);
    let target = dir.join(format!("{base}.{ext}"));
    let tmp = dir.join(format!("{base}.{ext}.{}.part", next_temp_id()));
    {
        let mut f = File::create(&tmp).map_err(|e| format!("create lyrics tmp failed: {e}"))?;
        f.write_all(content.as_bytes())
            .and_then(|_| f.flush())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("write lyrics tmp failed: {e}"))?;
    }
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename lyrics tmp failed: {e}")
    })?;
    Ok(target.to_string_lossy().to_string())
}

/// Atomically writes static artwork thumbnail (`.jpg` or `.png`) into `<media_root>\thumbnails`.
pub fn save_thumbnail(
    media_root: &Path,
    name: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let ext = normalize_ext(extension);
    if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!("Unsupported thumbnail extension: .{ext}"));
    }
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
        return Err("Invalid thumbnail size".into());
    }
    if detect_image_mime(bytes).is_none() {
        return Err("Thumbnail bytes are not a valid JPEG or PNG image".into());
    }
    let dir = media_root.join("thumbnails");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = clean_file_name(name);
    let target = dir.join(format!("{base}.{ext}"));
    let tmp = dir.join(format!("{base}.{ext}.{}.part", next_temp_id()));
    {
        let mut f = File::create(&tmp).map_err(|e| format!("create thumb tmp failed: {e}"))?;
        f.write_all(bytes)
            .and_then(|_| f.flush())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("write thumb tmp failed: {e}"))?;
    }
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename thumb tmp failed: {e}")
    })?;
    Ok(target.to_string_lossy().to_string())
}

/// Looks up matching lyrics (sidecar `.ttml` -> sidecar `.lrc` -> embedded `©lyr`/`LYRICS`)
/// for a given song path or lyrics path inside the downloads folder.
pub fn read_lyrics_for_path(media_root: &Path, candidate_path: &str) -> Option<ReadLyricsResult> {
    let lyrics_dir = media_root.join("lyrics");
    if let Ok(resolved) = resolve_inside_dir(&lyrics_dir, candidate_path) {
        if let Some(ext) = resolved.extension().and_then(|e| e.to_str()) {
            let ext_lower = ext.to_ascii_lowercase();
            if LYRICS_EXTENSIONS.contains(&ext_lower.as_str()) && resolved.is_file() {
                let content = fs::read_to_string(&resolved).ok()?;
                if !content.trim().is_empty() {
                    return Some(ReadLyricsResult {
                        ext: ext_lower,
                        content,
                    });
                }
            }
        }
    }
    let songs_dir = songs_dir_for(media_root);
    let song_resolved = resolve_inside_dir(&songs_dir, candidate_path).ok()?;
    let stem = song_resolved.file_stem()?.to_str()?;
    for ext in LYRICS_EXTENSIONS {
        let sidecar = lyrics_dir.join(format!("{stem}.{ext}"));
        if sidecar.is_file() {
            if let Ok(content) = fs::read_to_string(&sidecar) {
                if !content.trim().is_empty() {
                    return Some(ReadLyricsResult {
                        ext: (*ext).to_string(),
                        content,
                    });
                }
            }
        }
    }
    // Fallback: embedded lyrics tag (`©lyr` in M4A/MP4, `LYRICS` in FLAC).
    let tags = read_media_tags(&song_resolved);
    if let Some(embedded) = tags.lyrics {
        if !embedded.trim().is_empty() {
            let ext = if embedded.trim_start().starts_with('<') && embedded.contains("</tt") {
                "ttml"
            } else {
                "lrc"
            };
            return Some(ReadLyricsResult {
                ext: ext.to_string(),
                content: embedded,
            });
        }
    }
    None
}

/// Removes a downloaded audio file plus matching lyrics and static thumbnail sidecars.
pub fn remove_download_with_sidecars(media_root: &Path, candidate_path: &str) -> bool {
    let Ok(resolved) = resolve_inside_dir(media_root, candidate_path) else {
        return false;
    };
    let stem = resolved
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string());
    if fs::remove_file(&resolved).is_err() {
        return false;
    }
    if let Some(stem) = stem {
        for ext in LYRICS_EXTENSIONS {
            let _ = fs::remove_file(media_root.join("lyrics").join(format!("{stem}.{ext}")));
        }
        for ext in IMAGE_EXTENSIONS {
            let _ = fs::remove_file(media_root.join("thumbnails").join(format!("{stem}.{ext}")));
        }
    }
    true
}

fn find_sidecar_ext(dir: &Path, stem: &str, exts: &[&str]) -> Option<String> {
    for ext in exts {
        if dir.join(format!("{stem}.{ext}")).is_file() {
            return Some((*ext).to_string());
        }
    }
    None
}

/// Lists downloaded audio files with embedded metadata tags, duration, cover URL, and sidecar flags.
pub fn list_downloads(media_root: &Path) -> Vec<ListedDownloadFile> {
    let songs_dir = songs_dir_for(media_root);
    let lyrics_dir = media_root.join("lyrics");
    let thumbs_dir = media_root.join("thumbnails");
    let Ok(entries) = fs::read_dir(&songs_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let path = entry.path();
        let Some(ext_os) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext = ext_os.to_ascii_lowercase();
        if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);

        let tags = read_media_tags(&path);
        let sidecar_lyrics = find_sidecar_ext(&lyrics_dir, &stem, LYRICS_EXTENSIONS);
        let lyrics_ext = sidecar_lyrics.or_else(|| {
            tags.lyrics.as_ref().map(|l| {
                if l.trim_start().starts_with('<') && l.contains("</tt") {
                    "ttml".to_string()
                } else {
                    "lrc".to_string()
                }
            })
        });
        let animated_art_ext = find_sidecar_ext(&thumbs_dir, &stem, ANIMATED_ART_EXTENSIONS);
        let sidecar_cover = find_sidecar_ext(&thumbs_dir, &stem, IMAGE_EXTENSIONS).is_some();
        let has_cover = sidecar_cover || tags.has_cover;
        let cover_url = if has_cover {
            Some(format!(
                "bitchord-cover://track/{}",
                encode_uri_component(&file_name)
            ))
        } else {
            None
        };

        items.push(ListedDownloadFile {
            path: path.to_string_lossy().to_string(),
            file_name,
            stem,
            ext,
            size_bytes: meta.len(),
            mtime_ms,
            lyrics_ext,
            animated_art_ext,
            title: tags.title,
            artist: tags.artist,
            album: tags.album,
            duration_sec: tags.duration_sec,
            has_cover,
            cover_url,
        });
    }
    items.sort_by(|a, b| b.mtime_ms.total_cmp(&a.mtime_ms));
    items
}

/// Parses an RFC 9110 single byte range header (e.g. `bytes=0-1023`, `bytes=500-`, `bytes=-256`).
pub fn parse_byte_range(header: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    if start_str.is_empty() {
        let suffix: u64 = end_str.trim().parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let len = suffix.min(total_len);
        return Some((total_len - len, total_len - 1));
    }
    let start: u64 = start_str.trim().parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_str.trim().is_empty() {
        (start + MAX_RANGE_CHUNK_BYTES - 1).min(total_len - 1)
    } else {
        end_str
            .trim()
            .parse::<u64>()
            .ok()?
            .min(total_len - 1)
            .min(start + MAX_RANGE_CHUNK_BYTES - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

#[derive(Debug, PartialEq, Eq)]
pub struct RangeReadResult {
    pub status: u16,
    pub content_type: &'static str,
    pub content_range: Option<String>,
    pub total_len: u64,
    pub body: Vec<u8>,
}

pub fn read_audio_range(path: &Path, range_header: Option<&str>) -> Result<RangeReadResult, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed to open audio file: {e}"))?;
    let total_len = file
        .metadata()
        .map_err(|e| format!("Failed to stat audio file: {e}"))?
        .len();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let content_type = audio_mime_for_ext(ext);

    if let Some(raw_range) = range_header {
        let Some((start, end)) = parse_byte_range(raw_range, total_len) else {
            return Ok(RangeReadResult {
                status: 416,
                content_type,
                content_range: Some(format!("bytes */{total_len}")),
                total_len,
                body: Vec::new(),
            });
        };
        let to_read = (end - start + 1) as usize;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| format!("Seek failed: {e}"))?;
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf)
            .map_err(|e| format!("Read failed: {e}"))?;
        return Ok(RangeReadResult {
            status: 206,
            content_type,
            content_range: Some(format!("bytes {start}-{end}/{total_len}")),
            total_len,
            body: buf,
        });
    }

    let to_read = total_len.min(MAX_RANGE_CHUNK_BYTES) as usize;
    let mut buf = vec![0u8; to_read];
    file.read_exact(&mut buf)
        .map_err(|e| format!("Read failed: {e}"))?;
    let status = if (to_read as u64) < total_len { 206 } else { 200 };
    let content_range = if status == 206 {
        Some(format!("bytes 0-{}/{total_len}", to_read - 1))
    } else {
        None
    };
    Ok(RangeReadResult {
        status,
        content_type,
        content_range,
        total_len,
        body: buf,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "soulsg-dl-test-{tag}-{}-{}",
            std::process::id(),
            next_temp_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(dir.join("lyrics")).unwrap();
        fs::create_dir_all(dir.join("thumbnails")).unwrap();
        dir
    }

    fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn mp4_data_item(fourcc: &[u8; 4], type_ind: u32, payload: &[u8]) -> Vec<u8> {
        let mut data_body = Vec::with_capacity(8 + payload.len());
        data_body.extend_from_slice(&type_ind.to_be_bytes());
        data_body.extend_from_slice(&0u32.to_be_bytes());
        data_body.extend_from_slice(payload);
        let data_box = mp4_box(b"data", &data_body);
        mp4_box(fourcc, &data_box)
    }

    fn make_tagged_m4a(title: &str, artist: &str, album: &str, lyrics: &str, jpeg: &[u8]) -> Vec<u8> {
        let ftyp = mp4_box(b"ftyp", b"M4A \0\0\0\0isom");
        let mut mvhd_body = vec![0u8; 100];
        mvhd_body[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale
        mvhd_body[16..20].copy_from_slice(&213_000u32.to_be_bytes()); // 213s
        let mvhd = mp4_box(b"mvhd", &mvhd_body);
        let mut ilst_body = Vec::new();
        ilst_body.extend_from_slice(&mp4_data_item(&[0xA9, b'n', b'a', b'm'], 1, title.as_bytes()));
        ilst_body.extend_from_slice(&mp4_data_item(&[0xA9, b'A', b'R', b'T'], 1, artist.as_bytes()));
        ilst_body.extend_from_slice(&mp4_data_item(&[0xA9, b'a', b'l', b'b'], 1, album.as_bytes()));
        ilst_body.extend_from_slice(&mp4_data_item(&[0xA9, b'l', b'y', b'r'], 1, lyrics.as_bytes()));
        ilst_body.extend_from_slice(&mp4_data_item(b"covr", 13, jpeg));
        let ilst = mp4_box(b"ilst", &ilst_body);
        let mut meta_body = vec![0u8; 4];
        meta_body.extend_from_slice(&mp4_box(b"hdlr", &[0u8; 25]));
        meta_body.extend_from_slice(&ilst);
        let udta = mp4_box(b"udta", &mp4_box(b"meta", &meta_body));
        let mut moov_body = Vec::new();
        moov_body.extend_from_slice(&mvhd);
        moov_body.extend_from_slice(&udta);
        let moov = mp4_box(b"moov", &moov_body);
        let mdat = mp4_box(b"mdat", &[1, 2, 3, 4]);
        let mut all = Vec::new();
        all.extend_from_slice(&ftyp);
        all.extend_from_slice(&moov);
        all.extend_from_slice(&mdat);
        all
    }

    #[test]
    fn filename_sanitization_and_reserved_names() {
        assert_eq!(clean_file_name("AC/DC: Back in Black?"), "AC-DC- Back in Black-");
        assert_eq!(clean_file_name("CON"), "Track");
        assert_eq!(clean_file_name("com1"), "Track");
        assert_eq!(clean_file_name("日本語ソング ★"), "日本語ソング ★");
        assert_eq!(clean_file_name("   ...  "), "Track");
    }

    #[test]
    fn percent_decode_preserves_plus_sign() {
        assert_eq!(percent_decode_path("A+B%20-%20C%26D.m4a"), "A+B - C&D.m4a");
    }

    #[test]
    fn path_traversal_is_rejected() {
        let root = temp_root("traversal");
        assert!(resolve_inside_dir(&root, "../secret.txt").is_err());
        assert!(resolve_inside_dir(&root, r"..\..\Windows\win.ini").is_err());
        assert!(resolve_inside_dir(&root, r"C:\Windows\System32\cmd.exe").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extracts_embedded_m4a_tags_cover_and_lyrics() {
        let root = temp_root("tags");
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
        let m4a = make_tagged_m4a(
            "Bangles",
            "Sanju Rathod, G-SPXRK",
            "Bangles Single",
            "[00:01.00]Embedded line",
            &jpeg,
        );
        let audio_path = save_audio(&root, "Sanju Rathod, G-SPXRK - Bangles", "m4a", &m4a).unwrap();

        let listed = list_downloads(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title.as_deref(), Some("Bangles"));
        assert_eq!(listed[0].artist.as_deref(), Some("Sanju Rathod, G-SPXRK"));
        assert_eq!(listed[0].album.as_deref(), Some("Bangles Single"));
        assert_eq!(listed[0].duration_sec, 213);
        assert!(listed[0].has_cover);
        assert!(listed[0].cover_url.as_deref().unwrap().starts_with("bitchord-cover://track/"));
        assert_eq!(listed[0].lyrics_ext.as_deref(), Some("lrc"));

        let cover = read_cover_for_file(&root, &listed[0].file_name).unwrap();
        assert_eq!(cover.mime, "image/jpeg");
        assert_eq!(cover.bytes, jpeg);

        let lyr = read_lyrics_for_path(&root, &audio_path).unwrap();
        assert_eq!(lyr.ext, "lrc");
        assert_eq!(lyr.content, "[00:01.00]Embedded line");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_and_read_lyrics_and_sidecar_thumbnail_contract() {
        let root = temp_root("contract");
        let audio_path = save_audio(&root, "Test Track", "mp3", b"ID3FAKEAUDIOBYTES").unwrap();
        save_lyrics(&root, "Test Track", "lrc", "[00:01.00]Line One").unwrap();
        let png = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
        save_thumbnail(&root, "Test Track", "png", &png).unwrap();

        let listed = list_downloads(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].file_name, "Test Track.mp3");
        assert_eq!(listed[0].stem, "Test Track");
        assert_eq!(listed[0].ext, "mp3");
        assert_eq!(listed[0].size_bytes, 17);
        assert_eq!(listed[0].lyrics_ext.as_deref(), Some("lrc"));
        assert!(listed[0].has_cover);
        let cover = read_cover_for_file(&root, "Test Track.mp3").unwrap();
        assert_eq!(cover.mime, "image/png");

        let lr = read_lyrics_for_path(&root, &audio_path).unwrap();
        assert_eq!(lr.ext, "lrc");
        assert_eq!(lr.content, "[00:01.00]Line One");

        // .ttml takes precedence over .lrc when both exist.
        save_lyrics(&root, "Test Track", "ttml", "<tt><body></body></tt>").unwrap();
        let lr2 = read_lyrics_for_path(&root, &audio_path).unwrap();
        assert_eq!(lr2.ext, "ttml");

        // Deleting removes audio + sidecars cleanly.
        assert!(remove_download_with_sidecars(&root, &audio_path));
        assert!(!root.join("lyrics").join("Test Track.lrc").exists());
        assert!(!root.join("lyrics").join("Test Track.ttml").exists());
        assert!(!root.join("thumbnails").join("Test Track.png").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn downloads_location_persists_keeps_or_migrates_with_sha256() {
        let app_dir = temp_root("loc-app");
        let default_dir = temp_root("loc-default");
        let dir2 = temp_root("loc-dir2");
        let dir3 = temp_root("loc-dir3");

        let audio = save_audio(&default_dir, "KeepMe", "m4a", b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00").unwrap();
        save_lyrics(&default_dir, "KeepMe", "lrc", "[00:00.50]Hello").unwrap();
        let orig_hash = sha256_file(Path::new(&audio)).unwrap();

        let mgr = DownloadsLocationManager::load(&app_dir, default_dir.clone());
        assert_eq!(mgr.root(), default_dir);

        // 1) Change WITHOUT migrating: old file stays in default_dir.
        let r_keep = mgr
            .set_or_migrate_dir(&dir2.to_string_lossy(), false, None, |_| {})
            .unwrap();
        assert!(r_keep.kept_in_old_location);
        assert_eq!(r_keep.migrated_count, 0);
        assert!(Path::new(&audio).is_file());
        assert_eq!(mgr.root(), dir2);

        // Persist check after reload
        let mgr_reloaded = DownloadsLocationManager::load(&app_dir, default_dir.clone());
        assert_eq!(mgr_reloaded.root(), dir2);

        // Save a new song in dir2, then migrate WITH SHA-256 verification to dir3.
        let audio2 = save_audio(&dir2, "MoveMe", "m4a", b"\x00\x00\x00\x18ftypM4A \x01\x02\x03\x04").unwrap();
        save_lyrics(&dir2, "MoveMe", "lrc", "[00:02.00]Moving").unwrap();
        let move_hash = sha256_file(Path::new(&audio2)).unwrap();

        let r_mig = mgr_reloaded
            .set_or_migrate_dir(&dir3.to_string_lossy(), true, None, |_| {})
            .unwrap();
        assert!(!r_mig.kept_in_old_location);
        assert_eq!(r_mig.migrated_count, 1);
        assert!(!Path::new(&audio2).exists());
        let moved_path = dir3.join("MoveMe.m4a");
        assert!(moved_path.is_file());
        assert_eq!(sha256_file(&moved_path).unwrap(), move_hash);
        assert!(dir3.join("lyrics").join("MoveMe.lrc").is_file());
        // Original file in default_dir untouched
        assert_eq!(sha256_file(Path::new(&audio)).unwrap(), orig_hash);

        let _ = fs::remove_dir_all(&app_dir);
        let _ = fs::remove_dir_all(&default_dir);
        let _ = fs::remove_dir_all(&dir2);
        let _ = fs::remove_dir_all(&dir3);
    }

    #[test]
    fn http_range_parsing_and_partial_reads() {
        let root = temp_root("range");
        let p = root.join("sample.flac");
        fs::write(&p, b"0123456789ABCDEF").unwrap();

        let r1 = read_audio_range(&p, Some("bytes=2-5")).unwrap();
        assert_eq!(r1.status, 206);
        assert_eq!(r1.content_type, "audio/flac");
        assert_eq!(r1.content_range.as_deref(), Some("bytes 2-5/16"));
        assert_eq!(r1.body, b"2345");

        let r2 = read_audio_range(&p, Some("bytes=-4")).unwrap();
        assert_eq!(r2.status, 206);
        assert_eq!(r2.body, b"CDEF");

        let r3 = read_audio_range(&p, Some("bytes=99-120")).unwrap();
        assert_eq!(r3.status, 416);
        assert_eq!(r3.content_range.as_deref(), Some("bytes */16"));

        let r4 = read_audio_range(&p, None).unwrap();
        assert_eq!(r4.status, 200);
        assert_eq!(r4.body, b"0123456789ABCDEF");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn chunked_atomic_download_lifecycle_and_abort() {
        let root = temp_root("chunked");
        let store = DownloadSessionStore::default();

        let sid = store.begin(&root, "日本語 Track", "m4a").unwrap();
        assert_eq!(store.append(&sid, b"\x00\x00\x00\x18ftyp").unwrap(), 8);
        assert_eq!(store.append(&sid, b"M4A \x00\x00\x00\x00").unwrap(), 16);
        let final_path = store.commit(&sid, Some(16)).unwrap();
        assert!(Path::new(&final_path).exists());
        assert_eq!(fs::read(&final_path).unwrap().len(), 16);
        assert_eq!(list_downloads(&root).len(), 1);

        let sid_dup = store.begin(&root, "日本語 Track", "m4a").unwrap();
        store.append(&sid_dup, b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00").unwrap();
        let dup_path = store.commit(&sid_dup, Some(16)).unwrap();
        assert_ne!(dup_path, final_path);
        assert!(dup_path.contains("(2)"));
        assert!(Path::new(&final_path).exists());

        let sid_bad = store.begin(&root, "BadSize", "mp3").unwrap();
        store.append(&sid_bad, b"short").unwrap();
        let err = store.commit(&sid_bad, Some(999)).unwrap_err();
        assert!(err.contains("Incomplete download write"));
        assert!(!root.join("BadSize.mp3").exists());

        let sid_html = store.begin(&root, "HtmlErr", "m4a").unwrap();
        store.append(&sid_html, b"<html>error 403 forbidden</html>").unwrap();
        assert!(store.commit(&sid_html, None).is_err());
        assert!(!root.join("HtmlErr.m4a").exists());

        let sid_abort = store.begin(&root, "Aborted", "flac").unwrap();
        store.append(&sid_abort, b"partial").unwrap();
        assert!(store.abort(&sid_abort));
        assert!(!root.join("Aborted.flac").exists());

        assert!(store.begin(&root, "Nope", "exe").is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
