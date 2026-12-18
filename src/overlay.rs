//! GUI-independent planning for optional AI-routing overlay rules.
//!
//! Planning is deliberately side-effect free: it only reads the supplied preset
//! catalog and routing inventory, validates the requested rules, and renders a
//! YAML snippet in memory. It never writes configuration, reloads Mihomo, probes
//! an upstream, or changes system state.

#![forbid(unsafe_code)]

use crate::presets::{self, AI_PRESETS};
use crate::routing::{RoutingInventory, UpstreamKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_CUSTOM_RULES: usize = 200;
const RULE_SOURCE: &str = "DOMAIN-SUFFIX";
const UNAPPLIED_WARNING: &str =
    "以下仅为未应用的规则片段；不会写入配置、重载 Mihomo 或修改网络状态。";
const TARGET_WARNING: &str =
    "出站名称仅来自当前清单，未验证其真实身份、健康状况或出口类型；ISP/住宅标签不构成出口保证。";

/// The user-selectable upstream category for an overlay rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayTarget {
    /// The existing default outbound discovered on the local Mihomo instance.
    LocalDefault,
    /// An upstream classified by the read-only inventory as an ISP candidate.
    Isp,
    /// An upstream classified by the read-only inventory as residential.
    Residential,
}

impl OverlayTarget {
    /// Returns the stable Chinese display label for this target category.
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalDefault => "本机默认代理",
            Self::Isp => "ISP",
            Self::Residential => "住宅代理",
        }
    }

    fn routing_kind(self) -> UpstreamKind {
        match self {
            Self::LocalDefault => UpstreamKind::LocalDefault,
            Self::Isp => UpstreamKind::Isp,
            Self::Residential => UpstreamKind::Residential,
        }
    }
}

/// One persisted overlay selection.
///
/// A nonempty `service_id` selects a curated preset. An absent or blank
/// `service_id` selects the custom `domain` instead.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OverlayRule {
    pub service_id: Option<String>,
    pub domain: String,
    pub target: OverlayTarget,
    pub enabled: bool,
}

impl Default for OverlayRule {
    fn default() -> Self {
        Self {
            service_id: None,
            domain: String::new(),
            target: OverlayTarget::LocalDefault,
            enabled: false,
        }
    }
}

/// Persisted overlay selections.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OverlaySettings {
    pub rules: Vec<OverlayRule>,
}

/// A validated rule ready to be rendered as a Mihomo rule string.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PlannedRule {
    pub source: String,
    pub payload: String,
    pub target_kind: OverlayTarget,
    pub target_name: String,
}

