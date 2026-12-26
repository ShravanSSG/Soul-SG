// Soul-SG V1-11-R-SG — Native Rust YouTube Music Google Authentication
// Mirrors G:\Soul-SG-PC\extension\lib\ytAuth.ts & desktop\src\windows.ts:
//   - Cookies stay EXCLUSIVELY in Windows WebView2's DPAPI-encrypted cookie jar.
//   - Only non-sensitive prefs ({ connected, selectedChannelId }) are saved to disk.
//   - SAPISIDHASH is computed in memory in Rust; cookies/secrets are NEVER logged
//     or returned to the frontend renderer page.

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

const MAX_DIAG_LOG_BYTES: u64 = 64 * 1024;

pub const MUSIC_ORIGIN: &str = "https://music.youtube.com";
const WEB_REMIX_VERSION: &str = "1.20251006.03.00";
const MAX_LOGINS: usize = 10;
const ACCOUNTS_TTL: Duration = Duration::from_secs(10 * 60);
const SIGNING_COOKIES: &[&str] = &["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtAuthPrefs {
    pub connected: bool,
    pub selected_channel_id: Option<String>,
}

impl Default for YtAuthPrefs {
    fn default() -> Self {
        Self {
            connected: true,
            selected_channel_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YtChannelPublic {
    pub id: String,
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
    pub brand: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YtActiveChannel {
    pub id: String,
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
    pub brand: bool,
    pub auth_user: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YtAccountPublic {
    pub auth_user: String,
    pub name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub channels: Vec<YtChannelPublic>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YtAuthState {
    pub browser_signed_in: bool,
    pub connected: bool,
    pub signed_in: bool,
    pub accounts: Vec<YtAccountPublic>,
    pub active: Option<YtActiveChannel>,
    pub problem: Option<String>,
}

impl YtAuthState {
    pub fn signed_out(browser_signed_in: bool, connected: bool, problem: Option<String>) -> Self {
        Self {
            browser_signed_in,
            connected,
            signed_in: false,
            accounts: Vec::new(),
            active: None,
            problem,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StoredChannel {
    pub id: String,
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
    pub brand: bool,
    pub auth_user: String,
    pub page_id: Option<String>,
    pub selected_on_web: bool,
}

impl StoredChannel {
    fn to_public(&self) -> YtChannelPublic {
        YtChannelPublic {
            id: self.id.clone(),
            name: self.name.clone(),
            handle: self.handle.clone(),
            avatar_url: self.avatar_url.clone(),
            brand: self.brand,
        }
    }

    fn to_active(&self) -> YtActiveChannel {
        YtActiveChannel {
            id: self.id.clone(),
            name: self.name.clone(),
            handle: self.handle.clone(),
            avatar_url: self.avatar_url.clone(),
            brand: self.brand,
            auth_user: self.auth_user.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StoredAccount {
    pub auth_user: String,
    pub name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub channels: Vec<StoredChannel>,
}

impl StoredAccount {
    fn to_public(&self) -> YtAccountPublic {
        YtAccountPublic {
            auth_user: self.auth_user.clone(),
            name: self.name.clone(),
            email: self.email.clone(),
            avatar_url: self.avatar_url.clone(),
            channels: self.channels.iter().map(StoredChannel::to_public).collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CachedAccounts {
    pub list: Vec<StoredAccount>,
    pub web_index: Option<String>,
    pub problem: Option<String>,
    pub at: Instant,
}

#[derive(Debug, Clone)]
pub struct ActiveIdentity {
    pub auth_user: String,
    pub page_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MusicCookies {
    pub cookie_header: String,
    pub signing_secret: String,
}

/// Validates URLs allowed inside the dedicated YouTube/Google sign-in WebView window.
/// Matches `G:\Soul-SG-PC\desktop\src\windows.ts` (`IN_APP_HOSTS`).
pub fn is_in_app_auth_url(url: &Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = host.to_ascii_lowercase();
    h == "google.com"
        || h.ends_with(".google.com")
        || h == "youtube.com"
        || h.ends_with(".youtube.com")
        || h == "gstatic.com"
        || h.ends_with(".gstatic.com")
        || h == "googleusercontent.com"
        || h.ends_with(".googleusercontent.com")
}

/// True when the Google sign-in flow has landed back on YouTube Music / YouTube.
pub fn is_auth_finished_url(url: &Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str().map(|h| h.to_ascii_lowercase()).as_deref(),
            Some("music.youtube.com") | Some("www.youtube.com")
        )
}

/// Strict allow-list for signed `yt.fetch` requests (matches `extension/lib/ytFetch.ts`).
/// Only InnerTube v1 API calls and play/watchtime/atr stats pings (GET) are permitted.
pub fn is_allowed_signed_yt_url(url: &Url, method: &str) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let path = url.path();
    if matches!(host, "music.youtube.com" | "www.youtube.com") && path.starts_with("/youtubei/v1/")
    {
        return true;
    }
    if method.eq_ignore_ascii_case("GET")
        && matches!(host, "s.youtube.com" | "music.youtube.com" | "www.youtube.com")
        && matches!(
            path,
            "/api/stats/playback" | "/api/stats/watchtime" | "/api/stats/atr"
        )
    {
        return true;
    }
    false
}

/// Computes `SAPISIDHASH <timestamp>_<sha1(timestamp + " " + secret + " " + origin)>`.
pub fn sapisid_hash(secret: &str, origin: &str, timestamp_sec: u64) -> String {
    let mut hasher = Sha1::new();
    hasher.update(format!("{timestamp_sec} {secret} {origin}").as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("SAPISIDHASH {timestamp_sec}_{hex}")
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Extracts the `Cookie` header and preferred signing secret from `(name, value)` pairs.
/// Returns `None` if no Google/YouTube signing cookie (`SAPISID`, `__Secure-3PAPISID`,
/// `__Secure-1PAPISID`) is present.
pub fn extract_music_cookies(pairs: &[(String, String)]) -> Option<MusicCookies> {
    let mut secret: Option<String> = None;
    for want in SIGNING_COOKIES {
        if let Some((_, val)) = pairs.iter().find(|(n, v)| n == *want && !v.is_empty()) {
            secret = Some(val.clone());
            break;
        }
    }
    let signing_secret = secret?;
    let cookie_header = pairs
        .iter()
        .filter(|(n, v)| !n.is_empty() && !v.is_empty())
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    Some(MusicCookies {
        cookie_header,
        signing_secret,
    })
}

pub fn build_signed_headers(
    cookies: &MusicCookies,
    origin: &str,
    auth_user: &str,
    page_id: Option<&str>,
) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let auth_val = sapisid_hash(&cookies.signing_secret, origin, now_epoch_secs());
    if let Ok(v) = HeaderValue::from_str(&auth_val) {
        headers.insert(HeaderName::from_static("authorization"), v);
    }
    if let Ok(v) = HeaderValue::from_str(&cookies.cookie_header) {
        headers.insert(HeaderName::from_static("cookie"), v);
    }
    if let Ok(v) = HeaderValue::from_str(auth_user) {
        headers.insert(HeaderName::from_static("x-goog-authuser"), v);
    }
    if let Ok(v) = HeaderValue::from_str(origin) {
        headers.insert(HeaderName::from_static("origin"), v.clone());
        headers.insert(HeaderName::from_static("x-origin"), v);
    }
    if let Ok(v) = HeaderValue::from_str(&format!("{origin}/")) {
        headers.insert(HeaderName::from_static("referer"), v);
    }
    if let Some(pid) = page_id.filter(|s| !s.is_empty()) {
        if let Ok(v) = HeaderValue::from_str(pid) {
            headers.insert(HeaderName::from_static("x-goog-pageid"), v);
        }
    }
    headers
}

// ---- Account Renderer Parsing (mirrors DesktopAccountParser in ytAuth.ts) ----

fn collect_renderers<'a>(root: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match root {
        Value::Array(arr) => {
            for item in arr {
                collect_renderers(item, key, out);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                if k == key && v.is_object() {
                    out.push(v);
                } else {
                    collect_renderers(v, key, out);
                }
            }
        }
        _ => {}
    }
}

fn find_string<'a>(root: &'a Value, key: &str) -> Option<&'a str> {
    match root {
        Value::Array(arr) => arr.iter().find_map(|item| find_string(item, key)),
        Value::Object(map) => {
            for (k, v) in map {
                if k == key {
                    if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                        return Some(s);
                    }
                }
                if let Some(found) = find_string(v, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_text(node: Option<&Value>) -> String {
    let Some(obj) = node.and_then(|v| v.as_object()) else {
        return String::new();
    };
    if let Some(runs) = obj.get("runs").and_then(|v| v.as_array()) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect::<String>();
    }
    obj.get("simpleText")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn extract_photo(item: &Value) -> Option<String> {
    let thumbs = item
        .get("accountPhoto")?
        .get("thumbnails")?
        .as_array()?;
    thumbs
        .last()?
        .get("url")?
        .as_str()
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .map(|s| s.to_string())
}

fn channel_id(auth_user: &str, page_id: Option<&str>) -> String {
    format!("{auth_user}:{}", page_id.unwrap_or("own"))
}

pub fn parse_channels(root: &Value, auth_user: &str) -> Vec<StoredChannel> {
    let mut items = Vec::new();
    collect_renderers(root, "accountItem", &mut items);
    let mut channels = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let name = extract_text(item.get("accountName"));
        if name.is_empty() {
            continue;
        }
        let page_id = find_string(item, "pageId").map(|s| s.to_string());
        let handle_raw = extract_text(item.get("channelHandle"));
        let byline_raw = extract_text(item.get("accountByline"));
        let handle = if !handle_raw.is_empty() {
            Some(handle_raw)
        } else if !byline_raw.is_empty() {
            Some(byline_raw)
        } else {
            None
        };
        let id = channel_id(auth_user, page_id.as_deref());
        if !seen.insert(id.clone()) {
            continue;
        }
        channels.push(StoredChannel {
            id,
            name,
            handle,
            avatar_url: extract_photo(item),
            brand: page_id.is_some(),
            auth_user: auth_user.to_string(),
            page_id,
            selected_on_web: item.get("isSelected").and_then(|v| v.as_bool()).unwrap_or(false),
        });
    }
    channels
}

pub fn describe_empty(endpoint: &str, body: &Value) -> String {
    let logged_in = body
        .get("responseContext")
        .and_then(|rc| rc.get("serviceTrackingParams"))
        .and_then(|stp| stp.as_array())
        .and_then(|arr| {
            arr.iter()
                .filter_map(|s| s.get("params").and_then(|p| p.as_array()))
                .flatten()
                .find(|p| p.get("key").and_then(|k| k.as_str()) == Some("logged_in"))
                .and_then(|p| p.get("value").and_then(|v| v.as_str()))
        });
    if logged_in == Some("0") {
        return format!("{endpoint}: YouTube answered as if signed out (the session wasn't accepted)");
    }
    let keys = body
        .as_object()
        .map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    format!("{endpoint}: no account in the answer ({keys})")
}

pub fn parse_account_menu(menu: &Value, auth_user: &str) -> Result<StoredAccount, String> {
    let mut headers = Vec::new();
    collect_renderers(menu, "activeAccountHeaderRenderer", &mut headers);
    let Some(header) = headers.first() else {
        return Err(describe_empty("account_menu", menu));
    };
    let name_raw = extract_text(header.get("accountName"));
    let name = if name_raw.is_empty() {
        "YouTube Music".to_string()
    } else {
        name_raw
    };
    let email_raw = extract_text(header.get("email"));
    let email = if email_raw.is_empty() {
        None
    } else {
        Some(email_raw)
    };
    let handle_raw = extract_text(header.get("channelHandle"));
    let handle = if handle_raw.is_empty() {
        None
    } else {
        Some(handle_raw)
    };
    let avatar_url = extract_photo(header);
    Ok(StoredAccount {
        auth_user: auth_user.to_string(),
        name: name.clone(),
        email: email.clone(),
        avatar_url: avatar_url.clone(),
        channels: vec![StoredChannel {
            id: channel_id(auth_user, None),
            name,
            handle: handle.or(email),
            avatar_url,
            brand: false,
            auth_user: auth_user.to_string(),
            page_id: None,
            selected_on_web: true,
        }],
    })
}

pub fn choose_channel<'a>(
    list: &'a [StoredAccount],
    web_index: Option<&str>,
    selected_id: Option<&str>,
) -> Option<&'a StoredChannel> {
    if let Some(sel) = selected_id {
        if let Some(ch) = list
            .iter()
            .flat_map(|a| a.channels.iter())
            .find(|c| c.id == sel)
        {
            return Some(ch);
        }
    }
    let web = web_index
        .and_then(|idx| list.iter().find(|a| a.auth_user == idx))
        .or_else(|| list.first())?;
    web.channels
        .iter()
        .find(|c| c.selected_on_web)
        .or_else(|| web.channels.first())
}

// ---- Network Account Discovery ----

fn music_client(ipv4_only: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .connect_timeout(Duration::from_secs(if ipv4_only { 6 } else { 3 }))
        .no_proxy()
        .referer(false)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36");
    if ipv4_only {
        builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    }
    builder
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

async fn send_with_ip_fallback<F, Fut>(mut make_req: F) -> Result<reqwest::Response, String>
where
    F: FnMut(reqwest::Client) -> Fut,
    Fut: std::future::Future<Output = Result<reqwest::Response, reqwest::Error>>,
{
    let mut last_err = String::new();
    for ipv4_only in [false, true] {
        let client = music_client(ipv4_only)?;
        match make_req(client).await {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                let is_connect = e.is_connect();
                last_err = e.without_url().to_string();
                if !is_connect || ipv4_only {
                    return Err(last_err);
                }
            }
        }
    }
    Err(last_err)
}

async fn music_api(cookies: &MusicCookies, endpoint: &str, auth_user: &str) -> Result<Value, String> {
    let url = format!("{MUSIC_ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false");
    let mut headers = build_signed_headers(cookies, MUSIC_ORIGIN, auth_user, None);
    headers.insert(
        HeaderName::from_static("content-type"),
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        HeaderName::from_static("x-youtube-client-name"),
        HeaderValue::from_static("67"),
    );
    headers.insert(
        HeaderName::from_static("x-youtube-client-version"),
        HeaderValue::from_static(WEB_REMIX_VERSION),
    );
    let body = json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": WEB_REMIX_VERSION,
                "hl": "en",
                "gl": "US"
            },
            "user": {}
        }
    })
    .to_string();
    let resp = send_with_ip_fallback(|client| {
        client.post(&url).headers(headers.clone()).body(body.clone()).send()
    })
    .await
    .map_err(|e| format!("{endpoint}: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("{endpoint}: HTTP {}", status.as_u16()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("{endpoint}: body read failed: {}", e.without_url()))?;
    serde_json::from_str(&text).map_err(|e| format!("{endpoint}: invalid JSON: {e}"))
}

async fn read_web_session_index(cookies: &MusicCookies) -> Option<String> {
    let mut headers = build_signed_headers(cookies, MUSIC_ORIGIN, "0", None);
    headers.insert(
        HeaderName::from_static("accept"),
        HeaderValue::from_static("text/html"),
    );
    let url = format!("{MUSIC_ORIGIN}/");
    let resp = send_with_ip_fallback(|client| {
        client.get(&url).headers(headers.clone()).send()
    })
    .await
    .ok()?;
    let html = resp.text().await.ok()?;
    let marker = "\"SESSION_INDEX\":\"";
    if let Some(pos) = html.find(marker) {
        let rest = &html[pos + marker.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(digits);
        }
    }
    let marker2 = "\"SESSION_INDEX\":";
    if let Some(pos) = html.find(marker2) {
        let rest = &html[pos + marker2.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(digits);
        }
    }
    None
}

async fn read_login(cookies: &MusicCookies, auth_user: String) -> (Option<StoredAccount>, Option<String>) {
    let menu = match music_api(cookies, "account/account_menu", &auth_user).await {
        Ok(m) => m,
        Err(e) => return (None, Some(e)),
    };
    let mut account = match parse_account_menu(&menu, &auth_user) {
        Ok(a) => a,
        Err(e) => return (None, Some(e)),
    };
    if let Ok(list_json) = music_api(cookies, "account/accounts_list", &auth_user).await {
        let parsed = parse_channels(&list_json, &auth_user);
        if !parsed.is_empty() {
            account.channels = parsed;
        }
    }
    (Some(account), None)
}

pub async fn discover_accounts(cookies: &MusicCookies) -> CachedAccounts {
    let mut handles = Vec::with_capacity(MAX_LOGINS);
    for i in 0..MAX_LOGINS {
        let ck = cookies.clone();
        handles.push(tokio::spawn(async move {
            read_login(&ck, i.to_string()).await
        }));
    }
    let web_index = read_web_session_index(cookies).await;

    let mut results = Vec::with_capacity(MAX_LOGINS);
    for h in handles {
        results.push(h.await.unwrap_or((None, None)));
    }

    let mut list = Vec::new();
    let mut seen = HashSet::new();
    for (acc_opt, _) in &results {
        if let Some(acc) = acc_opt {
            let key = acc.email.clone().unwrap_or_else(|| {
                let chs = acc
                    .channels
                    .iter()
                    .map(|c| c.id.split(':').nth(1).unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{}|{chs}", acc.name)
            });
            if seen.insert(key) {
                list.push(acc.clone());
            }
        }
    }

    let problem = if list.is_empty() {
        let idx = web_index
            .as_deref()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            .min(MAX_LOGINS - 1);
        results[idx]
            .1
            .clone()
            .or_else(|| results[0].1.clone())
            .or_else(|| Some("No signed-in Google account found.".into()))
    } else {
        None
    };

    CachedAccounts {
        list,
        web_index,
        problem,
        at: Instant::now(),
    }
}

// ---- Manager ----

pub struct YtAuthManager {
    prefs_path: PathBuf,
    diag_log_path: PathBuf,
    prefs: Mutex<YtAuthPrefs>,
    cache: Mutex<Option<CachedAccounts>>,
    diag_lock: Mutex<()>,
}

impl YtAuthManager {
    pub fn load(data_dir: &Path) -> Self {
        let prefs_path = data_dir.join("yt-auth-prefs.json");
        let diag_log_path = data_dir.join("yt-auth-diagnostics.log");
        let prefs = fs::read_to_string(&prefs_path)
            .ok()
            .and_then(|s| serde_json::from_str::<YtAuthPrefs>(&s).ok())
            .unwrap_or_default();
        Self {
            prefs_path,
            diag_log_path,
            prefs: Mutex::new(prefs),
            cache: Mutex::new(None),
            diag_lock: Mutex::new(()),
        }
    }

    /// Writes ONLY non-sensitive lifecycle events (no cookies, emails, query strings, or headers).
    pub fn record_diag(&self, stage: &str, detail: &str) {
        let ts = now_epoch_secs();
        let line = format!("[yt-auth] ts={ts} stage={stage} {detail}");
        eprintln!("{line}");
        let _guard = self.diag_lock.lock().unwrap();
        if let Some(parent) = self.diag_log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let should_truncate = fs::metadata(&self.diag_log_path)
            .map(|m| m.len() >= MAX_DIAG_LOG_BYTES)
            .unwrap_or(false);
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .write(true)
            .append(!should_truncate)
            .truncate(should_truncate)
            .open(&self.diag_log_path)
        {
            let _ = writeln!(f, "{line}");
        }
    }

    fn save_prefs(&self, prefs: &YtAuthPrefs) {
        if let Some(parent) = self.prefs_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = self.prefs_path.with_extension("json.tmp");
        if let Ok(data) = serde_json::to_string_pretty(prefs) {
            if fs::write(&tmp, data).is_ok() {
                if self.prefs_path.exists() {
                    let _ = fs::remove_file(&self.prefs_path);
                }
                let _ = fs::rename(&tmp, &self.prefs_path);
            }
        }
    }

    pub fn invalidate(&self) {
        *self.cache.lock().unwrap() = None;
    }

    pub fn prefs(&self) -> YtAuthPrefs {
        self.prefs.lock().unwrap().clone()
    }

    pub fn set_connected(&self, connected: bool) -> YtAuthPrefs {
        let mut p = self.prefs.lock().unwrap();
        p.connected = connected;
        let out = p.clone();
        self.save_prefs(&out);
        if connected {
            self.invalidate();
        }
        out
    }

    pub fn select_channel(&self, channel_id: &str) -> Result<YtAuthPrefs, String> {
        let exists = self
            .cache
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.list.iter().any(|a| a.channels.iter().any(|ch| ch.id == channel_id)));
        if !exists {
            return Err(format!("No channel {channel_id} in this session"));
        }
        let mut p = self.prefs.lock().unwrap();
        p.selected_channel_id = Some(channel_id.to_string());
        let out = p.clone();
        self.save_prefs(&out);
        Ok(out)
    }

    pub async fn auth_state(&self, cookies: Option<&MusicCookies>, refresh: bool) -> YtAuthState {
        let prefs = self.prefs();
        let browser_signed_in = cookies.is_some();
        let Some(ck) = cookies else {
            self.invalidate();
            return YtAuthState::signed_out(false, prefs.connected, None);
        };
        if !prefs.connected {
            return YtAuthState::signed_out(true, false, None);
        }

        let cached = if !refresh {
            self.cache
                .lock()
                .unwrap()
                .as_ref()
                .filter(|c| c.at.elapsed() < ACCOUNTS_TTL)
                .cloned()
        } else {
            None
        };

        let read = match cached {
            Some(c) => c,
            None => {
                let fresh = discover_accounts(ck).await;
                *self.cache.lock().unwrap() = Some(fresh.clone());
                fresh
            }
        };

        let active = choose_channel(
            &read.list,
            read.web_index.as_deref(),
            prefs.selected_channel_id.as_deref(),
        );
        YtAuthState {
            browser_signed_in,
            connected: true,
            signed_in: active.is_some(),
            accounts: read.list.iter().map(StoredAccount::to_public).collect(),
            active: active.map(StoredChannel::to_active),
            problem: if active.is_some() { None } else { read.problem },
        }
    }

    pub async fn active_identity(&self, cookies: Option<&MusicCookies>) -> Option<ActiveIdentity> {
        let prefs = self.prefs();
        if !prefs.connected {
            return None;
        }
        let ck = cookies?;
        let cached = self
            .cache
            .lock()
            .unwrap()
            .as_ref()
            .filter(|c| c.at.elapsed() < ACCOUNTS_TTL)
            .cloned();
        let read = match cached {
            Some(c) => c,
            None => {
                let fresh = discover_accounts(ck).await;
                *self.cache.lock().unwrap() = Some(fresh.clone());
                fresh
            }
        };
        let active = choose_channel(
            &read.list,
            read.web_index.as_deref(),
            prefs.selected_channel_id.as_deref(),
        )?;
        Some(ActiveIdentity {
            auth_user: active.auth_user.clone(),
            page_id: active.page_id.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sapisid_hash_matches_reference_sha1_format() {
        let h = sapisid_hash("secret123", "https://music.youtube.com", 1700000000);
        assert!(h.starts_with("SAPISIDHASH 1700000000_"));
        let hex = h.split('_').nth(1).unwrap();
        assert_eq!(hex.len(), 40);
        assert_eq!(
            h,
            sapisid_hash("secret123", "https://music.youtube.com", 1700000000)
        );
    }

    #[test]
    fn auth_url_allow_lists_are_strict() {
        assert!(is_in_app_auth_url(
            &Url::parse("https://accounts.google.com/ServiceLogin?service=youtube").unwrap()
        ));
        assert!(is_in_app_auth_url(
            &Url::parse("https://music.youtube.com/").unwrap()
        ));
        assert!(!is_in_app_auth_url(
            &Url::parse("http://accounts.google.com/ServiceLogin").unwrap()
        ));
        assert!(!is_in_app_auth_url(
            &Url::parse("https://evilgoogle.com/").unwrap()
        ));

        assert!(is_auth_finished_url(
            &Url::parse("https://music.youtube.com/").unwrap()
        ));
        assert!(is_auth_finished_url(
            &Url::parse("https://www.youtube.com/?app=desktop").unwrap()
        ));
        assert!(!is_auth_finished_url(
            &Url::parse("https://accounts.google.com/").unwrap()
        ));

        assert!(is_allowed_signed_yt_url(
            &Url::parse("https://music.youtube.com/youtubei/v1/browse").unwrap(),
            "POST"
        ));
        assert!(is_allowed_signed_yt_url(
            &Url::parse("https://s.youtube.com/api/stats/playback?docid=abc").unwrap(),
            "GET"
        ));
        assert!(!is_allowed_signed_yt_url(
            &Url::parse("https://s.youtube.com/api/stats/playback").unwrap(),
            "POST"
        ));
        assert!(!is_allowed_signed_yt_url(
            &Url::parse("https://myaccount.google.com/").unwrap(),
            "GET"
        ));
    }

    #[test]
    fn parses_account_menu_channels_and_empty_error() {
        let menu = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Shravan" }] },
                                    "email": { "simpleText": "shravan@example.com" },
                                    "accountPhoto": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/a.jpg" }] }
                                }
                            }
                        }
                    }
                }
            }]
        });
        let acc = parse_account_menu(&menu, "0").unwrap();
        assert_eq!(acc.name, "Shravan");
        assert_eq!(acc.email.as_deref(), Some("shravan@example.com"));
        assert_eq!(acc.channels[0].id, "0:own");

        let empty = json!({
            "responseContext": {
                "serviceTrackingParams": [{
                    "params": [{ "key": "logged_in", "value": "0" }]
                }]
            }
        });
        assert!(describe_empty("account_menu", &empty).contains("signed out"));
    }

    #[test]
    fn extracts_cookies_and_selects_signing_secret_priority() {
        assert!(extract_music_cookies(&[("SID".into(), "abc".into())]).is_none());
        let ck = extract_music_cookies(&[
            ("SID".into(), "s1".into()),
            ("__Secure-3PAPISID".into(), "p3".into()),
            ("SAPISID".into(), "sap".into()),
        ])
        .unwrap();
        assert_eq!(ck.signing_secret, "sap");
        assert!(ck.cookie_header.contains("SAPISID=sap"));
        assert!(ck.cookie_header.contains("SID=s1"));
    }
}
