use crate::config::MihomoConfig;
use crate::endpoint::{normalize_controller, Endpoint};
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

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub endpoint: Endpoint,
    pub score: i32,
    pub reasons: Vec<String>,
    pub tcp_ok: bool,
}

#[derive(Clone, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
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
    pub selected_proxy: Option<Endpoint>,
    pub config_routing: crate::routing::ConfigRoutingSnapshot,
}

impl DiscoveryReport {
    pub fn primary_controller(&self) -> Option<&ControllerInfo> {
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
                && (listener.address == selected.host
                    || listener.address == "0.0.0.0"
                    || listener.address == "::")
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

fn env_proxy_endpoints() -> Vec<Endpoint> {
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
    .filter_map(|value| crate::endpoint::parse_proxy_server(&value))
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

fn build_candidates(
    config: Option<&MihomoConfig>,
    system_proxy: &SystemProxy,
    listeners: &[Listener],
    controller_ports: &BTreeSet<u16>,
    stopped: Option<&AtomicBool>,
) -> Vec<Candidate> {
    let mut scores: BTreeMap<Endpoint, (i32, BTreeSet<String>)> = BTreeMap::new();
    let cancelled = || is_cancelled(stopped);
    let mut add = |endpoint: Endpoint, score: i32, reason: &str| {
        if !endpoint.is_local() {
            return;
        }
        let entry = scores.entry(endpoint).or_default();
        entry.0 += score;
        entry.1.insert(reason.to_owned());
    };

    for port in [
        7890, 7891, 7892, 7897, 1080, 10808, 10809, 8080, 8888, 20171, 20172,
    ] {
        add(Endpoint::local(port), 1, "常见代理端口");
    }
    if let Some(config) = config {
        for port in config.proxy_ports() {
            if config.mixed_port == Some(port) {
                add(Endpoint::local(port), 12, "配置 mixed-port");
            } else if config.port == Some(port) {
                add(Endpoint::local(port), 8, "配置 HTTP port");
            } else {
                add(Endpoint::local(port), 6, "配置 SOCKS port");
            }
        }
    }
    if system_proxy.enabled {
        if let Some(endpoint) = &system_proxy.endpoint {
            add(endpoint.clone(), 15, "Windows 系统代理正在使用");
        }
    }
    for endpoint in env_proxy_endpoints() {
        add(endpoint, 4, "环境变量代理");
    }
    for endpoint in listener_endpoints(listeners) {
        add(endpoint, 10, "代理进程监听");
    }
    // A controller port speaks HTTP JSON, not a proxy protocol. Never recommend
    // it as usable merely because the same Mihomo process also listens there.
    let candidates: Vec<_> = scores
        .into_iter()
        .filter(|(endpoint, _)| !is_controller_endpoint(endpoint, controller_ports))
        .collect();
    let mut probed = Vec::with_capacity(candidates.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .into_iter()
            .map(|(endpoint, (score, reasons))| {
                scope.spawn(move || {
                    if cancelled() {
                        return None;
                    }
                    let tcp_ok = tcp_probe(&endpoint);
                    Some(Candidate {
                        score: score + if tcp_ok { 5 } else { 0 },
                        endpoint,
                        tcp_ok,
                        reasons: reasons.into_iter().collect(),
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

fn is_controller_endpoint(endpoint: &Endpoint, controller_ports: &BTreeSet<u16>) -> bool {
    controller_ports.contains(&endpoint.port)
}

fn controller_endpoints(configured: Option<&Endpoint>) -> BTreeSet<Endpoint> {
    CONTROLLER_PORTS
        .into_iter()
        .map(Endpoint::local)
        .chain(configured.cloned())
        .collect()
}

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
    let controller_ports = controller_ports(config.as_ref(), configured_endpoint.as_ref());
    let system_proxy = crate::system_proxy::read_system_proxy();
    let listeners = scan_listeners().context("扫描 Windows 监听端口失败")?;
    if cancelled() {
        anyhow::bail!("扫描已取消");
    }
    let controller_listeners = listeners
        .iter()
        .filter(|listener| controller_ports.contains(&listener.port))
        .cloned()
        .collect();
    let mut candidates = build_candidates(
        config.as_ref(),
        &system_proxy,
        &listeners,
        &controller_ports,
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

    let controller_candidates = controller_endpoints(configured_endpoint.as_ref());
    let mut controllers = probe_controllers(controller_candidates, config.as_ref(), stopped);
    if cancelled() {
        anyhow::bail!("扫描已取消");
    }
    controllers.sort_by_key(|controller| controller.endpoint.to_string());

    let selected_proxy = candidates
        .iter()
        .find(|candidate| candidate.tcp_ok)
        .map(|candidate| candidate.endpoint.clone());
    let config_routing = config
        .as_ref()
        .map(crate::routing::config_snapshot)
        .unwrap_or_default();

    Ok(DiscoveryReport {
        config_path,
        config_error,
        system_proxy,
        listeners,
        controller_listeners,
        proxy_candidates: candidates,
        controllers,
        configured_controller: configured_endpoint,
        selected_proxy,
        config_routing,
    })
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
    fn custom_controller_ports_are_not_proxy_candidates() {
        let config = config("127.0.0.1:19090");
        let endpoint = Endpoint::local(19090);
        let ports = controller_ports(Some(&config), Some(&endpoint));
        assert!(ports.contains(&19090));
        assert!(ports.contains(&9090));
        assert!(is_controller_endpoint(&endpoint, &ports));
        assert!(controller_endpoints(Some(&endpoint)).contains(&endpoint));
    }

    #[test]
    fn invalid_controller_port_is_excluded_without_becoming_a_probe_target() {
        let config = config("192.168.1.10:19090");
        let ports = controller_ports(Some(&config), None);
        assert!(ports.contains(&19090));
        assert!(!controller_endpoints(None).contains(&Endpoint::local(19090)));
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
            &controller_ports(None, None),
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
