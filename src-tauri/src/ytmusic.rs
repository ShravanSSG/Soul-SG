// Soul-SG V1-11-R-SG — Restricted YouTube Music Bridge Proxy
// Enforces exact URL rules from extension/lib/ytFetch.ts and extension/lib/rules.ts
// on both initial URL and every redirect hop. Never exposes unrestricted arbitrary URLs.
// Automatically applies dual-stack IPv4/IPv6 fallback matching lyrics.rs.

use crate::lyrics::{HttpRequest, HttpResponse, IpFamily, LyricsCancelRegistry, LyricsError};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::Method;
use serde::Serialize;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use url::Url;

const MAX_RESPONSE_BYTES: usize = 12 * 1024 * 1024; // 12 MiB (covers player JS + browse payloads)
const DEFAULT_TIMEOUT_MS: u64 = 20_000;
const PLAYER_SCRIPT_TIMEOUT_MS: u64 = 60_000;
const MAX_REDIRECTS: usize = 5;
const YT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Shared connection-pooled HTTP clients keyed by IP family so repeated YouTube
/// and googlevideo requests reuse warm DNS, TCP, and TLS sessions.
fn build_pooled_client(family: IpFamily) -> Result<reqwest::Client, LyricsError> {
    let policy = Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.stop();
        }
        if !is_allowed_yt_url(attempt.url(), "GET") {
            return attempt.stop();
        }
        attempt.follow()
    });
    let mut builder = reqwest::Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(8))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(8)
        .tcp_nodelay(true)
        .no_proxy()
        .referer(false)
        .user_agent(YT_USER_AGENT);
    match family {
        IpFamily::DualStack => {}
        IpFamily::Ipv4Only => builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        IpFamily::Ipv6Only => builder = builder.local_address(IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
    }
    builder
        .build()
        .map_err(|e| LyricsError::internal(format!("HTTP client error: {e}")))
}

pub fn pooled_yt_client(family: IpFamily) -> Result<reqwest::Client, LyricsError> {
    static DUAL: OnceLock<reqwest::Client> = OnceLock::new();
    static V4: OnceLock<reqwest::Client> = OnceLock::new();
    static V6: OnceLock<reqwest::Client> = OnceLock::new();
    let slot = match family {
        IpFamily::DualStack => &DUAL,
        IpFamily::Ipv4Only => &V4,
        IpFamily::Ipv6Only => &V6,
    };
    if let Some(c) = slot.get() {
        return Ok(c.clone());
    }
    let built = build_pooled_client(family)?;
    Ok(slot.get_or_init(|| built).clone())
}

const IDENTITY_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "x-goog-authuser",
    "x-goog-pageid",
    "x-origin",
    "origin",
    "referer",
    "host",
    "content-length",
    "connection",
];

