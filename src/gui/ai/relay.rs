//! Loopback HTTPS CONNECT relay. Only the local VPN listener is dialled directly.
use super::config::{Profile, Routes};
use super::policy::Policy;
use crate::discovery::DiscoveryReport;
use crate::endpoint::{listen_address_matches, Endpoint, ProxyProtocol};
use crate::overlay::OverlayTarget as Target;
use crate::presets::{find_service, is_download, normalized_domain};
use crate::routing::{ControllerProcessLink, RuleDisposition, RuntimeRoutingSnapshot};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::net::{IpAddr, SocketAddr};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{watch, Semaphore};
use tokio::time::timeout;

pub const ENTRY: &str = "127.0.0.1:17893";
const LIMIT: Duration = Duration::from_secs(12);
type Tunnel = BufReader<TcpStream>;

#[derive(Clone, PartialEq, Eq)]
pub struct Vpn {
    pub address: SocketAddr,
    pub socks5: bool,
    pub(in crate::gui) controller: Option<crate::discovery::ControllerInfo>,
    exits: Arc<[String]>,
    pub rules: Policy,
}

impl Vpn {
    pub fn discover(
        report: &DiscoveryReport,
        runtime: Option<&RuntimeRoutingSnapshot>,
    ) -> Option<Self> {
        let endpoint = report.selected_proxy.as_ref()?;
        let listener = report.selected_listener()?;
        let address = if endpoint.host.eq_ignore_ascii_case("localhost") {
            let ip: IpAddr = listener.address.parse().ok()?;
            SocketAddr::new(
                match ip {
                    IpAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
                    IpAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
                },
                endpoint.port,
            )
        } else {
            endpoint.socket_addr()?
        };
        if !address.ip().is_loopback()
            || listener.pid == 0
            || listener.pid == std::process::id()
            || address == ENTRY.parse().ok()?
            || report.listeners.iter().any(|l| {
                l.port == endpoint.port
                    && listen_address_matches(&l.address, endpoint)
                    && l.pid != listener.pid
            })
        {
            return None;
        }
        let system = &report.system_proxy;
        let active = system.enabled
            && system
                .endpoint
                .as_ref()
                .is_some_and(|e| e.same_address(endpoint));
        let linked = report.primary_controller().is_some_and(|controller| {
            ControllerProcessLink {
                listeners: &report.listeners,
                controller_endpoint: &controller.endpoint,
            }
            .selected_proxy_shares_controller_process(endpoint)
        });
        if !active && !linked {
            return None;
        }
        let socks5 = match report.selected_protocol? {
            ProxyProtocol::Http => false,
            ProxyProtocol::Socks5 | ProxyProtocol::Socks5h => true,
            ProxyProtocol::Https => return None,
        };
        let mut rules = Policy::default();
        if linked {
            let runtime = runtime.filter(|r| {
                r.controller.as_ref() == report.primary_controller().map(|c| &c.endpoint)
            })?;
            if runtime.mode.eq_ignore_ascii_case("direct") {
                return None;
            }
            rules = Policy::compile(report, runtime, address.port());
            if runtime.mode.eq_ignore_ascii_case("global")
                && rules.lookup("", 443) != Some(RuleDisposition::Proxy)
            {
                return None;
            }
        }
        Some(Self {
            address,
            socks5,
            controller: report.primary_controller().filter(|_| linked).cloned(),
            exits: runtime
                .into_iter()
                .flat_map(|r| &r.definitions)
                .filter(|d| !d.disabled && !d.is_group && super::policy::is_proxy(&d.kind))
                .map(|d| d.name.clone())
                .collect(),
            rules,
        })
    }

    fn policy(&self, host: &str) -> Option<RuleDisposition> {
        self.rules.lookup(host, 443)
    }