/// The complete, side-effect-free result of planning an overlay.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct OverlayPlan {
    pub rules: Vec<PlannedRule>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl OverlayPlan {
    /// Builds a plan from ordered user selections and a read-only inventory.
    pub fn build(rules: &[OverlayRule], inventory: &RoutingInventory) -> Self {
        let mut plan = Self {
            warnings: vec![UNAPPLIED_WARNING.to_owned(), TARGET_WARNING.to_owned()],
            ..Self::default()
        };

        if !inventory.mode.eq_ignore_ascii_case("rule") {
            let mode = if inventory.mode.trim().is_empty() {
                "未知"
            } else {
                inventory.mode.trim()
            };
            plan.errors.push(format!(
                "当前 Mihomo 模式为“{mode}”，不是 rule；该模式会绕过规则，无法生成可应用的规则片段"
            ));
        }

        let custom_count = rules
            .iter()
            .filter(|rule| rule.enabled && custom_service_id(rule).is_none())
            .count();
        if custom_count > MAX_CUSTOM_RULES {
            plan.errors.push(format!(
                "启用的自定义域名规则最多 {MAX_CUSTOM_RULES} 条，当前为 {custom_count} 条；超出部分不会规划"
            ));
        }

        let mut custom_seen = 0usize;
        let mut candidates = Vec::new();
        let mut target_cache: Vec<(OverlayTarget, Option<&str>)> = Vec::new();

        for (index, rule) in rules.iter().enumerate() {
            if !rule.enabled {
                continue;
            }

            if let Some(service_id) = custom_service_id(rule) {
                let Some(preset) = AI_PRESETS.iter().find(|preset| preset.id == service_id) else {
                    plan.errors.push(format!(
                        "第 {} 条规则的预设 ID“{service_id}”不存在，未按自定义域名处理",
                        index + 1
                    ));
                    continue;
                };
                let Some(target_name) =
                    resolve_target(rule.target, inventory, &mut target_cache, &mut plan.errors)
                else {
                    continue;
                };

                for &domain in preset.domains {
                    candidates.push(PlannedRule {
                        source: RULE_SOURCE.to_owned(),
                        payload: domain.to_owned(),
                        target_kind: rule.target,
                        target_name: target_name.to_owned(),
                    });
                }
                continue;
            }

            custom_seen += 1;
            if custom_seen > MAX_CUSTOM_RULES {
                continue;
            }
            let Some(domain) = presets::normalized_domain(&rule.domain) else {
                plan.errors.push(format!(
                    "第 {} 条自定义规则的域名无效；仅接受纯域名，不接受 URL、端口、通配符、路径或 malformed 标签",
                    index + 1
                ));
                continue;
            };
            let domain = domain.to_ascii_lowercase();
            let Some(target_name) =
                resolve_target(rule.target, inventory, &mut target_cache, &mut plan.errors)
            else {
                continue;
            };
            candidates.push(PlannedRule {
                source: RULE_SOURCE.to_owned(),
                payload: domain,
                target_kind: rule.target,
                target_name: target_name.to_owned(),
            });
        }

        let mut targets_by_domain: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for rule in &candidates {
            targets_by_domain
                .entry(rule.payload.clone())
                .or_default()
                .insert(rule.target_name.clone());
        }
        for (domain, targets) in &targets_by_domain {
            if targets.len() > 1 {
                let names = targets.iter().cloned().collect::<Vec<_>>().join("、");
                plan.errors.push(format!(
                    "域名“{domain}”被规划到多个不同出站（{names}），已移除该域名的全部冲突规则"
                ));
            }
        }

        let mut seen = BTreeSet::new();
        plan.rules = candidates
            .into_iter()
            .filter(|rule| {
                if targets_by_domain
                    .get(&rule.payload)
                    .is_some_and(|targets| targets.len() > 1)
                {
                    return false;
                }
                seen.insert((rule.payload.clone(), rule.target_name.clone()))
            })
            .collect();

        plan
    }

    /// Returns whether planning completed without errors.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// Serializes valid, nonempty planned rules as a YAML sequence.
    ///
    /// The result has no top-level `rules:` key, no comments, and no final
    /// `MATCH` rule, so unmatched traffic continues through existing rules.
    pub fn yaml_snippet(&self) -> Option<String> {
        if !self.is_valid() || self.rules.is_empty() {
            return None;
        }

        let lines = self
            .rules
            .iter()
            .map(|rule| format!("{},{},{}", rule.source, rule.payload, rule.target_name))
            .collect::<Vec<_>>();
        let mut yaml = serde_yaml::to_string(&lines).ok()?;
        if !yaml.ends_with('\n') {
            yaml.push('\n');
        }
        Some(yaml)
    }
}

/// Looks up a curated preset label by its stable identifier.
pub fn preset_label(id: &str) -> Option<&'static str> {
    AI_PRESETS
        .iter()
        .find(|preset| preset.id == id)
        .map(|preset| preset.label)
}

fn custom_service_id(rule: &OverlayRule) -> Option<&str> {
    rule.service_id
        .as_deref()
        .map(str::trim)
        .filter(|service_id| !service_id.is_empty())
}

fn resolve_target<'a>(
    target: OverlayTarget,
    inventory: &'a RoutingInventory,
    cache: &mut Vec<(OverlayTarget, Option<&'a str>)>,
    errors: &mut Vec<String>,
) -> Option<&'a str> {
    if let Some((_, cached)) = cache.iter().find(|(kind, _)| *kind == target) {
        return *cached;
    }

    let resolved = match resolve_target_uncached(target, inventory) {
        Ok(name) => Some(name),
        Err(message) => {
            errors.push(message.to_owned());
            None
        }
    };
    cache.push((target, resolved));
    resolved
}