/// Headers stripped from responses because reqwest returns decoded body bytes.
const STRIPPED_RESPONSE_HEADERS: &[&str] = &[
    "content-encoding",
    "content-length",
    "transfer-encoding",
    "set-cookie",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YtAuthState {
    pub browser_signed_in: bool,
    pub connected: bool,
    pub signed_in: bool,
    pub accounts: Vec<serde_json::Value>,
    pub active: Option<serde_json::Value>,
    pub problem: Option<String>,
}

impl YtAuthState {
    pub fn signed_out() -> Self {
        Self {
            browser_signed_in: false,
            connected: false,
            signed_in: false,
            accounts: Vec::new(),
            active: None,
            problem: Some(
                "Interactive Google sign-in WebView2 cookie bridge is pending migration in V1-11-R-SG."
                    .into(),
            ),
        }
    }
}

/// Validates anonymous YouTube fetch URLs matching BOTH `extension/lib/ytFetch.ts`
/// and `extension/lib/rules.ts` (required for YouTube.js bootstrap, Home, Search,
/// Suggestions, Browse, Player decipher, play stats, and googlevideo audio/video streams):
///   - `https://www.youtube.com/api/jnn/*`
///   - `https://(music|www).youtube.com/youtubei/*`
///   - `https://www.youtube.com/sw.js_data` (GET)
///   - `https://www.youtube.com/iframe_api` (GET)
///   - `https://www.youtube.com/s/player/*` (GET)
///   - `https://*.googlevideo.com/videoplayback` or `/initplayback` (GET/HEAD)
///   - `https://(s|music|www).youtube.com/api/stats/(playback|watchtime|atr)` (GET)
pub fn is_allowed_yt_url(url: &Url, method: &str) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let path = url.path();
    let is_get = method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD");

    if host == "www.youtube.com" && path.starts_with("/api/jnn/") {
        return true;
    }
    if matches!(host, "music.youtube.com" | "www.youtube.com") && path.starts_with("/youtubei/") {
        return true;
    }
    if is_get
        && host == "www.youtube.com"
        && (path == "/sw.js_data" || path == "/iframe_api" || path.starts_with("/s/player/"))
    {
        return true;
    }
    // GoogleVideo media delivery (rules.ts rules 6 & 7: GET/HEAD/POST for SABR).
    if is_googlevideo_host(host)
        && (path == "/videoplayback" || path == "/initplayback")
        && (is_get || method.eq_ignore_ascii_case("POST"))
    {
        return true;
    }
    if is_get
        && matches!(host, "s.youtube.com" | "music.youtube.com" | "www.youtube.com")
        && (path == "/api/stats/playback"
            || path == "/api/stats/watchtime"
            || path == "/api/stats/atr")
    {
        return true;
    }
    false
}

fn is_googlevideo_host(host: &str) -> bool {
    host == "googlevideo.com" || host.ends_with(".googlevideo.com")
}

fn is_visionos_url(url: &Url) -> bool {
    url.query_pairs()
        .any(|(k, v)| k == "c" && v.eq_ignore_ascii_case("VISIONOS"))
}

fn origin_headers_for(url: &Url) -> Option<(&'static str, &'static str)> {
    let host = url.host_str()?;
    let path = url.path();
    // BotGuard (/api/jnn/) rejects a rewritten YouTube Origin (extension/lib/rules.ts).
    if path.starts_with("/api/jnn/") {
        return None;
    }
    // Rule 7 (extension/lib/rules.ts): VISIONOS googlevideo URLs must NOT send Origin/Referer
    // (YouTube web Origin causes HTTP 403 mid-track).
    if is_googlevideo_host(host) {
        if is_visionos_url(url) {
            return None;
        }
        return Some(("https://www.youtube.com", "https://www.youtube.com/"));
    }
    match host {
        "music.youtube.com" | "s.youtube.com" => {
            Some(("https://music.youtube.com", "https://music.youtube.com/"))
        }
        "www.youtube.com" => Some(("https://www.youtube.com", "https://www.youtube.com/")),
        _ => None,
    }
}

