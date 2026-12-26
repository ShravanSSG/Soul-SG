// Soul-SG V1-11-R-SG — Software Update Checker (Read-Only, Isolated)
// Preserves exact upstream repository from desktop/src/updateRelease.ts and
// exact UpdateSnapshot shape expected by app/src/desktop.ts.
// Never downloads or executes arbitrary binaries silently.

use serde::Serialize;

#[allow(dead_code)]
pub const UPDATE_REPO: &str = "TeamBitChord/BitChord-PC";
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/TeamBitChord/BitChord-PC/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/TeamBitChord/BitChord-PC/releases/latest";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    pub version: String,
    pub release_url: String,
    pub notes: Option<String>,
    pub asset: Option<UpdateAsset>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdateDownload {
    Idle,
    Downloading { fraction: Option<f64> },
    Ready,
    Failed { message: String },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSnapshot {
    pub current_version: String,
    pub available: Option<AvailableUpdate>,
    pub download: UpdateDownload,
    pub install_kind: &'static str,
}

impl UpdateSnapshot {
    pub fn initial(current_version: &str) -> Self {
        Self {
            current_version: current_version.to_string(),
            available: None,
            download: UpdateDownload::Idle,
            install_kind: "nsis",
        }
    }
}

fn parse_version(raw: &str) -> (Vec<u64>, bool) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let (base, pre) = match trimmed.split_once('-') {
        Some((b, _)) => (b, true),
        None => (trimmed, false),
    };
    let parts = base
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect();
    (parts, pre)
}

/// Exact port of desktop/src/updateRelease.ts `isNewer`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let (l_parts, l_pre) = parse_version(latest);
    let (c_parts, c_pre) = parse_version(current);
    let max_len = l_parts.len().max(c_parts.len());
    for i in 0..max_len {
        let a = l_parts.get(i).copied().unwrap_or(0);
        let b = c_parts.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    c_pre && !l_pre
}

/// Safe read-only check against upstream GitHub releases API.
/// Always returns a valid UpdateSnapshot even if offline or rate-limited.
pub async fn check_latest_release(current_version: &str) -> UpdateSnapshot {
    let mut snap = UpdateSnapshot::initial(current_version);
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(format!("Soul-SG/{current_version} (Windows NT 10.0; Win64; x64)"))
        .build()
    else {
        return snap;
    };

    let Ok(resp) = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
    else {
        return snap;
    };

    if !resp.status().is_success() {
        return snap;
    }

    let Ok(body) = resp.text().await else {
        return snap;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) else {
        return snap;
    };

    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_start_matches(['v', 'V']);
    if tag.is_empty() || !is_newer(tag, current_version) {
        return snap;
    }

    let release_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or(RELEASES_PAGE)
        .to_string();
    let notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // Note: intentionally do not auto-select Electron NSIS installer for the
    // experimental Rust V1-11-R-SG edition — link to releases page instead.
    snap.available = Some(AvailableUpdate {
        version: tag.to_string(),
        release_url,
        notes,
        asset: None,
    });
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_matches_electron() {
        assert!(is_newer("1.12.0", "1.11.0"));
        assert!(is_newer("v1.11.1", "1.11.0"));
        assert!(is_newer("1.10", "1.9"));
        assert!(!is_newer("1.11", "1.11.0"));
        assert!(is_newer("1.11.0", "1.11.0-beta"));
        assert!(!is_newer("1.11.0-beta", "1.11.0"));
        assert!(!is_newer("1.10.5", "1.11.0"));
    }

    #[test]
    fn snapshot_matches_frontend_contract() {
        let s = UpdateSnapshot::initial("1.11.0");
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["currentVersion"], "1.11.0");
        assert!(v["available"].is_null());
        assert_eq!(v["download"]["state"], "idle");
        assert_eq!(v["installKind"], "nsis");
    }
}
