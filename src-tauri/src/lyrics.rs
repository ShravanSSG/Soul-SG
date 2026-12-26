// Soul-SG V1-11-R-SG — Native Rust Lyrics Networking Layer
// Enforces strict host allow-list matching extension/lib/lyricHosts.ts on both
// initial requests and every redirect hop. Never stores cookies or logs tokens.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use url::Url;

/// Exact allowed origins from `extension/lib/lyricHosts.ts`.
/// Production requests and redirects are strictly restricted to these HTTPS origins.
pub const LYRIC_ORIGINS: &[&str] = &[
    "https://lrc.red",
    "https://lyrics-api.binimum.org",
    "https://lyrics-api.boidu.dev",
    "https://unison.boidu.dev",
    "https://lyricsplus.prjktla.my.id",
    "https://lyricsplus.atomix.one",
    "https://lyricsplus.binimum.org",
    "https://lyricsplus.prjktla.workers.dev",
    "https://lyricsplus-seven.vercel.app",
    "https://lyrics-plus-backend.vercel.app",
    "https://lrclib.net",
    "https://mobileservice.kugou.com",
    "https://lyrics.kugou.com",
    "https://genius.com",
    "https://music.apple.com",
    "https://amp-api.music.apple.com",
];

pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;
pub const MIN_TIMEOUT_MS: u64 = 500;
pub const MAX_TIMEOUT_MS: u64 = 30_000;
pub const MAX_REDIRECTS: usize = 5;
pub const MAX_RESPONSE_BYTES: usize = 5 * 1024 * 1024; // 5 MiB safety cap

/// Sensitive headers that must never be logged or leaked in error messages.
const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "set-cookie",
    "media-user-token",
    "x-api-key",
    "proxy-authorization",
];

/// Request headers the caller is not allowed to spoof arbitrarily on generic hosts.
const FORBIDDEN_REQUEST_HEADERS: &[&str] = &["host", "content-length", "connection", "cookie"];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    pub url: String,
    pub method: Option<String>,
    pub headers: Option<HashMap<String, String>>,
    pub body: Option<String>,
    pub body_encoding: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: String,
    pub body_encoding: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LyricsError {
    pub code: String,
    pub message: String,
}

impl LyricsError {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::new("forbidden", msg)
    }

    pub fn timeout(ms: u64) -> Self {
        Self::new("timeout", format!("Lyrics request timed out after {ms} ms"))
    }

    pub fn cancelled() -> Self {
        Self::new("cancelled", "Lyrics request was cancelled")
    }

    pub fn network(msg: impl Into<String>) -> Self {
        Self::new("network", msg)
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::new("internal", msg)
    }
}

/// IP address family strategy for dual-stack connection & automatic fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpFamily {
    DualStack,
    Ipv4Only,
    Ipv6Only,
}

impl IpFamily {
    fn fallback_order(preferred: IpFamily) -> [IpFamily; 2] {
        match preferred {
            IpFamily::DualStack => [IpFamily::DualStack, IpFamily::Ipv4Only],
            IpFamily::Ipv4Only => [IpFamily::Ipv4Only, IpFamily::Ipv6Only],
            IpFamily::Ipv6Only => [IpFamily::Ipv6Only, IpFamily::Ipv4Only],
        }
    }
}

/// Remembers the last working IP family on the current network so broken
/// IPv6/NAT64 (or IPv4-only / IPv6-only) links avoid repeated fallback delay.
#[derive(Clone)]
pub struct NetworkFamilyHint {
    preferred: Arc<Mutex<IpFamily>>,
}

impl Default for NetworkFamilyHint {
    fn default() -> Self {
        Self {
            preferred: Arc::new(Mutex::new(IpFamily::DualStack)),
        }
    }
}

impl NetworkFamilyHint {
    pub fn preferred(&self) -> IpFamily {
        *self.preferred.lock().unwrap()
    }

    pub fn record_success(&self, family: IpFamily) {
        *self.preferred.lock().unwrap() = family;
    }

    #[cfg(test)]
    pub fn with_initial(family: IpFamily) -> Self {
        Self {
            preferred: Arc::new(Mutex::new(family)),
        }
    }
}

/// Registry of active in-flight lyrics requests allowing immediate cancellation
/// when switching tracks or cancelling from the UI.
#[derive(Clone, Default)]
pub struct LyricsCancelRegistry {
    inflight: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>,
    family_hint: NetworkFamilyHint,
}