    async fn verify_route(
        &self,
        source: SocketAddr,
        endpoint: Endpoint,
        consent: &Arc<AtomicBool>,
    ) -> Result<()> {
        let controller = self.controller.as_ref().context("没有已验证的本机控制器")?;
        ensure!(controller.endpoint.is_local(), "仅允许本机控制器");
        let client = crate::mihomo_api::MihomoClient::new(
            controller.endpoint.clone(),
            controller.secret.clone(),
        )
        .with_timeout(Duration::from_millis(800));
        let exits = self.exits.clone();
        let inbound = self.address.port();
        // CONNECT can acknowledge before the tracker appears. Look up this socket only,
        // before sending any upstream authentication bytes. Never retain the snapshot.
        static SLOTS: Semaphore = Semaphore::const_new(4);
        let allowed = consent.clone();
        let slot = SLOTS.acquire().await?;
        let verified = tokio::task::spawn_blocking(move || -> Result<bool> {
            let _slot = slot;
            for delay in [0, 100, 250, 500, 900] {
                std::thread::sleep(Duration::from_millis(delay));
                ensure!(allowed.load(Ordering::Acquire), "已取消二跳核验");
                let snapshot = client.connections().context("无法读取本机代理的连接状态")?;
                if let Some(result) = socket_route(&snapshot, source, inbound, &endpoint, &exits) {
                    return Ok(result);
                }
            }
            Ok(false)
        })
        .await
        .context("二跳核验任务中断")??;
        ensure!(
            verified && consent.load(Ordering::Acquire),
            "未确认二级代理经过代理节点，未发送认证信息"
        );
        Ok(())
    }

    async fn connect(
        &self,
        profile: Option<&Profile>,
        destination: &str,
        consent: &Arc<AtomicBool>,
    ) -> Result<(Tunnel, Duration)> {
        let start = Instant::now();
        let target = Endpoint::new(destination, 443);
        let upstream = profile.map(Profile::endpoint).transpose()?;
        let route = upstream
            .as_ref()
            .and_then(|e| self.rules.lookup(&e.host, e.port));
        ensure!(
            !matches!(
                route,
                Some(RuleDisposition::Direct | RuleDisposition::Reject)
            ),
            "本机规则对二级代理指定了直连或拒绝，已停止连接"
        );
        let verify = upstream.is_some() && self.controller.is_some() && route.is_none();
        if verify {
            ensure!(
                consent.load(Ordering::Acquire),
                "二级代理选路不明。请允许核验二跳，或在 Mihomo 中为代理地址指定代理节点"
            );
        }
        let mut stream = BufReader::new(
            TcpStream::connect(self.address)
                .await
                .context("本机代理连接失败")?,
        );
        negotiate(
            &mut stream,
            self.socks5,
            upstream.as_ref().unwrap_or(&target),
            None,
        )
        .await
        .context("本机代理未建立隧道")?;
        if let Some(endpoint) = upstream.filter(|_| verify) {
            self.verify_route(stream.get_ref().local_addr()?, endpoint, consent)
                .await?;
        }
        if let Some(profile) = profile {
            let auth = (!profile.username.is_empty()).then_some(profile);
            negotiate(&mut stream, profile.socks5, &target, auth)
                .await
                .context("二级代理连接失败")?;
        }
        Ok((stream, start.elapsed()))
    }

    pub async fn test(&self, profile: &Profile, consent: &Arc<AtomicBool>) -> Result<Duration> {
        let (_, elapsed) = timeout(
            LIMIT,
            self.connect(Some(profile), "api.openai.com", consent),
        )
        .await
        .context("检测超时")??;
        Ok(elapsed)
    }
}

fn socket_route(
    snapshot: &serde_json::Value,
    source: SocketAddr,
    inbound: u16,
    target: &Endpoint,
    exits: &[String],
) -> Option<bool> {
    let port = |v: &serde_json::Value| v.as_str()?.parse::<u16>().ok();
    let mut matched = snapshot["connections"].as_array()?.iter().filter(|entry| {
        let m = &entry["metadata"];
        m["network"] == "tcp"
            && port(&m["sourcePort"]) == Some(source.port())
            && m["sourceIP"]
                .as_str()
                .and_then(|ip| ip.parse::<IpAddr>().ok())
                .map(|ip| ip.to_canonical())
                == Some(source.ip().to_canonical())
            && port(&m["inboundPort"]) == Some(inbound)
            && port(&m["destinationPort"]) == Some(target.port)
            && match target.host.parse::<IpAddr>() {
                Ok(ip) => {
                    m["destinationIP"]
                        .as_str()
                        .and_then(|s| s.parse::<IpAddr>().ok())
                        == Some(ip)
                }
                Err(_) => m["host"]
                    .as_str()
                    .is_some_and(|h| h.eq_ignore_ascii_case(&target.host)),
            }
    });
    let chain = matched.next()?["chains"].as_array()?;
    Some(
        matched.next().is_none()
            && chain
                .first()
                .and_then(|v| v.as_str())
                .is_some_and(|leaf| exits.iter().any(|name| name == leaf))
            && chain.iter().all(|v| {
                v.as_str().is_some_and(|s| {
                    !matches!(
                        s,
                        "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE"
                    )
                })
            }),
    )
}

