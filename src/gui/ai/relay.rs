//! Loopback HTTPS CONNECT relay. Only the local VPN listener is dialled directly.
use super::config::{Profile, Routes};
use super::policy::Policy;
use crate::discovery::{ControllerInfo, DiscoveryReport};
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
pub(super) const LEGACY_PORT: u16 = 7891;
pub(super) const CHECK_HOSTS: [&str; 2] = ["chatgpt.com", "api.openai.com"];
const LIMIT: Duration = Duration::from_secs(12);
type Tunnel = BufReader<TcpStream>;

#[derive(Clone, PartialEq, Eq)]
pub struct Vpn {
    pub local: Hop,
    pub uplink: Result<Option<Hop>, &'static str>,
}

pub(in crate::gui) struct Link<'a> {
    pub controller: &'a ControllerInfo,
    address: SocketAddr,
    pid: u32,
    name: &'a str,
    selector: &'a str,
    socks5: bool,
}

// Follow only an explicit dialer-proxy. A second listening core alone proves nothing.
pub(in crate::gui) fn local_dialer(
    report: &DiscoveryReport,
) -> Result<Option<Link<'_>>, &'static str> {
    let cfg = &report.config_routing;
    let mut found = None;
    for selector in cfg
        .proxies
        .iter()
        .filter(|p| !p.disabled)
        .filter_map(|p| p.dialer_proxy.as_deref())
    {
        for node in &cfg.proxies {
            let Some(endpoint) = node.endpoint.as_ref().filter(|e| e.is_local()) else {
                continue;
            };
            if node.name != selector
                && !cfg
                    .groups
                    .iter()
                    .any(|g| g.name == selector && g.members.contains(&node.name))
            {
                continue;
            }
            // After migration the former dialer is the Windows entry itself, owned by a different core.
            if report.system_controller().is_some_and(|(system, owner)| {
                Some(system) == report.selected_proxy.as_ref()
                    && endpoint.same_address(system)
                    && report
                        .configured_controller
                        .as_ref()
                        .is_some_and(|old| old != &owner.endpoint)
            }) {
                continue;
            }
            let err = "本机前置代理不明确或已离线，已暂停双跳";
            let address = endpoint
                .socket_addr()
                .filter(|a| a.ip().is_loopback())
                .ok_or(err)?;
            let socks5 = match node.kind.to_ascii_lowercase().as_str() {
                "http" => false,
                "socks5" => true,
                _ => return Err(err),
            };
            let primary = report.selected_listener().ok_or(err)?;
            let pid = report
                .listeners
                .iter()
                .find(|l| {
                    l.proxy_process
                        && l.port == endpoint.port
                        && listen_address_matches(&l.address, endpoint)
                })
                .ok_or(err)?
                .pid;
            if pid == primary.pid
                || pid == std::process::id()
                || node.disabled
                || node.dialer_proxy.is_some()
                || report.configured_controller.is_none()
                || report.configured_controller.as_ref()
                    != report.primary_controller().map(|c| &c.endpoint)
            {
                return Err(err);
            }
            let mut controllers = report.controllers.iter().filter(|c| {
                c.endpoint.is_local()
                    && c.endpoint.port != endpoint.port
                    && ControllerProcessLink {
                        listeners: &report.listeners,
                        controller_endpoint: &c.endpoint,
                    }
                    .selected_proxy_shares_controller_process(endpoint)
            });
            let controller = controllers.next().ok_or(err)?;
            if controllers.next().is_some()
                || found
                    .as_ref()
                    .is_some_and(|l: &Link| l.name != node.name || l.selector != selector)
            {
                return Err(err);
            }
            found = Some(Link {
                controller,
                address,
                pid,
                name: &node.name,
                selector,
                socks5,
            });
        }
    }
    Ok(found)
}

impl Vpn {
    /// An explicit per-run choice for VPNs without a readable controller.
    /// Never infer the protocol from a port number or the executable name.
    pub fn manual(report: &DiscoveryReport, port: u16, socks5: bool) -> Result<Self> {
        let endpoint = Endpoint::local(port);
        let address = endpoint.socket_addr().context("无效的回环端口")?;
        ensure!(
            port != 0 && address.to_string() != ENTRY,
            "不能使用分流入口"
        );
        let mut owners = report
            .listeners
            .iter()
            .filter(|l| l.port == port && listen_address_matches(&l.address, &endpoint));
        let listener = owners.next().context("未检测到监听，请确认 VPN 端口")?;
        let pid = listener.pid;
        ensure!(
            pid > 4 && pid != std::process::id() && owners.all(|l| l.pid == pid),
            "端口归属不明确或指向系统或 Dock"
        );
        ensure!(
            !report
                .controllers
                .iter()
                .map(|c| &c.endpoint)
                .chain(&report.configured_controller)
                .any(|controller| {
                    controller.port == port
                        || report.listeners.iter().any(|l| {
                            l.pid == pid
                                && l.port == controller.port
                                && listen_address_matches(&l.address, controller)
                        })
                }),
            "检测到 Mihomo 控制器，请使用自动识别以保留规则核验"
        );
        Ok(Self {
            local: Hop {
                address,
                pid,
                socks5,
                verify_always: false,
                controller: None,
                exits: Arc::new([]),
                rules: Policy::default(),
            },
            uplink: Ok(None),
        })
    }

    pub fn discover(
        report: &DiscoveryReport,
        runtime: Option<&RuntimeRoutingSnapshot>,
        upstream: Option<&RuntimeRoutingSnapshot>,
    ) -> Option<Self> {
        let local = Hop::discover(report, runtime)?;
        let uplink = local_dialer(report).and_then(|link| {
            let Some(link) = link else { return Ok(None) };
            let err = "无法确认 VPN 前置节点或规则，已暂停双跳";
            let primary = runtime.filter(|_| local.controller.is_some()).ok_or(err)?;
            let active = primary.definitions.iter().any(|d| {
                !d.disabled
                    && d.name == link.name
                    && !d.is_group
                    && d.kind
                        .eq_ignore_ascii_case(if link.socks5 { "socks5" } else { "http" })
            });
            let selected = link.selector == link.name
                || primary.definitions.iter().any(|d| {
                    !d.disabled
                        && d.name == link.selector
                        && d.kind.eq_ignore_ascii_case("selector")
                        && d.selected.as_deref() == Some(link.name)
                        && d.members.iter().any(|n| n == link.name)
                });
            let rt = upstream
                .filter(|t| t.controller.as_ref() == Some(&link.controller.endpoint))
                .ok_or(err)?;
            let port = link.address.port();
            if !active || !selected || !supports_inbound(rt, port, link.socks5) {
                return Err(err);
            }
            let rules = Policy::compile(report, rt, port);
            if !rules.known()
                || (rt.mode.eq_ignore_ascii_case("global")
                    && rules.lookup("", 443) != Some(RuleDisposition::Proxy))
            {
                return Err(err);
            }
            Ok(Some(Hop {
                address: link.address,
                verify_always: true,
                pid: link.pid,
                socks5: link.socks5,
                controller: Some(link.controller.clone()),
                rules,
                exits: exits(rt),
            }))
        });
        Some(Self { local, uplink })
    }

    pub fn first(&self) -> Result<&Hop> {
        Ok(self
            .uplink
            .as_ref()
            .map_err(|e| anyhow::anyhow!(*e))?
            .as_ref()
            .unwrap_or(&self.local))
    }

    pub fn policy(&self, host: &str) -> Option<RuleDisposition> {
        self.decision(host, false).ok()?.1
    }

    fn decision(
        &self,
        host: &str,
        enhanced: bool,
    ) -> Result<(&Hop, Option<RuleDisposition>, bool)> {
        // A linked tray must independently approve the original hostname.
        if !matches!(self.uplink, Ok(None)) {
            let primary = self.local.rules.lookup(host, 443);
            if primary != Some(RuleDisposition::Proxy) {
                return Ok((&self.local, primary, false));
            }
        }
        let hop = self.first()?;
        let action = hop.rules.lookup(host, 443);
        if enhanced && action.is_none() && hop.controller.is_some() && !hop.exits.is_empty() {
            let extra = hop.rules.enhanced(host);
            return Ok((hop, extra, extra == Some(RuleDisposition::Proxy)));
        }
        Ok((hop, action, false))
    }

    pub(in crate::gui) fn enhanced_policy(&self, host: &str) -> Option<RuleDisposition> {
        self.decision(host, true).ok()?.1
    }

    fn route(&self, host: &str, target: Target, enhanced: bool) -> Result<(&Hop, Target, bool)> {
        if target == Target::LocalDefault {
            return Ok((&self.local, target, false));
        }
        let (hop, action, extra) = self.decision(host, enhanced)?;
        if hop.controller.is_some() || !matches!(self.uplink, Ok(None)) {
            ensure!(!hop.exits.is_empty(), "没有可用的 VPN 节点");
            match action {
                Some(RuleDisposition::Reject) => bail!("VPN 规则拒绝此连接"),
                Some(RuleDisposition::Direct) => return Ok((hop, Target::LocalDefault, false)),
                Some(RuleDisposition::Proxy) => (),
                None => bail!("无法确定目标的分流规则，已阻止双跳降级。可手动选择本机代理"),
            }
        }
        Ok((hop, target, extra))
    }

    pub async fn test(&self, profile: &Profile, consent: &Arc<AtomicBool>) -> Result<Duration> {
        self.first()?.test(profile, consent).await
    }
}

