use anyhow::{Context, Result};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        let host = host.into();
        // `url::Url::host_str` keeps brackets around IPv6 literals. Endpoint
        // stores the bare address so `IpAddr::parse`, locality checks and URL
        // construction all agree; `display` adds the brackets back when needed.
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&host)
            .to_owned();
        Self { host, port }
    }

    pub fn local(port: u16) -> Self {
        Self::new("127.0.0.1", port)
    }

    pub fn display(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn socket_addr(&self) -> Option<SocketAddr> {
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => Some(SocketAddr::new(IpAddr::V4(ip), self.port)),
            Ok(IpAddr::V6(ip)) => Some(SocketAddr::new(IpAddr::V6(ip), self.port)),
            Err(_) => None,
        }
    }

    /// Whether this endpoint can be contacted entirely on the local machine.
    ///
    /// Hostnames are deliberately not resolved here: automatic discovery must
    /// never turn a DNS lookup into a request to another machine.
    pub fn is_local(&self) -> bool {
        if self.host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_unspecified(),
            Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified(),
            Err(_) => false,
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display())
    }
}

pub fn normalize_controller(value: &str) -> Result<Endpoint> {
    let value = value.trim();
    if value.is_empty() {
        anyhow::bail!("控制器地址为空");
    }

    let candidate = if value.contains("://") {
        value.to_owned()
    } else {
        // A bare IPv6 controller such as `::1:9090` is ambiguous to `Url`.
        // Split only when the suffix is a port and the prefix is a valid IPv6
        // literal; hostnames and IPv4 keep the ordinary URL parser path.
        match value.rsplit_once(':') {
            Some((host, port))
                if !host.contains('[')
                    && host.parse::<std::net::Ipv6Addr>().is_ok()
                    && port.parse::<u16>().is_ok() =>
            {
                format!("http://[{host}]:{port}")
            }
            _ => format!("http://{value}"),
        }
    };
    let mut url = Url::parse(&candidate).context("控制器地址格式无效")?;
    if url.host_str().is_none() {
        anyhow::bail!("控制器地址缺少主机名");
    }
    if url.port().is_none() {
        return Err(anyhow::anyhow!("控制器地址缺少端口"));
    }

    let port = url.port().unwrap();
    let host = match url.host_str().unwrap() {
        "0.0.0.0" => "127.0.0.1".to_owned(),
        "::" | "[::]" => "::1".to_owned(),
        host => host.to_owned(),
    };
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(Endpoint::new(host, port))
}

pub fn parse_proxy_server(raw: &str) -> Option<Endpoint> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    let selected = raw
        .split(';')
        .find_map(|part| {
            let (key, value) = part.split_once('=')?;
            (key.eq_ignore_ascii_case("http") || key.eq_ignore_ascii_case("https"))
                .then_some(value.trim())
        })
        .unwrap_or(raw.split(';').next().unwrap_or(raw).trim());

    if selected.is_empty() {
        return None;
    }

    let with_scheme = if selected.contains("://") {
        selected.to_owned()
    } else {
        format!("http://{selected}")
    };
    let url = Url::parse(&with_scheme).ok()?;
    let host = url.host_str()?.to_owned();
    let port = url.port().or_else(|| match url.scheme() {
        "http" => Some(80),
        "https" => Some(443),
        "socks5" | "socks5h" => Some(1080),
        _ => None,
    })?;
    Some(Endpoint::new(host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_proxy_server_forms() {
        assert_eq!(
            parse_proxy_server("127.0.0.1:7891"),
            Some(Endpoint::local(7891))
        );
        assert_eq!(
            parse_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7890"),
            Some(Endpoint::local(7890))
        );
        assert_eq!(
            parse_proxy_server("socks5://127.0.0.1:1080"),
            Some(Endpoint::local(1080))
        );
        assert_eq!(parse_proxy_server(""), None);
    }

    #[test]
    fn recognizes_only_loopback_or_unspecified_endpoints_as_local() {
        assert!(Endpoint::local(7890).is_local());
        assert!(Endpoint::new("localhost", 9090).is_local());
        assert!(Endpoint::new("127.25.0.1", 7890).is_local());
        assert!(Endpoint::new("::1", 9090).is_local());
        assert!(Endpoint::new("0.0.0.0", 7890).is_local());
        assert!(Endpoint::new("::", 9090).is_local());

        assert!(!Endpoint::new("192.168.1.10", 7890).is_local());
        assert!(!Endpoint::new("8.8.8.8", 53).is_local());
        assert!(!Endpoint::new("example.com", 9090).is_local());
    }

    #[test]
    fn normalizes_ipv6_literals_without_brackets() {
        for raw in ["::1", "[::1]"] {
            let controller = if raw.starts_with('[') {
                format!("http://{raw}:9090")
            } else {
                format!("http://[{raw}]:9090")
            };
            assert_eq!(
                normalize_controller(&controller).unwrap(),
                Endpoint::new("::1", 9090)
            );
            assert_eq!(
                normalize_controller(&format!("{raw}:9090")).unwrap(),
                Endpoint::new("::1", 9090)
            );
            let bare = raw.trim_matches(['[', ']']);
            assert_eq!(
                parse_proxy_server(&format!("http://[{bare}]:7890")).unwrap(),
                Endpoint::new("::1", 7890)
            );
        }
        let controller = normalize_controller("http://[::]:9090").unwrap();
        assert_eq!(controller, Endpoint::new("::1", 9090));
        assert!(controller.is_local());
        assert!(controller.socket_addr().is_some());
    }

    #[test]
    fn normalizes_wildcard_controller() {
        assert_eq!(
            normalize_controller("0.0.0.0:9090").unwrap(),
            Endpoint::local(9090)
        );
        assert_eq!(
            normalize_controller("http://[::]:9090").unwrap(),
            Endpoint::new("::1", 9090)
        );
        assert!(normalize_controller("127.0.0.1").is_err());
    }
}