impl LyricsCancelRegistry {
    pub fn family_hint(&self) -> &NetworkFamilyHint {
        &self.family_hint
    }

    pub fn register(&self, request_id: String) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        let mut map = self.inflight.lock().unwrap();
        // Cancel any previous request sharing the same id.
        if let Some(prev) = map.insert(request_id, tx) {
            let _ = prev.send(());
        }
        rx
    }

    pub fn cancel(&self, request_id: &str) -> bool {
        let mut map = self.inflight.lock().unwrap();
        if let Some(tx) = map.remove(request_id) {
            let _ = tx.send(());
            true
        } else {
            false
        }
    }

    pub fn remove(&self, request_id: &str) {
        let mut map = self.inflight.lock().unwrap();
        map.remove(request_id);
    }
}

/// Shared allow-list check used by both initial validation and redirect policy.
#[derive(Clone)]
pub struct AllowList {
    origins: Arc<Vec<String>>,
    allow_insecure_loopback_for_tests: bool,
}

impl Default for AllowList {
    fn default() -> Self {
        Self {
            origins: Arc::new(LYRIC_ORIGINS.iter().map(|s| (*s).to_string()).collect()),
            allow_insecure_loopback_for_tests: false,
        }
    }
}

impl AllowList {
    pub fn origin_of(url: &Url) -> Option<String> {
        let host = url.host_str()?;
        let scheme = url.scheme();
        match (scheme, url.port()) {
            ("https", None) | ("https", Some(443)) => Some(format!("https://{host}")),
            ("http", None) | ("http", Some(80)) => Some(format!("http://{host}")),
            (_, Some(port)) => Some(format!("{scheme}://{host}:{port}")),
            _ => Some(format!("{scheme}://{host}")),
        }
    }

    pub fn is_allowed(&self, url: &Url) -> bool {
        if url.scheme() != "https" {
            if !(self.allow_insecure_loopback_for_tests
                && url.scheme() == "http"
                && matches!(
                    url.host_str(),
                    Some("127.0.0.1") | Some("localhost") | Some("[::1]")
                ))
            {
                return false;
            }
        }
        // Reject embedded credentials in URL (https://user:pass@host/...)
        if !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        let Some(origin) = Self::origin_of(url) else {
            return false;
        };
        self.origins.iter().any(|allowed| allowed == &origin)
    }

    #[cfg(test)]
    pub fn for_test_origins(origins: Vec<String>) -> Self {
        Self {
            origins: Arc::new(origins),
            allow_insecure_loopback_for_tests: true,
        }
    }
}

/// Returns which of the requested origins are present in the strict lyrics allow-list.
pub fn granted_origins(origins: &[String]) -> Vec<String> {
    origins
        .iter()
        .filter(|o| LYRIC_ORIGINS.contains(&o.as_str()))
        .cloned()
        .collect()
}

pub fn clamp_timeout(timeout_ms: Option<u64>) -> u64 {
    timeout_ms
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS)
}

fn is_textual_content_type(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("json")
        || lower.contains("text")
        || lower.contains("javascript")
        || lower.contains("xml")
        || lower.contains("html")
}

/// Redacts sensitive header names if ever formatted for diagnostics.
#[allow(dead_code)]
pub fn is_sensitive_header(name: &str) -> bool {
    SENSITIVE_HEADERS.contains(&name.to_ascii_lowercase().as_str())
}

fn build_headers(url: &Url, raw: Option<&HashMap<String, String>>) -> Result<HeaderMap, LyricsError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("accept"),
        HeaderValue::from_static("application/json, text/plain, */*"),
    );

    if let Some(map) = raw {
        for (k, v) in map {
            let lower = k.to_ascii_lowercase();
            if FORBIDDEN_REQUEST_HEADERS.contains(&lower.as_str()) {
                continue;
            }
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|_| LyricsError::internal(format!("Invalid header name: {k}")))?;
            // Do not echo header values (could contain provider tokens).
            let val = HeaderValue::from_str(v)
                .map_err(|_| LyricsError::internal(format!("Invalid value for header '{lower}'")))?;
            headers.insert(name, val);
        }
    }

    // Apply Apple Music headers required by extension/lib/lyricsFetch.ts RULES.
    if url.host_str() == Some("amp-api.music.apple.com") {
        headers.insert(
            HeaderName::from_static("origin"),
            HeaderValue::from_static("https://music.apple.com"),
        );
        headers.insert(
            HeaderName::from_static("referer"),
            HeaderValue::from_static("https://music.apple.com/"),
        );
    }

    Ok(headers)
}

