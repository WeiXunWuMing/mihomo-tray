//! Evaluate only what is known about a fresh CONNECT from Dock to the core.
//! A missing decision is different from a proven proxy route.
use crate::discovery::DiscoveryReport;
use crate::routing::{RuleDisposition as Action, RuleEntry, RuntimeRoutingSnapshot};
use ipnet::IpNet;
use std::net::IpAddr;
use std::sync::Arc;

const MAX_PORT_RANGES: usize = 28;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Policy(Arc<[(Condition, Option<Action>)]>);

#[derive(PartialEq, Eq)]
struct PortRanges(Box<[(u16, u16)]>);

impl PortRanges {
    // Accept ordinary Mihomo lists and inclusive ranges. Do not guess for
    // reversed bounds, empty segments or ports requiring integer truncation.
    fn parse(payload: &str) -> Option<Self> {
        fn number(s: &str) -> Option<u16> {
            let s = s.trim();
            if !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse().ok()
        }

        let mut ranges = Vec::new();
        for segment in payload.split(['/', ',']) {
            if ranges.len() == MAX_PORT_RANGES {
                return None;
            }
            let (start, end) = segment.split_once('-').unwrap_or((segment, segment));
            let bounds = (number(start)?, number(end)?);
            if bounds.0 > bounds.1 {
                return None;
            }
            ranges.push(bounds);
        }
        Some(Self(ranges.into_boxed_slice()))
    }

    fn contains(&self, port: u16) -> bool {
        self.0
            .iter()
            .any(|&(start, end)| port >= start && port <= end)
    }
}

#[derive(PartialEq, Eq)]
enum Condition {
    Domain(String),
    Suffix(String),
    Keyword(String),
    Cidr(IpNet, bool),
    Provider(Arc<super::mrs::Set>),
    GeoIp,
    Site(Arc<super::geosite::GeoSite>),
    Port(PortRanges),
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
                "dstport" => PortRanges::parse(payload)
                    .map(Condition::Port)
                    .unwrap_or(Condition::Unknown),
                "inport" => match PortRanges::parse(payload) {
                    Some(ranges) if ranges.contains(port) => Condition::Always,
                    Some(_) => continue,
                    None => Condition::Unknown,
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
                "ruleset" => runtime
                    .rules
                    .sets
                    .get(payload)
                    .cloned()
                    .map(Condition::Provider)
                    .unwrap_or(Condition::Unknown),
                "geoip"
                    if payload.eq_ignore_ascii_case("private")
                        || payload.eq_ignore_ascii_case("cn") =>
                {
                    Condition::GeoIp
                }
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
        self.evaluate(host, port, false)
    }

    /// Only for an explicitly enabled AI destination. Never for the ISP
    /// endpoint, arbitrary user input, or to infer the VPN's actual decision.
    pub(super) fn enhanced(&self, host: &str) -> Option<Action> {
        let host = crate::presets::normalized_domain(host)?;
        if crate::presets::find_service(host).is_none()
            || crate::presets::is_download(host)
            || crate::presets::matches_domain_suffix(host, "oaistatsig.com")
        {
            return None;
        }
        self.evaluate(host, 443, true)
    }

