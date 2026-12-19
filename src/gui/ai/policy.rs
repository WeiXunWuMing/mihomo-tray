//! Evaluate only what is known about a fresh CONNECT from Dock to the core.
//! A missing decision is different from a proven proxy route.
use crate::discovery::DiscoveryReport;
use crate::routing::{RuleDisposition as Action, RuleEntry, RuntimeRoutingSnapshot};
use ipnet::IpNet;
use std::net::IpAddr;
use std::sync::Arc;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Policy(Arc<[(Condition, Option<Action>)]>);

#[derive(PartialEq, Eq)]
enum Condition {
    Domain(String),
    Suffix(String),
    Keyword(String),
    Cidr(IpNet, bool),
    Site(Arc<super::geosite::GeoSite>),
    Port(u16),
    Always,
    Unknown,
}

pub(super) fn is_proxy(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "http"
            | "socks5"
            | "ss"
            | "ssr"
            | "shadowsocks"
            | "shadowsocksr"
            | "vmess"
            | "vless"
            | "trojan"
            | "wireguard"
            | "hysteria"
            | "hysteria2"
            | "tuic"
            | "snell"
            | "anytls"
            | "ssh"
            | "mieru"
    )
}

fn resolve(runtime: &RuntimeRoutingSnapshot, target: &str) -> Option<Action> {
    let mut name = target;
    for _ in 0..32 {
        match name {
            "DIRECT" => return Some(Action::Direct),
            "REJECT" | "REJECT-DROP" => return Some(Action::Reject),
            "PASS" | "COMPATIBLE" => return None,
            _ => {}
        }
        let node = runtime
            .definitions
            .iter()
            .find(|d| d.name == name && !d.disabled)?;
        if node.is_group {
            // A load balancer need not use the node reported by 'now'.
            if !matches!(
                node.kind.to_ascii_lowercase().as_str(),
                "selector" | "urltest" | "fallback"
            ) {
                return None;
            }
            name = node.selected.as_deref()?;
        } else {
            return match node.kind.to_ascii_lowercase().as_str() {
                "direct" => Some(Action::Direct),
                "reject" | "rejectdrop" | "reject-drop" => Some(Action::Reject),
                kind if is_proxy(kind) => Some(Action::Proxy),
                _ => None,
            };
        }
    }
    None
}

fn kind(s: &str) -> String {
    s.to_ascii_lowercase()
        .replace('-', "")
        .replace("ipcidr6", "ipcidr")
}

impl Policy {
    pub fn compile(report: &DiscoveryReport, runtime: &RuntimeRoutingSnapshot, port: u16) -> Self {
        if runtime.mode.eq_ignore_ascii_case("global") {
            return Self(Arc::new([(Condition::Always, resolve(runtime, "GLOBAL"))]));
        }
        if !runtime.mode.eq_ignore_ascii_case("rule")
            || !runtime.rules.available
            || runtime.rules.invalid_entries > 0
        {
            return Self::default();
        }
        let exe = std::env::current_exe().ok();
        let process = exe.as_deref().and_then(|p| p.file_name()?.to_str());
        let mut rules = Vec::new();
        let mut actions = std::collections::HashMap::new();
        for (index, rule) in runtime.rules.active.iter() {
            let payload = rule.payload.as_str();
            let condition = match kind(&rule.kind).as_str() {
                "domain" => Condition::Domain(payload.to_ascii_lowercase()),
                "domainsuffix" => Condition::Suffix(payload.to_ascii_lowercase()),
                "domainkeyword" => Condition::Keyword(payload.to_ascii_lowercase()),
                "inname" => match runtime.inbounds.get(&port) {
                    Some(inbound) if payload.split('/').any(|s| s.trim() == *inbound) => {
                        Condition::Always
                    }
                    Some(_) => continue,
                    None => Condition::Unknown,
                },
                "processname" => match process {
                    Some(p) if p.eq_ignore_ascii_case(payload) => Condition::Always,
                    Some(_) => continue,
                    None => Condition::Unknown,
                },
                "network" if payload.eq_ignore_ascii_case("tcp") => Condition::Always,
                "network" if payload.eq_ignore_ascii_case("udp") => continue,
                "dstport" => payload
                    .parse()
                    .map(Condition::Port)
                    .unwrap_or(Condition::Unknown),
                "inport" => match payload.parse::<u16>() {
                    Ok(p) if p == port => Condition::Always,
                    Ok(_) => continue,
                    Err(_) => Condition::Unknown,
                },
                "ipcidr" => {
                    let cfg = &report.config_routing;
                    let hint = report.configured_controller.is_some()
                        && report.configured_controller == runtime.controller
                        && cfg.total_rules == runtime.rules.total_rules
                        && cfg.no_resolve.get(index).is_some_and(|r: &RuleEntry| {
                            kind(&r.kind) == "ipcidr"
                                && r.payload == payload
                                && r.target == rule.target
                        });
                    payload
                        .parse()
                        .map(|net| Condition::Cidr(net, hint))
                        .unwrap_or(Condition::Unknown)
                }
                "match" => Condition::Always,
                "geosite" => {
                    let cfg = &report.config_routing;
                    let category = payload.to_ascii_lowercase();
                    cfg.sites
                        .get(&category)
                        .filter(|s| {
                            report.configured_controller.is_some()
                                && report.configured_controller == runtime.controller
                                && cfg.total_rules == runtime.rules.total_rules
                                && cfg.site_names.get(index) == Some(&category)
                                && runtime.rules.site_sizes.get(index) == Some(&s.count)
                        })
                        .cloned()
                        .map(Condition::Site)
                        .unwrap_or(Condition::Unknown)
                }
                // shortcut: opaque predicates require the core's DNS, process or rule-provider context.
                _ => Condition::Unknown,
            };
            let stop = matches!(condition, Condition::Always | Condition::Unknown);
            let action = *actions
                .entry(&rule.target)
                .or_insert_with(|| resolve(runtime, &rule.target));
            rules.push((condition, action));
            if stop {
                break;
            }
        }
        Self(rules.into())
    }

