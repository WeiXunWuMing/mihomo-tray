use crate::endpoint::Endpoint;
use anyhow::{Context, Result};
use reqwest::blocking::Client;
use reqwest::header::{HeaderValue, AUTHORIZATION};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;
use url::Url;

pub struct MihomoClient {
    controller: Endpoint,
    base_url: String,
    secret: Option<String>,
    timeout: Duration,
}

// A blocking reqwest client owns a Tokio current-thread runtime. Discovery
// probes several controllers in parallel, so each MihomoClient must not create
// its own client. Authentication and timeout stay request-local.
static HTTP_CLIENT: OnceLock<std::result::Result<Client, String>> = OnceLock::new();

impl std::fmt::Debug for MihomoClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MihomoClient")
            .field("controller", &self.controller)
            .field("base_url", &self.base_url)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl MihomoClient {
    pub fn new(controller: Endpoint, secret: Option<String>) -> Self {
        let base_url = format!("http://{}", controller.display());
        Self {
            controller,
            base_url,
            secret,
            timeout: Duration::from_millis(1500),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn controller(&self) -> &Endpoint {
        &self.controller
    }

    fn build_client() -> std::result::Result<Client, String> {
        Client::builder()
            .no_proxy()
            // Discovery is local-only. A controller must never be able to turn
            // a read-only probe into a request to some other host.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("无法创建 HTTP 客户端：{error}"))
    }

    fn send_request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::blocking::Response> {
        let url = api_request_url(&self.base_url, path)?;
        let client = HTTP_CLIENT.get_or_init(Self::build_client);
        let client = client
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.clone()))?;
        let mut request = client.request(method, url).timeout(self.timeout);
        if let Some(secret) = &self.secret {
            let value = HeaderValue::from_str(&format!("Bearer {secret}"))
                .map_err(|_| anyhow::anyhow!("API secret 包含无效字符"))?;
            request = request.header(AUTHORIZATION, value);
        }
        let response = request
            .send()
            .with_context(|| format!("无法连接控制器 {}", self.controller))?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("控制器返回 HTTP {}", status.as_u16());
        }
        Ok(response)
    }

    fn request(&self, method: reqwest::Method, path: &str) -> Result<Value> {
        self.send_request(method, path)?
            .json()
            .context("控制器返回的不是有效 JSON")
    }

    fn first_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        decode_first_json(self.send_request(reqwest::Method::GET, path)?)
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.request(reqwest::Method::GET, path)
    }

    /// Read only the first JSON object from an endless NDJSON response.
    ///
    /// Mihomo's `/traffic` endpoint keeps the connection open and emits a new
    /// total every second. Calling `Response::json()` would wait for EOF until
    /// the client timeout, even though the first sample is already available.
    pub fn traffic(&self) -> Result<TrafficTotals> {
        self.first_json("/traffic")
    }

    pub fn version<T: DeserializeOwned>(&self) -> Result<T> {
        let value = self.get("/version")?;
        serde_json::from_value(value).context("无法解析 /version 响应")
    }

    pub fn configs(&self) -> Result<Value> {
        self.get("/configs")
    }

    pub fn proxies(&self) -> Result<Value> {
        self.get("/proxies")
    }

    pub fn rules(&self) -> Result<Value> {
        self.get("/rules")
    }

    pub fn connections(&self) -> Result<Value> {
        self.get("/connections")
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct VersionResponse {
    pub meta: Option<bool>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize, serde::Serialize)]
pub struct TrafficTotals {
    pub up: Option<u64>,
    pub down: Option<u64>,
}

fn decode_first_json<R: Read, T: DeserializeOwned>(reader: R) -> Result<T> {
    let mut deserializer = serde_json::Deserializer::from_reader(reader);
    T::deserialize(&mut deserializer).context("无法解析控制器 JSON 响应")
}