    fn evaluate(&self, host: &str, port: u16, enhanced: bool) -> Option<Action> {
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
                Condition::Port(ranges) => ranges.contains(port),
                Condition::Site(site) => ip.is_none() && site.matches(&host)?,
                Condition::Provider(set) if enhanced => match set.as_ref() {
                    super::mrs::Set::Domain(domains) => domains.matches(&host)?,
                    super::mrs::Set::Ip if *action == Some(Action::Direct) => continue,
                    _ => return None,
                },
                Condition::GeoIp if enhanced && *action == Some(Action::Direct) => continue,
                Condition::Provider(_) | Condition::GeoIp => return None,
                Condition::Cidr(net, no_resolve) => match ip {
                    Some(ip) => net.contains(&ip),
                    None if *no_resolve => false,
                    // Opt-in gives an explicit AI hostname precedence over
                    // potential IP direct rules without resolving it locally.
                    None if enhanced && net.prefix_len() > 0 && *action == Some(Action::Direct) => {
                        continue
                    }
                    None if enhanced && *action != Some(Action::Proxy) => return None,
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
    fn enhanced_only_relaxes_ip_direct_for_curated_ai() {
        let mut rt = runtime(json!([
            {"type":"IPCIDR","payload":"192.168.0.0/16","proxy":"Home"},
            {"type":"GeoIP","payload":"private","proxy":"DIRECT"},
            {"type":"RuleSet","payload":"local","proxy":"DIRECT"},
            {"type":"Domain","payload":"blocked.openai.com","proxy":"Stop"},
            {"type":"Domain","payload":"home.openai.com","proxy":"Home"},
            {"type":"Match","proxy":"AI"}
        ]));
        let compile =
            |rt: &RuntimeRoutingSnapshot| Policy::compile(&DiscoveryReport::default(), rt, 7891);
        assert_eq!(compile(&rt).enhanced("chatgpt.com"), None);
        rt.rules
            .sets
            .insert("local".into(), Arc::new(crate::gui::RuleSet::Ip));
        let policy = compile(&rt);
        assert_eq!(policy.lookup("chatgpt.com", 443), None);
        assert_eq!(policy.enhanced("CHATGPT.com."), Some(Action::Proxy));
        assert_eq!(policy.enhanced("blocked.openai.com"), Some(Action::Reject));
        assert_eq!(policy.enhanced("home.openai.com"), Some(Action::Direct));
        for name in [
            "downloads.chatgpt.com",
            "desktop-release.openai.com",
            "oaistatsig.com",
            "events.oaistatsig.com",
            "isp.example",
            "1.1.1.1",
            "google.com",
            "notchatgpt.com",
        ] {
            assert_eq!(policy.enhanced(name), None, "{name}");
        }
        rt.rules.invalid_entries = 1;
        assert_eq!(compile(&rt).enhanced("chatgpt.com"), None);
        rt.rules.invalid_entries = 0;
        rt.mode = "direct".into();
        assert_eq!(compile(&rt).enhanced("chatgpt.com"), None);
    }

    #[test]
    fn enhanced_stops_at_possible_reject_unknown_or_global_direct() {
        for (kind, payload, target) in [
            ("IPCIDR", "192.168.0.0/16", "Stop"),
            ("GeoIP", "CN", "REJECT"),
            ("IPCIDR", "0.0.0.0/0", "DIRECT"),
            ("IPCIDR", "::/0", "Home"),
            ("GeoIP", "private", "Loop"),
            ("GeoIP", "other", "DIRECT"),
            ("DstPort", "bad", "DIRECT"),
            ("RuleSet", "unknown", "DIRECT"),
            ("RuleSet", "ip", "Stop"),
            ("RuleSet", "ip", "Loop"),
            ("DomainRegex", ".*", "Stop"),
            ("Match", "", "Loop"),
        ] {
            let mut rt = runtime(json!([
                {"type":"IPCIDR","payload":"10.0.0.0/8","proxy":"Home"},
                {"type":kind,"payload":payload,"proxy":target},
                {"type":"Match","proxy":"AI"}
            ]));
            rt.rules
                .sets
                .insert("ip".into(), Arc::new(crate::gui::RuleSet::Ip));
            let policy = Policy::compile(&DiscoveryReport::default(), &rt, 7891);
            assert_eq!(
                policy.enhanced("chatgpt.com"),
                None,
                "{kind} {payload} {target}"
            );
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

    #[test]
    fn dst_and_in_port_lists_and_ranges_match_positive_and_boundary_cases() {
        let rt = runtime(json!([
            {"type":"InPort","payload":"7890/7892-7895","proxy":"Stop"},
            {"type":"DstPort","payload":"80/443,8000-8080/ 9000 - 9002 ","proxy":"AI"},
            {"type":"DstPort","payload":"0/65535","proxy":"Stop"},
            {"type":"DstPort","payload":"1234-1234","proxy":"Home"},
            {"type":"Match","proxy":"Home"}
        ]));
        let p = Policy::compile(&Default::default(), &rt, 7891);
        // Positive matches (single ports, ranges, domain & IP)
        for port in [80, 443, 8000, 8042, 8080, 9000, 9001, 9002] {
            assert_eq!(p.lookup("example.com", port), Some(Action::Proxy));
            assert_eq!(p.lookup("192.0.2.10", port), Some(Action::Proxy));
        }
        // Boundary u16 min/max and single-point range
        assert_eq!(p.lookup("example.com", 0), Some(Action::Reject));
        assert_eq!(p.lookup("example.com", 65535), Some(Action::Reject));
        assert_eq!(p.lookup("example.com", 1234), Some(Action::Direct));
        // Range edge misses fall through to Match -> Home (Direct)
        for port in [79, 81, 442, 444, 7999, 8081, 8999, 9003, 1233, 1235] {
            assert_eq!(p.lookup("example.com", port), Some(Action::Direct));
        }
        // Full u16 range 0-65535 matches everything
        let all_ports = runtime(json!([
            {"type":"DstPort","payload":"0-65535","proxy":"AI"},
            {"type":"Match","proxy":"Home"}
        ]));
        let all_p = Policy::compile(&Default::default(), &all_ports, 7891);
        assert_eq!(all_p.lookup("example.com", 0), Some(Action::Proxy));
        assert_eq!(all_p.lookup("example.com", 443), Some(Action::Proxy));
        assert_eq!(all_p.lookup("example.com", 65535), Some(Action::Proxy));
        // Matching InPort list/range wins over later rules
        for inbound in [7890, 7892, 7893, 7895] {
            let hit = Policy::compile(&Default::default(), &rt, inbound);
            assert_eq!(hit.lookup("example.com", 443), Some(Action::Reject));
        }
        // Non-matching InPort edges do not trigger the Stop rule
        for inbound in [7889, 7891, 7896] {
            let miss = Policy::compile(&Default::default(), &rt, inbound);
            assert_eq!(miss.lookup("example.com", 443), Some(Action::Proxy));
        }
    }

    #[test]
    fn port_range_segment_limit_matches_upstream_twenty_eight() {
        let twenty_eight = (1..=28)
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join("/");
        let rt_ok = runtime(json!([
            {"type":"DstPort","payload":twenty_eight,"proxy":"AI"},
            {"type":"Match","proxy":"Home"}
        ]));
        let p_ok = Policy::compile(&Default::default(), &rt_ok, 7891);
        assert!(p_ok.known());
        assert_eq!(p_ok.lookup("example.com", 1), Some(Action::Proxy));
        assert_eq!(p_ok.lookup("example.com", 28), Some(Action::Proxy));
        assert_eq!(p_ok.lookup("example.com", 29), Some(Action::Direct));

        let twenty_nine = (1..=29)
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join("/");
        let rt_too_many = runtime(json!([
            {"type":"DstPort","payload":twenty_nine,"proxy":"Stop"},
            {"type":"Match","proxy":"AI"}
        ]));
        let p_too_many = Policy::compile(&Default::default(), &rt_too_many, 7891);
        assert!(!p_too_many.known());
        assert_eq!(p_too_many.lookup("example.com", 1), None);
        assert_eq!(p_too_many.lookup("example.com", 443), None);
    }

    #[test]
    fn malformed_or_ambiguous_port_payloads_stop_inference_conservatively() {
        assert!(PortRanges::parse("").is_none());
        assert!(PortRanges::parse("   ").is_none());

        let invalid_payloads = [
            "*",
            "65536",
            "70000",
            "80-65536",
            "8080-8000",
            "80-90-100",
            "-80",
            "80-",
            "-",
            "+80",
            "80-+443",
            "80//443",
            "/80",
            "80/",
            "80,,443",
            "80/ /443",
            "[80]",
            "http",
            "80:443",
            "80 443",
        ];

        for rule_type in ["DstPort", "InPort"] {
            for payload in invalid_payloads {
                let rt = runtime(json!([
                    {"type":rule_type,"payload":payload,"proxy":"Stop"},
                    {"type":"Match","proxy":"AI"}
                ]));
                let p = Policy::compile(&Default::default(), &rt, 7891);
                assert!(
                    !p.known(),
                    "{rule_type} payload {payload:?} must be unknown"
                );
                assert_eq!(
                    p.lookup("example.com", 443),
                    None,
                    "{rule_type} payload {payload:?} must not fall through to Match"
                );
            }
        }
    }

    #[test]
    fn port_rules_preserve_first_match_order_and_unresolved_cidr_safety() {
        let rt = runtime(json!([
            {"type":"DstPort","payload":"80/443","proxy":"Home"},
            {"type":"DstPort","payload":"443","proxy":"AI"},
            {"type":"DstPort","payload":"8080-8000","proxy":"Stop"},
            {"type":"Match","proxy":"AI"}
        ]));
        let p = Policy::compile(&Default::default(), &rt, 7891);
        assert!(p.known());
        // First matching rule wins over later overlapping DstPort
        assert_eq!(p.lookup("example.com", 443), Some(Action::Direct));
        assert_eq!(p.lookup("example.com", 80), Some(Action::Direct));
        // Unmatched traffic hits the malformed DstPort rule and stops instead of falling through
        assert_eq!(p.lookup("example.com", 8080), None);
        assert_eq!(p.lookup("example.com", 8443), None);

        // Unresolved IP-CIDR before a matching InPort range still requires agreement
        let cidr_disagree = runtime(json!([
            {"type":"IPCIDR","payload":"192.0.2.0/24","proxy":"Home"},
            {"type":"InPort","payload":"7890-7892","proxy":"AI"}
        ]));
        let p_disagree = Policy::compile(&Default::default(), &cidr_disagree, 7891);
        assert_eq!(p_disagree.lookup("example.com", 443), None);
        assert_eq!(p_disagree.lookup("192.0.2.5", 443), Some(Action::Direct));
        assert_eq!(p_disagree.lookup("198.51.100.5", 443), Some(Action::Proxy));

        let cidr_agree = runtime(json!([
            {"type":"IPCIDR","payload":"192.0.2.0/24","proxy":"AI"},
            {"type":"InPort","payload":"7890-7892","proxy":"AI"}
        ]));
        let p_agree = Policy::compile(&Default::default(), &cidr_agree, 7891);
        assert_eq!(p_agree.lookup("example.com", 443), Some(Action::Proxy));
    }
}