    pub fn known(&self) -> bool {
        self.0
            .first()
            .is_some_and(|(c, _)| !matches!(c, Condition::Unknown))
    }

    pub fn lookup(&self, host: &str, port: u16) -> Option<Action> {
        let ip = host.parse::<IpAddr>().ok();
        let host = host.to_ascii_lowercase();
        let mut possible = None;
        for (condition, action) in self.0.iter() {
            let matched = match condition {
                Condition::Domain(d) => ip.is_none() && host == *d,
                Condition::Suffix(d) => {
                    ip.is_none() && crate::presets::matches_domain_suffix(&host, d)
                }
                Condition::Keyword(d) => ip.is_none() && host.contains(d),
                Condition::Port(p) => port == *p,
                Condition::Site(site) => ip.is_none() && site.matches(&host)?,
                Condition::Cidr(net, no_resolve) => match ip {
                    Some(ip) => net.contains(&ip),
                    None if *no_resolve => false,
                    // Without DNS this rule might match. A later definite match
                    // is conclusive only if every possible outcome agrees.
                    None => {
                        let candidate = (*action)?;
                        if possible.is_some_and(|p| p != candidate) {
                            return None;
                        }
                        possible = Some(candidate);
                        continue;
                    }
                },
                Condition::Always => true,
                Condition::Unknown => return None,
            };
            if matched {
                return action.filter(|a| possible.is_none_or(|p| p == *a));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::Endpoint;
    use crate::routing::{definitions_from_proxies, RoutingRulesSnapshot};
    use serde_json::json;

    fn runtime(rules: serde_json::Value) -> RuntimeRoutingSnapshot {
        RuntimeRoutingSnapshot {
            mode: "rule".into(),
            controller: Some(Endpoint::local(9090)),
            inbounds: [(7891, "DEFAULT-MIXED")].into(),
            definitions: definitions_from_proxies(&json!({"proxies":{
                "AI":{"type":"Selector","now":"Fast","all":["Fast","DIRECT"]},
                "Fast":{"type":"URLTest","now":"Exit","all":["Exit"]},
                "Exit":{"type":"Socks5"},
                "Stop":{"type":"Selector","now":"REJECT","all":["REJECT"]},
                "Home":{"type":"Selector","now":"DIRECT","all":["DIRECT"]},
                "Loop":{"type":"Selector","now":"Loop","all":["Loop"]}
            }})),
            rules: RoutingRulesSnapshot::from_api(&json!({"rules":rules})),
            ..Default::default()
        }
    }

    #[test]
    fn real_order_no_resolve_is_never_inferred_from_the_api_alone() {
        let runtime = runtime(json!([
            {"type":"InName","payload":"other/alternate","proxy":"REJECT"},
            {"type":"ProcessName","payload":"other-process.exe","proxy":"DIRECT"},
            {"type":"IPCIDR","payload":"192.0.2.16/28","proxy":"AI"},
            {"type":"Domain","payload":"chatgpt.com","proxy":"Home","extra":{"disabled":true}},
            {"type":"DomainSuffix","payload":"chatgpt.com","proxy":"AI"},
            {"type":"Match","proxy":"Stop"}
        ]));
        let mut report = DiscoveryReport {
            configured_controller: runtime.controller.clone(),
            ..Default::default()
        };
        let cfg = &mut report.config_routing;
        cfg.total_rules = 6;
        cfg.no_resolve.insert(
            2,
            RuleEntry::from_config("IP-CIDR,192.0.2.16/28,AI,no-resolve").unwrap(),
        );
        let p = Policy::compile(&report, &runtime, 7891);
        assert_eq!(p.lookup("chatgpt.com", 443), Some(Action::Proxy));
        assert_eq!(p.lookup("192.0.2.19", 1122), Some(Action::Proxy));
        assert_eq!(p.lookup("notchatgpt.com", 443), Some(Action::Reject));
        assert_eq!(
            Policy::compile(&report, &runtime, 7892).lookup("chatgpt.com", 443),
            None
        );
        report.config_routing.no_resolve.clear();
        let without_hint = Policy::compile(&report, &runtime, 7891);
        assert_eq!(without_hint.lookup("chatgpt.com", 443), Some(Action::Proxy));
        assert_eq!(without_hint.lookup("other.example", 443), None);
    }

    #[test]
    fn unresolved_ip_ranges_must_all_agree_with_the_first_definite_match() {
        for target in ["AI", "DIRECT", "Stop", "Loop"] {
            let rt = runtime(json!([
                {"type":"IPCIDR","payload":"192.0.2.0/24","proxy":target},
                {"type":"IPCIDR","payload":"198.51.100.0/24","proxy":"AI"},
                {"type":"DomainSuffix","payload":"google.com","proxy":"AI"},
                {"type":"RuleSet","payload":"other","proxy":"DIRECT"}
            ]));
            let rules = Policy::compile(&Default::default(), &rt, 7891);
            assert_eq!(
                rules.lookup("aistudio.google.com", 443),
                (target == "AI").then_some(Action::Proxy)
            );
            assert_eq!(rules.lookup("other.example", 443), None);
        }
    }

    #[test]
    fn display_limit_does_not_change_decisions_and_opaque_rules_stop_at_their_position() {
        let mut rules = (0..120)
            .map(|i| json!({"type":"Domain","payload":format!("s{i}.example"),"proxy":"AI"}))
            .collect::<Vec<_>>();
        rules.extend([
            json!({"type":"Domain","payload":"direct.example","proxy":"Home"}),
            json!({"type":"Domain","payload":"loop.example","proxy":"Loop"}),
            json!({"type":"RuleSet","payload":"unread","proxy":"REJECT"}),
            json!({"type":"Match","proxy":"AI"}),
        ]);
        let runtime = runtime(json!(rules));
        let p = Policy::compile(&Default::default(), &runtime, 7891);
        assert_eq!(runtime.rules.rules.len(), 100);
        assert_eq!(p.lookup("s119.example", 443), Some(Action::Proxy));
        assert_eq!(p.lookup("direct.example", 443), Some(Action::Direct));
        assert_eq!(p.lookup("loop.example", 443), None);
        assert_eq!(p.lookup("unmatched.example", 443), None);
    }

    #[test]
    fn inbound_and_destination_ports_take_precedence_and_malformed_rules_stop_inference() {
        let mut rt = runtime(json!([
            {"type":"DstPort","payload":"8080","proxy":"REJECT"},
            {"type":"InName","payload":"DEFAULT-HTTP/DEFAULT-MIXED","proxy":"Home"},
            {"type":"Match","proxy":"AI"}
        ]));
        let p = Policy::compile(&Default::default(), &rt, 7891);
        assert_eq!(p.lookup("example.com", 8080), Some(Action::Reject));
        assert_eq!(p.lookup("example.com", 443), Some(Action::Direct));
        rt.rules.invalid_entries = 1;
        assert!(!Policy::compile(&Default::default(), &rt, 7891).known());
    }
}