async fn negotiate(
    stream: &mut Tunnel,
    socks5: bool,
    to: &Endpoint,
    auth: Option<&Profile>,
) -> Result<()> {
    if socks5 {
        return socks_connect(stream, to, auth).await;
    }
    let mut request = format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n");
    if let Some(account) = auth {
        let token = STANDARD.encode(format!("{}:{}", account.username, account.password));
        request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;
    let bytes = header(stream).await?;
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut fields);
    ensure!(response.parse(&bytes)?.is_complete(), "HTTP 响应不完整");
    match response.code {
        Some(200..=299) => Ok(()),
        Some(407) => bail!("HTTP 代理认证失败"),
        _ => bail!("HTTP 代理拒绝连接"),
    }
}

async fn header(stream: &mut Tunnel) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(512);
    let mut input = stream.take(16 * 1024);
    while !bytes.ends_with(b"\r\n\r\n") {
        ensure!(
            input.read_until(b'\n', &mut bytes).await? != 0,
            "无效或过大的 HTTP 头"
        );
    }
    Ok(bytes)
}

async fn socks_connect(stream: &mut Tunnel, to: &Endpoint, auth: Option<&Profile>) -> Result<()> {
    let method = if auth.is_some() { 2 } else { 0 };
    stream.write_all(&[5, 1, method]).await?;
    let mut reply = [0; 2];
    stream.read_exact(&mut reply).await?;
    ensure!(reply == [5, method], "SOCKS5 不支持此认证方式");
    if let Some(account) = auth {
        let mut data = vec![1, account.username.len().try_into()?];
        data.extend(account.username.as_bytes());
        data.push(account.password.len().try_into()?);
        data.extend(account.password.as_bytes());
        stream.write_all(&data).await?;
        stream.read_exact(&mut reply).await?;
        ensure!(reply == [1, 0], "SOCKS5 认证失败");
    }
    let mut request = vec![5, 1, 0];
    match to.host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend(ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend(ip.octets());
        }
        Err(_) => {
            request.extend([3, to.host.len().try_into()?]);
            request.extend(to.host.as_bytes());
        }
    }
    request.extend(to.port.to_be_bytes());
    stream.write_all(&request).await?;
    let mut result = [0; 4];
    stream.read_exact(&mut result).await?;
    ensure!(result[..3] == [5, 0, 0], "SOCKS5 拒绝连接");
    let len = match result[3] {
        1 => 4,
        3 => stream.read_u8().await? as usize,
        4 => 16,
        _ => bail!("SOCKS5 响应无效"),
    };
    stream.read_exact(&mut [0u8; 257][..len + 2]).await?;
    Ok(())
}

fn destination(bytes: &[u8]) -> Result<&str> {
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut fields);
    ensure!(
        request.parse(bytes)?.is_complete() && request.method == Some("CONNECT"),
        "仅支持 HTTPS CONNECT"
    );
    let raw = request
        .path
        .and_then(|path| path.strip_suffix(":443"))
        .context("仅支持 HTTPS 443")?;
    let host = normalized_domain(raw).context("目标域名无效")?;
    ensure!(
        host.contains('.')
            && host == raw.trim_end_matches('.')
            && !host.to_ascii_lowercase().ends_with(".localhost")
            && matches!(url::Host::parse(host), Ok(url::Host::Domain(_))),
        "仅支持域名"
    );
    Ok(host)
}