fn supports_inbound(rt: &RuntimeRoutingSnapshot, port: u16, socks5: bool) -> bool {
    rt.proxies_available
        && match rt.inbounds.get(&port).copied() {
            Some("DEFAULT-MIXED") => true,
            Some("DEFAULT-HTTP") => !socks5,
            Some("DEFAULT-SOCKS") => socks5,
            _ => false,
        }
}

fn exits(rt: &RuntimeRoutingSnapshot) -> Arc<[String]> {
    rt.definitions
        .iter()
        .filter(|d| !d.disabled && !d.is_group && super::policy::is_proxy(&d.kind))
        .map(|d| d.name.clone())
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
pub struct Hop {
    pub(super) verify_always: bool,
    pub pid: u32,
    pub address: SocketAddr,
    pub socks5: bool,
    pub(in crate::gui) controller: Option<crate::discovery::ControllerInfo>,
    exits: Arc<[String]>,
    pub rules: Policy,
}

impl Hop {
    pub fn needs_consent(&self, profile: &Profile) -> bool {
        self.controller.is_some()
            && (self.verify_always
                || profile
                    .endpoint()
                    .is_ok_and(|e| self.rules.lookup(&e.host, e.port).is_none()))
    }

    fn discover(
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
        let mut verify_always = false;
        if linked {
            let runtime = runtime.filter(|r| {
                r.controller.as_ref() == report.primary_controller().map(|c| &c.endpoint)
            })?;
            verify_always = report.configured_controller.is_some()
                && report.configured_controller != runtime.controller;
            if runtime.mode.eq_ignore_ascii_case("direct")
                || (verify_always && !supports_inbound(runtime, address.port(), socks5))
            {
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
            pid: listener.pid,
            verify_always,
            socks5,
            controller: report.primary_controller().filter(|_| linked).cloned(),
            exits: runtime.map(exits).unwrap_or_default(),
            rules,
        })
    }

    async fn verify_route(
        &self,
        source: SocketAddr,
        endpoint: Endpoint,
        consent: &Arc<AtomicBool>,
    ) -> Result<Option<String>> {
        let controller = self.controller.as_ref().context("没有已验证的本机控制器")?;
        ensure!(controller.endpoint.is_local(), "仅允许本机控制器");
        let mut api = controller.endpoint.clone();
        if api.host.eq_ignore_ascii_case("localhost") {
            api = Endpoint::local(api.port);
            if !crate::listeners::owns_loopback(api.socket_addr().unwrap(), self.pid)? {
                api = Endpoint::new("::1", api.port);
            }
        }
        let controller_address = api.socket_addr().context("无法核对控制器地址")?;
        let pid = self.pid;
        let client = crate::mihomo_api::MihomoClient::new(api, controller.secret.clone())
            .with_timeout(Duration::from_millis(800));
        let exits = self.exits.clone();
        let inbound = self.address.port();
        // CONNECT can acknowledge before the tracker appears. Look up this socket only,
        // before sending any upstream authentication bytes. Never retain the snapshot.
        static SLOTS: Semaphore = Semaphore::const_new(4);
        let allowed = consent.clone();
        let slot = SLOTS.acquire().await?;
        // An aborted tunnel drops the receiver. A running blocking read may
        // finish but must not initiate any more connection-table requests.
        let (cancel, _guard) = tokio::sync::oneshot::channel::<()>();
        let leaf = tokio::task::spawn_blocking(move || -> Result<Option<String>> {
            let _slot = slot;
            for delay in [0, 100, 250, 500, 900] {
                std::thread::sleep(Duration::from_millis(delay));
                ensure!(
                    !cancel.is_closed() && allowed.load(Ordering::Acquire),
                    "已取消二跳核验"
                );
                ensure!(
                    crate::listeners::owns_loopback(controller_address, pid)?,
                    "VPN 控制器归属已变化，请重新检测"
                );
                let snapshot = client.connections().context("无法读取本机代理的连接状态")?;
                if let Some(result) = socket_route(&snapshot, source, inbound, &endpoint, &exits) {
                    return Ok(result);
                }
            }
            Ok(None)
        })
        .await
        .context("二跳核验任务中断")??;
        let leaf = leaf.filter(|_| consent.load(Ordering::Acquire));
        ensure!(leaf.is_some(), "未确认二级代理经过代理节点，未发送认证信息");
        // Verification stands on its own; only the label shown to the user may be omitted.
        Ok(leaf.as_deref().and_then(node_label).map(str::to_owned))
    }

    async fn connect(
        &self,
        profile: Option<&Profile>,
        target: &Endpoint,
        consent: &Arc<AtomicBool>,
        enhanced: bool,
    ) -> Result<(Tunnel, Duration, bool, Option<String>)> {
        let start = Instant::now();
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
        ensure!(
            !enhanced || (upstream.is_some() && self.controller.is_some()),
            "增强分流需要核验 VPN"
        );
        let verify = upstream.is_some()
            && self.controller.is_some()
            && (enhanced
                || self.verify_always
                || route.is_none()
                || consent.load(Ordering::Acquire));
        if verify {
            ensure!(
                consent.load(Ordering::Acquire),
                "请勾选「允许读连接表核验双跳」，确认 VPN 节点后才能连接二级代理"
            );
        }
        let mut stream = BufReader::new(
            TcpStream::connect(self.address)
                .await
                .context("本机代理连接失败")?,
        );
        ensure!(
            crate::listeners::owns_loopback(self.address, self.pid)?,
            "本机代理端口归属已变化，请重新确认 VPN"
        );
        negotiate(
            &mut stream,
            self.socks5,
            upstream.as_ref().unwrap_or(target),
            None,
        )
        .await
        .context("本机代理未建立隧道")?;
        let mut node = None;
        if let Some(endpoint) = upstream.filter(|_| verify) {
            node = self
                .verify_route(stream.get_ref().local_addr()?, endpoint, consent)
                .await?;
        }
        if let Some(profile) = profile {
            ensure!(!verify || consent.load(Ordering::Acquire), "已撤销双跳核验");
            let auth = (!profile.username.is_empty()).then_some(profile);
            negotiate(&mut stream, profile.socks5, target, auth)
                .await
                .context("二级代理连接失败")?;
        }
        Ok((stream, start.elapsed(), verify, node))
    }

    pub async fn test(&self, profile: &Profile, consent: &Arc<AtomicBool>) -> Result<Duration> {
        let (_, elapsed, _, _) = timeout(
            LIMIT,
            self.connect(
                Some(profile),
                &Endpoint::new("api.openai.com", 443),
                consent,
                false,
            ),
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
) -> Option<Option<String>> {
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
    // mihomo's tracker reports `chains` leaf-first: the dialing adapter creates it with its
    // own name and each enclosing group appends itself (`Chain.Last()` returns `chains[0]`).
    // A selector's `now` can name a group or lag behind; this socket's leaf is the evidence.
    let chain = matched.next()?["chains"].as_array()?;
    let leaf = chain.first().and_then(|v| v.as_str()).unwrap_or_default();
    let proven = matched.next().is_none()
        && exits.iter().any(|name| name == leaf)
        && chain.iter().all(|v| {
            v.as_str().is_some_and(|s| {
                !matches!(
                    s,
                    "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE"
                )
            })
        });
    Some(proven.then(|| leaf.to_owned()))
}

// Node names come from subscriptions. Show only short, printable labels and omit anything
// that looks like a URL, credential, token or invisible formatting; never alter proof.
pub(super) fn node_label(name: &str) -> Option<&str> {
    let name = name.trim();
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    };
    let lower = name.to_ascii_lowercase();
    let ok = !name.is_empty()
        && name.chars().count() <= 48
        && !name.chars().any(invisible)
        && !name.contains([':', '?', '@', '&', '='])
        && !["password", "passwd", "secret", "token", "uuid"]
            .iter()
            .any(|k| lower.contains(k))
        && !name
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '_' | '-'))
            .any(|part| part.len() >= 24)
        && !name
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .any(|part| part.parse::<std::net::Ipv4Addr>().is_ok());
    ok.then_some(name)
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
    ensure!(
        response
            .parse(&bytes)
            .context("HTTP 响应无效，请核对协议和端口")?
            .is_complete(),
        "HTTP 响应不完整"
    );
    match response.code {
        Some(200..=299) => Ok(()),
        Some(407) => bail!("HTTP 代理认证失败"),
        Some(code) => bail!("HTTP 代理拒绝连接（{code}）"),
        None => bail!("HTTP 响应缺少状态码"),
    }
}

async fn header(stream: &mut Tunnel) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(512);
    let mut input = stream.take(16 * 1024);
    while !bytes.ends_with(b"\r\n\r\n") {
        ensure!(input.limit() != 0, "HTTP 头超出 16 KiB 上限");
        if input.read_until(b'\n', &mut bytes).await? == 0 {
            ensure!(
                !bytes.is_empty(),
                "对端未返回 HTTP 数据就断开，请核对协议和端口"
            );
            bail!("对端在 HTTP 头接收完整前断开");
        }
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

fn destination(bytes: &[u8]) -> Result<(&str, u16)> {
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut fields);
    ensure!(
        request.parse(bytes)?.is_complete() && request.method == Some("CONNECT"),
        "仅支持 HTTPS CONNECT"
    );
    let (raw, port) = request
        .path
        .and_then(|path| path.rsplit_once(':'))
        .context("目标缺少端口")?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|&p| p != 0 && p.to_string() == port)
        .context("目标端口无效")?;
    domain_target(raw, port)
}