fn fallback_order(preferred: IpFamily) -> [IpFamily; 2] {
    match preferred {
        IpFamily::DualStack => [IpFamily::DualStack, IpFamily::Ipv4Only],
        IpFamily::Ipv4Only => [IpFamily::Ipv4Only, IpFamily::Ipv6Only],
        IpFamily::Ipv6Only => [IpFamily::Ipv6Only, IpFamily::Ipv4Only],
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_once(
    parsed_url: &Url,
    method: Method,
    method_str: &str,
    headers: &HeaderMap,
    body_bytes: Option<&[u8]>,
    body_text: Option<&str>,
    remaining_ms: u64,
    connect_timeout_ms: u64,
    family: IpFamily,
) -> Result<HttpResponse, (LyricsError, bool /* retryable_connect_error */)> {
    // Use pooled keep-alive clients for GET/HEAD/POST to avoid fresh DNS+TCP+TLS on every request.
    let client = pooled_yt_client(family).map_err(|e| (e, false))?;
    let eff_timeout = remaining_ms.max(500);
    let _ = connect_timeout_ms;

    let mut req_b = client
        .request(method, parsed_url.clone())
        .timeout(Duration::from_millis(eff_timeout))
        .headers(headers.clone());
    if let Some(b) = body_bytes {
        req_b = req_b.body(b.to_vec());
    } else if let Some(t) = body_text {
        req_b = req_b.body(t.to_string());
    }

    let resp = req_b.send().await.map_err(|e| {
        if e.is_redirect() {
            return (LyricsError::forbidden("Redirect blocked to disallowed YouTube origin/path"), false);
        }
        if e.is_timeout() {
            if e.is_connect() {
                return (LyricsError::timeout(connect_timeout_ms), true);
            }
            return (LyricsError::timeout(remaining_ms), false);
        }
        let is_connect = e.is_connect();
        let src_detail = std::error::Error::source(&e)
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        // Treat TLS/TCP handshake errors before response headers as retryable on fallback IP family.
        let retryable = is_connect || src_detail.to_ascii_lowercase().contains("timed out");
        (
            LyricsError::network(format!("YouTube fetch failed: {}{src_detail}", e.without_url())),
            retryable,
        )
    })?;

    if resp.status().is_redirection() {
        return Err((
            LyricsError::forbidden("Redirect blocked to disallowed YouTube origin/path"),
            false,
        ));
    }
    if !is_allowed_yt_url(resp.url(), method_str) {
        return Err((
            LyricsError::forbidden("Redirect blocked to disallowed YouTube origin/path"),
            false,
        ));
    }

    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let mut resp_headers = HashMap::new();
    for (k, v) in resp.headers() {
        let lower = k.as_str().to_ascii_lowercase();
        if STRIPPED_RESPONSE_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(s) = v.to_str() {
            resp_headers.insert(lower, s.to_string());
        }
    }
    let ct = resp_headers
        .get("content-type")
        .cloned()
        .unwrap_or_default()
        .to_ascii_lowercase();

    let bytes = resp.bytes().await.map_err(|e| {
        if e.is_timeout() {
            (LyricsError::timeout(remaining_ms), false)
        } else {
            (
                LyricsError::network(format!("YouTube body read failed: {}", e.without_url())),
                false,
            )
        }
    })?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err((
            LyricsError::network("YouTube response exceeded size limit"),
            false,
        ));
    }
    let textual = ct.is_empty()
        || ct.contains("json")
        || ct.contains("text")
        || ct.contains("javascript")
        || ct.contains("xml");
    let (body, body_encoding) = if textual {
        match std::str::from_utf8(&bytes) {
            Ok(s) => (s.to_string(), "text".to_string()),
            Err(_) => (BASE64.encode(&bytes), "base64".to_string()),
        }
    } else {
        (BASE64.encode(&bytes), "base64".to_string())
    };
    Ok(HttpResponse {
        status,
        headers: resp_headers,
        body,
        body_encoding,
        url: final_url,
    })
}

pub async fn yt_fetch_anonymous(
    request: HttpRequest,
    registry: &LyricsCancelRegistry,
    request_id: Option<String>,
) -> Result<HttpResponse, LyricsError> {
    let started = Instant::now();
    let parsed_url =
        Url::parse(&request.url).map_err(|_| LyricsError::forbidden("Invalid YouTube URL"))?;
    let method_str = request.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    if !is_allowed_yt_url(&parsed_url, &method_str) {
        return Err(LyricsError::forbidden(format!(
            "yt.fetch does not serve {}{}",
            parsed_url.host_str().unwrap_or("unknown"),
            parsed_url.path()
        )));
    }
    let method = match method_str.as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "HEAD" => Method::HEAD,
        _ => return Err(LyricsError::forbidden(format!("Unsupported method: {method_str}"))),
    };

    let mut headers = HeaderMap::new();
    if let Some(raw) = request.headers.as_ref() {
        for (k, v) in raw {
            let lower = k.to_ascii_lowercase();
            if IDENTITY_HEADERS.contains(&lower.as_str()) {
                continue;
            }
            if let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v))
            {
                headers.insert(name, val);
            }
        }
    }
    if let Some((origin, referer)) = origin_headers_for(&parsed_url) {
        headers.insert(HeaderName::from_static("origin"), HeaderValue::from_static(origin));
        headers.insert(HeaderName::from_static("referer"), HeaderValue::from_static(referer));
        if parsed_url.path().starts_with("/youtubei/") {
            headers.insert(
                HeaderName::from_static("x-origin"),
                HeaderValue::from_static(origin),
            );
        }
    }
    if parsed_url.path().starts_with("/youtubei/") && headers.get("content-type").is_none() {
        headers.insert(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("application/json"),
        );
    }

    let (body_bytes, body_text) = match request.body {
        Some(b) if request.body_encoding.as_deref() == Some("base64") => (
            Some(
                BASE64
                    .decode(b.as_bytes())
                    .map_err(|_| LyricsError::internal("Invalid base64 body"))?,
            ),
            None,
        ),
        Some(b) => (None, Some(b)),
        None => (None, None),
    };

    let effective_timeout_ms = if parsed_url.path().starts_with("/s/player/") {
        PLAYER_SCRIPT_TIMEOUT_MS
    } else {
        DEFAULT_TIMEOUT_MS
    };
    let deadline = Instant::now() + Duration::from_millis(effective_timeout_ms);
    let cancel_rx = request_id.as_ref().map(|id| registry.register(id.clone()));
    let families = fallback_order(registry.family_hint().preferred());

    let outcome = async {
        let mut last_err = LyricsError::timeout(DEFAULT_TIMEOUT_MS);
        for (idx, family) in families.iter().copied().enumerate() {
            let remaining_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if remaining_ms == 0 {
                return Err(LyricsError::timeout(DEFAULT_TIMEOUT_MS));
            }
            let connect_timeout_ms = if idx == 0 && families.len() > 1 {
                remaining_ms.min(3_000)
            } else {
                remaining_ms.min(8_000)
            };
            match send_once(
                &parsed_url,
                method.clone(),
                &method_str,
                &headers,
                body_bytes.as_deref(),
                body_text.as_deref(),
                remaining_ms,
                connect_timeout_ms,
                family,
            )
            .await
            {
                Ok(resp) => {
                    registry.family_hint().record_success(family);
                    // Safe diagnostic log (no query string, no headers, no cookies/tokens).
                    eprintln!(
                        "[yt] {} {}{} -> {} ({} B, {} ms)",
                        method_str,
                        parsed_url.host_str().unwrap_or(""),
                        parsed_url.path(),
                        resp.status,
                        resp.body.len(),
                        started.elapsed().as_millis()
                    );
                    return Ok(resp);
                }
                Err((err, true)) if idx + 1 < families.len() => {
                    last_err = err;
                    continue;
                }
                Err((err, _)) => {
                    eprintln!(
                        "[yt] {} {}{} -> ERR({}) ({} ms)",
                        method_str,
                        parsed_url.host_str().unwrap_or(""),
                        parsed_url.path(),
                        err.code,
                        started.elapsed().as_millis()
                    );
                    return Err(err);
                }
            }
        }
        Err(last_err)
    };

    let res = match cancel_rx {
        Some(rx) => tokio::select! {
            r = outcome => r,
            _ = rx => Err(LyricsError::cancelled()),
        },
        None => outcome.await,
    };
    if let Some(id) = &request_id {
        registry.remove(id);
    }
    res
}