/// Build a URL only from a relative API path and the configured controller.
///
/// Concatenating an untrusted path can change URL parsing: for example,
/// `@other-host/proxies` makes `other-host` the userinfo/host, so adding the
/// Bearer header would send the secret to the wrong server. Validate the path
/// first and then verify the parsed origin still matches the controller.
fn api_request_url(base_url: &str, path: &str) -> Result<Url> {
    let invalid = || anyhow::anyhow!("API path 必须是以单个 / 开头的相对路径");
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('\\')
        || path.contains('#')
        || path.chars().any(char::is_control)
    {
        return Err(invalid());
    }

    let base = Url::parse(base_url).context("控制器地址格式无效")?;
    let url = base.join(path).context("API path 格式无效")?;
    if url.origin() != base.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str() != base.host_str()
        || url.port() != base.port()
    {
        return Err(invalid());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn builds_loopback_base_url() {
        let client = MihomoClient::new(Endpoint::local(9090), None);
        assert_eq!(client.base_url, "http://127.0.0.1:9090");
    }

    #[test]
    fn reads_first_object_without_waiting_for_stream_eof() {
        let stream = Cursor::new(b"{\"up\":12,\"down\":34}\n{\"up\":56,\"down\":78}\n");
        let totals = decode_first_json::<_, TrafficTotals>(stream).unwrap();
        assert_eq!(totals.up, Some(12));
        assert_eq!(totals.down, Some(34));
    }

    #[test]
    fn missing_traffic_counters_remain_unknown() {
        for (raw, expected) in [
            ("{}", (None, None)),
            ("{\"up\":12}", (Some(12), None)),
            ("{\"down\":34}", (None, Some(34))),
        ] {
            let totals = decode_first_json::<_, TrafficTotals>(Cursor::new(raw)).unwrap();
            assert_eq!((totals.up, totals.down), expected);
        }
    }

    #[test]
    fn debug_output_redacts_secret() {
        let client = MihomoClient::new(Endpoint::local(9090), Some("test-secret".to_owned()));
        let rendered = format!("{client:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("test-secret"));
    }

    #[test]
    fn api_paths_stay_on_the_configured_origin() {
        let base = "http://127.0.0.1:9090";
        for (path, expected_path) in [
            ("/version", "/version"),
            ("/proxies", "/proxies"),
            ("/connections?limit=1", "/connections"),
            ("/%2e%2e/version", "/version"),
        ] {
            let url = api_request_url(base, path).unwrap();
            assert_eq!(url.origin(), Url::parse(base).unwrap().origin());
            assert_eq!(url.path(), expected_path);
            assert_eq!(url.host_str(), Some("127.0.0.1"));
            assert!(url.username().is_empty());
            assert!(url.password().is_none());
        }
    }

    #[test]
    fn api_paths_reject_authority_and_userinfo_injection() {
        let base = "http://127.0.0.1:9090";
        for path in [
            "@192.168.1.10:9091/proxies",
            "//192.168.1.10:9091/proxies",
            "http://192.168.1.10:9091/proxies",
            "https://example.com/proxies",
            "/\\192.168.1.10:9091/proxies",
            "/version#fragment",
            "/version\r\nHost: example.com",
            "version",
            "",
        ] {
            assert!(
                api_request_url(base, path).is_err(),
                "unsafe API path unexpectedly accepted: {path:?}"
            );
        }
    }

    #[test]
    fn controller_redirects_are_not_followed() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0_u8; 1024];
            let read = stream.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..read]).starts_with("GET /version "));
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.2:9/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });

        let client = MihomoClient::build_client().unwrap();
        let response = client
            .get(format!("http://{address}/version"))
            .send()
            .unwrap();
        assert_eq!(response.status().as_u16(), 302);
        assert_eq!(
            response.headers().get(reqwest::header::LOCATION).unwrap(),
            "http://127.0.0.2:9/stolen"
        );
        server.join().unwrap();
    }
}
