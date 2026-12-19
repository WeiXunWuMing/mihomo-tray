use crate::config::MihomoConfig;
use crate::endpoint::{
    listen_address_endpoints, listen_address_matches, normalize_controller,
    parse_proxy_server_with_protocol, Endpoint, ProxyProtocol,
};
use crate::listeners::{listener_endpoints, scan_listeners, Listener};
use crate::mihomo_api::{MihomoClient, VersionResponse};
use crate::system_proxy::SystemProxy;
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const CONTROLLER_PORTS: [u16; 7] = [9090, 9091, 9092, 9093, 9097, 61778, 61779];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ProtocolSource {
    Config,
    SystemProxy,
    Environment,
    Observed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub endpoint: Endpoint,
    /// Wire protocol, when it could be established from configuration, the
    /// system proxy or an explicit environment URL. A bare TCP endpoint alone
    /// never implies HTTP.
    pub protocol: Option<ProxyProtocol>,
    pub protocol_source: Option<ProtocolSource>,
    pub score: i32,
    pub reasons: Vec<String>,
    pub tcp_ok: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ControllerInfo {
    pub endpoint: Endpoint,
    pub version: Option<String>,
    // A discovery report is a snapshot. Keep the credential captured with the
    // successful probe, but never include it in diagnostic JSON or debug output.
    #[serde(skip)]
    pub(crate) secret: Option<String>,
}

impl std::fmt::Debug for ControllerInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControllerInfo")
            .field("endpoint", &self.endpoint)
            .field("version", &self.version)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupInfo {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub now: Option<String>,
    pub node_count: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiscoveryReport {
    pub config_path: Option<PathBuf>,
    pub config_error: Option<String>,
    pub system_proxy: SystemProxy,
    pub listeners: Vec<Listener>,
    pub controller_listeners: Vec<Listener>,
    pub proxy_candidates: Vec<Candidate>,
    pub controllers: Vec<ControllerInfo>,
    // Remember which endpoint the configuration selected at probe time. Looking
    // this up again later could pair an old endpoint with a newly edited secret.
    pub configured_controller: Option<Endpoint>,
    /// Endpoint and protocol proven by the selected candidate. The endpoint is
    /// retained for compatibility, while `selected_protocol` lets copy/display
    /// paths avoid assuming that every listener speaks HTTP.
    pub selected_proxy: Option<Endpoint>,
    pub selected_protocol: Option<ProxyProtocol>,
    pub config_routing: crate::routing::ConfigRoutingSnapshot,
}

impl DiscoveryReport {
    // Only prefer Windows over a saved profile when the proxy and a unique controller share a PID.
    pub(crate) fn system_controller(&self) -> Option<(&Endpoint, &ControllerInfo)> {
        let proxy = self.system_proxy.endpoint.as_ref()?;
        if !self.system_proxy.enabled || !proxy.is_local() {
            return None;
        }
        let mut owners = self.controllers.iter().filter(|c| {
            c.endpoint.port != proxy.port
                && c.endpoint.is_local()
                && crate::routing::ControllerProcessLink {
                    listeners: &self.listeners,
                    controller_endpoint: &c.endpoint,
                }
                .selected_proxy_shares_controller_process(proxy)
        });
        let owner = owners.next()?;
        owners.next().is_none().then_some((proxy, owner))
    }

    pub(crate) fn select_proxy(&mut self) {
        let preferred = self.system_controller().map(|(e, _)| e);
        let selected = self
            .proxy_candidates
            .iter()
            .filter(|c| c.tcp_ok)
            .min_by_key(|c| Some(&c.endpoint) != preferred);
        self.selected_protocol = selected.and_then(|c| c.protocol);
        self.selected_proxy = selected.map(|c| c.endpoint.clone());
    }

    pub fn primary_controller(&self) -> Option<&ControllerInfo> {
        if let Some((_, owner)) = self
            .system_controller()
            .filter(|(proxy, _)| Some(*proxy) == self.selected_proxy.as_ref())
        {
            return Some(owner);
        }
        self.controllers
            .iter()
            .find(|controller| Some(&controller.endpoint) == self.configured_controller.as_ref())
            .or_else(|| self.controllers.first())
    }

    pub fn selected_listener(&self) -> Option<&Listener> {
        let selected = self.selected_proxy.as_ref()?;
        self.listeners.iter().find(|listener| {
            listener.port == selected.port
                && listener.proxy_process
                && listen_address_matches(&listener.address, selected)
        })
    }

    /// A copyable proxy URL, or `None` when the selected endpoint's protocol is
    /// unknown or evidence conflicts. TCP connectivity alone is not protocol
    /// proof, so the UI must not fall back to HTTP in that case.
    pub fn selected_proxy_url(&self) -> Option<String> {
        Some(
            self.selected_protocol?
                .proxy_url(self.selected_proxy.as_ref()?),
        )
    }

    /// Human-readable endpoint and protocol, explicitly marking unknown
    /// protocols rather than implying HTTP.
    pub fn selected_proxy_label(&self) -> Option<String> {
        let endpoint = self.selected_proxy.as_ref()?;
        Some(match self.selected_protocol {
            Some(protocol) => format!("{} · {}", endpoint, protocol.label()),
            None => format!("{endpoint} · 协议未知"),
        })
    }
}

pub fn default_config_path() -> PathBuf {
    for path in [
        PathBuf::from(r"D:\mihomo\config.yaml"),
        PathBuf::from("config.yaml"),
    ] {
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from("config.yaml")
}

pub fn load_optional_config(
    path: Option<PathBuf>,
) -> (Option<PathBuf>, Option<MihomoConfig>, Option<String>) {
    let path = path.unwrap_or_else(default_config_path);
    if !path.is_file() {
        return (Some(path), None, Some("配置文件不存在".into()));
    }
    match MihomoConfig::load(&path) {
        Ok(config) => (Some(path), Some(config), None),
        Err(error) => (Some(path), None, Some(format!("{error:#}"))),
    }
}

fn configured_controller(
    config: Option<&MihomoConfig>,
) -> Result<Option<(Endpoint, Option<String>)>> {
    let Some(config) = config else {
        return Ok(None);
    };
    let Some(controller) = config.external_controller.as_deref() else {
        return Ok(None);
    };
    let endpoint = normalize_controller(controller)
        .map_err(|error| anyhow::anyhow!("external-controller 地址无效：{error:#}"))?;
    if !endpoint.is_local() {
        anyhow::bail!(
            "external-controller 不是本地回环地址：{}；自动发现只检查本机",
            endpoint
        );
    }
    Ok(Some((endpoint, config.secret())))
}

fn secret_for_controller(
    config: Option<&MihomoConfig>,
    endpoint: &Endpoint,
) -> Option<Option<String>> {
    match configured_controller(config) {
        Ok(Some((configured, secret))) if &configured == endpoint => Some(secret),
        Ok(_) => None,
        Err(_) => None,
    }
}

pub fn client_from_config(path: Option<PathBuf>) -> Result<MihomoClient> {
    let (_, config, config_error) = load_optional_config(path);
    let config = config.ok_or_else(|| {
        anyhow::anyhow!(config_error.unwrap_or_else(|| "未找到可读取的 Mihomo 配置".into()))
    })?;
    let controller = config
        .external_controller
        .as_deref()
        .context("配置缺少 external-controller")?;
    Ok(MihomoClient::new(
        normalize_controller(controller)?,
        config.secret(),
    ))
}

pub fn client_for_report(report: &DiscoveryReport) -> Option<MihomoClient> {
    let controller = report.primary_controller()?;
    Some(MihomoClient::new(
        controller.endpoint.clone(),
        controller.secret.clone(),
    ))
}

fn env_proxy_endpoints() -> Vec<(Endpoint, ProxyProtocol)> {
    [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ]
    .into_iter()
    .filter_map(std::env::var_os)
    .filter_map(|value| value.into_string().ok())
    .filter_map(|value| parse_proxy_server_with_protocol(&value))
    .collect()
}

pub fn tcp_probe(endpoint: &Endpoint) -> bool {
    if !endpoint.is_local() {
        return false;
    }
    let timeout = Duration::from_millis(350);
    let addresses: Vec<SocketAddr> = match endpoint.host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let ip = if ip.is_unspecified() {
                Ipv4Addr::LOCALHOST
            } else {
                ip
            };
            vec![SocketAddr::new(IpAddr::V4(ip), endpoint.port)]
        }
        Ok(IpAddr::V6(ip)) => {
            let ip = if ip.is_unspecified() {
                Ipv6Addr::LOCALHOST
            } else {
                ip
            };
            vec![SocketAddr::new(IpAddr::V6(ip), endpoint.port)]
        }
        Err(_) if endpoint.host.eq_ignore_ascii_case("localhost") => vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), endpoint.port),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), endpoint.port),
        ],
        Err(_) => return false,
    };
    // Preserve the exact loopback address. A service may bind only 127.0.0.2,
    // and rewriting it to 127.0.0.1 reports a healthy listener as unreachable.
    addresses
        .into_iter()
        .any(|address| TcpStream::connect_timeout(&address, timeout).is_ok())
}

