//! Read-only routing and upstream inventory.
//!
//! This module never writes a Mihomo configuration, reloads the core, changes the
//! Windows proxy, or probes remote upstreams. It combines safely parsed local YAML
//! fields with controller snapshots so the UI can distinguish definitions from
//! entries actually loaded by the running core.

use crate::config::MihomoConfig;
use crate::endpoint::{parse_proxy_server, Endpoint};
use crate::system_proxy::SystemProxy;
use serde::Serialize;
use std::path::Path;

pub const VISIBILITY_LIMIT: &str = "只能读取本地 Mihomo 配置、Windows 系统代理绕过项和控制器返回的规则/连接；看不到其他 VPN 的内部路由，也看不到未进入 Mihomo 的直连流量。";
pub const NAME_HINT_NOTICE: &str = "Mihomo 没有 ISP/住宅代理标记。当前仅按名称提示候选；是否确实为 ISP 或住宅出口仍须由你确认，未执行测速或外部 IP 查询。";
const MAX_RULES: usize = 100;
pub(crate) const MAX_CONNECTIONS: usize = 20;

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
    pub mode: String,
    /// Local proxy/listener ports declared by this configuration. They link an
    /// observed loopback endpoint to the controller without guessing by name.
    pub proxy_ports: Vec<u16>,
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
        let mut invalid = 0;
        let mut default_outbound = None;
        let mut rule_summary = RuleSummary::default();
        for rule in rules {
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
            if kind.eq_ignore_ascii_case("Match") {
                default_outbound = Some(parsed_rule.target.clone());
            }
            rule_summary.record(&parsed_rule);
            if parsed.len() < MAX_RULES {
                parsed.push(parsed_rule);
            }
        }
        Self {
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
    pub total: usize,
    pub proxy: usize,
    pub direct: usize,
    pub reject: usize,
    pub unknown: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RuntimeRoutingSnapshot {
    pub definitions: Vec<UpstreamDefinition>,
    pub rules: RoutingRulesSnapshot,
    pub connections: Vec<ConnectionRoute>,
    pub active_connections: Option<u64>,
    pub proxies_available: bool,
    pub mode: String,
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
        let (upstreams, unavailable_upstreams, unresolved_local_default) =
            select_upstreams(selected_proxy, system_proxy, runtime, config, &definitions);
        let connections: Vec<_> = runtime
            .map(|runtime| runtime.connections.clone())
            .unwrap_or_default();
        let mut connection_summary = ConnectionSummary {
            total: runtime
                .and_then(|runtime| runtime.active_connections)
                .map_or(connections.len(), |count| count as usize),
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
            existing.dialer_proxy = latest.dialer_proxy.clone();
            if latest.endpoint.is_some() {
                existing.endpoint = latest.endpoint.clone();
            }
        } else {
            definitions.push(latest.clone());
        }
    }
}

fn upstream_match(name: &str, kind: UpstreamKind) -> bool {
    let normalized = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    match kind {
        UpstreamKind::LocalDefault => false,
        UpstreamKind::Isp => normalized.contains("isp"),
        UpstreamKind::Residential => {
            normalized.contains("residential")
                || normalized.contains("住宅")
                || normalized.contains("家宽")
        }
    }
}

fn select_upstreams(
    selected_proxy: Option<&Endpoint>,
    system_proxy: &SystemProxy,
    runtime: Option<&RuntimeRoutingSnapshot>,
    config: Option<&ConfigRoutingSnapshot>,
    definitions: &[UpstreamDefinition],
) -> (
    Vec<UpstreamOption>,
    Vec<UnavailableUpstream>,
    Option<UnavailableUpstream>,
) {
    let mut options = Vec::new();
    let mut unavailable = Vec::new();
    let mut unresolved_local_default = None;
    if let Some(endpoint) = selected_proxy {
        // A listening port alone is not an outbound. Require the loaded rule
        // set and a configuration link between that port and this controller.
        let linked = config.is_some_and(|config| {
            config.proxy_ports.contains(&endpoint.port)
                || config
                    .listeners
                    .iter()
                    .any(|listener| listener.port == Some(endpoint.port))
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
            .filter(|target| {
                !target.eq_ignore_ascii_case("DIRECT")
                    && !target.eq_ignore_ascii_case("REJECT")
                    && !target.eq_ignore_ascii_case("REJECT-DROP")
            });
        if let Some(target_name) = &target {
            // The final MATCH must still name a loaded, enabled proxy or group.
            // Selection and cached health are deliberately not inferred.
            let loaded = local_runtime.is_some_and(|runtime| {
                runtime
                    .definitions
                    .iter()
                    .any(|definition| definition.name == *target_name && !definition.disabled)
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
                    "Windows 系统代理正在使用；已关联配置与运行中规则，只读发现".to_owned()
                } else {
                    "已关联配置与运行中规则；只读发现，未修改".to_owned()
                },
            });
        } else {
            unresolved_local_default = Some(UnavailableUpstream {
                kind: UpstreamKind::LocalDefault,
                name: "本机默认代理".to_owned(),
                reason: "已发现本地代理端口，但无法确认其最终 MATCH 对应的 Mihomo 出站；当前不可选"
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
        // looking until a runtime-loaded, enabled and populated candidate is
        // found instead of letting that stale entry hide a usable later one.
        let mut selected = None;
        let mut empty_group = None;
        for definition in candidates {
            let loaded = runtime
                .definitions
                .iter()
                .any(|loaded| loaded.name == definition.name && !loaded.disabled);
            if loaded && (!definition.is_group || definition.member_count > 0) {
                selected = Some(definition);
                break;
            }
            if loaded && empty_group.is_none() {
                empty_group = Some(definition);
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
        } else if let Some(definition) = empty_group {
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
        proxy_ports: config.proxy_ports(),
        ..ConfigRoutingSnapshot::default()
    };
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
        snapshot.groups.push(UpstreamDefinition {
            name: name.to_owned(),
            kind: kind.to_owned(),
            endpoint: None,
            is_group: true,
            disabled: group.disable.unwrap_or(false) || group.disabled.unwrap_or(false),
            selected: None,
            member_count,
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
    for entry in &config.routing.rules {
        let Some(rule) = entry.0.as_deref().and_then(RuleEntry::from_config) else {
            snapshot.invalid_entries += 1;
            continue;
        };
        if rule.kind.eq_ignore_ascii_case("MATCH") {
            snapshot.default_outbound = Some(rule.target.clone());
        }
        snapshot.rule_summary.record(&rule);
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
        RoutingInventory::from_snapshots(
            Some(&config),
            Some(&endpoint),
            &SystemProxy::default(),
            runtime.as_ref(),
        )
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
                definition("住宅代理", true, false),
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
        assert_eq!(snapshot.proxy_ports, vec![7891, 7892, 7893]);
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
        let inventory = inventory(
            linked_config(),
            Some(RuntimeRoutingSnapshot {
                connections,
                active_connections: Some(9),
                ..RuntimeRoutingSnapshot::default()
            }),
        );
        assert_eq!(inventory.connections.len(), 4);
        assert_eq!(inventory.connection_summary.total, 9);
        assert_eq!(inventory.connection_summary.proxy, 1);
        assert_eq!(inventory.connection_summary.direct, 1);
        assert_eq!(inventory.connection_summary.reject, 1);
        assert_eq!(inventory.connection_summary.unknown, 1);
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