fn resolve_target_uncached(
    target: OverlayTarget,
    inventory: &RoutingInventory,
) -> Result<&str, String> {
    let upstream = inventory
        .upstreams
        .iter()
        .find(|upstream| upstream.kind == target.routing_kind());
    let label = target.label();
    let Some(upstream) = upstream else {
        let missing = match target {
            OverlayTarget::LocalDefault => {
                "当前 Mihomo 可用出站清单中没有“本机默认代理”，无法生成规则"
            }
            OverlayTarget::Isp | OverlayTarget::Residential => {
                return Err(format!(
                    "当前 Mihomo 可用出站清单中没有可用的{label}出站，无法生成规则"
                ));
            }
        };
        return Err(missing.to_owned());
    };

    upstream
        .target
        .as_deref()
        .map(str::trim)
        .filter(|name| valid_target_name(name))
        .ok_or_else(|| {
            format!("{label}出站缺少有效的实际 Mihomo 出站名称，不能使用显示名称代替或输出含分隔符的名称")
        })
}

fn valid_target_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(',')
        && !name.chars().any(char::is_control)
        && !matches!(
            name.to_ascii_uppercase().as_str(),
            "DIRECT" | "REJECT" | "REJECT-DROP"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{
        RoutingInventory, UnavailableUpstream, UpstreamClassification, UpstreamOption,
    };

    fn upstream(kind: UpstreamKind, name: &str, target: Option<&str>) -> UpstreamOption {
        UpstreamOption {
            kind,
            classification: if kind == UpstreamKind::LocalDefault {
                UpstreamClassification::LocalDiscovery
            } else {
                UpstreamClassification::NameHint
            },
            name: name.to_owned(),
            target: target.map(str::to_owned),
            endpoint: None,
            detail: String::new(),
        }
    }

    fn inventory(mode: &str, upstreams: Vec<UpstreamOption>) -> RoutingInventory {
        RoutingInventory {
            mode: mode.to_owned(),
            upstreams,
            ..RoutingInventory::default()
        }
    }

    fn custom(domain: &str, target: OverlayTarget) -> OverlayRule {
        OverlayRule {
            service_id: None,
            domain: domain.to_owned(),
            target,
            enabled: true,
        }
    }

    fn preset(service_id: &str, target: OverlayTarget) -> OverlayRule {
        OverlayRule {
            service_id: Some(service_id.to_owned()),
            domain: String::new(),
            target,
            enabled: true,
        }
    }

    fn all_upstreams() -> Vec<UpstreamOption> {
        vec![
            upstream(
                UpstreamKind::LocalDefault,
                "本机默认代理",
                Some("DEFAULT-OUT"),
            ),
            upstream(UpstreamKind::Isp, "ISP 显示名", Some("ACTUAL-ISP")),
            upstream(UpstreamKind::Residential, "住宅显示名", Some("住宅显示名")),
        ]
    }

    #[test]
    fn preset_expansion_preserves_catalog_order_and_uses_actual_target() {
        let plan = OverlayPlan::build(
            &[preset("openai", OverlayTarget::LocalDefault)],
            &inventory("RuLe", all_upstreams()),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        let openai = AI_PRESETS
            .iter()
            .find(|preset| preset.id == "openai")
            .unwrap();
        assert_eq!(plan.rules.len(), openai.domains.len());
        for (planned, domain) in plan.rules.iter().zip(openai.domains) {
            assert_eq!(planned.source, "DOMAIN-SUFFIX");
            assert_eq!(planned.payload, *domain);
            assert_eq!(planned.target_kind, OverlayTarget::LocalDefault);
            assert_eq!(planned.target_name, "DEFAULT-OUT");
        }
    }

    #[test]
    fn isp_uses_target_and_residential_requires_its_explicit_target() {
        let plan = OverlayPlan::build(
            &[
                custom("isp.example.com", OverlayTarget::Isp),
                custom("home.example.com", OverlayTarget::Residential),
            ],
            &inventory("rule", all_upstreams()),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(plan.rules[0].target_name, "ACTUAL-ISP");
        assert_eq!(plan.rules[1].target_name, "住宅显示名");
    }

    #[test]
    fn every_target_requires_an_explicit_syntactically_safe_name() {
        for kind in [
            UpstreamKind::LocalDefault,
            UpstreamKind::Isp,
            UpstreamKind::Residential,
        ] {
            for target_name in [None, Some(""), Some("DISPLAY,ONLY"), Some("DIRECT")] {
                let overlay_target = match kind {
                    UpstreamKind::LocalDefault => OverlayTarget::LocalDefault,
                    UpstreamKind::Isp => OverlayTarget::Isp,
                    UpstreamKind::Residential => OverlayTarget::Residential,
                };
                let mut routing = inventory(
                    "rule",
                    vec![upstream(kind, "显示名称不能代替实际出站", target_name)],
                );
                if let Some(upstream) = routing.upstreams.first_mut() {
                    upstream.name = "显示名称不能代替实际出站".to_owned();
                }
                let plan = OverlayPlan::build(&[custom("example.com", overlay_target)], &routing);

                assert!(!plan.is_valid(), "kind: {kind:?}, target: {target_name:?}");
                assert!(plan.rules.is_empty());
                assert_eq!(plan.yaml_snippet(), None);
                assert!(plan
                    .errors
                    .iter()
                    .any(|error| error.contains("实际 Mihomo 出站名称")));
            }
        }
    }

    #[test]
    fn local_default_missing_target_is_an_error_despite_display_name() {
        let plan = OverlayPlan::build(
            &[custom("example.com", OverlayTarget::LocalDefault)],
            &inventory(
                "rule",
                vec![upstream(UpstreamKind::LocalDefault, "本机默认代理", None)],
            ),
        );

        assert!(!plan.is_valid());
        assert!(plan
            .errors
            .iter()
            .any(|error| error.contains("实际 Mihomo 出站名称")));
        assert!(plan.rules.is_empty());
        assert_eq!(plan.yaml_snippet(), None);
    }

    #[test]
    fn unknown_preset_is_never_treated_as_custom_domain() {
        let plan = OverlayPlan::build(
            &[preset("not-a-preset", OverlayTarget::Isp)],
            &inventory("rule", all_upstreams()),
        );

        assert!(!plan.is_valid());
        assert!(plan.errors.iter().any(|error| error.contains("预设 ID")));
        assert!(plan.rules.is_empty());
    }

    #[test]
    fn custom_domain_is_trimmed_and_canonicalized_to_lowercase() {
        let plan = OverlayPlan::build(
            &[custom(" \tAPI.Example.COM.\r\n", OverlayTarget::Isp)],
            &inventory("rule", all_upstreams()),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(plan.rules[0].payload, "api.example.com");
    }

    #[test]
    fn malformed_custom_domains_produce_chinese_errors() {
        let cases = [
            "",
            " ",
            "https://example.com",
            "example.com:443",
            "*.example.com",
            "example.com/path",
            "example..com",
            "-example.com",
            "example-.com",
            "opénaï.com",
        ];

        for domain in cases {
            let plan = OverlayPlan::build(
                &[custom(domain, OverlayTarget::Isp)],
                &inventory("rule", all_upstreams()),
            );
            assert!(!plan.is_valid(), "domain: {domain:?}");
            assert!(
                plan.errors
                    .iter()
                    .any(|error| error.contains("域名无效") && error.contains("自定义")),
                "domain: {domain:?}, errors: {:?}",
                plan.errors
            );
            assert!(plan.rules.is_empty(), "domain: {domain:?}");
        }
    }

    #[test]
    fn blank_service_id_selects_custom_domain_mode() {
        let mut rule = custom("example.com", OverlayTarget::Isp);
        rule.service_id = Some(" \t ".to_owned());
        let plan = OverlayPlan::build(&[rule], &inventory("rule", all_upstreams()));

        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(plan.rules[0].payload, "example.com");
    }

    #[test]
    fn disabled_rules_are_skipped_without_validation_or_target_errors() {
        let mut unknown = preset("not-a-preset", OverlayTarget::Residential);
        unknown.enabled = false;
        let mut malformed = custom("https://example.com", OverlayTarget::LocalDefault);
        malformed.enabled = false;
        let plan = OverlayPlan::build(
            &[
                unknown,
                malformed,
                custom("example.com", OverlayTarget::Isp),
            ],
            &inventory(
                "rule",
                vec![upstream(UpstreamKind::Isp, "ISP", Some("ISP"))],
            ),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(plan.rules.len(), 1);
        assert_eq!(plan.rules[0].payload, "example.com");
    }

    #[test]
    fn unavailable_upstreams_are_not_used_for_planning() {
        let mut routing = inventory(
            "rule",
            vec![upstream(
                UpstreamKind::LocalDefault,
                "本机默认代理",
                Some("DEFAULT-OUT"),
            )],
        );
        routing.unavailable_upstreams.push(UnavailableUpstream {
            kind: UpstreamKind::Isp,
            name: "ISP".to_owned(),
            reason: "控制器未加载".to_owned(),
        });

        let plan = OverlayPlan::build(&[custom("example.com", OverlayTarget::Isp)], &routing);

        assert!(!plan.is_valid());
        assert!(plan.errors.iter().any(|error| error.contains("没有可用")));
        assert!(plan.rules.is_empty());
    }

    #[test]
    fn identical_domain_target_pairs_are_deduplicated() {
        let plan = OverlayPlan::build(
            &[
                custom(" Example.COM. ", OverlayTarget::Isp),
                custom("example.com", OverlayTarget::Isp),
                preset("openai", OverlayTarget::Isp),
                custom("openai.com", OverlayTarget::Isp),
            ],
            &inventory("rule", all_upstreams()),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        let openai = presets::find_service("openai.com").unwrap();
        assert_eq!(plan.rules.len(), 1 + openai.domains.len());
        assert_eq!(plan.rules[0].payload, "example.com");
        assert_eq!(plan.rules[1].payload, "openai.com");
        assert_eq!(plan.rules[2].payload, "chatgpt.com");
        assert_eq!(plan.rules[3].payload, "oaiusercontent.com");
    }

    #[test]
    fn conflicting_domain_targets_remove_every_conflicting_rule() {
        let plan = OverlayPlan::build(
            &[
                custom("example.com", OverlayTarget::Isp),
                custom("example.com", OverlayTarget::Isp),
                custom("other.example.com", OverlayTarget::Isp),
                custom("EXAMPLE.COM.", OverlayTarget::Residential),
                custom("example.com", OverlayTarget::Isp),
            ],
            &inventory("rule", all_upstreams()),
        );

        assert!(!plan.is_valid());
        assert!(plan
            .errors
            .iter()
            .any(|error| error.contains("多个不同出站") && error.contains("冲突")));
        assert_eq!(plan.rules.len(), 1);
        assert_eq!(plan.rules[0].payload, "other.example.com");
        assert_eq!(plan.yaml_snippet(), None);
    }

    #[test]
    fn user_order_and_preset_catalog_order_are_preserved() {
        let plan = OverlayPlan::build(
            &[
                custom("first.example.com", OverlayTarget::Isp),
                preset("anthropic", OverlayTarget::Isp),
                custom("last.example.com", OverlayTarget::Isp),
            ],
            &inventory("rule", all_upstreams()),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        let payloads = plan
            .rules
            .iter()
            .map(|rule| rule.payload.as_str())
            .collect::<Vec<_>>();
        assert_eq!(payloads[0], "first.example.com");
        assert_eq!(
            &payloads[1..payloads.len() - 1],
            presets::find_service("claude.ai").unwrap().domains
        );
        assert_eq!(payloads.last(), Some(&"last.example.com"));
    }

    #[test]
    fn non_rule_and_unknown_modes_are_rejected_case_insensitively() {
        for mode in ["global", "DIRECT", "unknown", ""] {
            let plan = OverlayPlan::build(
                &[custom("example.com", OverlayTarget::Isp)],
                &inventory(mode, all_upstreams()),
            );
            assert!(!plan.is_valid(), "mode: {mode:?}");
            assert!(plan
                .errors
                .iter()
                .any(|error| error.contains("不是 rule") && error.contains("绕过")));
            assert_eq!(plan.yaml_snippet(), None);
        }

        let plan = OverlayPlan::build(
            &[custom("example.com", OverlayTarget::Isp)],
            &inventory("RULE", all_upstreams()),
        );
        assert!(plan.is_valid(), "{:?}", plan.errors);
    }

    #[test]
    fn custom_rule_count_is_capped_at_two_hundred() {
        let rules = (0..201)
            .map(|index| custom(&format!("node{index}.example.com"), OverlayTarget::Isp))
            .collect::<Vec<_>>();
        let plan = OverlayPlan::build(&rules, &inventory("rule", all_upstreams()));

        assert!(!plan.is_valid());
        assert!(plan
            .errors
            .iter()
            .any(|error| error.contains("最多 200 条")));
        assert_eq!(plan.rules.len(), MAX_CUSTOM_RULES);
    }

    #[test]
    fn disabled_custom_rules_do_not_consume_the_custom_rule_cap() {
        let mut rules = (0..200)
            .map(|index| custom(&format!("node{index}.example.com"), OverlayTarget::Isp))
            .collect::<Vec<_>>();
        let mut disabled = custom("disabled.example.com", OverlayTarget::Isp);
        disabled.enabled = false;
        rules.push(disabled);
        let plan = OverlayPlan::build(&rules, &inventory("rule", all_upstreams()));

        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(plan.rules.len(), 200);
    }

    #[test]
    fn yaml_snippet_is_a_newline_terminated_sequence_without_rules_key_or_match() {
        let plan = OverlayPlan::build(
            &[
                preset("midjourney", OverlayTarget::Isp),
                custom("example.com", OverlayTarget::Isp),
            ],
            &inventory("rule", all_upstreams()),
        );
        let yaml = plan.yaml_snippet().unwrap();

        assert_eq!(
            yaml,
            "- DOMAIN-SUFFIX,midjourney.com,ACTUAL-ISP\n\
             - DOMAIN-SUFFIX,example.com,ACTUAL-ISP\n"
        );
        assert!(yaml.ends_with('\n'));
        assert!(!yaml.contains("rules:"));
        assert!(!yaml.contains("MATCH"));
        assert!(!yaml.contains('#'));
    }

    #[test]
    fn empty_and_invalid_plans_have_no_yaml_snippet() {
        let empty = OverlayPlan::build(&[], &inventory("rule", all_upstreams()));
        assert!(empty.is_valid());
        assert_eq!(empty.yaml_snippet(), None);

        let invalid = OverlayPlan::build(
            &[custom("https://example.com", OverlayTarget::Isp)],
            &inventory("rule", all_upstreams()),
        );
        assert!(!invalid.is_valid());
        assert_eq!(invalid.yaml_snippet(), None);
    }

    #[test]
    fn build_warnings_state_that_snippet_is_unapplied_and_targets_unverified() {
        let plan = OverlayPlan::build(&[], &inventory("rule", all_upstreams()));
        let warnings = plan.warnings.join("\n");

        assert!(warnings.contains("未应用"));
        assert!(warnings.contains("未验证"));
        assert!(warnings.contains("不构成出口保证"));
    }

    #[test]
    fn planned_rules_never_include_a_final_match_rule() {
        let plan = OverlayPlan::build(
            &[
                custom("example.com", OverlayTarget::Isp),
                custom("other.example.com", OverlayTarget::Residential),
            ],
            &inventory("rule", all_upstreams()),
        );

        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert!(plan.rules.iter().all(|rule| rule.source == "DOMAIN-SUFFIX"));
        assert!(!plan
            .rules
            .iter()
            .any(|rule| rule.payload.eq_ignore_ascii_case("match")));
    }

    #[test]
    fn preset_label_and_serde_contracts_are_stable() {
        assert_eq!(preset_label("openai"), Some("OpenAI / ChatGPT"));
        assert_eq!(preset_label("not-a-preset"), None);
        assert_eq!(
            serde_json::to_string(&OverlayTarget::LocalDefault).unwrap(),
            "\"local-default\""
        );
        assert_eq!(
            serde_json::from_str::<OverlayTarget>("\"residential\"").unwrap(),
            OverlayTarget::Residential
        );

        let settings: OverlaySettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, OverlaySettings::default());
        let rule: OverlayRule =
            serde_json::from_str(r#"{"domain":"example.com","target":"isp","enabled":true}"#)
                .unwrap();
        assert_eq!(rule.service_id, None);
        assert!(rule.enabled);
    }
}