fn configured_proxy_candidates(
    config: &MihomoConfig,
) -> Vec<(Endpoint, i32, String, Option<ProxyProtocol>)> {
    let mut candidates = Vec::new();
    let mut add =
        |endpoint: Endpoint, score: i32, reason: String, protocol: Option<ProxyProtocol>| {
            let Some(endpoint) = endpoint.local_probe_endpoint() else {
                return;
            };
            // Keep independent declarations as separate scoring contributions.
            // build_candidates() sums scores and deduplicates their reason labels.
            candidates.push((endpoint, score, reason, protocol));
        };

    for (port, protocol, score, reason) in [
        (
            config.mixed_port,
            ProxyProtocol::Http,
            12,
            "配置 mixed-port",
        ),
        (config.port, ProxyProtocol::Http, 8, "配置 HTTP port"),
        (
            config.socks_port,
            ProxyProtocol::Socks5,
            6,
            "配置 SOCKS port",
        ),
    ]
    .into_iter()
    .filter_map(|(port, protocol, score, reason)| {
        port.map(|port| (port, protocol, score, reason.to_owned()))
    }) {
        for host in config.top_level_listen_addresses() {
            for endpoint in listen_address_endpoints(&host, port) {
                add(endpoint, score, reason.clone(), Some(protocol));
            }
        }
    }
    for listener in config
        .routing
        .listeners
        .iter()
        .filter_map(|entry| entry.0.as_ref())
    {
        let Some(port) = listener.port else {
            continue;
        };
        // A `mixed` listener accepts HTTP as well as SOCKS5, so an HTTP URL is
        // valid there. Unsupported types stay unknown instead of being guessed.
        let protocol = match listener.kind.trim().to_ascii_lowercase().as_str() {
            "mixed" | "http" => Some(ProxyProtocol::Http),
            "https" => Some(ProxyProtocol::Https),
            "socks" | "socks5" => Some(ProxyProtocol::Socks5),
            _ => None,
        };
        let reason = format!(
            "配置 listener {}",
            listener.name.as_deref().unwrap_or(&listener.kind)
        );
        for endpoint in
            listen_address_endpoints(listener.listen.as_deref().unwrap_or("0.0.0.0"), port)
        {
            add(endpoint, 6, reason.clone(), protocol);
        }
    }
    candidates
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ProtocolEvidence {
    #[default]
    Unobserved,
    Known(ProxyProtocol, ProtocolSource),
    Unknown(ProtocolSource),
    Conflicting,
}

impl ProtocolEvidence {
    fn observe(&mut self, protocol: Option<ProxyProtocol>, source: ProtocolSource) {
        *self = match (*self, protocol) {
            (Self::Unobserved, protocol) => protocol.map_or_else(
                || Self::Unknown(source),
                |protocol| Self::Known(protocol, source),
            ),
            (Self::Known(existing, _), Some(protocol)) if existing == protocol => *self,
            (Self::Known(_, _), None) => Self::Unknown(source),
            (Self::Known(_, _), Some(_)) => Self::Conflicting,
            // An explicitly unknown listener and conflicting evidence are both
            // sticky: later observations must not make an unsafe URL copyable.
            (existing @ (Self::Unknown(_) | Self::Conflicting), _) => existing,
        };
    }

    fn result(self) -> (Option<ProxyProtocol>, Option<ProtocolSource>) {
        match self {
            Self::Known(protocol, source) => (Some(protocol), Some(source)),
            Self::Unknown(source) => (None, Some(source)),
            Self::Unobserved | Self::Conflicting => (None, None),
        }
    }
}

#[derive(Default)]
struct CandidateEvidence {
    score: i32,
    reasons: BTreeSet<String>,
    protocol: ProtocolEvidence,
}

fn candidate_evidence(
    config: Option<&MihomoConfig>,
    system_proxy: &SystemProxy,
    listeners: &[Listener],
    environment_proxies: &[(Endpoint, ProxyProtocol)],
    controller_endpoints: &BTreeSet<Endpoint>,
    fallback_controller_ports: &BTreeSet<u16>,
) -> BTreeMap<Endpoint, CandidateEvidence> {
    let mut scores: BTreeMap<Endpoint, CandidateEvidence> = BTreeMap::new();
    let mut add = |endpoint: Endpoint,
                   score: i32,
                   reason: &str,
                   protocol: Option<ProxyProtocol>,
                   source: Option<ProtocolSource>| {
        if !endpoint.is_local() {
            return;
        }
        let entry = scores.entry(endpoint).or_default();
        entry.score += score;
        entry.reasons.insert(reason.to_owned());
        if let Some(source) = source {
            entry.protocol.observe(protocol, source);
        }
    };

    for port in [
        7890, 7891, 7892, 7897, 1080, 10808, 10809, 8080, 8888, 20171, 20172,
    ] {
        add(Endpoint::local(port), 1, "常见代理端口", None, None);
    }
    if let Some(config) = config {
        for (endpoint, score, reason, protocol) in configured_proxy_candidates(config) {
            add(
                endpoint,
                score,
                &reason,
                protocol,
                Some(ProtocolSource::Config),
            );
        }
    }
    if system_proxy.enabled {
        if let Some(endpoint) = &system_proxy.endpoint {
            add(
                endpoint.clone(),
                15,
                "Windows 系统代理正在使用",
                system_proxy.protocol,
                Some(ProtocolSource::SystemProxy),
            );
        }
    }
    for (endpoint, protocol) in environment_proxies {
        add(
            endpoint.clone(),
            4,
            "环境变量代理",
            Some(*protocol),
            Some(ProtocolSource::Environment),
        );
    }
    for endpoint in listener_endpoints(listeners) {
        // A successful TCP connection proves reachability, not the wire protocol.
        add(endpoint, 10, "代理进程监听", None, None);
    }
    scores
        .into_iter()
        .filter(|(endpoint, _)| {
            !is_controller_endpoint(endpoint, controller_endpoints, fallback_controller_ports)
                && !listeners.iter().any(|l| {
                    l.pid == std::process::id()
                        && l.port == endpoint.port
                        && listen_address_matches(&l.address, endpoint)
                })
        })
        .collect()
}

/// Aggregate protocol evidence without guessing. A single distinct explicit
/// protocol is safe to copy. Multiple conflicting protocols, or an unknown
/// listener sharing the endpoint, make copying unavailable.
fn build_candidates(
    config: Option<&MihomoConfig>,
    system_proxy: &SystemProxy,
    listeners: &[Listener],
    controller_endpoints: &BTreeSet<Endpoint>,
    fallback_controller_ports: &BTreeSet<u16>,
    stopped: Option<&AtomicBool>,
) -> Vec<Candidate> {
    let candidates = candidate_evidence(
        config,
        system_proxy,
        listeners,
        &env_proxy_endpoints(),
        controller_endpoints,
        fallback_controller_ports,
    );
    let cancelled = || is_cancelled(stopped);
    let mut probed = Vec::with_capacity(candidates.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .into_iter()
            .map(|(endpoint, evidence)| {
                scope.spawn(move || {
                    if cancelled() {
                        return None;
                    }
                    let tcp_ok = tcp_probe(&endpoint);
                    let (protocol, protocol_source) = evidence.protocol.result();
                    Some(Candidate {
                        score: evidence.score + if tcp_ok { 5 } else { 0 },
                        endpoint,
                        protocol,
                        protocol_source,
                        tcp_ok,
                        reasons: evidence.reasons.into_iter().collect(),
                    })
                })
            })
            .collect();
        for handle in handles {
            if let Some(candidate) = handle_probe(handle.join()) {
                if !cancelled() {
                    probed.push(candidate);
                }
            }
        }
    });
    probed
}

