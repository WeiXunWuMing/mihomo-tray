use anyhow::{Context, Result};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use url::Url;

/// The proxy wire protocol accepted by a copied proxy URL. A bare endpoint does
/// not imply HTTP: Mihomo also exposes SOCKS and mixed-protocol listeners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyProtocol {
    Http,
    Https,
    Socks5,
    Socks5h,
}

impl ProxyProtocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
            Self::Socks5 => "SOCKS5",
            Self::Socks5h => "SOCKS5H",
        }
    }

    pub fn url_scheme(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5",
            Self::Socks5h => "socks5h",
        }
    }

    pub fn proxy_url(self, endpoint: &Endpoint) -> String {
        format!("{}://{endpoint}", self.url_scheme())
    }
}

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

    /// Whether two endpoints identify the same concrete address and port.
    /// Equivalent IP spellings compare equal; wildcard and hostname ambiguity
    /// are handled separately by [`listen_address_matches`].
    pub fn same_address(&self, other: &Self) -> bool {
        if self.port != other.port {
            return false;
        }
        match (self.host.parse::<IpAddr>(), other.host.parse::<IpAddr>()) {
            (Ok(left), Ok(right)) => left == right,
            _ => self.host.eq_ignore_ascii_case(&other.host),
        }
    }

    /// A concrete local address suitable for a discovery TCP probe. Wildcards
    /// become family-preserving loopback addresses; non-local hosts and hostnames
    /// other than `localhost` are rejected without DNS resolution.
    pub fn local_probe_endpoint(&self) -> Option<Self> {
        if self.host.eq_ignore_ascii_case("localhost") {
            return Some(self.clone());
        }
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) if ip.is_loopback() || ip.is_unspecified() => {
                let host = if ip.is_unspecified() {
                    std::net::Ipv4Addr::LOCALHOST.to_string()
                } else {
                    ip.to_string()
                };
                Some(Self::new(host, self.port))
            }
            Ok(IpAddr::V6(ip)) if ip.is_loopback() || ip.is_unspecified() => {
                let host = if ip.is_unspecified() {
                    std::net::Ipv6Addr::LOCALHOST.to_string()
                } else {
                    ip.to_string()
                };
                Some(Self::new(host, self.port))
            }
            _ => None,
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

/// Expand a configured listen address into address-family-preserving endpoints.
/// Mihomo's `"*"` means all addresses, so both families must remain eligible.
pub fn listen_address_endpoints(host: &str, port: u16) -> Vec<Endpoint> {
    let host = host.trim();
    if host == "*" {
        return vec![Endpoint::new("0.0.0.0", port), Endpoint::new("::", port)];
    }
    if host.is_empty() {
        return Vec::new();
    }
    vec![Endpoint::new(host, port)]
}