/// Tracks whether a redirect was rejected by the allow-list so callers receive
/// a precise `forbidden` error rather than a generic network error.
#[derive(Clone, Default)]
struct RedirectFlag(Arc<Mutex<Option<String>>>);

fn build_client(
    allow_list: AllowList,
    timeout_ms: u64,
    connect_timeout_ms: u64,
    family: IpFamily,
    redirect_flag: RedirectFlag,
) -> Result<reqwest::Client, LyricsError> {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            *redirect_flag.0.lock().unwrap() = Some(format!("Too many redirects (max {MAX_REDIRECTS})"));
            return attempt.stop();
        }
        let next = attempt.url();
        if !allow_list.is_allowed(next) {
            let origin = AllowList::origin_of(next).unwrap_or_else(|| "unknown".into());
            *redirect_flag.0.lock().unwrap() = Some(format!("Redirect blocked to disallowed origin: {origin}"));
            return attempt.stop();
        }
        attempt.follow()
    });

    let mut builder = reqwest::Client::builder()
        .redirect(policy)
        .timeout(Duration::from_millis(timeout_ms))
        .connect_timeout(Duration::from_millis(connect_timeout_ms))
        .no_proxy()
        .referer(false)
        .user_agent("Soul-SG/V1-11-R-SG (Windows NT 10.0; Win64; x64)");

    // Select socket family without weakening TLS verification or redirect validation.
    match family {
        IpFamily::DualStack => {}
        IpFamily::Ipv4Only => {
            builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        IpFamily::Ipv6Only => {
            builder = builder.local_address(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        }
    }

    builder
        .build()
        .map_err(|e| LyricsError::internal(format!("Failed to initialize HTTP client: {e}")))
}

fn build_pooled_lyrics_client(family: IpFamily) -> Result<reqwest::Client, LyricsError> {
    let allow_list = AllowList::default();
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.stop();
        }
        if !allow_list.is_allowed(attempt.url()) {
            return attempt.stop();
        }
        attempt.follow()
    });
    let mut builder = reqwest::Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(4))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(6)
        .tcp_nodelay(true)
        .no_proxy()
        .referer(false)
        .user_agent("Soul-SG/V1-11-R-SG (Windows NT 10.0; Win64; x64)");
    match family {
        IpFamily::DualStack => {}
        IpFamily::Ipv4Only => builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        IpFamily::Ipv6Only => builder = builder.local_address(IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
    }
    builder
        .build()
        .map_err(|e| LyricsError::internal(format!("Failed to initialize HTTP client: {e}")))
}

fn pooled_lyrics_client(family: IpFamily) -> Result<reqwest::Client, LyricsError> {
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
    let built = build_pooled_lyrics_client(family)?;
    Ok(slot.get_or_init(|| built).clone())
}