pub struct Hit {
    pub service: &'static str,
    pub target: Target,
    pub download: bool,
    pub unresolved: bool,
    pub when: Instant,
    pub elapsed: Result<Duration, String>,
}

#[derive(Clone)]
struct Plan {
    consent: Arc<AtomicBool>,
    routes: Arc<Routes>,
    vpn: Option<Vpn>,
    latest: watch::Sender<Option<Hit>>,
}

impl Plan {
    async fn open(&self, host: &str) -> Result<Tunnel> {
        let vpn = self.vpn.as_ref().context("等待本机代理")?;
        let service = find_service(host);
        let policy = service.and_then(|_| vpn.policy(host));
        let target = match policy {
            Some(RuleDisposition::Direct | RuleDisposition::Reject) => Target::LocalDefault,
            None if vpn.controller.is_some() => Target::LocalDefault,
            _ => self.routes.route(service.map(|s| s.id), host),
        };
        let profile = match target {
            Target::LocalDefault => None,
            _ => Some(self.routes.profiles.get(&target).context("线路未保存")?),
        };
        let opened = if policy == Some(RuleDisposition::Reject) {
            Err(anyhow::anyhow!("本机规则拒绝此连接"))
        } else {
            timeout(LIMIT, vpn.connect(profile, host, &self.consent))
                .await
                .context("隧道超时")
                .and_then(|r| r)
        };
        if let Some(service) = service {
            self.latest.send_replace(Some(Hit {
                service: service.label,
                target,
                download: is_download(host),
                unresolved: vpn.controller.is_some() && policy.is_none() && !is_download(host),
                when: Instant::now(),
                elapsed: opened
                    .as_ref()
                    .map(|(_, elapsed)| *elapsed)
                    .map_err(|e| format!("{e:#}")),
            }));
        }
        Ok(opened?.0)
    }
}