fn probe_controllers(
    controller_candidates: BTreeSet<Endpoint>,
    config: Option<&MihomoConfig>,
    stopped: Option<&AtomicBool>,
) -> Vec<ControllerInfo> {
    let mut controllers = Vec::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = controller_candidates
            .into_iter()
            .map(|endpoint| {
                let secret = secret_for_controller(config, &endpoint).flatten();
                scope.spawn(move || {
                    if is_cancelled(stopped) {
                        return None;
                    }
                    let client = MihomoClient::new(endpoint.clone(), secret.clone())
                        .with_timeout(Duration::from_millis(800));
                    match client.version::<VersionResponse>() {
                        Ok(version) if version.meta == Some(true) => Some(ControllerInfo {
                            endpoint,
                            version: version.version,
                            secret,
                        }),
                        _ => None,
                    }
                })
            })
            .collect();
        for handle in handles {
            if let Some(controller) = handle_probe(handle.join()) {
                if !is_cancelled(stopped) {
                    controllers.push(controller);
                }
            }
        }
    });
    controllers
}

#[cfg(all(test, windows, feature = "gui"))]
pub(crate) fn probe_controllers_for_test(
    endpoint: Endpoint,
    stopped: &AtomicBool,
) -> Vec<ControllerInfo> {
    probe_controllers(BTreeSet::from([endpoint]), None, Some(stopped))
}