/// Match an observed endpoint against a configured listen address without DNS
/// resolution. Configured IP literals are compared after normalization, so
/// equivalent IPv6 spellings link the same listener. Exact hosts must match; a
/// configured wildcard only matches its own address family. An observed wildcard
/// does not prove that a more specific configured address was used. `localhost`
/// is ambiguous, so it may match loopback addresses of either family, but it is
/// never silently rewritten to a concrete loopback address.
pub fn listen_address_matches(listen_host: &str, endpoint: &Endpoint) -> bool {
    let listen_host = listen_host.trim();
    let listen_host = listen_host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(listen_host);
    if listen_host.eq_ignore_ascii_case("*") {
        return endpoint.host.parse::<IpAddr>().is_ok()
            || endpoint.host.eq_ignore_ascii_case("localhost");
    }
    if listen_host.eq_ignore_ascii_case(&endpoint.host) {
        return true;
    }
    match (
        listen_host.parse::<IpAddr>(),
        endpoint.host.parse::<IpAddr>(),
    ) {
        (Ok(listen), Ok(observed)) => {
            // Parse equality comes before wildcard handling: `0:0:0:0:0:0:0:1`
            // and `::1` identify the same bind address. A configured wildcard
            // still only matches concrete addresses of its own family.
            match (listen, observed) {
                (IpAddr::V4(listen), IpAddr::V4(observed)) => {
                    listen == observed || listen.is_unspecified()
                }
                (IpAddr::V6(listen), IpAddr::V6(observed)) => {
                    listen == observed || listen.is_unspecified()
                }
                _ => false,
            }
        }
        (Ok(IpAddr::V4(listen)), Err(_)) => {
            endpoint.host.eq_ignore_ascii_case("localhost") && listen.is_loopback()
        }
        (Ok(IpAddr::V6(listen)), Err(_)) => {
            endpoint.host.eq_ignore_ascii_case("localhost") && listen.is_loopback()
        }
        (Err(_), Ok(IpAddr::V4(observed))) => {
            listen_host.eq_ignore_ascii_case("localhost") && observed.is_loopback()
        }
        (Err(_), Ok(IpAddr::V6(observed))) => {
            listen_host.eq_ignore_ascii_case("localhost") && observed.is_loopback()
        }
        _ => false,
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
    parse_proxy_server_address(raw).map(|(endpoint, _)| endpoint)
}

/// Parse a Windows proxy-server value while retaining whether its wire protocol
/// is known. Windows' per-protocol form is inspected for `http=`/`https=`;
/// `socks=` remains protocol-unknown here rather than being relabeled as HTTP.
pub fn parse_proxy_server_address(raw: &str) -> Option<(Endpoint, Option<ProxyProtocol>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    let mut fallback = None;
    let mut http_entry = None;
    for part in raw.split(';') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=') {
            if key.contains("://") {
                continue;
            }
            let key = key.trim();
            let value = value.trim();
            let protocol = if key.eq_ignore_ascii_case("http") {
                Some(ProxyProtocol::Http)
            } else if key.eq_ignore_ascii_case("https") {
                Some(ProxyProtocol::Https)
            } else {
                // `socks=` and unsupported Windows keys are endpoint evidence,
                // but they must never be relabeled as HTTP.
                None
            };
            fallback.get_or_insert((value, protocol, false));
            if protocol.is_some() {
                http_entry.get_or_insert((value, protocol, false));
            }
        } else {
            // Only a completely bare legacy value retains the historical HTTP
            // interpretation. A keyed value with unknown protocol does not.
            fallback.get_or_insert((part, None, true));
        }
    }
    let (selected, keyed_protocol, bare_entry) = http_entry.or(fallback)?;
    if selected.is_empty() {
        return None;
    }

    let explicit_scheme = selected.contains("://");
    let with_scheme = if explicit_scheme {
        selected.to_owned()
    } else if let Some(protocol) = keyed_protocol {
        format!("{}://{selected}", protocol.url_scheme())
    } else {
        // This is only a parser aid for an address such as `socks=host:1080`;
        // the resulting synthetic scheme is never reported as protocol evidence.
        format!("http://{selected}")
    };
    let url = Url::parse(&with_scheme).ok()?;
    let url_protocol = match url.scheme() {
        "http" => Some(ProxyProtocol::Http),
        "https" => Some(ProxyProtocol::Https),
        "socks5" => Some(ProxyProtocol::Socks5),
        "socks5h" => Some(ProxyProtocol::Socks5h),
        _ => return None,
    };
    let protocol = if explicit_scheme {
        // An explicit scheme is strong evidence for a bare legacy value. A
        // keyed Windows entry must agree with it; an unsupported/unknown key
        // such as `socks=` cannot safely choose between the two signals.
        match (bare_entry, keyed_protocol) {
            (true, None) => url_protocol,
            (false, Some(keyed)) if Some(keyed) == url_protocol => url_protocol,
            _ => None,
        }
    } else if bare_entry {
        Some(ProxyProtocol::Http)
    } else {
        keyed_protocol
    };
    let host = url.host_str()?.to_owned();
    let port = url.port().or_else(|| {
        let default_protocol = if explicit_scheme {
            url_protocol
        } else {
            protocol
        };
        match default_protocol {
            Some(ProxyProtocol::Http) => Some(80),
            Some(ProxyProtocol::Https) => Some(443),
            Some(ProxyProtocol::Socks5 | ProxyProtocol::Socks5h) => Some(1080),
            None => Some(1080),
        }
    })?;
    Some((Endpoint::new(host, port), protocol))
}