async fn serve(socket: TcpStream, plan: watch::Receiver<Plan>) -> Result<()> {
    let mut client = BufReader::new(socket);
    let bytes = timeout(LIMIT, header(&mut client)).await??;
    let Ok(host) = destination(&bytes) else {
        client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    let current = plan.borrow().clone();
    drop(plan);
    let opened = current.open(host).await;
    drop(current);
    let Ok(mut upstream) = opened else {
        client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

pub struct Relay {
    plan: watch::Sender<Plan>,
    task: tokio::task::JoinHandle<()>,
}

impl Relay {
    pub fn start(
        runtime: &Runtime,
        routes: Arc<Routes>,
        vpn: Option<Vpn>,
        consent: Arc<AtomicBool>,
    ) -> Result<Self> {
        let listener = runtime
            .block_on(TcpListener::bind(ENTRY))
            .context("本机分流端口 17893 不可用")?;
        let (plan, receiver) = watch::channel(Plan {
            consent,
            routes,
            vpn,
            latest: watch::channel(None).0,
        });
        let task = runtime.spawn(async move {
            let slots = Arc::new(Semaphore::new(128));
            while let Ok((socket, _)) = listener.accept().await {
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let plan = receiver.clone();
                tokio::spawn(async move {
                    let _slot = slot;
                    let _ = serve(socket, plan).await;
                });
            }
        });
        Ok(Self { plan, task })
    }

    pub fn running(&self) -> bool {
        !self.task.is_finished()
    }

    pub fn update(&self, routes: Arc<Routes>, vpn: Option<Vpn>) {
        let consent = self.plan.borrow().consent.clone();
        self.plan.send_replace(Plan {
            consent,
            routes,
            vpn,
            latest: watch::channel(None).0,
        });
    }

    pub fn with_hit(&self, show: impl FnOnce(Option<&Hit>)) {
        let plan = self.plan.borrow();
        let hit = plan.latest.borrow();
        show(hit.as_ref());
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn runtime() -> Result<Runtime> {
    Ok(Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::ControllerInfo;
    use crate::listeners::Listener;

    fn vpn(address: SocketAddr, socks5: bool) -> Vpn {
        Vpn {
            address,
            socks5,
            controller: None,
            exits: Arc::new([]),
            rules: Policy::default(),
        }
    }

    fn profile(socks5: bool) -> Profile {
        Profile {
            host: "isp.example".into(),
            port: "12345".into(),
            username: "user".into(),
            password: "pass".into(),
            socks5,
        }
    }

    #[test]
    fn first_hop_requires_explicit_protocol_and_unique_loopback_owner() {
        let proxy = Listener {
            address: "127.0.0.1".into(),
            port: 7890,
            pid: 123,
            process: None,
            executable: None,
            proxy_process: true,
        };
        let mut report = DiscoveryReport {
            listeners: vec![
                proxy.clone(),
                Listener {
                    port: 9090,
                    ..proxy.clone()
                },
            ],
            selected_proxy: Some(Endpoint::local(7890)),
            selected_protocol: Some(ProxyProtocol::Http),
            controllers: vec![ControllerInfo {
                endpoint: Endpoint::local(9090),
                secret: None,
                version: None,
            }],
            ..Default::default()
        };
        let mut inventory = RuntimeRoutingSnapshot {
            mode: "rule".into(),
            controller: Some(Endpoint::local(9090)),
            rules: crate::routing::RoutingRulesSnapshot::from_api(&serde_json::json!({"rules":[
                {"type":"Domain","payload":"api.openai.com","proxy":"PROXY"},
                {"type":"DomainSuffix","payload":"openai.com","proxy":"DIRECT"},
                {"type":"DomainKeyword","payload":"blocked","proxy":"REJECT"},
                {"type":"Match","proxy":"PROXY"}
            ]})),
            definitions: crate::routing::definitions_from_proxies(
                &serde_json::json!({"proxies":{"PROXY":{"type":"Http"}}}),
            ),
            ..Default::default()
        };
        let discovered = Vpn::discover(&report, Some(&inventory)).unwrap();
        assert!(discovered.controller.is_some());
        let mut page = super::super::Page::default();
        page.discover(Some(&report), Some(&inventory));
        page.verification.store(true, Ordering::Release);
        let mut offline = report.clone();
        offline.controllers.clear();
        offline.system_proxy.enabled = true;
        offline.system_proxy.endpoint = offline.selected_proxy.clone();
        page.discover(Some(&offline), None);
        assert!(page.vpn.is_none());
        assert!(!page.verification.load(Ordering::Acquire));
        assert_eq!(
            discovered.policy("API.openai.com"),
            Some(RuleDisposition::Proxy)
        );
        assert_eq!(
            discovered.policy("www.openai.com"),
            Some(RuleDisposition::Direct)
        );
        assert_eq!(
            discovered.policy("blocked.chatgpt.com"),
            Some(RuleDisposition::Reject)
        );
        assert_eq!(
            discovered.policy("notopenai.com"),
            Some(RuleDisposition::Proxy)
        );
        inventory.mode = "direct".into();
        assert!(Vpn::discover(&report, Some(&inventory)).is_none());
        inventory.mode = "rule".into();
        report.selected_protocol = None;
        assert!(Vpn::discover(&report, Some(&inventory)).is_none());
        report.selected_protocol = Some(ProxyProtocol::Socks5);
        report.controllers.clear();
        assert!(Vpn::discover(&report, Some(&inventory)).is_none());
        report.system_proxy.enabled = true;
        report.system_proxy.endpoint = report.selected_proxy.clone();
        let system_only = Vpn::discover(&report, Some(&inventory)).unwrap();
        assert!(system_only.socks5);
        assert!(system_only.controller.is_none());
        report.listeners.push(Listener { pid: 234, ..proxy });
        assert!(Vpn::discover(&report, Some(&inventory)).is_none());
    }

    #[test]
    fn evidence_requires_unique_exact_socket_and_known_proxy_leaf() {
        use serde_json::json;
        let src = "127.0.0.1:52001".parse().unwrap();
        let target = Endpoint::new("isp.example", 12345);
        let item = json!({"metadata":{"network":"tcp","sourceIP":"127.0.0.1","sourcePort":"52001",
            "destinationPort":"12345","inboundPort":"7891","host":"isp.example"},"chains":["exit","AI"]});
        let check = |rows: Vec<serde_json::Value>| {
            socket_route(
                &json!({"connections":rows}),
                src,
                7891,
                &target,
                &["exit".to_string()],
            )
        };
        assert_eq!(check(vec![item.clone()]), Some(true));
        assert_eq!(check(vec![item.clone(), item.clone()]), Some(false));
        for field in [
            "network",
            "sourceIP",
            "sourcePort",
            "inboundPort",
            "destinationPort",
            "host",
        ] {
            let mut wrong = item.clone();
            wrong["metadata"][field] = json!("other");
            assert_eq!(check(vec![wrong]), None);
        }
        for chain in [
            json!(["DIRECT", "AI"]),
            json!(["other", "AI"]),
            json!(["exit", "REJECT"]),
            json!([]),
        ] {
            let mut wrong = item.clone();
            wrong["chains"] = chain;
            assert_eq!(check(vec![wrong]), Some(false));
        }
    }

    #[test]
    fn unknown_exit_needs_consent_and_direct_never_gets_authentication() {
        runtime().unwrap().block_on(async {
            let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut vpn = vpn(local.local_addr().unwrap(), false);
            let port = vpn.address.port();
            vpn.controller = Some(ControllerInfo {
                endpoint: Endpoint::local(api.local_addr().unwrap().port()),
                secret: None,
                version: None,
            });
            vpn.exits = Arc::new(["test".into()]);
            let allowed = Arc::new(AtomicBool::new(false));
            assert!(vpn
                .test(&profile(false), &allowed)
                .await
                .unwrap_err()
                .to_string()
                .contains("允许核验"));
            allowed.store(true, Ordering::Release);
            let server = tokio::spawn(async move {
                let (stream, peer) = local.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                accept_hop(&mut stream, false, false, "isp.example", 12345).await;
                let mut ctl = BufReader::new(api.accept().await.unwrap().0);
                assert!(header(&mut ctl)
                    .await
                    .unwrap()
                    .starts_with(b"GET /connections "));
                let body = serde_json::json!({"connections":[{"metadata":{
                    "network":"tcp","sourceIP":"127.0.0.1","sourcePort":peer.port().to_string(),
                    "destinationPort":"12345","inboundPort":port.to_string(),"host":"isp.example"
                },"chains":["DIRECT","some group"]}]})
                .to_string();
                ctl.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
                let mut bytes = Vec::new();
                stream.read_to_end(&mut bytes).await.unwrap();
                assert!(bytes.is_empty());
            });
            let error = vpn.test(&profile(false), &allowed).await.unwrap_err();
            assert!(error.to_string().contains("未发送认证信息"), "{error:#}");
            timeout(Duration::from_secs(3), server)
                .await
                .unwrap()
                .unwrap();
        });
    }

    async fn expect_bytes(stream: &mut Tunnel, bytes: &[u8]) {
        let mut buf = vec![0; bytes.len()];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(buf, bytes);
    }

    // Script both peers on the far side of the same tunnel. Neither performs DNS.
    async fn accept_hop(stream: &mut Tunnel, socks: bool, account: bool, host: &str, port: u16) {
        if socks {
            let method = if account { 2 } else { 0 };
            expect_bytes(stream, &[5, 1, method]).await;
            stream.write_all(&[5, method]).await.unwrap();
            if account {
                expect_bytes(stream, b"\x01\x04user\x04pass").await;
                stream.write_all(&[1, 0]).await.unwrap();
            }
            expect_bytes(stream, &[5, 1, 0, 3, host.len() as u8]).await;
            expect_bytes(stream, host.as_bytes()).await;
            expect_bytes(stream, &port.to_be_bytes()).await;
            stream
                .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
        } else {
            let auth = if account {
                "Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"
            } else {
                ""
            };
            let expected =
                format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n{auth}\r\n");
            assert_eq!(header(stream).await.unwrap(), expected.as_bytes());
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        }
    }

    #[test]
    fn tests_both_hops_in_all_protocol_combinations() {
        runtime().unwrap().block_on(async {
            for first in [false, true] {
                for (second, auth) in [(false, true), (false, false), (true, true), (true, false)] {
                    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let vpn = vpn(listener.local_addr().unwrap(), first);
                    let server = tokio::spawn(async move {
                        let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                        accept_hop(&mut peer, first, false, "isp.example", 12345).await;
                        accept_hop(&mut peer, second, auth, "api.openai.com", 443).await;
                    });
                    let mut line = profile(second);
                    if !auth {
                        line.username.clear();
                        line.password.clear();
                    }
                    vpn.test(&line, &Arc::default()).await.unwrap();
                    server.await.unwrap();
                }
            }
        });
    }

    #[test]
    fn entry_forwards_payload_excludes_downloads_and_fails_closed() {
        runtime().unwrap().block_on(async {
            timeout(Duration::from_secs(6), async {
                let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let entry = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let mut routes = Routes::default();
                routes.put(Target::Isp, profile(false)).unwrap();
                routes.select("anthropic", Target::LocalDefault).unwrap();
                let vpn = vpn(local.local_addr().unwrap(), false);
                let (latest, _) = watch::channel(None);
                let plan = Plan {
                    consent: Arc::default(),
                    routes: Arc::new(routes),
                    vpn: Some(vpn),
                    latest: latest.clone(),
                };
                let (tx, rx) = watch::channel(plan.clone());
                for (host, expected, fail) in [
                    ("chatgpt.com", Some(Target::Isp), false),
                    ("downloads.openai.com", Some(Target::LocalDefault), false),
                    ("claude.ai", Some(Target::LocalDefault), false),
                    ("openai.com.example", None, false),
                    ("api.openai.com", Some(Target::Isp), true),
                    ("chatgpt.com", None, true),
                ] {
                    latest.send_replace(None);
                    if expected.is_none() && fail {
                        tx.send_replace(Plan {
                            vpn: None,
                            ..plan.clone()
                        });
                    }
                    let mut client = BufReader::new(
                        TcpStream::connect(entry.local_addr().unwrap())
                            .await
                            .unwrap(),
                    );
                    let task = tokio::spawn(serve(entry.accept().await.unwrap().0, rx.clone()));
                    client
                        .write_all(format!("CONNECT {host}:443 HTTP/1.1\r\n\r\nping").as_bytes())
                        .await
                        .unwrap();
                    if expected.is_some() || !fail {
                        let mut peer = BufReader::new(local.accept().await.unwrap().0);
                        if expected == Some(Target::Isp) {
                            accept_hop(&mut peer, false, false, "isp.example", 12345).await;
                        }
                        if fail {
                            header(&mut peer).await.unwrap();
                            peer.write_all(b"HTTP/1.1 407 Unauthorized\r\n\r\n")
                                .await
                                .unwrap();
                        } else {
                            accept_hop(&mut peer, false, expected == Some(Target::Isp), host, 443)
                                .await;
                            expect_bytes(&mut peer, b"ping").await;
                            peer.write_all(b"pong").await.unwrap();
                        }
                    }
                    let status = header(&mut client).await.unwrap();
                    if fail {
                        assert!(status.starts_with(b"HTTP/1.1 502"));
                    } else {
                        assert!(status.starts_with(b"HTTP/1.1 200"));
                        expect_bytes(&mut client, b"pong").await;
                    }
                    drop(client);
                    task.await.unwrap().unwrap();
                    let hit = latest.borrow();
                    assert_eq!(hit.as_ref().map(|h| h.target), expected);
                    if let Some(h) = hit.as_ref() {
                        assert_eq!(h.elapsed.is_err(), fail);
                        assert_eq!(h.download, host.starts_with("downloads."));
                    }
                }
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn invalid_requests_never_become_tunnels() {
        for line in [
            "GET https://openai.com/",
            "CONNECT example.org:80",
            "CONNECT 127.0.0.1:443",
            "CONNECT 0x7f.0.0.1:443",
            "CONNECT app.localhost:443",
            "CONNECT user@openai.com:443",
            "CONNECT openai.com..:443",
        ] {
            assert!(destination(format!("{line} HTTP/1.1\r\n\r\n").as_bytes()).is_err());
        }
    }
}