fn domain_target(raw: &str, port: u16) -> Result<(&str, u16)> {
    ensure!(port != 0, "目标端口无效");
    let host = normalized_domain(raw).context("目标域名无效")?;
    ensure!(
        host.contains('.')
            && host == raw.trim_end_matches('.')
            && !host.to_ascii_lowercase().ends_with(".localhost")
            && matches!(url::Host::parse(host), Ok(url::Host::Domain(_))),
        "仅支持域名"
    );
    // PAC decisions may be cached by host. Only allow non-443 passthrough
    // for the same AI names the script directs here, never as a general proxy.
    ensure!(
        port == 443 || (find_service(host).is_some() && !is_download(host)),
        "仅支持 AI 域名的备用端口"
    );
    Ok((host, port))
}

pub struct Hit {
    pub enhanced: bool,
    pub service: &'static str,
    pub target: Target,
    pub download: bool,
    pub verified: bool,
    /// Leaf node mihomo reported for this exact socket. Some only when `verified`.
    pub verified_node: Option<String>,
    pub port: Option<u16>,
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
    async fn open(&self, host: &str, port: u16) -> Result<(Tunnel, bool)> {
        let vpn = self.vpn.as_ref().context("等待本机代理")?;
        // The 443 overlay never supplies an ISP account on another port.
        let service = find_service(host).filter(|_| port == 443);
        let destination = Endpoint::new(host, port);
        let requested = self.routes.route(service.map(|s| s.id), host);
        let route = vpn.route(host, requested, self.routes.enhanced);
        let enhanced = route.as_ref().is_ok_and(|(_, _, e)| *e);
        let (port, target) = route.as_ref().map_or((None, requested), |(hop, t, _)| {
            (Some(hop.address.port()), *t)
        });
        let opened = async {
            let (hop, _, _) = route?;
            let profile = match target {
                Target::LocalDefault => None,
                _ => Some(self.routes.profiles.get(&target).context("线路未保存")?),
            };
            timeout(
                LIMIT,
                hop.connect(profile, &destination, &self.consent, enhanced),
            )
            .await
            .context("隧道超时")?
        }
        .await;
        if let Some(service) = service {
            self.latest.send_replace(Some(Hit {
                enhanced,
                service: service.label,
                target,
                download: is_download(host),
                verified: opened.as_ref().is_ok_and(|(_, _, verified, _)| *verified),
                verified_node: opened
                    .as_ref()
                    .ok()
                    .filter(|(_, _, verified, _)| *verified)
                    .and_then(|(_, _, _, node)| node.clone()),
                port,
                when: Instant::now(),
                elapsed: opened
                    .as_ref()
                    .map(|(_, elapsed, _, _)| *elapsed)
                    .map_err(|e| format!("{e:#}")),
            }));
        }
        let (stream, _, verified, _) = opened?;
        Ok((stream, verified))
    }
}

async fn socks_target(client: &mut Tunnel) -> Result<(String, u16)> {
    ensure!(client.read_u8().await? == 5, "不支持的协议");
    let mut methods = vec![0; client.read_u8().await? as usize];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        client.write_all(&[5, 255]).await?;
        bail!("仅支持本机免认证 SOCKS5");
    }
    client.write_all(&[5, 0]).await?;
    let mut request = [0; 4];
    client.read_exact(&mut request).await?;
    // A locally resolved IP loses the hostname required by the AI rules.
    if request != [5, 1, 0, 3] {
        let code = if request[1] == 1 { 8 } else { 7 };
        client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        bail!("仅支持 SOCKS5 域名 CONNECT");
    }
    let mut name = vec![0; client.read_u8().await? as usize];
    client.read_exact(&mut name).await?;
    let (host, port) = domain_target(std::str::from_utf8(&name)?, client.read_u16().await?)?;
    Ok((host.to_owned(), port))
}