/// Parse a proxy URL without discarding its wire protocol. Bare addresses keep
/// the historical HTTP interpretation; explicit schemes are preserved so a
/// SOCKS listener can never be copied as an HTTP proxy URL.
pub fn parse_proxy_server_with_protocol(raw: &str) -> Option<(Endpoint, ProxyProtocol)> {
    let (endpoint, protocol) = parse_proxy_server_address(raw)?;
    Some((endpoint, protocol?))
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
            parse_proxy_server_with_protocol("https=proxy.example:443"),
            Some((Endpoint::new("proxy.example", 443), ProxyProtocol::Https))
        );
        assert_eq!(
            parse_proxy_server_with_protocol("socks=127.0.0.1:1080"),
            None,
            "Windows socks= evidence must not be relabeled as HTTP"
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
    fn equivalent_ipv6_spellings_match_without_crossing_families() {
        let expanded = Endpoint::new("0:0:0:0:0:0:0:1", 7891);
        let compressed = Endpoint::new("::1", 7891);
        assert!(expanded.same_address(&compressed));
        assert!(compressed.same_address(&expanded));
        assert!(listen_address_matches("0:0:0:0:0:0:0:1", &compressed));
        assert!(listen_address_matches("::1", &expanded));
        assert!(!listen_address_matches("0.0.0.0", &compressed));
        assert!(!listen_address_matches("::", &Endpoint::local(7891)));
        assert!(!expanded.same_address(&Endpoint::new("::1", 7892)));
    }

    #[test]
    fn proxy_protocol_is_preserved_and_used_for_copy_urls() {
        for (raw, endpoint, protocol, expected_url) in [
            (
                "127.0.0.1:7891",
                Endpoint::local(7891),
                ProxyProtocol::Http,
                "http://127.0.0.1:7891",
            ),
            (
                "https://example.test:8443",
                Endpoint::new("example.test", 8443),
                ProxyProtocol::Https,
                "https://example.test:8443",
            ),
            (
                "socks5://127.0.0.1:1080",
                Endpoint::local(1080),
                ProxyProtocol::Socks5,
                "socks5://127.0.0.1:1080",
            ),
            (
                "socks5h://[::1]:1080",
                Endpoint::new("::1", 1080),
                ProxyProtocol::Socks5h,
                "socks5h://[::1]:1080",
            ),
        ] {
            assert_eq!(
                parse_proxy_server_with_protocol(raw),
                Some((endpoint.clone(), protocol))
            );
            assert_eq!(protocol.proxy_url(&endpoint), expected_url);
        }
        assert_eq!(
            ProxyProtocol::Socks5.proxy_url(&Endpoint::local(1080)),
            "socks5://127.0.0.1:1080"
        );
        assert_eq!(
            ProxyProtocol::Socks5h.proxy_url(&Endpoint::new("::1", 1080)),
            "socks5h://[::1]:1080"
        );
        assert_eq!(
            parse_proxy_server_with_protocol("ftp://example.test:21"),
            None
        );
    }

    #[test]
    fn windows_proxy_protocol_evidence_fails_closed_on_conflicts() {
        for (raw, endpoint, protocol) in [
            (
                "127.0.0.1:7890",
                Endpoint::local(7890),
                Some(ProxyProtocol::Http),
            ),
            (
                "http=127.0.0.1:7890",
                Endpoint::local(7890),
                Some(ProxyProtocol::Http),
            ),
            (
                "https=proxy.example.test:443",
                Endpoint::new("proxy.example.test", 443),
                Some(ProxyProtocol::Https),
            ),
            ("socks=127.0.0.1:1080", Endpoint::local(1080), None),
            (
                "socks5://[::1]:1080",
                Endpoint::new("::1", 1080),
                Some(ProxyProtocol::Socks5),
            ),
            (
                "https=proxy.example.test",
                Endpoint::new("proxy.example.test", 443),
                Some(ProxyProtocol::Https),
            ),
        ] {
            assert_eq!(
                parse_proxy_server_address(raw),
                Some((endpoint.clone(), protocol)),
                "raw: {raw}"
            );
        }

        for (raw, endpoint) in [
            ("http=socks5://127.0.0.1:1080", Endpoint::local(1080)),
            (
                "https=http://proxy.example.test:443",
                Endpoint::new("proxy.example.test", 443),
            ),
            ("socks=socks5://[::1]:1080", Endpoint::new("::1", 1080)),
        ] {
            assert_eq!(
                parse_proxy_server_address(raw),
                Some((endpoint, None)),
                "conflicting Windows key and URL scheme: {raw}"
            );
            assert_eq!(parse_proxy_server_with_protocol(raw), None);
        }
    }

    #[test]
    fn listen_address_matching_preserves_host_and_address_family() {
        let v4 = Endpoint::local(7891);
        let v6 = Endpoint::new("::1", 7891);
        assert!(listen_address_matches("0.0.0.0", &v4));
        assert!(!listen_address_matches("0.0.0.0", &v6));
        assert!(listen_address_matches("::", &v6));
        assert!(!listen_address_matches("::", &v4));
        assert!(listen_address_matches("127.0.0.1", &v4));
        assert!(!listen_address_matches("127.0.0.1", &v6));
        assert!(listen_address_matches("[::1]", &v6));
        assert!(!listen_address_matches("[::1]", &v4));
        assert!(!listen_address_matches("127.0.0.2", &v4));
        assert!(!listen_address_matches("192.0.2.10", &v4));
        assert!(
            !listen_address_matches("127.0.0.1", &Endpoint::new("0.0.0.0", 7891)),
            "an observed wildcard does not prove a specific bind address"
        );
        assert!(
            !listen_address_matches("::1", &Endpoint::new("::", 7891)),
            "an observed wildcard does not prove a specific bind address"
        );

        let localhost = Endpoint::new("localhost", 7891);
        assert!(listen_address_matches("localhost", &v4));
        assert!(listen_address_matches("localhost", &v6));
        assert!(
            !listen_address_matches("0.0.0.0", &localhost),
            "an ambiguous hostname does not prove the configured address family"
        );
        assert!(
            !listen_address_matches("::", &localhost),
            "an ambiguous hostname does not prove the configured address family"
        );
        assert!(
            !listen_address_matches("localhost", &Endpoint::new("0.0.0.0", 7891)),
            "an observed wildcard does not prove a specific loopback bind address"
        );
        assert!(
            !listen_address_matches("localhost", &Endpoint::new("::", 7891)),
            "an observed wildcard does not prove a specific loopback bind address"
        );
        assert!(!listen_address_matches("example.com", &localhost));
        assert!(!listen_address_matches("", &v4));
    }

    #[test]
    fn wildcard_listen_addresses_keep_both_families() {
        assert_eq!(
            listen_address_endpoints("*", 7891),
            vec![Endpoint::new("0.0.0.0", 7891), Endpoint::new("::", 7891)]
        );
        assert_eq!(
            listen_address_endpoints(" [::1] ", 7891),
            vec![Endpoint::new("::1", 7891)]
        );
        assert!(listen_address_endpoints(" ", 7891).is_empty());
    }

    #[test]
    fn local_probe_endpoints_preserve_family_without_resolving_hostnames() {
        assert_eq!(
            Endpoint::new("0.0.0.0", 7891).local_probe_endpoint(),
            Some(Endpoint::local(7891))
        );
        assert_eq!(
            Endpoint::new("::", 7891).local_probe_endpoint(),
            Some(Endpoint::new("::1", 7891))
        );
        assert_eq!(
            Endpoint::new("127.0.0.2", 7891).local_probe_endpoint(),
            Some(Endpoint::new("127.0.0.2", 7891))
        );
        assert_eq!(
            Endpoint::new("localhost", 7891).local_probe_endpoint(),
            Some(Endpoint::new("localhost", 7891))
        );
        assert_eq!(
            Endpoint::new("example.com", 7891).local_probe_endpoint(),
            None
        );
        assert_eq!(
            Endpoint::new("192.0.2.10", 7891).local_probe_endpoint(),
            None
        );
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