async fn send_once(
    parsed_url: &Url,
    method: Method,
    headers: &HeaderMap,
    body_bytes: Option<&[u8]>,
    body_text: Option<&str>,
    allow_list: &AllowList,
    remaining_ms: u64,
    connect_timeout_ms: u64,
    family: IpFamily,
) -> Result<HttpResponse, (LyricsError, bool /* retryable_connect_error */)> {
    let redirect_flag = RedirectFlag::default();
    let client = if allow_list.allow_insecure_loopback_for_tests {
        build_client(
            allow_list.clone(),
            remaining_ms,
            connect_timeout_ms,
            family,
            redirect_flag.clone(),
        )
        .map_err(|e| (e, false))?
    } else {
        pooled_lyrics_client(family).map_err(|e| (e, false))?
    };

    let mut req_builder = client
        .request(method, parsed_url.clone())
        .timeout(Duration::from_millis(remaining_ms.max(500)))
        .headers(headers.clone());
    if let Some(bytes) = body_bytes {
        req_builder = req_builder.body(bytes.to_vec());
    } else if let Some(text) = body_text {
        req_builder = req_builder.body(text.to_string());
    }

    let response = req_builder.send().await.map_err(|err| {
        if let Some(reason) = redirect_flag.0.lock().unwrap().take() {
            return (LyricsError::forbidden(reason), false);
        }
        if err.is_timeout() {
            if err.is_connect() {
                return (LyricsError::timeout(connect_timeout_ms), true);
            }
            return (LyricsError::timeout(remaining_ms), false);
        }
        let is_connect_fail = err.is_connect();
        (
            LyricsError::network(format!("Upstream lyrics request failed: {}", err.without_url())),
            is_connect_fail,
        )
    })?;

    // If redirect policy called attempt.stop(), reqwest returns the 3xx response.
    if let Some(reason) = redirect_flag.0.lock().unwrap().take() {
        return Err((LyricsError::forbidden(reason), false));
    }
    if response.status().is_redirection() || !allow_list.is_allowed(response.url()) {
        return Err((
            LyricsError::forbidden("Redirect blocked to disallowed lyrics origin"),
            false,
        ));
    }

    let status = response.status().as_u16();
    let final_url = response.url().to_string();
    let mut resp_headers = HashMap::new();
    for (name, value) in response.headers() {
        if let Ok(v) = value.to_str() {
            resp_headers.insert(name.as_str().to_ascii_lowercase(), v.to_string());
        }
    }
    let content_type = resp_headers
        .get("content-type")
        .cloned()
        .unwrap_or_default();

    if let Some(cl) = response.content_length() {
        if cl as usize > MAX_RESPONSE_BYTES {
            return Err((
                LyricsError::network(format!(
                    "Lyrics response exceeds maximum allowed size ({MAX_RESPONSE_BYTES} bytes)"
                )),
                false,
            ));
        }
    }

    let bytes = response.bytes().await.map_err(|err| {
        if err.is_timeout() {
            (LyricsError::timeout(remaining_ms), false)
        } else {
            (
                LyricsError::network(format!("Failed reading lyrics body: {}", err.without_url())),
                false,
            )
        }
    })?;

    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err((
            LyricsError::network(format!(
                "Lyrics response exceeds maximum allowed size ({MAX_RESPONSE_BYTES} bytes)"
            )),
            false,
        ));
    }

    let textual = is_textual_content_type(&content_type);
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