fn is_controller_endpoint(
    endpoint: &Endpoint,
    controller_endpoints: &BTreeSet<Endpoint>,
    fallback_controller_ports: &BTreeSet<u16>,
) -> bool {
    fallback_controller_ports.contains(&endpoint.port)
        || controller_endpoints
            .iter()
            .any(|controller| controller.same_address(endpoint))
}

fn is_controller_listener(
    listener: &Listener,
    controller_endpoints: &BTreeSet<Endpoint>,
    fallback_controller_ports: &BTreeSet<u16>,
) -> bool {
    if fallback_controller_ports.contains(&listener.port) {
        return true;
    }
    let observed = Endpoint::new(listener.address.clone(), listener.port);
    controller_endpoints.iter().any(|controller| {
        controller.port == observed.port && listen_address_matches(&listener.address, controller)
    })
}

fn controller_endpoints(configured: Option<&Endpoint>) -> BTreeSet<Endpoint> {
    CONTROLLER_PORTS
        .into_iter()
        .map(Endpoint::local)
        .chain(configured.cloned())
        .collect()
}

#[cfg(test)]
fn controller_ports(config: Option<&MihomoConfig>, configured: Option<&Endpoint>) -> BTreeSet<u16> {
    let mut ports: BTreeSet<_> = CONTROLLER_PORTS.into_iter().collect();
    if let Some(endpoint) = configured {
        ports.insert(endpoint.port);
    } else if let Some(port) = config.and_then(controller_port) {
        // Exclude the configured API port even when its address is invalid or
        // non-local. This never makes that endpoint a probe candidate.
        ports.insert(port);
    }
    ports
}

fn controller_port(config: &MihomoConfig) -> Option<u16> {
    normalize_controller(config.external_controller.as_deref()?)
        .ok()
        .map(|endpoint| endpoint.port)
}

fn handle_probe<T>(result: std::thread::Result<Option<T>>) -> Option<T> {
    result.unwrap_or_else(|_| {
        // Panic payloads can contain request data or credentials. Production
        // binaries install a payload-free process hook before discovery starts.
        let _ = writeln!(
            std::io::stderr().lock(),
            "Mihomo Dock 探测线程异常；该候选按不可用处理"
        );
        None
    })
}

fn is_cancelled(stopped: Option<&AtomicBool>) -> bool {
    stopped.is_some_and(|stopped| stopped.load(Ordering::Acquire))
}

pub fn discover(config_path: Option<PathBuf>) -> Result<DiscoveryReport> {
    discover_with_cancellation(config_path, None)
}