/// Executes an authenticated YouTube Music request signed with `SAPISIDHASH` and
/// the WebView2 cookie jar. Strictly restricted to InnerTube v1 API and stats pings.
/// Cookies and signing headers are NEVER logged or returned to the renderer.
#[allow(clippy::too_many_arguments)]
pub async fn yt_fetch_signed(
    request: HttpRequest,
    cookies: &crate::yt_auth::MusicCookies,
    auth_user: &str,
    page_id: Option<&str>,
    registry: &LyricsCancelRegistry,
    request_id: Option<String>,
) -> Result<HttpResponse, LyricsError> {
    let started = Instant::now();
    let parsed_url =
        Url::parse(&request.url).map_err(|_| LyricsError::forbidden("Invalid YouTube URL"))?;
    let method_str = request.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    if !crate::yt_auth::is_allowed_signed_yt_url(&parsed_url, &method_str) {
        return Err(LyricsError::forbidden(format!(
            "yt.fetch (auth) does not serve {}{}",
            parsed_url.host_str().unwrap_or("unknown"),
            parsed_url.path()
        )));
    }
    let method = match method_str.as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        _ => return Err(LyricsError::forbidden(format!("Unsupported method: {method_str}"))),
    };

    let is_stats = parsed_url.path().starts_with("/api/stats/");
    let sign_origin = if is_stats {
        crate::yt_auth::MUSIC_ORIGIN.to_string()
    } else {
        parsed_url.origin().ascii_serialization()
    };

    let mut headers = HeaderMap::new();
    if let Some(raw) = request.headers.as_ref() {
        for (k, v) in raw {
            let lower = k.to_ascii_lowercase();
            if IDENTITY_HEADERS.contains(&lower.as_str()) {
                continue;
            }
            if let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v))
            {
                headers.insert(name, val);
            }
        }
    }
    let signed = crate::yt_auth::build_signed_headers(cookies, &sign_origin, auth_user, page_id);
    for (k, v) in signed {
        if let Some(name) = k {
            headers.insert(name, v);
        }
    }
    if parsed_url.path().starts_with("/youtubei/") && headers.get("content-type").is_none() {
        headers.insert(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("application/json"),
        );
    }

    let (body_bytes, body_text) = match request.body {
        Some(b) if request.body_encoding.as_deref() == Some("base64") => (
            Some(
                BASE64
                    .decode(b.as_bytes())
                    .map_err(|_| LyricsError::internal("Invalid base64 body"))?,
            ),
            None,
        ),
        Some(b) => (None, Some(b)),
        None => (None, None),
    };

    let deadline = Instant::now() + Duration::from_millis(DEFAULT_TIMEOUT_MS);
    let cancel_rx = request_id.as_ref().map(|id| registry.register(id.clone()));
    let families = fallback_order(registry.family_hint().preferred());

    let outcome = async {
        let mut last_err = LyricsError::timeout(DEFAULT_TIMEOUT_MS);
        for (idx, family) in families.iter().copied().enumerate() {
            let remaining_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if remaining_ms == 0 {
                return Err(LyricsError::timeout(DEFAULT_TIMEOUT_MS));
            }
            let connect_timeout_ms = if idx == 0 && families.len() > 1 {
                remaining_ms.min(3_000)
            } else {
                remaining_ms.min(8_000)
            };
            match send_once(
                &parsed_url,
                method.clone(),
                &method_str,
                &headers,
                body_bytes.as_deref(),
                body_text.as_deref(),
                remaining_ms,
                connect_timeout_ms,
                family,
            )
            .await
            {
                Ok(resp) => {
                    registry.family_hint().record_success(family);
                    eprintln!(
                        "[yt-auth] {} {}{} -> {} ({} B, {} ms)",
                        method_str,
                        parsed_url.host_str().unwrap_or(""),
                        parsed_url.path(),
                        resp.status,
                        resp.body.len(),
                        started.elapsed().as_millis()
                    );
                    return Ok(resp);
                }
                Err((err, true)) if idx + 1 < families.len() => {
                    last_err = err;
                    continue;
                }
                Err((err, _)) => {
                    eprintln!(
                        "[yt-auth] {} {}{} -> ERR({}) ({} ms)",
                        method_str,
                        parsed_url.host_str().unwrap_or(""),
                        parsed_url.path(),
                        err.code,
                        started.elapsed().as_millis()
                    );
                    return Err(err);
                }
            }
        }
        Err(last_err)
    };

    let res = match cancel_rx {
        Some(rx) => tokio::select! {
            r = outcome => r,
            _ = rx => Err(LyricsError::cancelled()),
        },
        None => outcome.await,
    };
    if let Some(id) = &request_id {
        registry.remove(id);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yt_url_allow_list_is_strict() {
        assert!(is_allowed_yt_url(
            &Url::parse("https://www.youtube.com/api/jnn/v1/Create").unwrap(),
            "POST"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://music.youtube.com/youtubei/v1/search?prettyPrint=false").unwrap(),
            "POST"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://www.youtube.com/sw.js_data").unwrap(),
            "GET"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://www.youtube.com/iframe_api").unwrap(),
            "GET"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://www.youtube.com/s/player/abc123/player_ias.vflset/en_US/base.js").unwrap(),
            "GET"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://s.youtube.com/api/stats/playback?docid=abc").unwrap(),
            "GET"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://rr1---sn-abc.googlevideo.com/videoplayback?c=VISIONOS&itag=140").unwrap(),
            "GET"
        ));
        assert!(is_allowed_yt_url(
            &Url::parse("https://rr1---sn-abc.googlevideo.com/videoplayback?c=WEB&sabr=1").unwrap(),
            "POST"
        ));
        assert!(origin_headers_for(
            &Url::parse("https://rr1---sn-abc.googlevideo.com/videoplayback?c=VISIONOS").unwrap()
        ).is_none());
        assert!(origin_headers_for(
            &Url::parse("https://rr1---sn-abc.googlevideo.com/videoplayback?c=WEB").unwrap()
        ).is_some());
        // Disallowed:
        assert!(!is_allowed_yt_url(
            &Url::parse("https://rr1---sn-abc.googlevideo.com/otherpath").unwrap(),
            "GET"
        ));
        assert!(!is_allowed_yt_url(
            &Url::parse("https://evilgooglevideo.com/videoplayback").unwrap(),
            "GET"
        ));
        assert!(!is_allowed_yt_url(
            &Url::parse("https://www.youtube.com/sw.js_data").unwrap(),
            "POST"
        ));
        assert!(!is_allowed_yt_url(
            &Url::parse("https://s.youtube.com/api/stats/playback").unwrap(),
            "POST"
        ));
        assert!(!is_allowed_yt_url(
            &Url::parse("https://www.youtube.com/account").unwrap(),
            "GET"
        ));
        assert!(!is_allowed_yt_url(
            &Url::parse("http://music.youtube.com/youtubei/v1/search").unwrap(),
            "POST"
        ));
        assert!(!is_allowed_yt_url(
            &Url::parse("https://evil.example.com/youtubei/v1/search").unwrap(),
            "POST"
        ));
    }

    #[tokio::test]
    #[ignore = "hits live YouTube Music endpoints over HTTPS"]
    async fn live_youtube_home_and_search_smoke_test() {
        let reg = LyricsCancelRegistry::default();
        let client_ctx = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": "1.20250101.01.00",
                    "hl": "en",
                    "gl": "US"
                }
            }
        });

        // 1) Bootstrap /sw.js_data
        let sw = yt_fetch_anonymous(
            HttpRequest {
                url: "https://www.youtube.com/sw.js_data".into(),
                method: Some("GET".into()),
                headers: None,
                body: None,
                body_encoding: None,
            },
            &reg,
            Some("yt-live-sw".into()),
        )
        .await
        .expect("sw.js_data should succeed");
        assert_eq!(sw.status, 200);
        assert!(!sw.body.is_empty());

        // 2) Home feed
        let mut home_body = client_ctx.clone();
        home_body["browseId"] = serde_json::json!("FEmusic_home");
        let home = yt_fetch_anonymous(
            HttpRequest {
                url: "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false".into(),
                method: Some("POST".into()),
                headers: None,
                body: Some(home_body.to_string()),
                body_encoding: Some("text".into()),
            },
            &reg,
            Some("yt-live-home".into()),
        )
        .await
        .expect("Home browse should succeed");
        assert_eq!(home.status, 200);
        assert!(home.body.contains("contents"), "Home body missing contents");

        // 3) Search suggestions
        let mut sug_body = client_ctx.clone();
        sug_body["input"] = serde_json::json!("blinding lights");
        let sug = yt_fetch_anonymous(
            HttpRequest {
                url: "https://music.youtube.com/youtubei/v1/music/get_search_suggestions?prettyPrint=false".into(),
                method: Some("POST".into()),
                headers: None,
                body: Some(sug_body.to_string()),
                body_encoding: Some("text".into()),
            },
            &reg,
            Some("yt-live-sug".into()),
        )
        .await
        .expect("Search suggestions should succeed");
        assert_eq!(sug.status, 200);
        assert!(sug.body.len() > 100);

        // 4) Search results
        let mut search_body = client_ctx.clone();
        search_body["query"] = serde_json::json!("Blinding Lights The Weeknd");
        let search = yt_fetch_anonymous(
            HttpRequest {
                url: "https://music.youtube.com/youtubei/v1/search?prettyPrint=false".into(),
                method: Some("POST".into()),
                headers: None,
                body: Some(search_body.to_string()),
                body_encoding: Some("text".into()),
            },
            &reg,
            Some("yt-live-search".into()),
        )
        .await
        .expect("Search should succeed");
        assert_eq!(search.status, 200);
        assert!(search.body.contains("contents"), "Search body missing contents");

        println!(
            "LIVE YT OK: sw={}B | home={}B | suggestions={}B | search={}B",
            sw.body.len(),
            home.body.len(),
            sug.body.len(),
            search.body.len()
        );
    }

    #[tokio::test]
    #[ignore = "hits live YouTube player + googlevideo audio streams"]
    async fn live_three_tracks_stream_range_smoke_test() {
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
            Some("pb-sw".into()),
        )
        .await
        .expect("sw.js_data should succeed");
        let vd = sw
            .body
            .split('"')
            .find(|s| s.starts_with("Cgt") && s.len() > 20)
            .map(|s| s.to_string())
            .expect("visitorData present in sw.js_data");

        for (id, name) in [
            ("4NRXx6U8ABQ", "Blinding Lights"),
            ("JGwWNGJdvx8", "Shape of You"),
            ("kJQP7kiw5Fk", "Despacito"),
        ] {
            let body = serde_json::json!({
                "videoId": id,
                "contentCheckOk": true,
                "racyCheckOk": true,
                "context": {
                    "client": {
                        "clientName": "VISIONOS",
                        "clientVersion": "0.1",
                        "hl": "en",
                        "gl": "US",
                        "visitorData": vd
                    }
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
                Some(format!("pb-player-{id}")),
            )
            .await
            .expect("player request should succeed");
            assert_eq!(pr.status, 200);
            let parsed: serde_json::Value = serde_json::from_str(&pr.body).unwrap();
            assert_eq!(parsed["playabilityStatus"]["status"], "OK", "{name} not OK");
            let formats = parsed["streamingData"]["adaptiveFormats"]
                .as_array()
                .expect("adaptiveFormats present");
            let audio_fmt = formats
                .iter()
                .find(|f| {
                    f["mimeType"].as_str().is_some_and(|m| m.starts_with("audio/"))
                        && f["url"].as_str().is_some()
                })
                .expect("direct audio format present");
            let url = audio_fmt["url"].as_str().unwrap().to_string();
            let mime = audio_fmt["mimeType"].as_str().unwrap();

            let mut hdrs = HashMap::new();
            hdrs.insert("Range".into(), "bytes=0-65535".into());
            let chunk = yt_fetch_anonymous(
                HttpRequest {
                    url,
                    method: Some("GET".into()),
                    headers: Some(hdrs),
                    body: None,
                    body_encoding: None,
                },
                &reg,
                Some(format!("pb-chunk-{id}")),
            )
            .await
            .expect("googlevideo range fetch should succeed");
            assert_eq!(chunk.status, 206, "{name} expected 206 Partial Content");
            assert_eq!(chunk.body_encoding, "base64");
            let raw = BASE64.decode(chunk.body.as_bytes()).unwrap();
            assert!(raw.len() >= 1024, "{name} chunk too small: {}", raw.len());
            // Verify real MP4 container signature ("ftyp" box at offset 4).
            assert_eq!(&raw[4..8], b"ftyp", "{name} missing MP4 ftyp header");
            println!(
                "LIVE PLAYBACK STREAM OK: {name} ({id}) | mime={mime} | status=206 | bytes={} | content-range={:?}",
                raw.len(),
                chunk.headers.get("content-range")
            );
        }
    }
}