/// Executes a real HTTPS request restricted to `allow_list`, with safe dual-stack
/// IPv4/IPv6 fallback, timeout, redirect-hop validation, body size cap, and cancellation.
pub async fn fetch_lyrics_with_policy(
    request: HttpRequest,
    allow_list: &AllowList,
    registry: &LyricsCancelRegistry,
    request_id: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<HttpResponse, LyricsError> {
    let parsed_url = Url::parse(&request.url)
        .map_err(|_| LyricsError::forbidden("Invalid lyrics request URL"))?;

    if !allow_list.is_allowed(&parsed_url) {
        let origin = AllowList::origin_of(&parsed_url).unwrap_or_else(|| "unknown".into());
        return Err(LyricsError::forbidden(format!(
            "lyrics.fetch does not serve origin {origin}"
        )));
    }

    let method_str = request.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    let method = match method_str.as_str() {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        "POST" => Method::POST,
        _ => return Err(LyricsError::forbidden(format!("Unsupported HTTP method: {method_str}"))),
    };

    let headers = build_headers(&parsed_url, request.headers.as_ref())?;
    let effective_timeout = clamp_timeout(timeout_ms);
    let deadline = Instant::now() + Duration::from_millis(effective_timeout);

    let (body_bytes, body_text) = match request.body {
        Some(body) if request.body_encoding.as_deref() == Some("base64") => {
            let decoded = BASE64
                .decode(body.as_bytes())
                .map_err(|_| LyricsError::internal("Invalid base64 request body"))?;
            (Some(decoded), None)
        }
        Some(body) => (None, Some(body)),
        None => (None, None),
    };

    let cancel_rx = request_id.as_ref().map(|id| registry.register(id.clone()));
    let families = IpFamily::fallback_order(registry.family_hint().preferred());

    let outcome = async {
        let mut last_err = LyricsError::timeout(effective_timeout);
        for (idx, family) in families.iter().copied().enumerate() {
            let remaining_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            if remaining_ms == 0 {
                return Err(LyricsError::timeout(effective_timeout));
            }
            // Use a shorter connect probe on the primary attempt so broken IPv6/NAT64
            // links fall back promptly while preserving full time for the working family.
            let is_first_with_fallback = idx == 0 && families.len() > 1;
            let connect_timeout_ms = if is_first_with_fallback {
                remaining_ms.min(3_000)
            } else {
                remaining_ms.min(8_000)
            };

            match send_once(
                &parsed_url,
                method.clone(),
                &headers,
                body_bytes.as_deref(),
                body_text.as_deref(),
                allow_list,
                remaining_ms,
                connect_timeout_ms,
                family,
            )
            .await
            {
                Ok(resp) => {
                    registry.family_hint().record_success(family);
                    return Ok(resp);
                }
                Err((err, true)) if idx + 1 < families.len() => {
                    // Safe fallback only on connect failure/connect timeout (never on TLS/forbidden).
                    last_err = err;
                    continue;
                }
                Err((err, _)) => return Err(err),
            }
        }
        Err(last_err)
    };

    let result = match cancel_rx {
        Some(rx) => {
            tokio::select! {
                res = outcome => res,
                _ = rx => Err(LyricsError::cancelled()),
            }
        }
        None => outcome.await,
    };

    if let Some(id) = &request_id {
        registry.remove(id);
    }

    result
}

pub async fn fetch_lyrics(
    request: HttpRequest,
    registry: &LyricsCancelRegistry,
    request_id: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<HttpResponse, LyricsError> {
    let allow_list = AllowList::default();
    fetch_lyrics_with_policy(request, &allow_list, registry, request_id, timeout_ms).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_server<F, Fut>(handler: F) -> String
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = String> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let h = handler.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let resp = h(req).await;
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    fn http_req(url: String) -> HttpRequest {
        HttpRequest {
            url,
            method: Some("GET".into()),
            headers: None,
            body: None,
            body_encoding: None,
        }
    }

    #[test]
    fn allow_list_accepts_known_https_origins_only() {
        let al = AllowList::default();
        assert!(al.is_allowed(&Url::parse("https://lrclib.net/api/get?track_name=Test").unwrap()));
        assert!(al.is_allowed(&Url::parse("https://genius.com/api/search/multi?q=test").unwrap()));
        assert!(al.is_allowed(&Url::parse("https://amp-api.music.apple.com/v1/catalog/us").unwrap()));
        // Disallowed hosts & schemes
        assert!(!al.is_allowed(&Url::parse("http://lrclib.net/api/get").unwrap()));
        assert!(!al.is_allowed(&Url::parse("https://example.com/secret").unwrap()));
        assert!(!al.is_allowed(&Url::parse("https://lrclib.net.evil.com/x").unwrap()));
        assert!(!al.is_allowed(&Url::parse("https://user:pass@lrclib.net/api/get").unwrap()));
        assert!(!al.is_allowed(&Url::parse("file:///C:/Windows/win.ini").unwrap()));
    }

    #[test]
    fn granted_origins_filters_unknown_hosts() {
        let out = granted_origins(&[
            "https://lrclib.net".into(),
            "https://evil.example".into(),
            "https://lyrics.kugou.com".into(),
        ]);
        assert_eq!(out, vec!["https://lrclib.net", "https://lyrics.kugou.com"]);
    }

    #[test]
    fn apple_music_headers_injected_and_cookie_stripped() {
        let url = Url::parse("https://amp-api.music.apple.com/v1/test").unwrap();
        let mut raw = HashMap::new();
        raw.insert("Cookie".into(), "secret=123".into());
        raw.insert("Host".into(), "spoofed.example".into());
        raw.insert("Authorization".into(), "Bearer redaction-test".into());
        let built = build_headers(&url, Some(&raw)).unwrap();
        assert_eq!(built.get("origin").unwrap(), "https://music.apple.com");
        assert_eq!(built.get("referer").unwrap(), "https://music.apple.com/");
        assert!(built.get("cookie").is_none());
        assert!(built.get("host").is_none());
        assert!(built.get("authorization").is_some());
        assert!(is_sensitive_header("authorization"));
        assert!(is_sensitive_header("media-user-token"));
    }

    #[tokio::test]
    async fn successful_lyrics_retrieval_and_empty_body() {
        let origin = spawn_mock_server(|req| async move {
            if req.contains("/empty") {
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 0\r\n\r\n"
                    .to_string()
            } else {
                let body = r#"{"syncedLyrics":"[00:01.00]Hello Soul-SG"}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
            }
        })
        .await;
        let al = AllowList::for_test_origins(vec![origin.clone()]);
        let reg = LyricsCancelRegistry::default();

        let ok = fetch_lyrics_with_policy(http_req(format!("{origin}/ok")), &al, &reg, Some("r1".into()), Some(3000))
            .await
            .unwrap();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body_encoding, "text");
        assert!(ok.body.contains("Hello Soul-SG"));

        let empty = fetch_lyrics_with_policy(http_req(format!("{origin}/empty")), &al, &reg, Some("r2".into()), Some(3000))
            .await
            .unwrap();
        assert_eq!(empty.status, 200);
        assert_eq!(empty.body, "");
    }

    #[tokio::test]
    async fn provider_unavailable_and_binary_response() {
        let origin = spawn_mock_server(|req| async move {
            if req.contains("/down") {
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\ndown".to_string()
            } else {
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 3\r\n\r\nABC".to_string()
            }
        })
        .await;
        let al = AllowList::for_test_origins(vec![origin.clone()]);
        let reg = LyricsCancelRegistry::default();

        let down = fetch_lyrics_with_policy(http_req(format!("{origin}/down")), &al, &reg, None, Some(3000))
            .await
            .unwrap();
        assert_eq!(down.status, 503);
        assert_eq!(down.body, "down");

        let bin = fetch_lyrics_with_policy(http_req(format!("{origin}/bin")), &al, &reg, None, Some(3000))
            .await
            .unwrap();
        assert_eq!(bin.body_encoding, "base64");
        assert_eq!(bin.body, BASE64.encode(b"ABC"));
    }

    #[tokio::test]
    async fn disallowed_host_and_redirect_are_blocked() {
        let allowed_origin = spawn_mock_server(|req| async move {
            if req.contains("/redir-evil") {
                "HTTP/1.1 302 Found\r\nLocation: https://evil.example.com/steal\r\nContent-Length: 0\r\n\r\n".to_string()
            } else {
                "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\n\r\n".to_string()
            }
        })
        .await;
        let al = AllowList::for_test_origins(vec![allowed_origin.clone()]);
        let reg = LyricsCancelRegistry::default();

        let err_direct = fetch_lyrics_with_policy(http_req("https://evil.example.com/x".into()), &al, &reg, None, Some(3000))
            .await
            .unwrap_err();
        assert_eq!(err_direct.code, "forbidden");

        let err_redir = fetch_lyrics_with_policy(
            http_req(format!("{allowed_origin}/redir-evil")),
            &al,
            &reg,
            None,
            Some(3000),
        )
        .await
        .unwrap_err();
        assert_eq!(err_redir.code, "forbidden");
    }

    #[tokio::test]
    async fn timeout_cancellation_and_track_switch() {
        let origin = spawn_mock_server(|req| async move {
            if req.contains("/slow") {
                tokio::time::sleep(Duration::from_millis(1200)).await;
            }
            let body = if req.contains("/track-b") { "track-b-lyrics" } else { "slow-lyrics" };
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        })
        .await;
        let al = AllowList::for_test_origins(vec![origin.clone()]);
        let reg = LyricsCancelRegistry::default();

        // Timeout test (500 ms minimum clamp)
        let timed_out = fetch_lyrics_with_policy(
            http_req(format!("{origin}/slow")),
            &al,
            &reg,
            None,
            Some(500),
        )
        .await
        .unwrap_err();
        assert_eq!(timed_out.code, "timeout");

        // Cancellation + track switch test
        let reg_a = reg.clone();
        let al_a = al.clone();
        let url_a = format!("{origin}/slow");
        let task_a = tokio::spawn(async move {
            fetch_lyrics_with_policy(http_req(url_a), &al_a, &reg_a, Some("track-a".into()), Some(5000)).await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(reg.cancel("track-a"));

        let res_b = fetch_lyrics_with_policy(
            http_req(format!("{origin}/track-b")),
            &al,
            &reg,
            Some("track-b".into()),
            Some(3000),
        )
        .await
        .unwrap();
        assert_eq!(res_b.body, "track-b-lyrics");

        let err_a = task_a.await.unwrap().unwrap_err();
        assert_eq!(err_a.code, "cancelled");
    }

    #[tokio::test]
    async fn dual_stack_ipv4_and_ipv6_fallback() {
        // 1) IPv4-only server with initial hint set to Ipv6Only -> falls back to Ipv4Only.
        let v4_origin = spawn_mock_server(|_| async move {
            let body = "ipv4-ok";
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        })
        .await;
        let al_v4 = AllowList::for_test_origins(vec![v4_origin.clone()]);
        let reg_v4 = LyricsCancelRegistry {
            inflight: Arc::new(Mutex::new(HashMap::new())),
            family_hint: NetworkFamilyHint::with_initial(IpFamily::Ipv6Only),
        };
        let r4 = fetch_lyrics_with_policy(
            http_req(format!("{v4_origin}/test")),
            &al_v4,
            &reg_v4,
            None,
            Some(5000),
        )
        .await
        .expect("IPv6Only hint should fall back to IPv4 for IPv4-only server");
        assert_eq!(r4.body, "ipv4-ok");
        assert_eq!(reg_v4.family_hint().preferred(), IpFamily::Ipv4Only);

        // 2) IPv6-only loopback server with initial hint set to Ipv4Only -> falls back to Ipv6Only.
        if let Ok(listener_v6) = TcpListener::bind("[::1]:0").await {
            let port = listener_v6.local_addr().unwrap().port();
            tokio::spawn(async move {
                if let Ok((mut socket, _)) = listener_v6.accept().await {
                    let mut buf = vec![0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let body = "ipv6-ok";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                }
            });
            let v6_origin = format!("http://[::1]:{port}");
            let al_v6 = AllowList::for_test_origins(vec![v6_origin.clone()]);
            let reg_v6 = LyricsCancelRegistry {
                inflight: Arc::new(Mutex::new(HashMap::new())),
                family_hint: NetworkFamilyHint::with_initial(IpFamily::Ipv4Only),
            };
            let r6 = fetch_lyrics_with_policy(
                http_req(format!("{v6_origin}/test")),
                &al_v6,
                &reg_v6,
                None,
                Some(5000),
            )
            .await
            .expect("IPv4Only hint should fall back to IPv6 for IPv6-only server");
            assert_eq!(r6.body, "ipv6-ok");
            assert_eq!(reg_v6.family_hint().preferred(), IpFamily::Ipv6Only);
        } else {
            println!("IPv6 loopback unavailable on host; IPv6 server sub-test skipped.");
        }
    }

    #[tokio::test]
    async fn disallowed_origin_and_cancelled_do_not_change_family_hint() {
        let reg = LyricsCancelRegistry {
            inflight: Arc::new(Mutex::new(HashMap::new())),
            family_hint: NetworkFamilyHint::with_initial(IpFamily::DualStack),
        };
        let al = AllowList::default();
        let err = fetch_lyrics_with_policy(
            http_req("https://not-allowed.example.com/lyrics".into()),
            &al,
            &reg,
            None,
            Some(2000),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "forbidden");
        assert_eq!(reg.family_hint().preferred(), IpFamily::DualStack);
    }

    #[tokio::test]
    #[ignore = "hits live lyrics providers over HTTPS"]
    async fn live_lrclib_retrieval_smoke_test() {
        let reg = LyricsCancelRegistry::default();
        for (name, url) in [
            (
                "lrclib",
                "https://lrclib.net/api/get?track_name=Blinding+Lights&artist_name=The+Weeknd&duration=200",
            ),
            (
                "boidu",
                "https://lyrics-api.boidu.dev/getLyrics?s=Blinding+Lights&a=The+Weeknd&d=200",
            ),
            (
                "lrcred",
                "https://lrc.red/search.json?q=Blinding+Lights+The+Weeknd",
            ),
        ] {
            let t0 = std::time::Instant::now();
            let req = http_req(url.into());
            match fetch_lyrics(req, &reg, Some(format!("live-{name}")), Some(20_000)).await {
                Ok(resp) => {
                    println!(
                        "LIVE {name} OK in {} ms: status={}, bytes={}, enc={}, url={}",
                        t0.elapsed().as_millis(),
                        resp.status,
                        resp.body.len(),
                        resp.body_encoding,
                        resp.url
                    );
                    assert_eq!(resp.status, 200);
                    assert_eq!(resp.body_encoding, "text");
                    assert!(!resp.body.is_empty());
                }
                Err(e) => {
                    panic!("LIVE {name} FAILED in {} ms: {:?}", t0.elapsed().as_millis(), e);
                }
            }
        }
    }
}