/// Discover local controllers, optionally aborting bounded probes during shutdown.
pub fn discover_with_cancellation(
    config_path: Option<PathBuf>,
    stopped: Option<&AtomicBool>,
) -> Result<DiscoveryReport> {
    let cancelled = || is_cancelled(stopped);
    if cancelled() {
        anyhow::bail!("扫描已取消");
    }
    let (config_path, config, mut config_error) = load_optional_config(config_path);
    let configured = match configured_controller(config.as_ref()) {
        Ok(configured) => configured,
        Err(error) => {
            config_error.get_or_insert_with(|| format!("{error:#}"));
            None
        }
    };
    let configured_endpoint = configured.as_ref().map(|(endpoint, _)| endpoint.clone());
    let controller_candidates = controller_endpoints(configured_endpoint.as_ref());
    // Only an invalid/non-local configured controller gets a port-wide safety
    // fallback. Default controller ports must not hide valid IPv6 proxies.
    let fallback_controller_ports: BTreeSet<_> = if configured.is_none() {
        config
            .as_ref()
            .and_then(controller_port)
            .into_iter()
            .collect()
    } else {
        BTreeSet::new()
    };
    let listeners = scan_listeners().context("扫描 Windows 监听端口失败")?;
    let system_proxy = crate::system_proxy::read_system_proxy();
    let controller_listeners = listeners
        .iter()
        .filter(|listener| {
            is_controller_listener(listener, &controller_candidates, &fallback_controller_ports)
        })
        .cloned()
        .collect();
    let mut candidates = build_candidates(
        config.as_ref(),
        &system_proxy,
        &listeners,
        &controller_candidates,
        &fallback_controller_ports,
        stopped,
    );
    if cancelled() {
        anyhow::bail!("扫描已取消");
    }
    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.tcp_ok.cmp(&a.tcp_ok))
            .then_with(|| a.endpoint.to_string().cmp(&b.endpoint.to_string()))
    });

    let mut controllers = probe_controllers(controller_candidates, config.as_ref(), stopped);
    if cancelled() {
        anyhow::bail!("扫描已取消");
    }
    controllers.sort_by_key(|controller| controller.endpoint.to_string());

    let config_routing = config
        .as_ref()
        .map(crate::routing::config_snapshot)
        .unwrap_or_default();

    let mut report = DiscoveryReport {
        config_path,
        config_error,
        system_proxy,
        listeners,
        controller_listeners,
        proxy_candidates: candidates,
        controllers,
        configured_controller: configured_endpoint,
        config_routing,
        ..Default::default()
    };
    report.select_proxy();
    Ok(report)
}

