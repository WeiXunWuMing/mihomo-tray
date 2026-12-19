//! Read-only routing and upstream inventory.
//!
//! This module never writes a Mihomo configuration, reloads the core, changes the
//! Windows proxy, or probes remote upstreams. It combines safely parsed local YAML
//! fields with controller snapshots so the UI can distinguish definitions from
//! entries actually loaded by the running core.

use crate::config::MihomoConfig;
use crate::endpoint::{listen_address_matches, parse_proxy_server, Endpoint};
use crate::listeners::Listener;
use crate::system_proxy::SystemProxy;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

pub const VISIBILITY_LIMIT: &str = "只能读取本地 Mihomo 配置、Windows 系统代理绕过项和控制器返回的规则/连接；看不到其他 VPN 的内部路由，也看不到未进入 Mihomo 的直连流量。";
pub const NAME_HINT_NOTICE: &str = "Mihomo 没有 ISP/住宅代理标记。当前仅按名称提示候选；是否确实为 ISP 或住宅出口仍须由你确认，未执行测速或外部 IP 查询。";
const MAX_RULES: usize = 100;
pub(crate) const MAX_CONNECTIONS: usize = 20;
const MAX_UPSTREAM_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleDisposition {
    #[default]
    Proxy,
    Direct,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleEntry {
    pub kind: String,
    pub payload: String,
    pub target: String,
    pub disposition: RuleDisposition,
}

impl RuleEntry {
    pub fn from_config(rule: &str) -> Option<Self> {
        let rule = rule.trim();
        let rule = rule.strip_suffix(",no-resolve").unwrap_or(rule);
        let (kind, rest) = rule.split_once(',')?;
        let kind = kind.trim();
        let rest = rest.trim();
        let (payload, target) = rest
            .rsplit_once(',')
            .map_or(("", rest), |(payload, target)| {
                (payload.trim(), target.trim())
            });
        if kind.is_empty()
            || target.is_empty()
            || (payload.is_empty() && !kind.eq_ignore_ascii_case("MATCH"))
        {
            return None;
        }
        Some(Self::from_parts(
            kind.to_owned(),
            payload.to_owned(),
            target.to_owned(),
        ))
    }

    pub fn from_parts(kind: String, payload: String, target: String) -> Self {
        let kind = kind.trim().to_owned();
        let payload = payload.trim().to_owned();
        let target = target.trim().to_owned();
        let disposition = match target.to_ascii_uppercase().as_str() {
            "DIRECT" => RuleDisposition::Direct,
            "REJECT" | "REJECT-DROP" => RuleDisposition::Reject,
            _ => RuleDisposition::Proxy,
        };
        Self {
            kind,
            payload,
            target,
            disposition,
        }
    }
}

#[derive(Clone, Default, Serialize)]
pub struct UpstreamDefinition {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    // Remote server addresses are useful to the live view but are deliberately
    // excluded from copied diagnostics and serialized discovery reports.
    #[serde(skip)]
    pub endpoint: Option<Endpoint>,
    pub is_group: bool,
    pub disabled: bool,
    pub selected: Option<String>,
    pub member_count: usize,
    /// Loaded member names from `/proxies`, when available. This intentionally
    /// contains no remote endpoints, provider URLs, or other sensitive metadata.
    #[serde(skip)]
    pub members: Vec<String>,
    pub dialer_proxy: Option<String>,
}

impl UpstreamDefinition {
    fn endpoint(server: Option<&str>, port: Option<u16>) -> Option<Endpoint> {
        let server = server?.trim();
        let port = port?;
        if server.is_empty() || server.contains('@') || server.contains("://") {
            return None;
        }
        let address = if server.starts_with('[') && server.ends_with(']') {
            format!("{server}:{port}")
        } else if server.contains(':') {
            format!("[{server}]:{port}")
        } else {
            format!("{server}:{port}")
        };
        parse_proxy_server(&address)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ListenerDefinition {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub port: Option<u16>,
    pub listen: Option<String>,
    pub proxy: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpstreamKind {
    #[default]
    LocalDefault,
    Isp,
    Residential,
}

impl UpstreamKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalDefault => "本机默认代理",
            Self::Isp => "ISP",
            Self::Residential => "住宅代理",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpstreamClassification {
    LocalDiscovery,
    NameHint,
}

impl std::fmt::Debug for UpstreamDefinition {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UpstreamDefinition")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("is_group", &self.is_group)
            .field("disabled", &self.disabled)
            .field("selected", &self.selected)
            .field("member_count", &self.member_count)
            .field("dialer_proxy", &self.dialer_proxy)
            .field("endpoint", &self.endpoint.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}
#[derive(Clone, Serialize)]
pub struct UpstreamOption {
    pub kind: UpstreamKind,
    pub classification: UpstreamClassification,
    pub name: String,
    /// Actual Mihomo outbound name. The display name of LocalDefault is not a
    /// Mihomo rule target, so planners must use this field instead. `None`
    /// means the local endpoint was observed but no loaded final-`MATCH`
    /// outbound could be verified.
    #[serde(skip)]
    pub target: Option<String>,
    #[serde(skip)]
    pub endpoint: Option<Endpoint>,
    pub detail: String,
}

impl std::fmt::Debug for UpstreamOption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UpstreamOption")
            .field("kind", &self.kind)
            .field("classification", &self.classification)
            .field("name", &self.name)
            .field("target", &self.target)
            .field("endpoint", &self.endpoint.as_ref().map(|_| "[REDACTED]"))
            .field("detail", &self.detail)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UnavailableUpstream {
    pub kind: UpstreamKind,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ConfigRoutingSnapshot {
    #[cfg(all(windows, feature = "gui"))]
    #[serde(skip)]
    pub(crate) local_mrs: BTreeSet<String>,
    #[serde(skip)]
    pub site_names: BTreeMap<usize, String>,
    #[cfg(all(windows, feature = "gui"))]
    #[serde(skip)]
    pub(crate) sites: BTreeMap<String, Arc<crate::gui::GeoSite>>,
    /// /rules omits no-resolve. Only trust hints at the same index with the same rule.
    #[serde(skip)]
    pub no_resolve: BTreeMap<usize, RuleEntry>,
    pub mode: String,
    /// Local proxy/listener endpoints declared by this configuration. They link
    /// an observed endpoint to the controller without guessing by name. Wildcard
    /// addresses are retained; non-local endpoints never become probe targets.
    #[serde(skip)]
    pub listen_endpoints: Vec<Endpoint>,
    pub proxies: Vec<UpstreamDefinition>,
    pub groups: Vec<UpstreamDefinition>,
    pub proxy_providers: Vec<UpstreamDefinition>,
    pub rule_providers: Vec<UpstreamDefinition>,
    pub listeners: Vec<ListenerDefinition>,
    pub rules: Vec<RuleEntry>,
    /// The last explicit `MATCH` target found while parsing the full YAML list,
    /// including when the displayed rule list is capped.
    pub default_outbound: Option<String>,
    /// Counts over the complete YAML rule list, not only the displayed sample.
    pub rule_summary: RuleSummary,
    pub total_rules: usize,
    pub sub_rules: usize,
    pub invalid_entries: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RoutingRulesSnapshot {
    #[cfg(all(windows, feature = "gui"))]
    #[serde(skip)]
    pub(crate) sets: BTreeMap<String, Arc<crate::gui::RuleSet>>,
    #[serde(skip)]
    pub site_sizes: BTreeMap<usize, usize>,
    /// In-memory active rules, independent of the diagnostics sample limit.
    #[serde(skip)]
    pub active: Arc<[(usize, RuleEntry)]>,
    pub available: bool,
    pub rules: Vec<RuleEntry>,
    /// The last explicit `Match` target in the complete controller response.
    pub default_outbound: Option<String>,
    /// Counts over the complete response, not only the displayed rule sample.
    pub rule_summary: RuleSummary,
    pub total_rules: usize,
    pub invalid_entries: usize,
    pub error: Option<String>,
}

impl RoutingRulesSnapshot {
    pub fn from_api(value: &serde_json::Value) -> Self {
        let Some(rules) = value.get("rules").and_then(serde_json::Value::as_array) else {
            return Self {
                error: Some("控制器 /rules 响应缺少 rules 数组".to_owned()),
                ..Self::default()
            };
        };
        let mut parsed = Vec::new();
        let mut active = Vec::new();
        let mut site_sizes = BTreeMap::new();
        let mut invalid = 0;
        let mut default_outbound = None;
        let mut rule_summary = RuleSummary::default();
        for (index, rule) in rules.iter().enumerate() {
            if rule.pointer("/extra/disabled").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let Some(kind) = rule.get("type").and_then(serde_json::Value::as_str) else {
                invalid += 1;
                continue;
            };
            let kind = kind.trim();
            let payload = rule
                .get("payload")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let target = rule
                .get("proxy")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if kind.is_empty()
                || target.is_empty()
                || (payload.is_empty() && !kind.eq_ignore_ascii_case("Match"))
            {
                invalid += 1;
                continue;
            }
            let parsed_rule = RuleEntry::from_parts(kind.to_owned(), payload, target);
            if kind.eq_ignore_ascii_case("geosite") {
                if let Some(size) = rule["size"].as_u64() {
                    site_sizes.insert(index, size as usize);
                }
            }
            if kind.eq_ignore_ascii_case("Match") {
                default_outbound = Some(parsed_rule.target.clone());
            }
            rule_summary.record(&parsed_rule);
            if parsed.len() < MAX_RULES {
                parsed.push(parsed_rule.clone());
            }
            active.push((index, parsed_rule));
        }
        Self {
            #[cfg(all(windows, feature = "gui"))]
            sets: BTreeMap::new(),
            active: active.into(),
            site_sizes,
            available: true,
            total_rules: rules.len(),
            rules: parsed,
            default_outbound,
            rule_summary,
            invalid_entries: invalid,
            error: (invalid > 0).then(|| format!("忽略了 {invalid} 条无法解析的控制器规则")),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectionDisposition {
    Proxy,
    Direct,
    Reject,
    #[default]
    Unknown,
}

impl ConnectionDisposition {
    pub fn label(self) -> &'static str {
        match self {
            Self::Proxy => "代理",
            Self::Direct => "直连",
            Self::Reject => "拒绝",
            Self::Unknown => "未知",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionRoute {
    pub process: String,
    pub host: String,
    pub destination: String,
    pub chain: Vec<String>,
    pub rule: String,
    pub payload: String,
}

impl ConnectionRoute {
    pub fn from_api(value: &serde_json::Value) -> Option<Self> {
        let metadata = value.get("metadata")?;
        let process = metadata
            .get("processPath")
            .and_then(serde_json::Value::as_str)
            .map(process_name)
            .or_else(|| {
                metadata
                    .get("process")
                    .and_then(serde_json::Value::as_str)
                    .map(process_name)
            })
            .unwrap_or_else(|| "未知进程".to_owned());
        let host = metadata
            .get("host")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let destination = [
            metadata
                .get("destinationIP")
                .and_then(serde_json::Value::as_str),
            metadata
                .get("destinationPort")
                .and_then(serde_json::Value::as_str),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(":");
        let chain = value
            .get("chains")
            .and_then(serde_json::Value::as_array)
            .map(|chains| {
                chains
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            process,
            host,
            destination,
            chain,
            rule: value
                .get("rule")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("未知规则")
                .to_owned(),
            payload: value
                .get("rulePayload")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    }

    pub fn disposition(&self) -> ConnectionDisposition {
        if self.chain.is_empty() {
            return ConnectionDisposition::Unknown;
        }
        let mut saw_proxy = false;
        for hop in &self.chain {
            match hop.to_ascii_uppercase().as_str() {
                "DIRECT" => {}
                "REJECT" | "REJECT-DROP" => return ConnectionDisposition::Reject,
                _ => saw_proxy = true,
            }
        }
        if saw_proxy {
            ConnectionDisposition::Proxy
        } else {
            ConnectionDisposition::Direct
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RuleSummary {
    pub total: usize,
    pub proxy_rules: usize,
    pub direct_rules: usize,
    pub reject_rules: usize,
}

impl RuleSummary {
    fn record(&mut self, rule: &RuleEntry) {
        self.total += 1;
        match rule.disposition {
            RuleDisposition::Proxy => self.proxy_rules += 1,
            RuleDisposition::Direct => self.direct_rules += 1,
            RuleDisposition::Reject => self.reject_rules += 1,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ConnectionSummary {
    pub total: Option<u64>,
    pub proxy: usize,
    pub direct: usize,
    pub reject: usize,
    pub unknown: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RuntimeRoutingSnapshot {
    #[serde(skip)]
    pub controller: Option<Endpoint>,
    #[serde(skip)]
    pub tun_enabled: Option<bool>,
    #[serde(skip)]
    pub inbounds: BTreeMap<u16, &'static str>,
    pub definitions: Vec<UpstreamDefinition>,
    pub rules: RoutingRulesSnapshot,
    pub connections: Vec<ConnectionRoute>,
    pub active_connections: Option<u64>,
    pub proxies_available: bool,
    pub mode: String,
}

/// Listener ownership evidence for the controller that supplied the runtime
/// snapshot. A reachable endpoint and a matching YAML declaration are not proof
/// that the selected proxy belongs to that controller's process.
#[derive(Debug, Clone, Copy)]
pub struct ControllerProcessLink<'a> {
    pub listeners: &'a [Listener],
    pub controller_endpoint: &'a Endpoint,
}

impl ControllerProcessLink<'_> {
    /// Prove that exactly one nonzero process owns both the selected proxy
    /// listener and the authenticated controller listener. Multiple distinct
    /// PIDs on either side are ambiguous and deliberately fail closed.
    pub fn selected_proxy_shares_controller_process(&self, selected_proxy: &Endpoint) -> bool {
        fn listener_pids(listeners: &[Listener], endpoint: &Endpoint) -> BTreeSet<u32> {
            listeners
                .iter()
                .filter(|listener| {
                    listener.port == endpoint.port
                        && listen_address_matches(&listener.address, endpoint)
                })
                .map(|listener| listener.pid)
                .collect()
        }

        let proxy_pids = listener_pids(self.listeners, selected_proxy);
        let controller_pids = listener_pids(self.listeners, self.controller_endpoint);
        match (proxy_pids.len(), controller_pids.len()) {
            (1, 1) => {
                let proxy_pid = proxy_pids.first().copied().unwrap_or(0);
                let controller_pid = controller_pids.first().copied().unwrap_or(0);
                proxy_pid != 0 && proxy_pid == controller_pid
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RoutingInventory {
    pub mode: String,
    pub upstreams: Vec<UpstreamOption>,
    pub unavailable_upstreams: Vec<UnavailableUpstream>,
    /// Present when a local proxy endpoint was observed but no loaded, linked
    /// final-`MATCH` outbound could be verified. This is intentionally absent
    /// from `upstreams`, so it cannot be selected or planned against.
    pub unresolved_local_default: Option<UnavailableUpstream>,
    pub definitions: Vec<UpstreamDefinition>,
    pub listeners: Vec<ListenerDefinition>,
    pub rules: Vec<RuleEntry>,
    pub rule_summary: RuleSummary,
    pub rules_source: String,
    pub total_rules: usize,
    pub sub_rules: usize,
    pub invalid_entries: usize,
    pub truncated: bool,
    pub connections: Vec<ConnectionRoute>,
    pub connection_summary: ConnectionSummary,
    pub error: Option<String>,
    pub config_error: Option<String>,
    pub visibility_limit: &'static str,
    pub name_hint_notice: &'static str,
}

impl RoutingInventory {
    pub fn from_snapshots(
        config: Option<&ConfigRoutingSnapshot>,
        selected_proxy: Option<&Endpoint>,
        system_proxy: &SystemProxy,
        runtime: Option<&RuntimeRoutingSnapshot>,
        process_link: Option<ControllerProcessLink<'_>>,
    ) -> Self {
        let mut definitions = config
            .map(|config| config.proxies.clone())
            .unwrap_or_default();
        definitions.extend(
            config
                .map(|config| config.groups.clone())
                .unwrap_or_default(),
        );
        if let Some(runtime) = runtime {
            merge_definitions(&mut definitions, &runtime.definitions);
        }
        definitions.sort_by(|a, b| a.name.cmp(&b.name));

        // Prefer the running core's effective rules. Fall back to YAML only when
        // `/rules` was not available; an empty effective rule list is meaningful.
        let (rules, total_rules, rule_summary, rules_source, error) = match runtime {
            Some(runtime) if runtime.rules.available => (
                runtime.rules.rules.clone(),
                runtime.rules.total_rules,
                runtime.rules.rule_summary.clone(),
                "运行中控制器".to_owned(),
                runtime.rules.error.clone(),
            ),
            _ => (
                config
                    .map(|config| config.rules.clone())
                    .unwrap_or_default(),
                config.map_or(0, |config| config.total_rules),
                config.map_or_else(RuleSummary::default, |config| config.rule_summary.clone()),
                if runtime.is_some() {
                    "本地配置（控制器规则不可用）".to_owned()
                } else {
                    "本地配置".to_owned()
                },
                runtime.and_then(|runtime| runtime.rules.error.clone()),
            ),
        };
        let truncated = total_rules > rules.len();
        let (upstreams, unavailable_upstreams, unresolved_local_default) = select_upstreams(
            selected_proxy,
            system_proxy,
            runtime,
            config,
            &definitions,
            process_link,
        );
        let connections: Vec<_> = runtime
            .map(|runtime| runtime.connections.clone())
            .unwrap_or_default();
        let mut connection_summary = ConnectionSummary {
            total: runtime.and_then(|runtime| runtime.active_connections),
            ..ConnectionSummary::default()
        };
        for connection in &connections {
            match connection.disposition() {
                ConnectionDisposition::Proxy => connection_summary.proxy += 1,
                ConnectionDisposition::Direct => connection_summary.direct += 1,
                ConnectionDisposition::Reject => connection_summary.reject += 1,
                ConnectionDisposition::Unknown => connection_summary.unknown += 1,
            }
        }
        Self {
            mode: runtime
                .and_then(|runtime| {
                    let mode = runtime.mode.trim();
                    (!mode.is_empty() && !mode.eq_ignore_ascii_case("未知"))
                        .then(|| mode.to_owned())
                })
                .or_else(|| {
                    let mode = config.map_or("", |config| config.mode.trim());
                    (!mode.is_empty()).then(|| mode.to_owned())
                })
                .unwrap_or_else(|| "未知".to_owned()),
            upstreams,
            unavailable_upstreams,
            unresolved_local_default,
            definitions,
            listeners: config
                .map(|config| config.listeners.clone())
                .unwrap_or_default(),
            rules: rules.into_iter().take(MAX_RULES).collect(),
            rule_summary,
            rules_source,
            total_rules,
            sub_rules: config.map_or(0, |config| config.sub_rules),
            invalid_entries: runtime.map_or(0, |runtime| runtime.rules.invalid_entries)
                + config.map_or(0, |config| config.invalid_entries),
            truncated,
            connections: connections.into_iter().take(MAX_CONNECTIONS).collect(),
            connection_summary,
            error,
            config_error: None,
            visibility_limit: VISIBILITY_LIMIT,
            name_hint_notice: NAME_HINT_NOTICE,
        }
    }
}

fn merge_definitions(definitions: &mut Vec<UpstreamDefinition>, runtime: &[UpstreamDefinition]) {
    for latest in runtime {
        if let Some(existing) = definitions
            .iter_mut()
            .find(|definition| definition.name == latest.name)
        {
            existing.kind = latest.kind.clone();
            existing.is_group = latest.is_group;
            existing.disabled = latest.disabled;
            existing.selected = latest.selected.clone();
            existing.member_count = latest.member_count;
            existing.members = latest.members.clone();
            existing.dialer_proxy = latest.dialer_proxy.clone();
            if latest.endpoint.is_some() {
                existing.endpoint = latest.endpoint.clone();
            }
        } else {
            definitions.push(latest.clone());
        }
    }
}

fn contains_name_token(name: &str, token: &str) -> bool {
    let normalized = name.to_lowercase();
    normalized.match_indices(token).any(|(index, _)| {
        normalized[..index]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_ascii_alphanumeric())
            && normalized[index + token.len()..]
                .chars()
                .next()
                .is_none_or(|character| !character.is_ascii_alphanumeric())
    })
}

fn upstream_match(name: &str, kind: UpstreamKind) -> bool {
    match kind {
        UpstreamKind::LocalDefault => false,
        UpstreamKind::Isp => contains_name_token(name, "isp"),
        UpstreamKind::Residential => {
            contains_name_token(name, "residential")
                || name.contains("住宅")
                || name.contains("家宽")
                || name.contains("家庭宽带")
        }
    }
}

fn is_special_outbound(name: &str) -> bool {
    ["DIRECT", "REJECT", "REJECT-DROP"]
        .into_iter()
        .any(|special| name.eq_ignore_ascii_case(special))
}

fn runtime_definition_index(
    definitions: &[UpstreamDefinition],
) -> BTreeMap<&str, &UpstreamDefinition> {
    definitions
        .iter()
        .map(|definition| (definition.name.as_str(), definition))
        .collect()
}

/// A group is usable only when at least one member resolves to a loaded,
/// enabled non-special outbound. Nested groups are checked recursively, cycles
/// are rejected, and cached health is deliberately not inferred.
fn definition_is_usable<'a>(
    definition: &'a UpstreamDefinition,
    by_name: &BTreeMap<&'a str, &'a UpstreamDefinition>,
    visiting: &mut BTreeSet<&'a str>,
) -> bool {
    definition_is_usable_at_depth(definition, by_name, visiting, 0)
}

fn definition_is_usable_at_depth<'a>(
    definition: &'a UpstreamDefinition,
    by_name: &BTreeMap<&'a str, &'a UpstreamDefinition>,
    visiting: &mut BTreeSet<&'a str>,
    depth: usize,
) -> bool {
    if depth >= MAX_UPSTREAM_DEPTH
        || definition.disabled
        || definition.name.trim().is_empty()
        || is_special_outbound(&definition.name)
    {
        return false;
    }
    if !definition.is_group {
        return true;
    }
    if !visiting.insert(definition.name.as_str()) {
        return false;
    }
    let usable = definition.members.iter().any(|member| {
        !is_special_outbound(member)
            && by_name.get(member.as_str()).is_some_and(|loaded| {
                definition_is_usable_at_depth(loaded, by_name, visiting, depth + 1)
            })
    });
    visiting.remove(definition.name.as_str());
    usable
}

fn select_upstreams(
    selected_proxy: Option<&Endpoint>,
    system_proxy: &SystemProxy,
    runtime: Option<&RuntimeRoutingSnapshot>,
    config: Option<&ConfigRoutingSnapshot>,
    definitions: &[UpstreamDefinition],
    process_link: Option<ControllerProcessLink<'_>>,
) -> (
    Vec<UpstreamOption>,
    Vec<UnavailableUpstream>,
    Option<UnavailableUpstream>,
) {
    let mut options = Vec::new();
    let mut unavailable = Vec::new();
    let mut unresolved_local_default = None;
    if let Some(endpoint) = selected_proxy {
        // A listening port alone is not an outbound. Require same-process
        // listener ownership, the loaded rule set and a configuration link
        // between the selected proxy and this authenticated controller.
        let same_process = process_link
            .is_some_and(|link| link.selected_proxy_shares_controller_process(endpoint));
        let linked = same_process
            && config.is_some_and(|config| {
                config.listen_endpoints.iter().any(|listen| {
                    listen.port == endpoint.port && listen_address_matches(&listen.host, endpoint)
                })
            });
        let local_runtime = runtime.filter(|runtime| {
            linked
                && runtime.proxies_available
                && runtime.rules.available
                && !runtime.rules.rules.is_empty()
                && !runtime.mode.trim().is_empty()
                && !runtime.mode.trim().eq_ignore_ascii_case("未知")
                && runtime.mode.trim().eq_ignore_ascii_case("rule")
        });
        let mut target = local_runtime
            .and_then(|runtime| runtime.rules.default_outbound.clone())
            .map(|target| target.trim().to_owned())
            .filter(|target| !target.is_empty())
            .filter(|target| !is_special_outbound(target));
        if let Some(target_name) = &target {
            // The final MATCH must name a runtime-loaded, enabled outbound or a
            // group with at least one usable loaded member. Use the runtime
            // index so configuration-only entries can never satisfy this check.
            let loaded = local_runtime.is_some_and(|runtime| {
                let by_name = runtime_definition_index(&runtime.definitions);
                by_name.get(target_name.as_str()).is_some_and(|definition| {
                    definition_is_usable(definition, &by_name, &mut BTreeSet::new())
                })
            });
            if !loaded {
                target = None;
            }
        }
        if let Some(target) = target {
            options.push(UpstreamOption {
                kind: UpstreamKind::LocalDefault,
                classification: UpstreamClassification::LocalDiscovery,
                name: "本机默认代理".to_owned(),
                target: Some(target),
                endpoint: Some(endpoint.clone()),
                detail: if system_proxy.enabled && system_proxy.endpoint.as_ref() == Some(endpoint)
                {
                    "Windows 系统代理正在使用；已核实代理与控制器同进程，并关联配置与运行中规则，只读发现".to_owned()
                } else {
                    "已核实代理与控制器同进程，并关联配置与运行中规则；只读发现，未修改".to_owned()
                },
            });
        } else {
            unresolved_local_default = Some(UnavailableUpstream {
                kind: UpstreamKind::LocalDefault,
                name: "本机默认代理".to_owned(),
                reason: "已发现本地代理端口，但无法核实其与控制器监听属于同一进程，或无法确认最终 MATCH 对应的 Mihomo 出站；当前不可选"
                    .to_owned(),
            });
        }
    }

    for kind in [UpstreamKind::Isp, UpstreamKind::Residential] {
        let mut candidates: Vec<_> = definitions
            .iter()
            .filter(|definition| !definition.disabled && upstream_match(&definition.name, kind))
            .collect();
        candidates.sort_by_key(|definition| (!definition.is_group, definition.name.as_str()));
        let Some(first_definition) = candidates.first() else {
            continue;
        };
        let first_name = first_definition.name.clone();
        let Some(runtime) = runtime else {
            unavailable.push(UnavailableUpstream {
                kind,
                name: first_name,
                reason: "尚未连接控制器，无法确认是否已启用".to_owned(),
            });
            continue;
        };
        if !runtime.proxies_available {
            unavailable.push(UnavailableUpstream {
                kind,
                name: first_name,
                reason: "控制器未提供代理列表，无法确认是否已启用".to_owned(),
            });
            continue;
        }

        // A name hint earlier in sorted order may exist only in YAML. Keep
        // looking until a runtime-loaded, enabled candidate with a usable
        // outbound path is found instead of letting that entry hide a later one.
        let by_name = runtime_definition_index(&runtime.definitions);
        let mut selected = None;
        let mut unusable = None;
        for definition in candidates {
            let loaded = by_name.get(definition.name.as_str()).copied();
            if loaded
                .is_some_and(|loaded| definition_is_usable(loaded, &by_name, &mut BTreeSet::new()))
            {
                selected = Some(definition);
                break;
            }
            if loaded.is_some() && unusable.is_none() {
                unusable = Some(definition);
            }
        }
        if let Some(definition) = selected {
            options.push(UpstreamOption {
                kind,
                classification: UpstreamClassification::NameHint,
                name: definition.name.clone(),
                target: Some(definition.name.clone()),
                endpoint: definition.endpoint.clone(),
                detail: match definition.kind.as_str() {
                    "Selector" | "URLTest" | "Fallback" => format!(
                        "{} · {} 个成员；按名称识别，未测速",
                        definition.kind, definition.member_count
                    ),
                    _ => "运行中控制器已加载；按名称识别，未测速".to_owned(),
                },
            });
        } else if let Some(definition) = unusable {
            unavailable.push(UnavailableUpstream {
                kind,
                name: definition.name.clone(),
                reason: "代理组没有可用成员".to_owned(),
            });
        } else {
            unavailable.push(UnavailableUpstream {
                kind,
                name: first_name,
                reason: "配置中存在，但当前控制器未加载或已禁用".to_owned(),
            });
        }
    }
    (options, unavailable, unresolved_local_default)
}

fn process_name(path: &str) -> String {
    Path::new(path.trim_matches(['"', '\'']))
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("未知进程")
        .to_owned()
}

/// Parse only non-secret routing fields from the typed configuration. Unknown
/// YAML fields stay ignored, so proxy credentials never enter this inventory.
pub fn config_snapshot(config: &MihomoConfig) -> ConfigRoutingSnapshot {
    let mut snapshot = ConfigRoutingSnapshot {
        mode: config.mode.clone().unwrap_or_default(),
        listen_endpoints: config.proxy_endpoints(),
        ..ConfigRoutingSnapshot::default()
    };
    #[cfg(all(windows, feature = "gui"))]
    for (name, entry) in &config.routing.rule_providers {
        if let Some(provider) = &entry.0 {
            if provider.kind.eq_ignore_ascii_case("file")
                && !provider.disable.unwrap_or(false)
                && !provider.disabled.unwrap_or(false)
                && provider.path.as_deref().is_some_and(|p| {
                    let path = p
                        .strip_prefix("./")
                        .or_else(|| p.strip_prefix(".\\"))
                        .unwrap_or(p);
                    path == format!("{name}.mrs")
                })
            {
                snapshot.local_mrs.insert(name.clone());
            }
        }
    }
    for entry in &config.routing.proxies {
        let Some(proxy) = entry.0.as_ref() else {
            snapshot.invalid_entries += 1;
            continue;
        };
        let name = proxy.name.trim();
        let kind = proxy.kind.trim();
        if name.is_empty() || kind.is_empty() {
            snapshot.invalid_entries += 1;
            continue;
        }
        snapshot.proxies.push(UpstreamDefinition {
            name: name.to_owned(),
            kind: kind.to_owned(),
            endpoint: proxy.endpoint.as_ref().and_then(|endpoint| {
                UpstreamDefinition::endpoint(endpoint.server.as_deref(), endpoint.port)
            }),
            is_group: false,
            disabled: proxy.disable.unwrap_or(false) || proxy.disabled.unwrap_or(false),
            selected: None,
            member_count: 0,
            members: Vec::new(),
            dialer_proxy: proxy.dialer_proxy.clone(),
        });
    }
    for entry in &config.routing.proxy_groups {
        let Some(group) = entry.0.as_ref() else {
            snapshot.invalid_entries += 1;
            continue;
        };
        let name = group.name.trim();
        let kind = group.kind.trim();
        if name.is_empty() || kind.is_empty() {
            snapshot.invalid_entries += 1;
            continue;
        }
        let member_count = group
            .proxies
            .iter()
            .filter_map(|entry| entry.0.as_deref().map(str::trim))
            .filter(|member| !member.is_empty())
            .count();
        let members = group
            .proxies
            .iter()
            .filter_map(|entry| entry.0.as_deref().map(str::trim))
            .filter(|member| !member.is_empty())
            .map(str::to_owned)
            .collect();
        snapshot.groups.push(UpstreamDefinition {
            name: name.to_owned(),
            kind: kind.to_owned(),
            endpoint: None,
            is_group: true,
            disabled: group.disable.unwrap_or(false) || group.disabled.unwrap_or(false),
            selected: None,
            member_count,
            members,
            dialer_proxy: group.dialer_proxy.clone(),
        });
    }
    for (providers, target) in [
        (
            &config.routing.proxy_providers,
            &mut snapshot.proxy_providers,
        ),
        (&config.routing.rule_providers, &mut snapshot.rule_providers),
    ] {
        for (name, entry) in providers {
            let Some(provider) = entry.0.as_ref() else {
                snapshot.invalid_entries += 1;
                continue;
            };
            let kind = provider.kind.trim();
            if name.trim().is_empty() || kind.is_empty() {
                snapshot.invalid_entries += 1;
                continue;
            }
            target.push(UpstreamDefinition {
                name: name.clone(),
                kind: kind.to_owned(),
                endpoint: None,
                is_group: false,
                disabled: provider.disable.unwrap_or(false) || provider.disabled.unwrap_or(false),
                selected: None,
                member_count: 0,
                members: Vec::new(),
                dialer_proxy: provider.dialer_proxy.clone(),
            });
        }
    }
    for entry in &config.routing.listeners {
        let Some(listener) = entry.0.as_ref() else {
            snapshot.invalid_entries += 1;
            continue;
        };
        if listener.kind.trim().is_empty() {
            snapshot.invalid_entries += 1;
            continue;
        }
        snapshot.listeners.push(ListenerDefinition {
            name: listener.name.clone().unwrap_or_else(|| "未命名".to_owned()),
            kind: listener.kind.clone(),
            port: listener.port,
            listen: listener.listen.clone(),
            proxy: listener.proxy.clone(),
        });
    }
    snapshot.total_rules = config.routing.rules.len();
    for (index, entry) in config.routing.rules.iter().enumerate() {
        let Some(rule) = entry.0.as_deref().and_then(RuleEntry::from_config) else {
            snapshot.invalid_entries += 1;
            continue;
        };
        if rule.kind.eq_ignore_ascii_case("MATCH") {
            snapshot.default_outbound = Some(rule.target.clone());
        }
        snapshot.rule_summary.record(&rule);
        if rule.kind.eq_ignore_ascii_case("geosite") {
            snapshot
                .site_names
                .insert(index, rule.payload.to_ascii_lowercase());
        }
        if entry
            .0
            .as_deref()
            .is_some_and(|s| s.trim().ends_with(",no-resolve"))
        {
            snapshot.no_resolve.insert(index, rule.clone());
        }
        if snapshot.rules.len() < MAX_RULES {
            snapshot.rules.push(rule);
        }
    }
    snapshot.sub_rules = config.routing.sub_rules.0;
    snapshot
}

/// Extract safe `/proxies` metadata without retaining provider URLs, credentials,
/// or other raw response fields.
pub fn definitions_from_proxies(value: &serde_json::Value) -> Vec<UpstreamDefinition> {
    let Some(proxies) = value.get("proxies").and_then(serde_json::Value::as_object) else {
        return Vec::new();
    };
    let mut definitions = Vec::new();
    for (name, proxy) in proxies {
        let members = proxy.get("all").and_then(serde_json::Value::as_array);
        definitions.push(UpstreamDefinition {
            name: name.clone(),
            kind: proxy
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("未知")
                .to_owned(),
            endpoint: None,
            is_group: members.is_some(),
            disabled: proxy
                .get("disabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            selected: proxy
                .get("now")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            member_count: members.map_or(0, Vec::len),
            members: members.map_or_else(Vec::new, |members| {
                members
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|member| !member.is_empty())
                    .map(str::to_owned)
                    .collect()
            }),
            dialer_proxy: proxy
                .get("dialer-proxy")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        });
    }
    definitions.sort_by(|a, b| a.name.cmp(&b.name));
    definitions
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config_snapshot_from_yaml(raw: &str) -> ConfigRoutingSnapshot {
        let config: MihomoConfig = serde_yaml::from_str(raw).unwrap();
        config_snapshot(&config)
    }

    fn definition(name: &str, group: bool, disabled: bool) -> UpstreamDefinition {
        UpstreamDefinition {
            name: name.to_owned(),
            kind: if group {
                "Selector".to_owned()
            } else {
                "Shadowsocks".to_owned()
            },
            is_group: group,
            disabled,
            member_count: if group { 2 } else { 0 },
            ..UpstreamDefinition::default()
        }
    }

    fn group_with_members(name: &str, members: &[&str]) -> UpstreamDefinition {
        UpstreamDefinition {
            members: members.iter().map(|member| (*member).to_owned()).collect(),
            member_count: members.len(),
            ..definition(name, true, false)
        }
    }

    fn inventory(
        config: ConfigRoutingSnapshot,
        runtime: Option<RuntimeRoutingSnapshot>,
    ) -> RoutingInventory {
        inventory_with_endpoint(config, runtime, Endpoint::local(7891))
    }

    fn inventory_with_endpoint(
        config: ConfigRoutingSnapshot,
        runtime: Option<RuntimeRoutingSnapshot>,
        endpoint: Endpoint,
    ) -> RoutingInventory {
        let controller_endpoint = Endpoint::local(9090);
        let listeners = vec![
            listener(&endpoint, 4242, true),
            listener(&controller_endpoint, 4242, false),
        ];
        RoutingInventory::from_snapshots(
            Some(&config),
            Some(&endpoint),
            &SystemProxy::default(),
            runtime.as_ref(),
            Some(ControllerProcessLink {
                listeners: &listeners,
                controller_endpoint: &controller_endpoint,
            }),
        )
    }

    fn listener(endpoint: &Endpoint, pid: u32, proxy_process: bool) -> Listener {
        Listener {
            address: endpoint.host.clone(),
            port: endpoint.port,
            pid,
            process: Some("mihomo.exe".to_owned()),
            executable: None,
            proxy_process,
        }
    }

    fn linked_config() -> ConfigRoutingSnapshot {
        config_snapshot_from_yaml(
            "mode: rule\nmixed-port: 7891\nrules:\n  - DOMAIN,example.com,DEFAULT-OUT\n  - MATCH,DEFAULT-OUT\n",
        )
    }

    fn runtime_with_rules(target: &str) -> RuntimeRoutingSnapshot {
        RuntimeRoutingSnapshot {
            definitions: vec![definition("DEFAULT-OUT", false, false)],
            rules: RoutingRulesSnapshot::from_api(&json!({
                "rules": [{"type": "Match", "payload": "", "proxy": target}]
            })),
            proxies_available: true,
            mode: "rule".to_owned(),
            ..RuntimeRoutingSnapshot::default()
        }
    }

    #[test]
    fn config_rules_preserve_order_and_classify_targets() {
        let snapshot = config_snapshot_from_yaml(
            "rules:\n  - DOMAIN-SUFFIX,google.com,住宅\n  - DOMAIN,openai.com,ISP\n  - GEOIP,CN,DIRECT\n  - MATCH,本机默认代理\n",
        );
        assert_eq!(snapshot.rule_summary.total, 4);
        assert_eq!(snapshot.rule_summary.proxy_rules, 3);
        assert_eq!(snapshot.rule_summary.direct_rules, 1);
        assert_eq!(snapshot.rule_summary.reject_rules, 0);
        assert_eq!(snapshot.rules[0].kind, "DOMAIN-SUFFIX");
        assert_eq!(snapshot.rules[0].payload, "google.com");
        assert_eq!(snapshot.rules[0].target, "住宅");
        assert_eq!(snapshot.rules[0].disposition, RuleDisposition::Proxy);
        assert_eq!(snapshot.rules[2].disposition, RuleDisposition::Direct);
        assert_eq!(snapshot.rules[3].payload, "");
        assert_eq!(snapshot.rules[3].target, "本机默认代理");
    }

    #[test]
    fn config_parser_ignores_credentials_and_malformed_rules() {
        let snapshot = config_snapshot_from_yaml(
            "secret: super-secret\nproxies:\n  - name: residential\n    type: socks5\n    server: proxy.example\n    port: 1080\n    password: node-secret\nrules:\n  - DOMAIN,example.com,住宅\n  - {name: unsupported}\n",
        );
        let rendered = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(snapshot.total_rules, 2);
        assert_eq!(snapshot.rule_summary.total, 1);
        assert_eq!(snapshot.rule_summary.proxy_rules, 1);
        assert_eq!(snapshot.invalid_entries, 1);
        assert_eq!(snapshot.proxies[0].kind, "socks5");
        assert_eq!(snapshot.proxies[0].endpoint.as_ref().unwrap().port, 1080);
        assert!(!rendered.contains("super-secret"));
        assert!(!rendered.contains("node-secret"));
        assert!(
            !rendered.contains("proxy.example"),
            "remote endpoints stay out of diagnostics"
        );
    }

    #[test]
    fn api_rules_are_read_in_order_and_malformed_entries_are_reported() {
        let snapshot = RoutingRulesSnapshot::from_api(&json!({
            "rules": [
                {"type":"DomainSuffix","payload":"google.com","proxy":"住宅"},
                {"type":"Match","payload":"","proxy":"DIRECT"},
                {"type":"Domain","proxy":"ISP"}
            ]
        }));
        assert!(snapshot.available);
        assert_eq!(snapshot.total_rules, 3);
        assert_eq!(snapshot.rules.len(), 2);
        assert_eq!(snapshot.rules[0].target, "住宅");
        assert_eq!(snapshot.rules[1].disposition, RuleDisposition::Direct);
        assert_eq!(snapshot.default_outbound.as_deref(), Some("DIRECT"));
        assert_eq!(snapshot.rule_summary.total, 2);
        assert_eq!(snapshot.rule_summary.proxy_rules, 1);
        assert_eq!(snapshot.rule_summary.direct_rules, 1);
        assert_eq!(snapshot.rule_summary.reject_rules, 0);
        assert!(snapshot.error.unwrap().contains("1 条"));
    }

    #[test]
    fn upstream_options_hide_missing_unloaded_or_disabled_definitions() {
        let config = config_snapshot_from_yaml(
            "proxies:\n  - {name: ISP-主节点, type: ss, server: isp.example, port: 443}\n  - {name: 住宅-主节点, type: socks5, server: home.example, port: 1080, disabled: true}\nproxy-groups:\n  - {name: 住宅代理, type: Selector, proxies: [住宅-主节点]}\n",
        );
        let runtime = RuntimeRoutingSnapshot {
            definitions: vec![definition("ISP-主节点", false, false)],
            proxies_available: true,
            ..RuntimeRoutingSnapshot::default()
        };
        let inventory = inventory(config, Some(runtime));
        assert_eq!(inventory.upstreams.len(), 1);
        assert_eq!(inventory.upstreams[0].name, "ISP-主节点");
        assert_eq!(inventory.upstreams[0].target.as_deref(), Some("ISP-主节点"));
        assert!(inventory
            .unresolved_local_default
            .as_ref()
            .is_some_and(|entry| entry.kind == UpstreamKind::LocalDefault));
        assert!(inventory.unavailable_upstreams.iter().any(|entry| {
            entry.kind == UpstreamKind::Residential && entry.name == "住宅代理"
        }));
    }

    #[test]
    fn later_loaded_name_hint_is_not_hidden_by_an_unloaded_candidate() {
        let config = config_snapshot_from_yaml(
            "proxies:\n  - {name: ISP-A-未加载, type: ss, server: a.example, port: 443}\n  - {name: ISP-B-已加载, type: ss, server: b.example, port: 443}\n",
        );
        let runtime = RuntimeRoutingSnapshot {
            definitions: vec![definition("ISP-B-已加载", false, false)],
            proxies_available: true,
            ..RuntimeRoutingSnapshot::default()
        };
        let inventory = inventory(config, Some(runtime));
        assert_eq!(inventory.upstreams.len(), 1);
        assert_eq!(inventory.upstreams[0].name, "ISP-B-已加载");
        assert!(inventory.unavailable_upstreams.is_empty());
    }

    #[test]
    fn loaded_residential_group_becomes_a_name_hint_without_remote_probes() {
        let config = linked_config();
        let runtime = RuntimeRoutingSnapshot {
            definitions: vec![
                definition("DEFAULT-OUT", false, false),
                group_with_members("住宅代理", &["住宅-节点", "DIRECT", "REJECT"]),
                definition("住宅-节点", false, false),
                definition("DISABLED-NODE", false, true),
            ],
            mode: "rule".to_owned(),
            rules: RoutingRulesSnapshot {
                available: true,
                ..RoutingRulesSnapshot::default()
            },
            proxies_available: true,
            ..RuntimeRoutingSnapshot::default()
        };
        let inventory = inventory(config, Some(runtime));
        assert_eq!(inventory.upstreams.len(), 1);
        assert!(inventory.unresolved_local_default.is_some());
        assert_eq!(inventory.upstreams[0].kind, UpstreamKind::Residential);
        assert_eq!(inventory.upstreams[0].target.as_deref(), Some("住宅代理"));
        assert_eq!(
            inventory.upstreams[0].classification,
            UpstreamClassification::NameHint
        );
        assert!(inventory.upstreams[0].detail.contains("未测速"));
        assert_eq!(inventory.rules_source, "运行中控制器");
        assert!(
            inventory.rules.is_empty(),
            "an empty effective rule list must not fall back to YAML"
        );
    }

    #[test]
    fn upstream_name_hints_require_whole_ascii_tokens() {
        for name in ["ISP", "ISP-出口", "isp节点", "节点_ISP_01"] {
            assert!(upstream_match(name, UpstreamKind::Isp), "name: {name}");
        }
        for name in ["crisp", "myisp", "ISPish"] {
            assert!(!upstream_match(name, UpstreamKind::Isp), "name: {name}");
        }
        for name in [
            "residential",
            "Residential-出口",
            "住宅-节点",
            "家宽",
            "家庭宽带",
        ] {
            assert!(
                upstream_match(name, UpstreamKind::Residential),
                "name: {name}"
            );
        }
        assert!(!upstream_match("住宅", UpstreamKind::LocalDefault));
    }

    #[test]
    fn loaded_group_requires_a_usable_loaded_member() {
        let config = config_snapshot_from_yaml(
            "proxy-groups:\n  - {name: ISP-出口, type: Selector, proxies: [DIRECT, REJECT, ISP-DISABLED]}\n",
        );
        let runtime = RuntimeRoutingSnapshot {
            definitions: vec![
                group_with_members("ISP-出口", &["DIRECT", "REJECT", "ISP-DISABLED"]),
                definition("ISP-DISABLED", false, true),
            ],
            proxies_available: true,
            ..RuntimeRoutingSnapshot::default()
        };
        let inventory = inventory(config, Some(runtime));
        assert!(inventory.upstreams.is_empty());
        assert!(inventory.unavailable_upstreams.iter().any(|entry| {
            entry.kind == UpstreamKind::Isp
                && entry.name == "ISP-出口"
                && entry.reason.contains("没有可用成员")
        }));
    }

    #[test]
    fn nested_groups_are_usable_but_cycles_are_not() {
        let config = config_snapshot_from_yaml(
            "proxy-groups:\n  - {name: ISP-A-出口, type: Selector, proxies: [ISP-B-内层]}\n",
        );
        let runtime = RuntimeRoutingSnapshot {
            definitions: vec![
                group_with_members("ISP-A-出口", &["ISP-B-内层"]),
                group_with_members("ISP-B-内层", &["ISP-节点"]),
                definition("ISP-节点", false, false),
            ],
            proxies_available: true,
            ..RuntimeRoutingSnapshot::default()
        };
        let usable_inventory = inventory(config, Some(runtime));
        assert_eq!(usable_inventory.upstreams.len(), 1);
        assert_eq!(
            usable_inventory.upstreams[0].target.as_deref(),
            Some("ISP-A-出口")
        );

        let cyclic_config = config_snapshot_from_yaml(
            "proxy-groups:\n  - {name: ISP-A-出口, type: Selector, proxies: [ISP-B-内层]}\n",
        );
        let cyclic_runtime = RuntimeRoutingSnapshot {
            definitions: vec![
                group_with_members("ISP-A-出口", &["ISP-B-内层"]),
                group_with_members("ISP-B-内层", &["ISP-A-出口"]),
            ],
            proxies_available: true,
            ..RuntimeRoutingSnapshot::default()
        };
        let cyclic = inventory(cyclic_config, Some(cyclic_runtime));
        assert!(cyclic.upstreams.is_empty());
        assert!(cyclic.unavailable_upstreams.iter().any(|entry| {
            entry.kind == UpstreamKind::Isp && entry.reason.contains("没有可用成员")
        }));
    }

    #[test]
    fn upstream_group_depth_is_bounded() {
        let mut definitions = Vec::new();
        for index in 0..=MAX_UPSTREAM_DEPTH {
            let name = format!("ISP-GROUP-{index}");
            let next = format!("ISP-GROUP-{}", index + 1);
            definitions.push(group_with_members(&name, &[&next]));
        }
        let leaf = format!("ISP-GROUP-{}", MAX_UPSTREAM_DEPTH + 1);
        definitions.push(definition(&leaf, false, false));
        let by_name = runtime_definition_index(&definitions);
        assert!(!definition_is_usable(
            by_name["ISP-GROUP-0"],
            &by_name,
            &mut BTreeSet::new()
        ));
    }

    #[test]
    fn local_default_group_must_resolve_to_a_usable_loaded_outbound() {
        let config = linked_config();
        let mut unusable_runtime = runtime_with_rules("DEFAULT-OUT");
        unusable_runtime.definitions = vec![
            group_with_members("DEFAULT-OUT", &["DIRECT", "DISABLED-NODE"]),
            definition("DISABLED-NODE", false, true),
        ];
        assert!(inventory(config.clone(), Some(unusable_runtime))
            .unresolved_local_default
            .is_some());

        let mut usable_runtime = runtime_with_rules("DEFAULT-OUT");
        usable_runtime.definitions = vec![
            group_with_members("DEFAULT-OUT", &["INNER"]),
            group_with_members("INNER", &["NODE"]),
            definition("NODE", false, false),
        ];
        let usable = inventory(config, Some(usable_runtime));
        assert_eq!(usable.upstreams.len(), 1);
        assert_eq!(usable.upstreams[0].target.as_deref(), Some("DEFAULT-OUT"));
        assert!(usable.unresolved_local_default.is_none());
    }

    #[test]
    fn local_default_linkage_preserves_address_family_and_wildcard_semantics() {
        let ipv4_config = config_snapshot_from_yaml(
            "mode: rule\nmixed-port: 7891\nallow-lan: true\nbind-address: 0.0.0.0\nrules:\n  - MATCH,DEFAULT-OUT\n",
        );
        let runtime = runtime_with_rules("DEFAULT-OUT");
        assert_eq!(
            inventory_with_endpoint(
                ipv4_config.clone(),
                Some(runtime.clone()),
                Endpoint::local(7891)
            )
            .upstreams
            .len(),
            1
        );
        assert!(inventory_with_endpoint(
            ipv4_config,
            Some(runtime.clone()),
            Endpoint::new("::1", 7891)
        )
        .unresolved_local_default
        .is_some());

        let dual_config = config_snapshot_from_yaml(
            "mode: rule\nmixed-port: 7891\nallow-lan: true\nbind-address: '*'\nrules:\n  - MATCH,DEFAULT-OUT\n",
        );
        for endpoint in [Endpoint::local(7891), Endpoint::new("::1", 7891)] {
            assert_eq!(
                inventory_with_endpoint(dual_config.clone(), Some(runtime.clone()), endpoint)
                    .upstreams
                    .len(),
                1
            );
        }

        let specific_ipv6 = config_snapshot_from_yaml(
            "mode: rule\nmixed-port: 7891\nallow-lan: true\nbind-address: '::1'\nrules:\n  - MATCH,DEFAULT-OUT\n",
        );
        assert!(
            inventory_with_endpoint(specific_ipv6, Some(runtime), Endpoint::new("::", 7891))
                .unresolved_local_default
                .is_some()
        );
    }

    #[test]
    fn unavailable_controller_proxy_list_does_not_claim_an_upstream_is_disabled() {
        let config = config_snapshot_from_yaml(
            "proxies:\n  - {name: ISP, type: ss, server: isp.example, port: 443}\n",
        );
        let inventory = inventory(
            config,
            Some(RuntimeRoutingSnapshot {
                proxies_available: false,
                ..RuntimeRoutingSnapshot::default()
            }),
        );
        assert_eq!(inventory.upstreams.len(), 0);
        assert!(inventory
            .unresolved_local_default
            .as_ref()
            .is_some_and(|entry| entry.kind == UpstreamKind::LocalDefault));
        assert!(inventory.unavailable_upstreams[0]
            .reason
            .contains("无法确认"));
    }

    #[test]
    fn connection_inventory_uses_rule_chain_and_basename_only() {
        let connection = ConnectionRoute::from_api(&json!({
            "metadata": {
                "processPath": "C:\\Users\\alice\\Apps\\chrome.exe",
                "host": "api.openai.com",
                "destinationIP": "127.0.0.1",
                "destinationPort": "443"
            },
            "chains": ["ISP", "node-a"],
            "rule": "DomainSuffix",
            "rulePayload": "openai.com"
        }))
        .unwrap();
        assert_eq!(connection.process, "chrome.exe");
        assert_eq!(connection.destination, "127.0.0.1:443");
        assert_eq!(connection.disposition(), ConnectionDisposition::Proxy);
        assert_eq!(
            ConnectionRoute::from_api(&json!({
                "metadata": {}, "chains": ["DIRECT"], "rule": "GeoIP", "rulePayload": "CN"
            }))
            .unwrap()
            .disposition(),
            ConnectionDisposition::Direct
        );
        assert_eq!(
            ConnectionRoute::from_api(&json!({"metadata": {}}))
                .unwrap()
                .disposition(),
            ConnectionDisposition::Unknown
        );
    }

    #[test]
    fn config_snapshot_counts_the_full_rule_list_and_last_match() {
        let mut lines = (0..MAX_RULES + 5)
            .map(|index| format!("  - DOMAIN,node{index}.example,DEFAULT-OUT\n"))
            .collect::<String>();
        lines.push_str(
            "  - GEOIP,CN,DIRECT\n\
             \x20 - DOMAIN,blocked.example,REJECT-DROP\n\
             \x20 - MATCH,FIRST-OUT\n\
             \x20 - MATCH,SECOND-OUT\n\
             \x20 - MATCH,\n",
        );
        let snapshot = config_snapshot_from_yaml(&format!(
            "mode: rule\nmixed-port: 7891\nport: 7892\nsocks-port: 7893\nrules:\n{lines}sub-rules:\n  - MATCH,DIRECT\n  - {{name: ignored, secret: not-retained}}\n"
        ));

        assert_eq!(snapshot.mode, "rule");
        assert_eq!(
            snapshot.listen_endpoints,
            vec![
                Endpoint::local(7891),
                Endpoint::local(7892),
                Endpoint::local(7893)
            ]
        );
        assert_eq!(snapshot.total_rules, MAX_RULES + 10);
        assert_eq!(snapshot.rules.len(), MAX_RULES);
        assert_eq!(snapshot.default_outbound.as_deref(), Some("SECOND-OUT"));
        assert_eq!(snapshot.rule_summary.total, MAX_RULES + 9);
        assert_eq!(snapshot.rule_summary.proxy_rules, MAX_RULES + 7);
        assert_eq!(snapshot.rule_summary.direct_rules, 1);
        assert_eq!(snapshot.rule_summary.reject_rules, 1);
        assert_eq!(snapshot.invalid_entries, 1);
        assert_eq!(snapshot.sub_rules, 2);
        let rendered = serde_json::to_string(&snapshot).unwrap();
        assert!(!rendered.contains("not-retained"));
    }

    #[test]
    fn api_rules_scan_beyond_the_display_cap_for_default_and_summary() {
        let mut rules = (0..MAX_RULES + 3)
            .map(|index| {
                json!({"type": "Domain", "payload": format!("node{index}.example"), "proxy": "ISP"})
            })
            .collect::<Vec<_>>();
        rules.push(json!({"type": "Match", "payload": "", "proxy": "FINAL-OUT"}));
        rules.push(json!({"type": "Domain", "payload": "missing-target.example"}));
        let snapshot = RoutingRulesSnapshot::from_api(&json!({"rules": rules}));

        assert!(snapshot.available);
        assert_eq!(snapshot.rules.len(), MAX_RULES);
        assert_eq!(snapshot.total_rules, MAX_RULES + 5);
        assert_eq!(snapshot.default_outbound.as_deref(), Some("FINAL-OUT"));
        assert_eq!(snapshot.rule_summary.total, MAX_RULES + 4);
        assert_eq!(snapshot.rule_summary.proxy_rules, MAX_RULES + 4);
        assert_eq!(snapshot.invalid_entries, 1);
    }

    #[test]
    fn local_default_requires_verified_same_process_listener_ownership() {
        fn inventory_with_process(proxy_pid: u32, controller_pid: u32) -> RoutingInventory {
            let endpoint = Endpoint::local(7891);
            let controller_endpoint = Endpoint::local(9090);
            let listeners = vec![
                listener(&endpoint, proxy_pid, true),
                listener(&controller_endpoint, controller_pid, false),
            ];
            RoutingInventory::from_snapshots(
                Some(&linked_config()),
                Some(&endpoint),
                &SystemProxy::default(),
                Some(&runtime_with_rules("DEFAULT-OUT")),
                Some(ControllerProcessLink {
                    listeners: &listeners,
                    controller_endpoint: &controller_endpoint,
                }),
            )
        }

        assert_eq!(inventory_with_process(4242, 4242).upstreams.len(), 1);
        for (proxy_pid, controller_pid) in [(4242, 4243), (0, 4242), (4242, 0), (0, 0)] {
            let inventory = inventory_with_process(proxy_pid, controller_pid);
            assert!(
                inventory.upstreams.is_empty(),
                "unverified PIDs {proxy_pid}/{controller_pid} must not produce LocalDefault"
            );
            assert!(inventory.unresolved_local_default.is_some());
        }
    }

    #[test]
    fn local_default_process_link_fails_closed_on_ambiguity_or_missing_evidence() {
        let endpoint = Endpoint::local(7891);
        let controller_endpoint = Endpoint::local(9090);
        let controller_listener = listener(&controller_endpoint, 4242, false);
        let proxy_listener = listener(&endpoint, 4242, true);

        assert!(!ControllerProcessLink {
            listeners: &[],
            controller_endpoint: &controller_endpoint,
        }
        .selected_proxy_shares_controller_process(&endpoint));
        assert!(!ControllerProcessLink {
            listeners: std::slice::from_ref(&proxy_listener),
            controller_endpoint: &controller_endpoint,
        }
        .selected_proxy_shares_controller_process(&endpoint));
        assert!(!ControllerProcessLink {
            listeners: std::slice::from_ref(&controller_listener),
            controller_endpoint: &controller_endpoint,
        }
        .selected_proxy_shares_controller_process(&endpoint));

        for ambiguous in [
            vec![
                proxy_listener.clone(),
                listener(&endpoint, 4243, true),
                controller_listener.clone(),
            ],
            vec![
                proxy_listener.clone(),
                controller_listener.clone(),
                listener(&controller_endpoint, 4243, false),
            ],
        ] {
            assert!(!ControllerProcessLink {
                listeners: &ambiguous,
                controller_endpoint: &controller_endpoint,
            }
            .selected_proxy_shares_controller_process(&endpoint));
        }
    }

    #[test]
    fn local_default_process_link_normalizes_ipv6_and_preserves_family() {
        let endpoint = Endpoint::new("0:0:0:0:0:0:0:1", 7891);
        let controller_endpoint = Endpoint::new("0:0:0:0:0:0:0:1", 9090);
        let listeners = vec![
            listener(&endpoint, 4242, true),
            listener(&controller_endpoint, 4242, false),
        ];
        assert!(ControllerProcessLink {
            listeners: &listeners,
            controller_endpoint: &controller_endpoint,
        }
        .selected_proxy_shares_controller_process(&Endpoint::new("::1", 7891)));

        let normalized_controller = Endpoint::new("::1", 9090);
        assert!(ControllerProcessLink {
            listeners: &[
                listener(&Endpoint::new("::1", 7891), 4242, true),
                listener(&controller_endpoint, 4242, false),
            ],
            controller_endpoint: &normalized_controller,
        }
        .selected_proxy_shares_controller_process(&Endpoint::new("::1", 7891)));

        // Each side must match its own endpoint without crossing families. The
        // proxy and controller may themselves use different families.
        assert!(!ControllerProcessLink {
            listeners: &[
                listener(&Endpoint::new("::1", 7891), 4242, true),
                listener(&normalized_controller, 4242, false),
            ],
            controller_endpoint: &normalized_controller,
        }
        .selected_proxy_shares_controller_process(&Endpoint::local(7891)));
        assert!(!ControllerProcessLink {
            listeners: &[
                listener(&Endpoint::new("::1", 7891), 4242, true),
                listener(&Endpoint::local(9090), 4242, false),
            ],
            controller_endpoint: &normalized_controller,
        }
        .selected_proxy_shares_controller_process(&Endpoint::new("::1", 7891)));
    }

    #[test]
    fn local_default_requires_explicit_process_link_context() {
        let endpoint = Endpoint::local(7891);
        let inventory = RoutingInventory::from_snapshots(
            Some(&linked_config()),
            Some(&endpoint),
            &SystemProxy::default(),
            Some(&runtime_with_rules("DEFAULT-OUT")),
            None,
        );
        assert!(inventory.upstreams.is_empty());
        assert!(inventory.unresolved_local_default.is_some());
    }

    #[test]
    fn local_default_requires_a_linked_enabled_loaded_final_match() {
        let linked_inventory =
            inventory(linked_config(), Some(runtime_with_rules(" DEFAULT-OUT ")));
        assert_eq!(linked_inventory.upstreams.len(), 1);
        let local = &linked_inventory.upstreams[0];
        assert_eq!(local.kind, UpstreamKind::LocalDefault);
        assert_eq!(local.target.as_deref(), Some("DEFAULT-OUT"));
        assert_eq!(local.endpoint.as_ref(), Some(&Endpoint::local(7891)));
        assert!(linked_inventory.unresolved_local_default.is_none());

        for target in ["DIRECT", "REJECT", "REJECT-DROP", "NOT-LOADED"] {
            let invalid_inventory = inventory(linked_config(), Some(runtime_with_rules(target)));
            assert!(invalid_inventory.upstreams.is_empty(), "target: {target}");
            assert!(
                invalid_inventory.unresolved_local_default.is_some(),
                "target: {target}"
            );
        }

        let mut disabled_runtime = runtime_with_rules("DEFAULT-OUT");
        disabled_runtime.definitions[0].disabled = true;
        assert!(inventory(linked_config(), Some(disabled_runtime))
            .unresolved_local_default
            .is_some());

        let mut non_rule_runtime = runtime_with_rules("DEFAULT-OUT");
        non_rule_runtime.mode = "global".to_owned();
        assert!(inventory(linked_config(), Some(non_rule_runtime))
            .unresolved_local_default
            .is_some());

        let mismatched_inventory = inventory_with_endpoint(
            linked_config(),
            Some(runtime_with_rules("DEFAULT-OUT")),
            Endpoint::local(7890),
        );
        assert!(mismatched_inventory.upstreams.is_empty());
        assert!(mismatched_inventory.unresolved_local_default.is_some());

        let mut missing_proxies = runtime_with_rules("DEFAULT-OUT");
        missing_proxies.proxies_available = false;
        assert!(inventory(linked_config(), Some(missing_proxies))
            .unresolved_local_default
            .is_some());

        let mut missing_rules = runtime_with_rules("DEFAULT-OUT");
        missing_rules.rules = RoutingRulesSnapshot::default();
        assert!(inventory(linked_config(), Some(missing_rules))
            .unresolved_local_default
            .is_some());

        let mut empty_rules = runtime_with_rules("DEFAULT-OUT");
        empty_rules.rules = RoutingRulesSnapshot {
            available: true,
            ..RoutingRulesSnapshot::default()
        };
        assert!(inventory(linked_config(), Some(empty_rules))
            .unresolved_local_default
            .is_some());
    }

    #[test]
    fn configured_mode_is_a_fallback_but_does_not_guess_local_outbound() {
        let runtime = RuntimeRoutingSnapshot {
            definitions: vec![definition("DEFAULT-OUT", false, false)],
            rules: RoutingRulesSnapshot::from_api(&json!({
                "rules": [{"type": "Match", "payload": "", "proxy": "DEFAULT-OUT"}]
            })),
            proxies_available: true,
            mode: "未知".to_owned(),
            ..RuntimeRoutingSnapshot::default()
        };
        let inventory = inventory(linked_config(), Some(runtime));
        assert_eq!(inventory.mode, "rule");
        assert!(inventory.upstreams.is_empty());
        assert!(inventory.unresolved_local_default.is_some());
    }

    #[test]
    fn typed_config_keeps_valid_entries_and_discards_malformed_or_secret_fields() {
        let snapshot = config_snapshot_from_yaml(
            r#"
proxies:
  - {name: valid-node, type: socks5, server: proxy.example, port: 1080, password: node-password}
  - malformed
  - {name: '', type: ss}
  - {name: missing-type}
proxy-groups:
  - {name: ISP, type: Selector, proxies: [valid-node, '', 42]}
  - {name: missing-group-type}
proxy-providers:
  bad-provider: malformed
  empty-provider: {}
  good-provider: {type: http, url: 'https://provider.example/secret-token', path: './nodes.yaml'}
rule-providers:
  good-rules: {type: file, path: './private-rules.yaml'}
listeners:
  - {name: mixed, type: mixed, port: 7891, listen: 127.0.0.1, proxy: ISP}
  - malformed
  - {name: missing-listener-type, port: 7892}
rules:
  - DOMAIN,example.com,ISP
  - DOMAIN,missing-target.example
  - 42
  - MATCH,ISP
sub-rules:
  - {secret: hidden-sub-rule}
  - MATCH,DIRECT
"#,
        );

        assert_eq!(snapshot.proxies.len(), 1);
        assert_eq!(snapshot.proxies[0].kind, "socks5");
        assert_eq!(snapshot.groups.len(), 1);
        assert_eq!(snapshot.groups[0].member_count, 1);
        assert_eq!(snapshot.proxy_providers.len(), 1);
        assert_eq!(snapshot.proxy_providers[0].name, "good-provider");
        assert_eq!(snapshot.rule_providers.len(), 1);
        assert_eq!(snapshot.listeners.len(), 1);
        assert_eq!(snapshot.listeners[0].port, Some(7891));
        assert_eq!(snapshot.rules.len(), 2);
        assert_eq!(snapshot.default_outbound.as_deref(), Some("ISP"));
        assert_eq!(snapshot.rule_summary.total, 2);
        assert_eq!(snapshot.rule_summary.proxy_rules, 2);
        assert_eq!(snapshot.sub_rules, 2);
        assert_eq!(snapshot.invalid_entries, 10);
        let rendered = serde_json::to_string(&snapshot).unwrap();
        for forbidden in [
            "node-password",
            "secret-token",
            "provider.example",
            "private-rules.yaml",
            "hidden-sub-rule",
        ] {
            assert!(!rendered.contains(forbidden), "leaked: {forbidden}");
        }
    }

    #[test]
    fn connection_summary_counts_sampled_reject_routes_without_claiming_full_coverage() {
        let connections = vec![
            ConnectionRoute::from_api(&json!({"metadata": {}, "chains": ["ISP", "node-a"]}))
                .unwrap(),
            ConnectionRoute::from_api(&json!({"metadata": {}, "chains": ["DIRECT"]})).unwrap(),
            ConnectionRoute::from_api(&json!({"metadata": {}, "chains": ["REJECT"]})).unwrap(),
            ConnectionRoute::from_api(&json!({"metadata": {}})).unwrap(),
        ];
        assert_eq!(connections[2].disposition(), ConnectionDisposition::Reject);
        assert_eq!(ConnectionDisposition::Reject.label(), "拒绝");
        let sampled_inventory = inventory(
            linked_config(),
            Some(RuntimeRoutingSnapshot {
                connections,
                active_connections: Some(9),
                ..RuntimeRoutingSnapshot::default()
            }),
        );
        assert_eq!(sampled_inventory.connections.len(), 4);
        assert_eq!(sampled_inventory.connection_summary.total, Some(9));
        assert_eq!(sampled_inventory.connection_summary.proxy, 1);
        assert_eq!(sampled_inventory.connection_summary.direct, 1);
        assert_eq!(sampled_inventory.connection_summary.reject, 1);
        assert_eq!(sampled_inventory.connection_summary.unknown, 1);

        let without_details = inventory(
            linked_config(),
            Some(RuntimeRoutingSnapshot {
                ..RuntimeRoutingSnapshot::default()
            }),
        );
        assert_eq!(without_details.connection_summary.total, None);
        assert_eq!(without_details.connection_summary.proxy, 0);
    }

    #[test]
    fn upstream_option_serialization_omits_internal_target_and_endpoint() {
        let option = UpstreamOption {
            kind: UpstreamKind::LocalDefault,
            classification: UpstreamClassification::LocalDiscovery,
            name: "本机默认代理".to_owned(),
            target: Some("DEFAULT-OUT".to_owned()),
            endpoint: Some(Endpoint::local(7891)),
            detail: "只读发现".to_owned(),
        };
        let rendered = serde_json::to_string(&option).unwrap();
        assert!(rendered.contains("本机默认代理"));
        assert!(rendered.contains("local-discovery"));
        assert!(!rendered.contains("DEFAULT-OUT"));
        assert!(!rendered.contains("7891"));
        assert!(!format!("{option:?}").contains("127.0.0.1"));
    }

    #[test]
    fn visibility_and_name_hints_are_part_of_every_inventory() {
        let inventory = inventory(ConfigRoutingSnapshot::default(), None);
        assert_eq!(inventory.visibility_limit, VISIBILITY_LIMIT);
        assert_eq!(inventory.name_hint_notice, NAME_HINT_NOTICE);
        assert!(inventory.visibility_limit.contains("看不到其他 VPN"));
        assert!(inventory.name_hint_notice.contains("没有 ISP/住宅代理标记"));
    }
}