async fn serve(socket: TcpStream, plan: watch::Receiver<Plan>, mixed: bool) -> Result<()> {
    let mut client = BufReader::new(socket);
    let socks = mixed && timeout(LIMIT, client.fill_buf()).await??.first() == Some(&5);
    let (host, port) = if socks {
        timeout(LIMIT, socks_target(&mut client)).await??
    } else {
        let bytes = timeout(LIMIT, header(&mut client)).await??;
        let Ok((host, port)) = destination(&bytes) else {
            client
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await?;
            return Ok(());
        };
        (host.to_owned(), port)
    };
    let current = plan.borrow().clone();
    drop(plan);
    let opened = current.open(&host, port).await;
    drop(current);
    let reply: &[u8] = match (socks, opened.is_ok()) {
        (true, true) => &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0],
        (true, false) => &[5, 1, 0, 1, 0, 0, 0, 0, 0, 0],
        (false, true) => b"HTTP/1.1 200 Connection Established\r\n\r\n",
        (false, false) => b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n",
    };
    client.write_all(reply).await?;
    let Ok((mut upstream, _)) = opened else {
        return Ok(());
    };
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
        Ok(Self::listen(
            runtime,
            listener,
            Plan {
                consent,
                routes,
                vpn,
                latest: watch::channel(None).0,
            },
        ))
    }

    fn listen(runtime: &Runtime, listener: TcpListener, initial: Plan) -> Self {
        Self::spawn(runtime, listener, watch::channel(initial).0, false)
    }

    pub(super) fn reserve(&self, runtime: &Runtime, port: u16) -> Result<TcpListener> {
        {
            let plan = self.plan.borrow();
            let vpn = plan.vpn.as_ref().context("未检测到本机 VPN")?;
            ensure!(
                matches!(vpn.uplink, Ok(None))
                    && vpn.local.address.port() != port
                    && vpn.local.controller.is_some()
                    && plan.consent.load(Ordering::Acquire),
                "兼容入口需要独立、可核验的 VPN"
            );
        }
        runtime
            .block_on(TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)))
            .context("兼容端口不可用，请保留现有代理")
    }

    pub(super) fn compatibility(&self, runtime: &Runtime, listener: TcpListener) -> Self {
        Self::spawn(runtime, listener, self.plan.clone(), true)
    }

    fn spawn(
        runtime: &Runtime,
        listener: TcpListener,
        plan: watch::Sender<Plan>,
        mixed: bool,
    ) -> Self {
        let receiver = plan.subscribe();
        let task = runtime.spawn(async move {
            // Ending a trial must close its established tunnels as well as the listener.
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((socket, _)) = listener.accept().await {
                while connections.try_join_next().is_some() {}
                if connections.len() >= 128 {
                    continue;
                }
                let plan = receiver.clone();
                connections.spawn(serve(socket, plan, mixed));
            }
        });
        Self { plan, task }
    }

    pub fn running(&self) -> bool {
        !self.task.is_finished()
    }

    pub fn update(&self, routes: Arc<Routes>, vpn: Option<Vpn>, consent: Arc<AtomicBool>) {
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

    pub(super) fn check_chatgpt(&self) -> impl std::future::Future<Output = Result<()>> + use<> {
        let mut plan = self.plan.borrow().clone();
        async move {
            let vpn = plan.vpn.as_mut().context("缺少 VPN")?;
            vpn.local.verify_always = true;
            ensure!(
                vpn.first()?.controller.is_some() && plan.consent.load(Ordering::Acquire),
                "请先允许核验双跳"
            );
            let target = plan.routes.selected("openai");
            ensure!(
                target != Target::LocalDefault,
                "请先为 OpenAI 选择 ISP 或住宅"
            );
            // Both domains must be eligible before either tunnel is opened.
            for host in CHECK_HOSTS {
                ensure!(
                    vpn.route(host, target, plan.routes.enhanced)
                        .with_context(|| host)?
                        .1
                        == target,
                    "{host} 由 VPN 直连，无法验证双跳"
                );
            }
            for [host, label] in [
                [CHECK_HOSTS[0], "网页隧道失败"],
                [CHECK_HOSTS[1], "网页隧道已建立，API 隧道失败"],
            ] {
                let (_, verified) = plan
                    .open(host, 443)
                    .await
                    .with_context(|| format!("{label}（{host}）"))?;
                ensure!(verified, "{host} 未核验 VPN 节点");
            }
            Ok(())
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// An explicit, short-lived preview of routing with the old entry removed.
/// No system settings, Edge profiles or listeners are shared with the regular entry.
pub(super) struct Trial {
    pub relay: Relay,
    pub address: SocketAddr,
    check: Option<tokio::task::JoinHandle<Result<()>>>,
    pub result: Option<Result<()>>,
}

impl Trial {
    pub fn policy(&self, host: &str, enhanced: bool) -> Option<RuleDisposition> {
        let plan = self.relay.plan.borrow();
        plan.vpn.as_ref()?.decision(host, enhanced).ok()?.1
    }

    pub fn start(runtime: &Runtime, current: &Relay) -> Result<Self> {
        let mut plan = current.plan.borrow().clone();
        ensure!(plan.consent.load(Ordering::Acquire), "请先允许核验双跳");
        let front = plan
            .vpn
            .take()
            .and_then(|v| v.uplink.ok().flatten())
            .filter(|h| {
                h.controller.is_some() && !h.exits.is_empty() && h.verify_always && h.rules.known()
            })
            .context("未确认独立的前置 VPN")?;
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
        let address = listener.local_addr()?;
        plan.vpn = Some(Vpn {
            local: front,
            uplink: Ok(None),
        });
        plan.latest = watch::channel(None).0;
        let relay = Relay::listen(runtime, listener, plan);
        Ok(Self {
            relay,
            address,
            check: None,
            result: None,
        })
    }

    pub fn test_chatgpt(&mut self, runtime: &Runtime) {
        if self.check.is_none() {
            self.result = None;
            self.check = Some(runtime.spawn(self.relay.check_chatgpt()));
        }
    }

    pub fn testing(&mut self, runtime: &Runtime) -> bool {
        if self.check.as_ref().is_some_and(|task| task.is_finished()) {
            self.result = self.check.take().map(|task| {
                runtime
                    .block_on(task)
                    .context("试用检测中断")
                    .and_then(|r| r)
            });
        }
        self.check.is_some()
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if let Some(task) = &self.check {
            task.abort();
        }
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
    use crate::listeners::Listener;

    fn vpn(address: SocketAddr, socks5: bool) -> Vpn {
        Vpn {
            local: Hop {
                verify_always: false,
                address,
                pid: std::process::id(),
                socks5,
                controller: None,
                exits: Arc::new([]),
                rules: Policy::default(),
            },
            uplink: Ok(None),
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
    fn ordinary_vpn_needs_no_old_profile_and_stays_pinned_to_its_owner() {
        let listener = Listener {
            address: "127.0.0.1".into(),
            port: 43210,
            pid: 99333,
            process: Some("OtherVpn.exe".into()),
            executable: None,
            proxy_process: false,
        };
        let mut report = DiscoveryReport {
            listeners: vec![listener.clone()],
            ..Default::default()
        };
        assert!(Vpn::discover(&report, None, None).is_none());
        report.system_proxy.enabled = true;
        report.system_proxy.endpoint = Some(Endpoint::local(listener.port));
        report.system_proxy.protocol = Some(ProxyProtocol::Http);
        assert_eq!(
            super::super::windows_http_port(&report),
            Some(listener.port)
        );
        report.system_proxy.protocol = None;
        assert_eq!(super::super::windows_http_port(&report), None);
        report.system_proxy = Default::default();
        for socks in [false, true] {
            let vpn = Vpn::manual(&report, listener.port, socks).unwrap();
            assert!(super::super::system::Session::eligible(&vpn.local));
            assert_eq!(vpn.first().unwrap().socks5, socks);
            assert!(vpn.local.controller.is_none() && matches!(vpn.uplink, Ok(None)));
            assert_eq!(vpn.policy("chatgpt.com"), None);
            assert_eq!(
                vpn.route("chatgpt.com", Target::Isp, false).unwrap().1,
                Target::Isp
            );
        }
        let mut page = super::super::Page {
            manual: Some(Vpn::manual(&report, listener.port, true).unwrap()),
            ..Default::default()
        };
        page.discover(Some(&report), None, None);
        assert!(page.vpn.is_some());
        report.listeners[0].pid += 1;
        page.discover(Some(&report), None, None);
        assert!(page.vpn.is_none());
        report.listeners.push(listener.clone());
        assert!(Vpn::manual(&report, listener.port, true).is_err());
        report.listeners.clear();
        assert!(Vpn::manual(&report, listener.port, true).is_err());
        report.listeners.push(Listener {
            pid: std::process::id(),
            ..listener
        });
        assert!(Vpn::manual(&report, 43210, true).is_err());
    }

    #[test]
    fn replaced_vpn_listener_receives_no_handshake_between_scans() {
        runtime().unwrap().block_on(async {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut old = vpn(server.local_addr().unwrap(), false);
            old.local.pid += 1;
            for linked in [false, true] {
                old.local.controller = linked.then(|| ControllerInfo {
                    endpoint: Endpoint::local(api.local_addr().unwrap().port()),
                    secret: None,
                    version: None,
                });
                let err = old
                    .test(&profile(false), &Arc::new(AtomicBool::new(true)))
                    .await
                    .unwrap_err();
                assert!(err.to_string().contains("归属"));
                let mut peer = server.accept().await.unwrap().0;
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            }
            let err = old
                .local
                .verify_route(
                    server.local_addr().unwrap(),
                    Endpoint::new("isp.example", 12345),
                    &Arc::new(AtomicBool::new(true)),
                )
                .await
                .unwrap_err();
            assert!(err.to_string().contains("控制器归属"));
            assert!(timeout(Duration::from_millis(50), api.accept())
                .await
                .is_err());
        });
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
        assert!(Vpn::manual(&report, 7890, false).is_err());
        assert!(Vpn::manual(&report, 9090, false).is_err());
        let discovered = Vpn::discover(&report, Some(&inventory), None).unwrap();
        assert!(discovered.local.controller.is_some());
        let mut page = super::super::Page::default();
        page.discover(Some(&report), Some(&inventory), None);
        page.verification.store(true, Ordering::Release);
        let mut offline = report.clone();
        offline.controllers.clear();
        offline.system_proxy.enabled = true;
        offline.system_proxy.endpoint = offline.selected_proxy.clone();
        page.discover(Some(&offline), None, None);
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
        assert!(Vpn::discover(&report, Some(&inventory), None).is_none());
        inventory.mode = "global".into();
        for (selected, allowed) in [
            ("PROXY", true),
            ("DIRECT", false),
            ("REJECT", false),
            ("missing", false),
        ] {
            inventory.definitions =
                crate::routing::definitions_from_proxies(&serde_json::json!({"proxies":{
                    "GLOBAL":{"type":"Selector", "now":selected, "all":["PROXY","DIRECT","REJECT"]},
                    "PROXY":{"type":"Http"}
                }}));
            for tun in [Some(true), Some(false), None] {
                inventory.tun_enabled = tun;
                let active = Vpn::discover(&report, Some(&inventory), None);
                assert_eq!(active.is_some(), allowed);
                if let Some(vpn) = active {
                    assert_eq!(vpn.policy("www.openai.com"), Some(RuleDisposition::Proxy));
                }
            }
        }
        inventory.mode = "rule".into();
        report.selected_protocol = None;
        assert!(Vpn::discover(&report, Some(&inventory), None).is_none());
        report.selected_protocol = Some(ProxyProtocol::Socks5);
        report.controllers.clear();
        assert!(Vpn::discover(&report, Some(&inventory), None).is_none());
        report.system_proxy.enabled = true;
        report.system_proxy.endpoint = report.selected_proxy.clone();
        let system_only = Vpn::discover(&report, Some(&inventory), None).unwrap();
        assert!(system_only.local.socks5);
        assert!(system_only.local.controller.is_none());
        report.listeners.push(Listener { pid: 234, ..proxy });
        assert!(Vpn::discover(&report, Some(&inventory), None).is_none());
    }

    fn linked_fixture(
        base: u16,
        front: u16,
        api: u16,
    ) -> (
        DiscoveryReport,
        RuntimeRoutingSnapshot,
        RuntimeRoutingSnapshot,
    ) {
        use crate::routing::{config_snapshot, definitions_from_proxies, RoutingRulesSnapshot};
        use serde_json::json;
        let cfg = serde_yaml::from_str(&format!(
            r#"
proxies:
  - {{name: saved, type: socks5, server: exit.example, port: 1111, dialer-proxy: first}}
  - {{name: local, type: http, server: 127.0.0.1, port: {front}}}
proxy-groups:
  - {{name: first, type: select, proxies: [local, DIRECT]}}
"#
        ))
        .unwrap();
        let report = DiscoveryReport {
            listeners: [(base, 123), (9090, 123), (front, 456), (api, 456)]
                .into_iter()
                .map(|(port, pid)| Listener {
                    address: "127.0.0.1".into(),
                    port,
                    pid,
                    process: None,
                    executable: None,
                    proxy_process: true,
                })
                .collect(),
            controllers: [9090, api]
                .into_iter()
                .map(|port| ControllerInfo {
                    endpoint: Endpoint::local(port),
                    secret: None,
                    version: None,
                })
                .collect(),
            configured_controller: Some(Endpoint::local(9090)),
            selected_proxy: Some(Endpoint::local(base)),
            selected_protocol: Some(ProxyProtocol::Http),
            config_routing: config_snapshot(&cfg),
            ..Default::default()
        };
        let primary = RuntimeRoutingSnapshot {
            mode: "rule".into(),
            controller: report.configured_controller.clone(),
            definitions: definitions_from_proxies(&json!({"proxies":{
                "saved":{"type":"Socks5"}, "local":{"type":"Http"},
                "first":{"type":"Selector","now":"local","all":["local","DIRECT"]}
            }})),
            rules: RoutingRulesSnapshot::from_api(&json!({"rules":[
                {"type":"Domain","payload":"direct.openai.com","proxy":"DIRECT"},
                {"type":"Domain","payload":"blocked.openai.com","proxy":"REJECT"},
                {"type":"Match","proxy":"saved"}
            ]})),
            ..Default::default()
        };
        let upstream = RuntimeRoutingSnapshot {
            mode: "rule".into(),
            controller: Some(Endpoint::local(api)),
            proxies_available: true,
            inbounds: [(front, "DEFAULT-MIXED")].into(),
            definitions: definitions_from_proxies(
                &json!({"proxies":{"vpn-node":{"type":"AnyTLS"}}}),
            ),
            rules: RoutingRulesSnapshot::from_api(&json!({"rules":[
                {"type":"Domain","payload":"deny.openai.com","proxy":"REJECT"},
                {"type":"Domain","payload":"original.openai.com","proxy":"DIRECT"},
                {"type":"DomainSuffix","payload":"chatgpt.com","proxy":"vpn-node"},
                {"type":"DomainSuffix","payload":"gemini.google.com","proxy":"vpn-node"},
                {"type":"Domain","payload":"isp.example","proxy":"vpn-node"},
                {"type":"RuleSet","payload":"opaque","proxy":"DIRECT"}
            ]})),
            ..Default::default()
        };
        (report, primary, upstream)
    }

    #[test]
    fn standalone_vpn_ignores_a_retired_trays_dialer_only_with_a_verified_owner() {
        let (mut report, _, mut front) = linked_fixture(7891, 7890, 9092);
        report.system_proxy.enabled = true;
        report.system_proxy.endpoint = Some(Endpoint::local(7890));
        report.system_proxy.protocol = Some(ProxyProtocol::Http);
        report.proxy_candidates = [7891, 7890]
            .map(|port| crate::discovery::Candidate {
                endpoint: Endpoint::local(port),
                protocol: Some(ProxyProtocol::Http),
                protocol_source: None,
                score: i32::from(port),
                reasons: Vec::new(),
                tcp_ok: true,
            })
            .into();
        report.select_proxy();
        assert_eq!(report.selected_proxy, report.system_proxy.endpoint);
        assert_eq!(
            report.primary_controller().unwrap().endpoint,
            Endpoint::local(9092)
        );
        assert!(Vpn::discover(&report, Some(&front), None)
            .unwrap()
            .route("chatgpt.com", Target::Isp, false)
            .is_ok());
        report.listeners.retain(|l| l.pid != 123);
        report.controllers.remove(0);
        report.proxy_candidates[0].tcp_ok = false;
        report.select_proxy();
        let discover =
            |r: &DiscoveryReport, rt: &RuntimeRoutingSnapshot| Vpn::discover(r, Some(rt), None);
        let vpn = discover(&report, &front).unwrap();
        assert!(matches!(vpn.uplink, Ok(None)));
        assert!(vpn.local.needs_consent(&profile(false)));
        let (hop, line, _) = vpn.route("chatgpt.com", Target::Isp, false).unwrap();
        assert_eq!((hop.address.port(), line), (7890, Target::Isp));
        assert_eq!(
            vpn.route("original.openai.com", Target::Isp, false)
                .unwrap()
                .1,
            Target::LocalDefault
        );
        assert!(vpn.route("deny.openai.com", Target::Isp, false).is_err());

        let blocked = |r: &DiscoveryReport, rt: &RuntimeRoutingSnapshot| {
            assert!(
                discover(r, rt).is_none_or(|v| v.route("chatgpt.com", Target::Isp, false).is_err())
            );
        };
        front.inbounds.insert(7890, "DEFAULT-SOCKS");
        blocked(&report, &front);
        front.inbounds.insert(7890, "DEFAULT-MIXED");
        report.system_proxy.endpoint = Some(Endpoint::local(7891));
        blocked(&report, &front);
        report.system_proxy.endpoint = report.selected_proxy.clone();
        report.controllers.clear();
        blocked(&report, &front);
    }

    #[test]
    fn only_the_declared_active_vpn_can_carry_the_second_hop() {
        let (mut report, mut primary, mut front) = linked_fixture(7891, 7890, 9092);
        let check = |report: &DiscoveryReport,
                     primary: &RuntimeRoutingSnapshot,
                     front: Option<&RuntimeRoutingSnapshot>| {
            let vpn = Vpn::discover(report, Some(primary), front).unwrap();
            assert!(vpn.route("chatgpt.com", Target::Isp, false).is_err());
            assert_eq!(
                vpn.route("chatgpt.com", Target::LocalDefault, false)
                    .unwrap()
                    .0
                    .address
                    .port(),
                7891
            );
        };
        let vpn = Vpn::discover(&report, Some(&primary), Some(&front)).unwrap();
        for (domain, port, target) in [
            ("direct.openai.com", 7891, Target::LocalDefault),
            ("original.openai.com", 7890, Target::LocalDefault),
            ("chatgpt.com", 7890, Target::Isp),
        ] {
            let (hop, chosen, _) = vpn.route(domain, Target::Isp, false).unwrap();
            assert_eq!((hop.address.port(), chosen), (port, target));
        }
        for domain in [
            "blocked.openai.com",
            "deny.openai.com",
            "unknown.openai.com",
        ] {
            assert!(vpn.route(domain, Target::Residential, false).is_err());
        }
        let mut page = super::super::Page::default();
        page.discover(Some(&report), Some(&primary), Some(&front));
        let previous = page.verification.clone();
        previous.store(true, Ordering::Release);
        page.discover(Some(&report), Some(&primary), None);
        assert!(!previous.load(Ordering::Acquire));
        page.discover(Some(&report), Some(&primary), Some(&front));
        assert!(!page.verification.load(Ordering::Acquire));
        assert!(!Arc::ptr_eq(&previous, &page.verification));
        check(&report, &primary, None);
        front.mode = "direct".into();
        check(&report, &primary, Some(&front));
        front.mode = "rule".into();
        front.inbounds.insert(7890, "DEFAULT-SOCKS");
        check(&report, &primary, Some(&front));
        front.inbounds.insert(7890, "DEFAULT-MIXED");
        report.listeners[3].pid = 999;
        check(&report, &primary, Some(&front));
        report.listeners[3].pid = 456;
        primary
            .definitions
            .iter_mut()
            .find(|d| d.name == "first")
            .unwrap()
            .selected = Some("DIRECT".into());
        check(&report, &primary, Some(&front));
        report.config_routing.proxies[0].dialer_proxy = None;
        assert!(local_dialer(&report).unwrap().is_none());
    }

    #[test]
    fn old_protocol_hint_requires_one_matching_dialer_and_changes_nothing() {
        use super::super::prior_proxy;
        let (report, _, _) = linked_fixture(7891, 7890, 9092);
        let mut nodes = report.config_routing.proxies;
        let mut draft = profile(false);
        assert_eq!(prior_proxy(&draft, &nodes), None);
        draft.host = "EXIT.example".into();
        let before = draft.clone();
        assert_eq!(prior_proxy(&draft, &nodes), Some(("SOCKS5", 1111)));
        assert!(draft == before);
        draft.port = "1111".into();
        assert_eq!(prior_proxy(&draft, &nodes), Some(("SOCKS5", 1111)));
        draft.socks5 = true;
        assert_eq!(prior_proxy(&draft, &nodes), None);
        draft.port = "2222".into();
        assert_eq!(prior_proxy(&draft, &nodes), Some(("SOCKS5", 1111)));
        nodes.push(nodes[0].clone());
        assert_eq!(prior_proxy(&draft, &nodes), None);
        nodes[0].disabled = true;
        nodes[2].dialer_proxy = None;
        assert_eq!(prior_proxy(&draft, &nodes), None);
    }

    async fn verified_connect(
        first: &TcpListener,
        ctl: &TcpListener,
        host: &str,
        socks: bool,
        leaf: &str,
    ) {
        let mut peer = verified_first_hop(first, ctl, leaf).await;
        accept_hop(&mut peer, socks, true, host, 443).await;
    }

    async fn verified_first_hop(first: &TcpListener, ctl: &TcpListener, leaf: &str) -> Tunnel {
        let port = first.local_addr().unwrap().port();
        let (peer, source) = first.accept().await.unwrap();
        let mut peer = BufReader::new(peer);
        accept_hop(&mut peer, false, false, "isp.example", 12345).await;
        let mut api = BufReader::new(ctl.accept().await.unwrap().0);
        assert!(header(&mut api)
            .await
            .unwrap()
            .starts_with(b"GET /connections "));
        let body = serde_json::json!({"connections":[{"metadata":{
            "network":"tcp","sourceIP":"127.0.0.1","sourcePort":source.port().to_string(),
            "destinationPort":"12345","inboundPort":port.to_string(),"host":"isp.example"
        },"chains":[leaf,"AI"]}]})
        .to_string();
        api.write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        peer
    }

    #[test]
    fn enhanced_requires_the_original_tray_and_the_actual_vpn_socket() {
        use crate::routing::RoutingRulesSnapshot;
        use serde_json::json;
        runtime().unwrap().block_on(async {
            let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ctl = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = first.local_addr().unwrap().port();
            let (report, mut primary, mut front) =
                linked_fixture(7891, port, ctl.local_addr().unwrap().port());
            front.rules = RoutingRulesSnapshot::from_api(&json!({"rules":[
                {"type":"Domain","payload":"isp.example","proxy":"vpn-node"},
                {"type":"GeoIP","payload":"private","proxy":"DIRECT"},
                {"type":"Match","proxy":"vpn-node"}
            ]}));
            let linked = Vpn::discover(&report, Some(&primary), Some(&front)).unwrap();
            assert!(linked.route("chatgpt.com", Target::Isp, false).is_err());
            assert!(linked.route("chatgpt.com", Target::Isp, true).unwrap().2);
            assert!(linked
                .route("blocked.openai.com", Target::Isp, true)
                .is_err());
            assert_eq!(
                linked
                    .route("direct.openai.com", Target::Isp, true)
                    .unwrap()
                    .1,
                Target::LocalDefault
            );
            primary.rules = RoutingRulesSnapshot::from_api(&json!({"rules":[
                {"type":"GeoIP","payload":"cn","proxy":"DIRECT"},
                {"type":"Match","proxy":"saved"}
            ]}));
            let unclear = Vpn::discover(&report, Some(&primary), Some(&front)).unwrap();
            assert!(unclear.route("chatgpt.com", Target::Isp, true).is_err());

            let mut local = linked.uplink.unwrap().unwrap();
            local.pid = std::process::id();
            local.verify_always = false;
            assert!(!local.needs_consent(&profile(false)));
            let mut routes = Routes::default();
            routes.put(Target::Isp, profile(false)).unwrap();
            routes.enhanced = true;
            let plan = Plan {
                vpn: Some(Vpn {
                    local,
                    uplink: Ok(None),
                }),
                routes: Arc::new(routes),
                consent: Arc::default(),
                latest: watch::channel(None).0,
            };
            assert!(plan.open("chatgpt.com", 443).await.is_err());
            plan.consent.store(true, Ordering::Release);
            let server = tokio::spawn(async move {
                verified_connect(&first, &ctl, "chatgpt.com", false, "vpn-node").await;
                for (host, port) in [("downloads.chatgpt.com", 443), ("chatgpt.com", 8443)] {
                    let mut peer = BufReader::new(first.accept().await.unwrap().0);
                    accept_hop(&mut peer, false, false, host, port).await;
                }
            });
            assert!(plan.open("chatgpt.com", 443).await.unwrap().1);
            assert!(plan
                .latest
                .borrow()
                .as_ref()
                .is_some_and(|h| h.enhanced && h.verified && h.target == Target::Isp));
            assert!(!plan.open("downloads.chatgpt.com", 443).await.unwrap().1);
            assert!(!plan.open("chatgpt.com", 8443).await.unwrap().1);
            server.await.unwrap();
        });
    }

    #[test]
    fn linked_and_standalone_vpn_verify_before_auth_and_keep_downloads_on_base() {
        let check = |standalone| async move {
            let base = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ctl = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = first.local_addr().unwrap().port();
            let (mut report, primary, mut front) = linked_fixture(
                base.local_addr().unwrap().port(),
                port,
                ctl.local_addr().unwrap().port(),
            );
            // The VPN dashboard shows AI -> vpn-node, but the second socket really leaves via hk-02.
            front.definitions =
                crate::routing::definitions_from_proxies(&serde_json::json!({"proxies":{
                    "vpn-node":{"type":"AnyTLS"}, "hk-02":{"type":"Vmess"},
                    "AI":{"type":"Selector","now":"vpn-node","all":["vpn-node","hk-02"]}
                }}));
            let mut base = Some(base);
            let mut vpn = if standalone {
                base = None;
                report.listeners.retain(|l| l.pid != 123);
                report.controllers.remove(0);
                report.system_proxy.enabled = true;
                report.selected_proxy = Some(Endpoint::local(port));
                report.system_proxy.endpoint = report.selected_proxy.clone();
                Vpn::discover(&report, Some(&front), None)
            } else {
                Vpn::discover(&report, Some(&primary), Some(&front))
            }
            .unwrap();
            vpn.local.pid = std::process::id();
            if let Ok(Some(first)) = &mut vpn.uplink {
                first.pid = std::process::id();
            }
            let mut routes = Routes::default();
            routes.put(Target::Isp, profile(false)).unwrap();
            routes.put(Target::Residential, profile(true)).unwrap();
            routes.select("google-gemini", Target::Residential).unwrap();
            routes.select("anthropic", Target::LocalDefault).unwrap();
            let plan = Plan {
                vpn: Some(vpn),
                routes: Arc::new(routes),
                consent: Arc::default(),
                latest: watch::channel(None).0,
            };
            assert!(plan.open("chatgpt.com", 443).await.is_err());
            plan.consent.store(true, Ordering::Release);
            let server = tokio::spawn(async move {
                for (host, socks, leaf) in [
                    ("chatgpt.com", false, "vpn-node"),
                    ("gemini.google.com", true, "hk-02"),
                ] {
                    verified_connect(&first, &ctl, host, socks, leaf).await;
                }
                let base = base.unwrap_or(first);
                for host in ["desktop-release.openai.com", "claude.ai", "www.google.com"] {
                    let mut peer = BufReader::new(base.accept().await.unwrap().0);
                    accept_hop(&mut peer, false, false, host, 443).await;
                }
            });
            for (domain, expected, leaf) in [
                ("chatgpt.com", Target::Isp, "vpn-node"),
                ("gemini.google.com", Target::Residential, "hk-02"),
            ] {
                plan.open(domain, 443).await.unwrap();
                let hit = plan.latest.borrow();
                let hit = hit.as_ref().unwrap();
                assert_eq!(
                    (
                        hit.port,
                        hit.target,
                        hit.verified,
                        hit.verified_node.as_deref()
                    ),
                    (Some(port), expected, true, Some(leaf))
                );
            }
            for domain in ["desktop-release.openai.com", "claude.ai", "www.google.com"] {
                plan.open(domain, 443).await.unwrap();
                if let Some(hit) = plan.latest.borrow().as_ref() {
                    assert!(!hit.verified && hit.verified_node.is_none());
                }
            }
            server.await.unwrap();
            assert!(plan.open("chatgpt.com", 443).await.is_err());
            let hit = plan.latest.borrow();
            let hit = hit.as_ref().unwrap();
            assert!(hit.elapsed.is_err() && !hit.verified && hit.verified_node.is_none());
        };
        runtime().unwrap().block_on(async {
            for standalone in [false, true] {
                timeout(Duration::from_secs(6), check(standalone))
                    .await
                    .unwrap();
            }
        });
    }

    #[test]
    fn migration_prechecks_rechecks_rolls_back_and_reauthorizes_restarted_vpn() {
        use super::super::{system::Session, Page};
        use crate::routing::RoutingRulesSnapshot;
        let ctx = eframe::egui::Context::default();
        for failure in [Some("pre"), Some("post"), Some("revoke"), None] {
            let mut page = Page::default();
            let rt = runtime().unwrap();
            let bind = || rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
            let (entry, vpn, ctl) = (bind(), bind(), bind());
            let port = vpn.local_addr().unwrap().port();
            let (mut report, _, mut front) =
                linked_fixture(7891, port, ctl.local_addr().unwrap().port());
            report.listeners.retain(|l| l.pid != 123);
            report.controllers.remove(0);
            report.system_proxy.enabled = true;
            report.selected_proxy = Some(Endpoint::local(port));
            report.system_proxy.endpoint = report.selected_proxy.clone();
            if failure != Some("pre") {
                front.rules = RoutingRulesSnapshot::from_api(
                    &serde_json::json!({"rules":[{"type":"Match","proxy":"vpn-node"}]}),
                );
            }
            page.discover(Some(&report), Some(&front), None);
            page.runtime = Some(rt);
            page.vpn.as_mut().unwrap().local.pid = std::process::id();
            let hop = page.vpn.as_ref().unwrap().local.clone();
            Arc::make_mut(&mut page.saved)
                .put(Target::Isp, profile(false))
                .unwrap();
            page.relay = Some(Relay::listen(
                page.runtime.as_ref().unwrap(),
                entry,
                Plan {
                    vpn: page.vpn.clone(),
                    routes: page.saved.clone(),
                    consent: page.verification.clone(),
                    latest: watch::channel(None).0,
                },
            ));
            assert!(page.begin_migration(false).is_err());
            page.set_verification(true);
            page.begin_migration(false).unwrap();
            assert!(Session::preview(&hop).unwrap().direct());
            let server = page.runtime.as_ref().unwrap().spawn(async move {
                for _ in 0..match failure {
                    Some("pre") => 0,
                    Some(_) => 1,
                    None => 2,
                } {
                    for host in ["chatgpt.com", "api.openai.com"] {
                        verified_connect(&vpn, &ctl, host, false, "vpn-node").await;
                    }
                }
                if failure == Some("post") {
                    drop(vpn.accept().await.unwrap());
                }
                // Keep the simulated VPN listening through the activation ownership check.
                vpn
            });
            let start = Instant::now();
            let mut applied = false;
            while page.pending.is_some() {
                assert!(start.elapsed() < Duration::from_secs(8));
                page.poll_migration(&ctx);
                if let Some(session) = &page.session {
                    assert!(session.current().unwrap());
                    applied = true;
                    if failure == Some("revoke") {
                        page.set_verification(false);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                applied,
                failure != Some("pre"),
                "{failure:?} {:?}",
                page.system_note
            );
            assert_eq!(
                page.session.is_some(),
                failure.is_none(),
                "{failure:?} {:?}",
                page.system_note
            );
            if failure.is_none() {
                let relay = page.relay.as_ref().unwrap();
                assert!(
                    relay
                        .plan
                        .borrow()
                        .vpn
                        .as_ref()
                        .unwrap()
                        .local
                        .verify_always
                );
                let old = page.verification.clone();
                page.discover(Some(&report), None, None);
                assert!(!old.load(Ordering::Acquire));
                assert!(page.session.is_some() && page.forward_vpn().is_none());
                for listener in &mut report.listeners {
                    listener.pid += 1;
                }
                page.discover(Some(&report), Some(&front), None);
                assert!(page.vpn.is_some() && page.forward_vpn().is_none());
                page.set_verification(true);
                assert!(page.forward_vpn().is_some());
                page.disconnect().unwrap();
            }
            assert!(page.guard.is_none() && Session::preview(&hop).unwrap().direct());
            assert!(server.is_finished());
            page.runtime.as_ref().unwrap().block_on(server).unwrap();
        }
    }

    #[test]
    fn mixed_entry_shares_rules_refuses_udp_and_releases_only_its_listener() {
        let rt = runtime().unwrap();
        let bind = || rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let (base, ctl, entry, busy) = (bind(), bind(), bind(), bind());
        let port = base.local_addr().unwrap().port();
        let (_, _, front) = linked_fixture(7891, port, ctl.local_addr().unwrap().port());
        let mut local = vpn(base.local_addr().unwrap(), false);
        local.local.controller = Some(ControllerInfo {
            endpoint: front.controller.clone().unwrap(),
            secret: None,
            version: None,
        });
        local.local.rules = Policy::compile(&DiscoveryReport::default(), &front, port);
        local.local.exits = exits(&front);
        let token = Arc::new(AtomicBool::new(true));
        let mut routes = Routes::default();
        routes.put(Target::Isp, profile(false)).unwrap();
        let relay = Relay::listen(
            &rt,
            entry,
            Plan {
                consent: token.clone(),
                vpn: Some(local.clone()),
                routes: Arc::new(routes.clone()),
                latest: watch::channel(None).0,
            },
        );
        assert!(relay.reserve(&rt, port).is_err());
        assert!(relay
            .reserve(&rt, busy.local_addr().unwrap().port())
            .is_err());
        let socket = relay.reserve(&rt, 0).unwrap();
        let address = socket.local_addr().unwrap();
        let mixed = relay.compatibility(&rt, socket);
        rt.block_on(async {
            timeout(Duration::from_secs(8), async {
                for (socks, isp) in [(true, true), (false, false)] {
                    let app = tokio::spawn(async move {
                        let mut client = BufReader::new(TcpStream::connect(address).await.unwrap());
                        negotiate(&mut client, socks, &Endpoint::new("chatgpt.com", 443), None)
                            .await
                            .unwrap();
                    });
                    if isp {
                        verified_connect(&base, &ctl, "chatgpt.com", false, "vpn-node").await;
                    } else {
                        let mut peer = BufReader::new(base.accept().await.unwrap().0);
                        accept_hop(&mut peer, false, false, "chatgpt.com", 443).await;
                    }
                    app.await.unwrap();
                    relay.with_hit(|hit| assert_eq!(hit.unwrap().verified, isp));
                    routes.select("openai", Target::LocalDefault).unwrap();
                    relay.update(Arc::new(routes.clone()), Some(local.clone()), token.clone());
                }
                for (command, kind, code) in [(3, 3, 7), (2, 3, 7), (1, 1, 8), (1, 4, 8)] {
                    let mut client = BufReader::new(TcpStream::connect(address).await.unwrap());
                    client
                        .write_all(&[5, 1, 0, 5, command, 0, kind])
                        .await
                        .unwrap();
                    expect_bytes(&mut client, &[5, 0, 5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                }
                relay.update(Arc::new(routes), None, token);
                let mut client = BufReader::new(TcpStream::connect(address).await.unwrap());
                assert!(
                    negotiate(&mut client, true, &Endpoint::new("chatgpt.com", 443), None)
                        .await
                        .is_err()
                );
                drop(mixed);
                while TcpListener::bind(address).await.is_err() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(relay.running());
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn trial_screen_fits_and_revocation_retires_only_the_trial() {
        use super::super::{design, AppData, Page};
        use eframe::egui::{self, accesskit::Role};
        let ctx = egui::Context::default();
        design::apply(&ctx);
        ctx.enable_accesskit();
        let (report, primary, front) = linked_fixture(7891, 7890, 9092);
        let mut page = Page::default();
        page.discover(Some(&report), Some(&primary), Some(&front));
        Arc::make_mut(&mut page.saved)
            .put(Target::Isp, profile(false))
            .unwrap();
        page.set_verification(true);
        let rt = page.runtime().unwrap();
        let socket = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        page.relay = Some(Relay::listen(
            page.runtime.as_ref().unwrap(),
            socket,
            Plan {
                consent: page.verification.clone(),
                vpn: page.vpn.clone(),
                routes: page.saved.clone(),
                latest: watch::channel(None).0,
            },
        ));
        page.set_enhanced(true);
        assert!(page.enhanced());
        let saved = serde_json::to_vec(page.saved.as_ref()).unwrap();
        assert!(!serde_json::from_slice::<Routes>(&saved).unwrap().enhanced);
        let retired = page.verification.clone();
        page.set_enhanced(false);
        assert!(!retired.load(Ordering::Acquire));
        assert!(page.verification.load(Ordering::Acquire));
        page.set_enhanced(true);
        let screen = |page: &mut Page| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(696.0, 650.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    assert!(page
                        .render(
                            ui,
                            &AppData {
                                discovery: Some(report.clone()),
                                ..Default::default()
                            }
                        )
                        .is_none());
                    let bounds = ui.min_rect();
                    assert!(
                        bounds.bottom() <= 650.0 && bounds.right() <= 696.0,
                        "{bounds:?}"
                    );
                },
            );
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .into_iter()
                .filter(|(_, node)| node.role() == Role::Button)
                .filter_map(|(_, node)| node.label().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        assert!(screen(&mut page).iter().any(|s| s == "试用单 VPN"));
        let mut trial =
            Trial::start(page.runtime.as_ref().unwrap(), page.relay.as_ref().unwrap()).unwrap();
        trial.result = Some(Ok(()));
        trial.relay.plan.borrow().latest.send_replace(Some(Hit {
            enhanced: false,
            service: "OpenAI / ChatGPT",
            target: Target::Isp,
            download: false,
            verified: true,
            verified_node: Some("区域节点".repeat(12)),
            port: Some(7890),
            when: Instant::now(),
            elapsed: Ok(Duration::from_millis(120)),
        }));
        page.trial = Some(trial);
        page.refresh_policy();
        assert_eq!(page.policy("direct.openai.com"), None);
        let buttons = screen(&mut page);
        assert!(buttons.iter().any(|s| s == "测 ChatGPT"));
        assert!(buttons.iter().any(|s| s == "打开试用窗口"));
        assert!(!buttons
            .iter()
            .any(|s| s == "打开分流窗口" || s == "系统接入" || s == "复制入口"));
        // The edit controls and old settings hint must fit alongside a trial error.
        page.cards[0].editing = true;
        page.cards[0].draft = profile(false);
        page.cards[0].draft.host = "exit.example".into();
        page.trial.as_mut().unwrap().result = Some(Err(anyhow::anyhow!(
            "网页隧道已建立，API 隧道失败（api.openai.com）: 二级代理连接失败: 对端未返回 HTTP 数据就断开，请核对协议和端口"
        )));
        assert!(screen(&mut page).iter().any(|s| s == "测 ChatGPT"));
        page.cards[0].editing = false;
        let previous = page.verification.clone();
        page.set_verification(false);
        assert!(!page.enhanced());
        page.set_enhanced(true);
        assert!(!page.enhanced());
        page.set_verification(true);
        assert!(!previous.load(Ordering::Acquire));
        assert!(page.trial.is_none());
        assert_eq!(
            page.policy("direct.openai.com"),
            Some(RuleDisposition::Direct)
        );
        let normal = page.relay.as_ref().unwrap();
        assert!(normal.running());
        normal.with_hit(|hit| assert!(hit.is_none()));
        let mut plain = vpn("127.0.0.1:43210".parse().unwrap(), true);
        plain.local.pid = 99333;
        page.vpn = Some(plain);
        page.confirming = Some(Default::default());
        let buttons = screen(&mut page);
        assert!(buttons.iter().any(|s| s == "确认开启"));
        assert!(!buttons.iter().any(|s| s == "试用单 VPN"));
        let token = page.verification.clone();
        page.set_enhanced(true);
        Arc::make_mut(&mut page.saved).remove(Target::Isp);
        page.sync_relay();
        assert!(!token.load(Ordering::Acquire));
        assert!(!page.enhanced() && page.relay.is_none());
        assert!(page.assisted.iter().all(|n| *n == 0));
    }

    #[test]
    fn trial_edge_uses_its_own_profile_and_only_the_front_vpn() {
        use super::super::edge_command;
        let (report, primary, front) = linked_fixture(7891, 7890, 9092);
        let linked = Vpn::discover(&report, Some(&primary), Some(&front)).unwrap();
        let args = |trial: Option<SocketAddr>| {
            edge_command(std::path::Path::new("msedge.exe"), &linked, trial)
                .unwrap()
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let regular = args(None);
        let first = args(Some("127.0.0.1:33001".parse().unwrap()));
        let next = args(Some("127.0.0.1:33002".parse().unwrap()));
        let profile = |args: &[String]| {
            args.iter()
                .find(|s| s.starts_with("--user-data-dir="))
                .unwrap()
                .clone()
        };
        assert_ne!(profile(&first), profile(&regular));
        assert_ne!(profile(&first), profile(&next));
        assert!(regular.contains(&format!(
            "--proxy-server=http=http://127.0.0.1:7891;https=http://{ENTRY}"
        )));
        assert!(first.contains(
            &"--proxy-server=http=http://127.0.0.1:7890;https=http://127.0.0.1:33001".into()
        ));
        assert!(first.iter().any(|a| a == "--inprivate"));
        assert_eq!(first.last().unwrap(), "about:blank");
        assert!(!first
            .iter()
            .any(|s| s.contains(":7891") || s.contains(ENTRY)));
    }

    #[test]
    fn trial_excludes_old_rules_and_revokes_its_own_tunnels_only() {
        use crate::routing::RoutingRulesSnapshot;
        use serde_json::json;
        let rt = runtime().unwrap();
        let bind = || rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let (old, first, ctl, entry) = (bind(), bind(), bind(), bind());
        let address = entry.local_addr().unwrap();
        let port = first.local_addr().unwrap().port();
        let (report, mut primary, mut front) = linked_fixture(
            old.local_addr().unwrap().port(),
            port,
            ctl.local_addr().unwrap().port(),
        );
        primary.rules =
            RoutingRulesSnapshot::from_api(&json!({"rules":[{"type":"Match","proxy":"DIRECT"}]}));
        let routes = {
            let mut r = Routes::default();
            r.put(Target::Isp, profile(false)).unwrap();
            Arc::new(r)
        };
        let consent = Arc::new(AtomicBool::new(false));
        let current = Relay::listen(
            &rt,
            entry,
            Plan {
                consent: consent.clone(),
                routes: routes.clone(),
                latest: watch::channel(None).0,
                vpn: Vpn::discover(&report, Some(&primary), Some(&front)),
            },
        );
        assert!(Trial::start(&rt, &current).is_err());
        consent.store(true, Ordering::Release);
        // The unknown API rule must stop the test before even opening the first tunnel.
        let mut blocked = Trial::start(&rt, &current).unwrap();
        blocked.test_chatgpt(&rt);
        let check = blocked.check.take().unwrap();
        let err = rt.block_on(check).unwrap().unwrap_err();
        assert!(err.to_string().contains("api.openai.com"));
        assert!(!err.to_string().contains("网页隧道已建立"));
        drop(blocked);
        front.rules =
            RoutingRulesSnapshot::from_api(&json!({"rules":[{"type":"Match","proxy":"vpn-node"}]}));
        let mut linked = Vpn::discover(&report, Some(&primary), Some(&front)).unwrap();
        linked.local.pid = std::process::id();
        linked.uplink.as_mut().unwrap().as_mut().unwrap().pid = std::process::id();
        assert_eq!(
            linked.route("chatgpt.com", Target::Isp, false).unwrap().1,
            Target::LocalDefault
        );
        current.update(routes, Some(linked), consent);
        let mut trial = Trial::start(&rt, &current).unwrap();
        assert!(trial.address.ip().is_loopback());
        assert_ne!(trial.address, address);
        trial.test_chatgpt(&rt);
        let check = trial.check.take().unwrap();
        rt.block_on(async {
            timeout(Duration::from_secs(6), async {
                verified_connect(&first, &ctl, CHECK_HOSTS[0], false, "vpn-node").await;
                let mut api = verified_first_hop(&first, &ctl, "vpn-node").await;
                assert!(header(&mut api)
                    .await
                    .unwrap()
                    .starts_with(b"CONNECT api.openai.com:443 "));
                drop(api);
                let error = format!("{:#}", check.await.unwrap().unwrap_err());
                assert!(error.contains("网页隧道已建立，API 隧道失败"), "{error}");
                assert!(error.contains("未返回 HTTP 数据"), "{error}");
                assert!(!error.contains("dXNlcjpwYXNz"));
                let check = tokio::spawn(trial.relay.check_chatgpt());
                for host in CHECK_HOSTS {
                    verified_connect(&first, &ctl, host, false, "vpn-node").await;
                }
                check.await.unwrap().unwrap();
                trial.relay.with_hit(|hit| {
                    let h = hit.unwrap();
                    assert_eq!(
                        (h.port, h.verified_node.as_deref()),
                        (Some(port), Some("vpn-node"))
                    );
                });
                current.with_hit(|hit| assert!(hit.is_none()));
                let download = |addr| async move {
                    let mut client = BufReader::new(TcpStream::connect(addr).await.unwrap());
                    negotiate(
                        &mut client,
                        false,
                        &Endpoint::new("downloads.chatgpt.com", 443),
                        None,
                    )
                    .await
                    .unwrap();
                    client
                };
                let app = tokio::spawn(download(trial.address));
                let mut vpn_side = BufReader::new(first.accept().await.unwrap().0);
                accept_hop(&mut vpn_side, false, false, "downloads.chatgpt.com", 443).await;
                let mut app = app.await.unwrap();
                drop(trial);
                let mut byte = [0];
                assert_eq!(app.read(&mut byte).await.unwrap_or(0), 0);
                assert_eq!(vpn_side.read(&mut byte).await.unwrap_or(0), 0);
                let original = tokio::spawn(download(address));
                let mut peer = BufReader::new(old.accept().await.unwrap().0);
                accept_hop(&mut peer, false, false, "downloads.chatgpt.com", 443).await;
                original.await.unwrap();
            })
            .await
            .unwrap();
        });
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
        assert_eq!(check(vec![item.clone()]), Some(Some("exit".into())));
        assert_eq!(check(vec![item.clone(), item.clone()]), Some(None));
        // Another socket's different leaf never leaks into this one.
        let mut other = item.clone();
        other["metadata"]["sourcePort"] = json!("52002");
        other["chains"] = json!(["spare", "AI"]);
        assert_eq!(check(vec![other, item.clone()]), Some(Some("exit".into())));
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
            assert_eq!(check(vec![wrong]), Some(None));
        }
        // The tracker row may appear before its chain; keep waiting rather than guessing.
        let mut pending = item.clone();
        pending.as_object_mut().unwrap().remove("chains");
        assert_eq!(check(vec![pending]), None);
    }

    #[test]
    fn node_labels_omit_urls_secrets_and_invisible_text() {
        for name in [
            "vpn-node",
            "🇯🇵 东京 01",
            "HK-IPLC-01-x2.0",
            "  US Los Angeles | 1.5x ",
        ] {
            assert_eq!(node_label(name), Some(name.trim()));
        }
        for name in [
            "",
            "   ",
            "vmess://eyJhZGQiOiIxLjIuMy40In0",
            "https://sub.example/api?token=abc",
            "user@relay.example",
            "hk-9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d",
            "node(Ym9ndXNTZWNyZXRWYWx1ZTEyMzQ1Njc4)",
            "sub.example.com/api?k=abc12345",
            "HK 203.0.113.42",
            "美国05:12345",
            "node password hunter2",
            "key=abcdef",
            "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d",
            "Ym9ndXNTZWNyZXRWYWx1ZTEyMzQ1Njc4",
            "evil\u{202E}gnp.exe",
            "line\nbreak",
            "zero\u{200B}width",
            &"长".repeat(49),
        ] {
            assert_eq!(node_label(name), None, "{name:?}");
        }
    }

    #[test]
    fn unsafe_node_name_keeps_verification_but_hides_label() {
        runtime().unwrap().block_on(async {
            for (leaf, shown) in [("hk-02", Some("hk-02")), ("ss://c2VjcmV0QGhvc3Q6MQ", None)] {
                let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let mut hop = vpn(local.local_addr().unwrap(), false).local;
                hop.controller = Some(ControllerInfo {
                    endpoint: Endpoint::local(api.local_addr().unwrap().port()),
                    secret: None,
                    version: None,
                });
                hop.exits = Arc::new(["hk-01".into(), leaf.into()]);
                let allowed = Arc::new(AtomicBool::new(true));
                let server = tokio::spawn(async move {
                    verified_connect(&local, &api, "api.openai.com", false, leaf).await;
                });
                let (_, _, verified, node) = timeout(
                    Duration::from_secs(3),
                    hop.connect(
                        Some(&profile(false)),
                        &Endpoint::new("api.openai.com", 443),
                        &allowed,
                        false,
                    ),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(verified);
                assert_eq!(node.as_deref(), shown);
                server.await.unwrap();
            }
            // Without a controller nothing is verified, so no node is ever claimed.
            let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let hop = vpn(local.local_addr().unwrap(), false).local;
            let server = tokio::spawn(async move {
                let mut peer = BufReader::new(local.accept().await.unwrap().0);
                accept_hop(&mut peer, false, false, "isp.example", 12345).await;
                accept_hop(&mut peer, false, true, "api.openai.com", 443).await;
            });
            let allowed = Arc::new(AtomicBool::new(true));
            let (_, _, verified, node) = hop
                .connect(
                    Some(&profile(false)),
                    &Endpoint::new("api.openai.com", 443),
                    &allowed,
                    false,
                )
                .await
                .unwrap();
            assert!(!verified && node.is_none());
            server.await.unwrap();
        });
    }

    #[test]
    fn unknown_exit_needs_consent_and_direct_never_gets_authentication() {
        runtime().unwrap().block_on(async {
            let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut vpn = vpn(local.local_addr().unwrap(), false).local;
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
                .contains("允许读连接表"));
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
    fn http_tunnel_reports_partial_headers_limits_and_status_separately() {
        runtime().unwrap().block_on(async {
            for (bytes, expected) in [
                (b"HTTP/1.1 200 OK\r\nX: private".to_vec(), "接收完整前断开"),
                (vec![b'x'; 16 * 1024], "16 KiB"),
                (b"private\r\n\r\n".to_vec(), "HTTP 响应无效"),
                (b"HTTP/1.1 407 private\r\n\r\n".to_vec(), "代理认证失败"),
                (b"HTTP/1.1 503 private\r\n\r\n".to_vec(), "503"),
            ] {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let vpn = vpn(listener.local_addr().unwrap(), false);
                let server = tokio::spawn(async move {
                    let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                    accept_hop(&mut peer, false, false, "isp.example", 12345).await;
                    header(&mut peer).await.unwrap();
                    peer.write_all(&bytes).await.unwrap();
                });
                let err = vpn
                    .test(&profile(false), &Arc::default())
                    .await
                    .unwrap_err();
                let message = format!("{err:#}");
                assert!(message.contains(expected), "{message}");
                assert!(!message.contains("private"));
                server.await.unwrap();
            }
        });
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
                for (host, port, expected, fail) in [
                    ("chatgpt.com", 8443, None, false),
                    ("chatgpt.com", 443, Some(Target::Isp), false),
                    (
                        "downloads.openai.com",
                        443,
                        Some(Target::LocalDefault),
                        false,
                    ),
                    ("claude.ai", 443, Some(Target::LocalDefault), false),
                    ("openai.com.example", 443, None, false),
                    ("api.openai.com", 443, Some(Target::Isp), true),
                    ("chatgpt.com", 443, None, true),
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
                    let task =
                        tokio::spawn(serve(entry.accept().await.unwrap().0, rx.clone(), false));
                    client
                        .write_all(format!("CONNECT {host}:{port} HTTP/1.1\r\n\r\nping").as_bytes())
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
                            accept_hop(&mut peer, false, expected == Some(Target::Isp), host, port)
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
            "CONNECT example.org:8443",
            "CONNECT downloads.openai.com:8443",
            "CONNECT openai.com:0",
            "CONNECT openai.com:+443",
            "CONNECT openai.com:65536",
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