pub fn extract_groups(value: &serde_json::Value) -> Vec<GroupInfo> {
    let mut groups = Vec::new();
    let Some(proxies) = value.get("proxies").and_then(serde_json::Value::as_object) else {
        return groups;
    };
    for (name, proxy) in proxies {
        let kind = proxy.get("type").and_then(serde_json::Value::as_str);
        if !matches!(kind, Some("Selector" | "URLTest" | "Fallback")) {
            continue;
        }
        groups.push(GroupInfo {
            name: name.clone(),
            kind: kind.unwrap_or("Selector").to_owned(),
            now: proxy
                .get("now")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            node_count: proxy
                .get("all")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len),
        });
    }
    groups.sort_by(|a, b| a.name.cmp(&b.name));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn config(controller: &str) -> MihomoConfig {
        serde_yaml::from_str(&format!(
            "external-controller: {controller}\nsecret: test-secret\n"
        ))
        .unwrap()
    }

    fn controller(endpoint: Endpoint, secret: Option<String>) -> ControllerInfo {
        ControllerInfo {
            endpoint,
            version: Some("test".to_owned()),
            secret,
        }
    }

    #[test]
    fn forwards_secret_only_to_configured_controller() {
        let config = config("127.0.0.1:9090");
        assert_eq!(
            secret_for_controller(Some(&config), &Endpoint::local(9090)),
            Some(Some("test-secret".to_owned()))
        );
        assert_eq!(
            secret_for_controller(Some(&config), &Endpoint::local(9092)),
            None
        );
    }

    #[test]
    fn wildcard_controller_receives_normalized_secret() {
        let config = config("0.0.0.0:9090");
        assert_eq!(
            secret_for_controller(Some(&config), &Endpoint::local(9090)),
            Some(Some("test-secret".to_owned()))
        );
    }

    #[test]
    fn configured_controller_selection_is_a_snapshot() {
        let mut config = config("127.0.0.1:9090");
        let (endpoint, secret) = configured_controller(Some(&config)).unwrap().unwrap();
        config.external_controller = Some("127.0.0.1:9092".to_owned());

        assert_eq!(endpoint, Endpoint::local(9090));
        assert_eq!(secret.as_deref(), Some("test-secret"));
        let report = DiscoveryReport {
            config_path: None,
            config_error: None,
            system_proxy: SystemProxy::default(),
            listeners: Vec::new(),
            controller_listeners: Vec::new(),
            proxy_candidates: Vec::new(),
            controllers: vec![
                controller(Endpoint::local(9090), secret),
                controller(Endpoint::local(9092), None),
            ],
            configured_controller: Some(endpoint),
            selected_proxy: None,
            selected_protocol: None,
            config_routing: crate::routing::ConfigRoutingSnapshot::default(),
        };
        assert_eq!(
            report.primary_controller().map(|item| &item.endpoint),
            Some(&Endpoint::local(9090))
        );
    }

    #[test]
    fn configured_controller_rejects_non_local_addresses() {
        assert!(configured_controller(Some(&config("192.168.1.10:9090"))).is_err());
        assert!(configured_controller(Some(&config("example.com:9090"))).is_err());
    }

    #[test]
    fn dock_compatibility_listener_is_never_a_vpn_candidate() {
        let listener = Listener {
            address: "127.0.0.1".into(),
            port: 7891,
            pid: std::process::id(),
            process: None,
            executable: None,
            proxy_process: false,
        };
        let candidates = candidate_evidence(
            None,
            &Default::default(),
            &[listener],
            &[(Endpoint::local(7891), ProxyProtocol::Http)],
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert!(!candidates.contains_key(&Endpoint::local(7891)));
        assert!(candidates.contains_key(&Endpoint::local(7890)));
    }

    #[test]
    fn custom_controller_ports_are_not_proxy_candidates() {
        let config = config("127.0.0.1:19090");
        let endpoint = Endpoint::local(19090);
        let endpoints = controller_endpoints(Some(&endpoint));
        let fallback = controller_ports(Some(&config), None);
        assert!(is_controller_endpoint(&endpoint, &endpoints, &fallback));
        // A valid configured controller uses address-aware exclusion, not the
        // invalid/non-local-controller port fallback.
        assert!(!is_controller_endpoint(
            &Endpoint::new("::1", 19090),
            &endpoints,
            &BTreeSet::new(),
        ));
        assert!(controller_endpoints(Some(&endpoint)).contains(&endpoint));
    }

    #[test]
    fn controller_exclusion_uses_address_and_family_not_only_port() {
        let endpoint = Endpoint::local(9090);
        let endpoints = BTreeSet::from([endpoint.clone()]);
        let fallback = controller_ports(Some(&config("127.0.0.1:9090")), None);
        assert!(is_controller_endpoint(&endpoint, &endpoints, &fallback));
        assert!(is_controller_endpoint(
            &Endpoint::new("0:0:0:0:0:0:0:1", 9090),
            &BTreeSet::from([Endpoint::new("::1", 9090)]),
            &BTreeSet::new(),
        ));

        let ipv4_controller = BTreeSet::from([endpoint]);
        assert!(!is_controller_endpoint(
            &Endpoint::new("::1", 9090),
            &ipv4_controller,
            &BTreeSet::new(),
        ));
        assert!(!is_controller_listener(
            &Listener {
                address: "::1".to_owned(),
                port: 9090,
                pid: 22,
                process: Some("proxy.exe".to_owned()),
                executable: None,
                proxy_process: true,
            },
            &ipv4_controller,
            &BTreeSet::new(),
        ));
        assert!(is_controller_listener(
            &Listener {
                address: "0.0.0.0".to_owned(),
                port: 9090,
                pid: 11,
                process: None,
                executable: None,
                proxy_process: false,
            },
            &ipv4_controller,
            &BTreeSet::new(),
        ));
    }

    #[test]
    fn invalid_controller_port_is_excluded_without_becoming_a_probe_target() {
        let config = config("192.168.1.10:19090");
        let fallback = controller_ports(Some(&config), None);
        assert!(fallback.contains(&19090));
        assert!(!controller_endpoints(None).contains(&Endpoint::local(19090)));
        assert!(is_controller_endpoint(
            &Endpoint::local(19090),
            &BTreeSet::new(),
            &fallback,
        ));
    }

    #[test]
    fn controller_secret_is_redacted_in_json_and_debug_output() {
        let controller = controller(Endpoint::local(9090), Some("test-secret".to_owned()));
        let json = serde_json::to_string(&controller).unwrap();
        let debug = format!("{controller:?}");
        assert!(!json.contains("test-secret"));
        assert!(!debug.contains("test-secret"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn pre_cancelled_discovery_performs_no_io() {
        use std::io::{ErrorKind, Write};
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let config_path = std::env::temp_dir().join(format!(
            "mihomo-dock-pre-cancelled-{}.yaml",
            std::process::id()
        ));
        let mut config = std::fs::File::create(&config_path).unwrap();
        writeln!(
            config,
            "external-controller: 127.0.0.1:{}\n",
            listener.local_addr().unwrap().port()
        )
        .unwrap();
        drop(config);
        let stopped = AtomicBool::new(true);
        stopped.store(true, Ordering::Release);

        let result = discover_with_cancellation(Some(config_path.clone()), Some(&stopped));
        std::fs::remove_file(config_path).unwrap();

        assert_eq!(result.unwrap_err().to_string(), "扫描已取消");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "a pre-cancelled discovery must not probe the configured controller"
        );
    }

    #[test]
    fn pre_cancelled_probe_helpers_return_no_candidates() {
        use std::io::ErrorKind;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let stopped = AtomicBool::new(true);

        assert!(build_candidates(
            None,
            &SystemProxy::default(),
            &[],
            &BTreeSet::new(),
            &BTreeSet::new(),
            Some(&stopped),
        )
        .is_empty());
        assert!(probe_controllers(BTreeSet::from([endpoint]), None, Some(&stopped)).is_empty());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "cancelled probe helpers must not connect to their candidates"
        );
    }

    #[test]
    fn tcp_probe_preserves_non_default_loopback_address() {
        let listener = TcpListener::bind("127.0.0.2:0").unwrap();
        let endpoint = Endpoint::new("127.0.0.2", listener.local_addr().unwrap().port());
        assert!(tcp_probe(&endpoint));
    }

    #[test]
    fn remote_endpoints_are_never_probed() {
        for endpoint in [
            Endpoint::new("192.168.1.10", 7890),
            Endpoint::new("8.8.8.8", 53),
            Endpoint::new("example.com", 9090),
        ] {
            assert!(!tcp_probe(&endpoint));
        }
    }

    #[test]
    fn selected_listener_matching_preserves_address_family() {
        let selected = Endpoint::new("127.0.0.1", 7891);
        let report = DiscoveryReport {
            selected_proxy: Some(selected.clone()),
            listeners: vec![
                Listener {
                    address: "::".to_owned(),
                    port: 7891,
                    pid: 1,
                    process: Some("mihomo.exe".to_owned()),
                    executable: None,
                    proxy_process: true,
                },
                Listener {
                    address: "0.0.0.0".to_owned(),
                    port: 7891,
                    pid: 1,
                    process: Some("mihomo.exe".to_owned()),
                    executable: None,
                    proxy_process: true,
                },
                Listener {
                    address: "127.0.0.2".to_owned(),
                    port: 7891,
                    pid: 1,
                    process: Some("mihomo.exe".to_owned()),
                    executable: None,
                    proxy_process: true,
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            report
                .selected_listener()
                .map(|listener| listener.address.as_str()),
            Some("0.0.0.0")
        );

        let ipv6_report = DiscoveryReport {
            selected_proxy: Some(Endpoint::new("::1", 7891)),
            ..report
        };
        assert_eq!(
            ipv6_report
                .selected_listener()
                .map(|listener| listener.address.as_str()),
            Some("::")
        );
    }

    #[test]
    fn configured_candidates_preserve_family_and_exclude_remote_addresses() {
        let config: MihomoConfig = serde_yaml::from_str(
            r#"
mixed-port: 7891
port: 7892
socks-port: 7893
allow-lan: true
bind-address: '*'
listeners:
  - {name: remote, type: socks5, port: 7894, listen: 192.0.2.10}
"#,
        )
        .unwrap();
        let candidates = configured_proxy_candidates(&config);
        for endpoint in [
            Endpoint::local(7891),
            Endpoint::new("::1", 7891),
            Endpoint::local(7892),
            Endpoint::new("::1", 7892),
            Endpoint::local(7893),
            Endpoint::new("::1", 7893),
        ] {
            let candidate = candidates
                .iter()
                .find(|(candidate, _, _, _)| *candidate == endpoint)
                .unwrap_or_else(|| panic!("missing candidate: {endpoint}"));
            assert!(candidate.2.contains("配置"));
        }
        assert!(!candidates
            .iter()
            .any(|(endpoint, _, _, _)| endpoint.port == 7894));
        assert!(!candidates
            .iter()
            .any(|(endpoint, _, _, _)| !endpoint.is_local()));
    }

    #[test]
    fn configured_candidates_ignore_bind_address_when_allow_lan_is_false() {
        let config: MihomoConfig =
            serde_yaml::from_str("mixed-port: 7891\nallow-lan: false\nbind-address: '*'\n")
                .unwrap();
        assert_eq!(
            configured_proxy_candidates(&config),
            vec![(
                Endpoint::local(7891),
                12,
                "配置 mixed-port".to_owned(),
                Some(ProxyProtocol::Http),
            )]
        );
    }

    #[test]
    fn configured_candidates_accumulate_duplicate_endpoint_scores() {
        let config: MihomoConfig = serde_yaml::from_str(
            r#"
mixed-port: 7891
allow-lan: true
bind-address: '*'
listeners:
  - {name: first, type: socks5, port: 7891, listen: 127.0.0.1}
  - {name: second, type: socks5, port: 7891, listen: 127.0.0.1}
"#,
        )
        .unwrap();
        let candidates = configured_proxy_candidates(&config);
        let matching: Vec<_> = candidates
            .into_iter()
            .filter(|(endpoint, _, _, _)| *endpoint == Endpoint::local(7891))
            .collect();
        assert_eq!(matching.len(), 3);
        assert_eq!(
            matching.iter().map(|(_, score, _, _)| score).sum::<i32>(),
            24
        );
        assert_eq!(
            matching
                .iter()
                .map(|(_, _, reason, _)| reason.as_str())
                .collect::<std::collections::BTreeSet<_>>(),
            std::collections::BTreeSet::from([
                "配置 mixed-port",
                "配置 listener first",
                "配置 listener second",
            ])
        );
    }

    #[test]
    fn configured_candidates_preserve_declared_proxy_protocols() {
        let config: MihomoConfig = serde_yaml::from_str(
            r#"
port: 7901
mixed-port: 7902
socks-port: 7903
listeners:
  - {name: mixed, type: mixed, port: 7904}
  - {name: http, type: http, port: 7905}
  - {name: https, type: HTTPS, port: 7906}
  - {name: socks, type: socks, port: 7907}
  - {name: socks5, type: socks5, port: 7908}
  - {name: unsupported, type: hysteria2, port: 7909}
"#,
        )
        .unwrap();
        let candidates = configured_proxy_candidates(&config);
        for (port, protocol) in [
            (7901, Some(ProxyProtocol::Http)),
            (7902, Some(ProxyProtocol::Http)),
            (7903, Some(ProxyProtocol::Socks5)),
            (7904, Some(ProxyProtocol::Http)),
            (7905, Some(ProxyProtocol::Http)),
            (7906, Some(ProxyProtocol::Https)),
            (7907, Some(ProxyProtocol::Socks5)),
            (7908, Some(ProxyProtocol::Socks5)),
            (7909, None),
        ] {
            let candidate = candidates
                .iter()
                .find(|(endpoint, _, _, _)| endpoint == &Endpoint::local(port))
                .unwrap_or_else(|| panic!("missing configured candidate on port {port}"));
            assert_eq!(candidate.3, protocol, "port: {port}");
        }
    }

    #[test]
    fn protocol_evidence_requires_one_consistent_known_protocol() {
        let known = |protocol| {
            let mut evidence = ProtocolEvidence::default();
            evidence.observe(Some(protocol), ProtocolSource::Config);
            evidence
        };
        assert_eq!(
            known(ProxyProtocol::Socks5).result(),
            (Some(ProxyProtocol::Socks5), Some(ProtocolSource::Config))
        );
        let mut duplicate = known(ProxyProtocol::Socks5);
        duplicate.observe(Some(ProxyProtocol::Socks5), ProtocolSource::Environment);
        assert_eq!(duplicate.result(), known(ProxyProtocol::Socks5).result());

        for (protocol, source, expected_source) in [
            (None, ProtocolSource::Config, Some(ProtocolSource::Config)),
            (Some(ProxyProtocol::Http), ProtocolSource::SystemProxy, None),
        ] {
            let mut evidence = known(ProxyProtocol::Socks5);
            evidence.observe(protocol, source);
            assert_eq!(
                evidence.result(),
                (None, expected_source),
                "unknown/conflicting evidence must not be overwritten by later observations"
            );
            let mut result = evidence;
            result.observe(Some(ProxyProtocol::Socks5), ProtocolSource::Config);
            assert_eq!(result.result(), evidence.result());
        }

        let mut unknown = ProtocolEvidence::default();
        unknown.observe(None, ProtocolSource::Config);
        unknown.observe(Some(ProxyProtocol::Http), ProtocolSource::Environment);
        assert_eq!(unknown.result(), (None, Some(ProtocolSource::Config)));

        let mut conflicting = ProtocolEvidence::default();
        conflicting.observe(Some(ProxyProtocol::Http), ProtocolSource::Config);
        conflicting.observe(Some(ProxyProtocol::Socks5), ProtocolSource::Config);
        assert_eq!(conflicting.result(), (None, None));
    }

    #[test]
    fn protocol_evidence_propagates_system_and_environment_protocols() {
        let endpoint = Endpoint::local(7891);
        let config: MihomoConfig = serde_yaml::from_str("socks-port: 7891\n").unwrap();
        for (proxy_protocol, source, config, system_proxy, environment) in [
            (
                ProxyProtocol::Socks5,
                ProtocolSource::SystemProxy,
                None,
                Some(SystemProxy {
                    enabled: true,
                    server: Some("test".to_owned()),
                    endpoint: Some(endpoint.clone()),
                    protocol: Some(ProxyProtocol::Socks5),
                    ..SystemProxy::default()
                }),
                vec![],
            ),
            (
                ProxyProtocol::Socks5,
                ProtocolSource::Environment,
                None,
                None,
                vec![(endpoint.clone(), ProxyProtocol::Socks5)],
            ),
            (
                ProxyProtocol::Socks5,
                ProtocolSource::Config,
                Some(&config),
                None,
                vec![(endpoint.clone(), ProxyProtocol::Socks5)],
            ),
        ] {
            let candidates = candidate_evidence(
                config,
                system_proxy.as_ref().unwrap_or(&SystemProxy::default()),
                &[],
                &environment,
                &BTreeSet::new(),
                &BTreeSet::new(),
            );
            let (protocol, protocol_source) = candidates[&endpoint].protocol.result();
            let candidate = Candidate {
                endpoint: endpoint.clone(),
                protocol,
                protocol_source,
                score: 0,
                reasons: Vec::new(),
                tcp_ok: true,
            };
            let report = DiscoveryReport {
                selected_proxy: Some(candidate.endpoint),
                selected_protocol: candidate.protocol,
                ..DiscoveryReport::default()
            };
            assert_eq!(
                report.selected_proxy_url(),
                candidate
                    .protocol
                    .map(|_| proxy_protocol.proxy_url(&endpoint))
            );
            assert_eq!(protocol, Some(proxy_protocol));
            assert_eq!(protocol_source, Some(source));
        }
    }

    #[test]
    fn observed_listener_does_not_imply_a_known_proxy_protocol() {
        let endpoint = Endpoint::local(7891);
        let candidates = candidate_evidence(
            None,
            &SystemProxy::default(),
            &[Listener {
                address: endpoint.host.clone(),
                port: endpoint.port,
                pid: 4242,
                process: Some("mihomo.exe".to_owned()),
                executable: None,
                proxy_process: true,
            }],
            &[],
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(candidates[&endpoint].protocol.result(), (None, None));
    }

    #[test]
    fn unknown_listener_on_an_endpoint_blocks_protocol_copying() {
        let endpoint = Endpoint::local(7891);
        let config: MihomoConfig = serde_yaml::from_str(
            "mixed-port: 7891\nlisteners:\n  - {name: other, type: hysteria2, port: 7891}\n",
        )
        .unwrap();
        let candidates = candidate_evidence(
            Some(&config),
            &SystemProxy::default(),
            &[],
            &[],
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(
            candidates[&endpoint].protocol.result(),
            (None, Some(ProtocolSource::Config))
        );
        assert!(!candidates[&endpoint].reasons.is_empty());
    }

    #[test]
    fn conflicting_listener_protocols_block_protocol_copying() {
        let endpoint = Endpoint::local(7891);
        let config: MihomoConfig = serde_yaml::from_str(
            "mixed-port: 7891\nlisteners:\n  - {name: socks, type: socks5, port: 7891}\n",
        )
        .unwrap();
        let candidates = candidate_evidence(
            Some(&config),
            &SystemProxy::default(),
            &[],
            &[],
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(candidates[&endpoint].protocol.result(), (None, None));
    }

    #[test]
    fn extracts_only_proxy_groups() {
        let value = serde_json::json!({
            "proxies": {
                "GLOBAL": {"type": "Selector", "now": "DIRECT", "all": ["DIRECT", "REJECT"]},
                "Auto": {"type": "URLTest", "now": "Node A", "all": ["Node A", "Node B"]},
                "Node A": {"type": "Shadowsocks", "now": null}
            }
        });
        let groups = extract_groups(&value);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "Auto");
        assert_eq!(groups[0].node_count, 2);
    }
}
