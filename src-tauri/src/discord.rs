// Soul-SG V1-11-R-SG — Discord Rich Presence (Local Named-Pipe IPC)
// Preserves exact existing Application ID from extension/lib/discord.ts:
//   APPLICATION_ID = "1543679166967193620"
// Never stores user tokens or logs credentials.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::sync::Mutex;

pub const DISCORD_APPLICATION_ID: &str = "1543679166967193620";
pub const DISCORD_APP_NAME: &str = "Soul-SG";
#[allow(dead_code)]
pub const DISCORD_PROJECT_URL: &str = "https://github.com/TeamBitChord/BitChord-PC";

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordState {
    pub available: bool,
    pub connected: bool,
    pub enabled: bool,
    pub user: Option<Value>,
    pub gateway: &'static str,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordNowPlaying {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub artwork_url: Option<String>,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub playback_rate: f64,
}

/// Encodes a Discord IPC frame: opcode (LE u32) + length (LE u32) + JSON UTF-8 bytes.
pub fn encode_ipc_frame(opcode: u32, payload: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(payload).unwrap_or_default();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    frame
}

pub fn build_activity_payload(track: &DiscordNowPlaying, now_ms: i64, pid: u32) -> Value {
    let rate = if track.playback_rate > 0.0 {
        track.playback_rate
    } else {
        1.0
    };
    let elapsed_ms = (track.position_ms / rate).round() as i64;
    let remaining_ms = ((track.duration_ms - track.position_ms).max(0.0) / rate).round() as i64;
    let mut activity = json!({
        "type": 2, // Listening
        "name": DISCORD_APP_NAME,
        "details": track.title,
        "state": track.artist,
        "timestamps": {
            "start": now_ms - elapsed_ms,
            "end": now_ms + remaining_ms
        }
    });
    if let Some(album) = &track.album {
        if !album.is_empty() {
            activity["assets"] = json!({
                "large_text": album
            });
        }
    }
    json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": pid,
            "activity": activity
        },
        "nonce": format!("soulsg-{now_ms}-{}", track.video_id)
    })
}

pub struct DiscordIpc {
    pipe: Mutex<Option<File>>,
    enabled: Mutex<bool>,
}

impl Default for DiscordIpc {
    fn default() -> Self {
        Self {
            pipe: Mutex::new(None),
            enabled: Mutex::new(true),
        }
    }
}

impl DiscordIpc {
    pub fn state(&self) -> DiscordState {
        let connected = self.pipe.lock().unwrap().is_some();
        let enabled = *self.enabled.lock().unwrap();
        DiscordState {
            available: true,
            connected,
            enabled,
            user: None,
            gateway: if connected && enabled { "ready" } else { "off" },
            problem: None,
        }
    }

    pub fn set_enabled(&self, enabled: bool) -> DiscordState {
        *self.enabled.lock().unwrap() = enabled;
        if !enabled {
            self.disconnect();
        }
        self.state()
    }

    #[cfg(windows)]
    pub fn connect(&self) -> Result<(), String> {
        let mut guard = self.pipe.lock().unwrap();
        if guard.is_some() {
            return Ok(());
        }
        for i in 0..10 {
            let pipe_path = format!(r"\\.\pipe\discord-ipc-{i}");
            if let Ok(mut f) = OpenOptions::new().read(true).write(true).open(&pipe_path) {
                let hs = encode_ipc_frame(
                    OP_HANDSHAKE,
                    &json!({ "v": 1, "client_id": DISCORD_APPLICATION_ID }),
                );
                if f.write_all(&hs).is_ok() {
                    // Best-effort read of READY frame header
                    let mut hdr = [0u8; 8];
                    if f.read_exact(&mut hdr).is_ok() {
                        let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                        if len > 0 && len < 65_536 {
                            let mut buf = vec![0u8; len];
                            let _ = f.read_exact(&mut buf);
                        }
                    }
                    *guard = Some(f);
                    return Ok(());
                }
            }
        }
        Err("Discord desktop client IPC pipe not found".into())
    }

    #[cfg(not(windows))]
    pub fn connect(&self) -> Result<(), String> {
        Err("Discord Windows named-pipe IPC only supported on Windows".into())
    }

    pub fn set_presence(&self, track: Option<&DiscordNowPlaying>) -> Result<(), String> {
        if !*self.enabled.lock().unwrap() {
            return Ok(());
        }
        if self.pipe.lock().unwrap().is_none() && track.is_some() {
            self.connect()?;
        }
        let mut guard = self.pipe.lock().unwrap();
        let Some(pipe) = guard.as_mut() else {
            return Ok(());
        };
        let pid = std::process::id();
        let payload = match track {
            Some(t) => {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                build_activity_payload(t, now_ms, pid)
            }
            None => json!({
                "cmd": "SET_ACTIVITY",
                "args": { "pid": pid, "activity": null },
                "nonce": format!("soulsg-clear-{pid}")
            }),
        };
        let frame = encode_ipc_frame(OP_FRAME, &payload);
        if let Err(e) = pipe.write_all(&frame) {
            *guard = None;
            return Err(format!("Discord IPC write failed: {e}"));
        }
        Ok(())
    }

    pub fn disconnect(&self) {
        if let Some(mut pipe) = self.pipe.lock().unwrap().take() {
            let frame = encode_ipc_frame(OP_CLOSE, &json!({}));
            let _ = pipe.write_all(&frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_frame_encoding_is_little_endian() {
        let frame = encode_ipc_frame(OP_HANDSHAKE, &json!({"v": 1}));
        let opcode = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
        let len = u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize;
        assert_eq!(opcode, 0);
        assert_eq!(len, frame.len() - 8);
        assert_eq!(&frame[8..], br#"{"v":1}"#);
    }

    #[test]
    fn activity_payload_preserves_app_identity_and_timestamps() {
        assert_eq!(DISCORD_APPLICATION_ID, "1543679166967193620");
        let track = DiscordNowPlaying {
            video_id: "abc12345678".into(),
            title: "Blinding Lights".into(),
            artist: "The Weeknd".into(),
            album: Some("After Hours".into()),
            artwork_url: None,
            position_ms: 10_000.0,
            duration_ms: 200_000.0,
            playback_rate: 1.0,
        };
        let p = build_activity_payload(&track, 1_000_000, 42);
        assert_eq!(p["cmd"], "SET_ACTIVITY");
        assert_eq!(p["args"]["activity"]["details"], "Blinding Lights");
        assert_eq!(p["args"]["activity"]["state"], "The Weeknd");
        assert_eq!(p["args"]["activity"]["timestamps"]["start"], 990_000);
        assert_eq!(p["args"]["activity"]["timestamps"]["end"], 1_190_000);
    }
}
