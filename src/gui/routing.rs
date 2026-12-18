//! Read-only routing inventory and unapplied overlay drafting UI.
//!
//! This module never calls Mihomo or Windows mutation APIs. VPN inspection is
//! requested through an explicit action handled by the application; rule
//! planning and YAML export remain separate from any live configuration change.

use crate::gui::design;
use crate::gui::worker::WorkerVpnState;
use crate::overlay::{OverlayPlan, OverlayRule, OverlaySettings, OverlayTarget};
use crate::presets::{self, AI_PRESETS};
use crate::routing::{RoutingInventory, RuleDisposition, UpstreamKind};
use crate::vpn::VpnVisibility;
use eframe::egui::{self, RichText};

#[derive(Debug, Default)]
pub struct RoutingActions {
    pub request_vpn: bool,
    pub save_drafts: bool,
    pub copy_yaml: Option<String>,
    pub export_yaml: Option<String>,
}

pub fn render(
    ui: &mut egui::Ui,
    inventory: &RoutingInventory,
    vpn: &WorkerVpnState,
    settings: &mut OverlaySettings,
    show_connections: &mut bool,
) -> RoutingActions {
    let mut actions = RoutingActions::default();

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(design::card_title("路由概览"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("只读").weak().small());
            });
        });
        ui.add_space(4.0);
        property_row(ui, "当前模式", mode_label(&inventory.mode));
        property_row(ui, "规则来源", &inventory.rules_source);
        ui.label(format!(
            "有效规则 {} / 解析总数 {} · 代理 {} · 直连 {} · 拒绝 {}",
            inventory.rule_summary.total,
            inventory.total_rules,
            inventory.rule_summary.proxy_rules,
            inventory.rule_summary.direct_rules,
            inventory.rule_summary.reject_rules,
        ));
        if inventory.truncated {
            ui.label(
                RichText::new(format!("规则列表仅显示前 {} 条。", inventory.rules.len()))
                    .weak()
                    .small(),
            );
        }
        if inventory.invalid_entries > 0 {
            ui.label(
                RichText::new(format!(
                    "配置与控制器响应中有 {} 个无法解析的条目，未计入有效规则。",
                    inventory.invalid_entries
                ))
                .small()
                .color(ui.style().visuals.warn_fg_color),
            );
        }
        if let Some(error) = inventory.error.as_deref() {
            ui.label(
                RichText::new(error)
                    .small()
                    .color(ui.style().visuals.warn_fg_color),
            );
        }
        if let Some(error) = inventory.config_error.as_deref() {
            ui.label(
                RichText::new(format!("本地配置：{error}"))
                    .small()
                    .color(ui.style().visuals.warn_fg_color),
            );
        }
        ui.add_space(4.0);
        ui.label(RichText::new(inventory.visibility_limit).weak().small());
        ui.label(RichText::new(inventory.name_hint_notice).weak().small());
    });
    ui.add_space(8.0);

    card(ui, |ui| {
        ui.label(design::card_title("可用上游"));
        ui.add_space(4.0);
        if inventory.upstreams.is_empty() {
            ui.label("当前没有可确认的可用上游；ISP/住宅代理不会显示为可选项。");
        } else {
            for upstream in &inventory.upstreams {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(upstream.kind.label()).strong());
                    ui.label(
                        RichText::new(
                            upstream
                                .target
                                .as_deref()
                                .unwrap_or("缺少实际出站名称，不可用于规划"),
                        )
                        .weak(),
                    );
                });
                ui.label(RichText::new(&upstream.detail).weak().small());
                ui.add_space(4.0);
            }
        }
        if let Some(unresolved) = inventory.unresolved_local_default.as_ref() {
            ui.label(
                RichText::new(format!("{}：{}", unresolved.name, unresolved.reason))
                    .small()
                    .color(ui.style().visuals.warn_fg_color),
            );
        }
        for unavailable in &inventory.unavailable_upstreams {
            ui.label(
                RichText::new(format!(
                    "{}（不可选）：{}",
                    unavailable.name, unavailable.reason
                ))
                .small()
                .color(ui.style().visuals.warn_fg_color),
            );
        }
    });
    ui.add_space(8.0);

    render_editor(ui, inventory, settings, &mut actions);
    ui.add_space(8.0);
    render_plan(ui, inventory, settings, &mut actions);
    ui.add_space(8.0);
    render_current_rules(ui, inventory);
    ui.add_space(8.0);
    render_listeners(ui, inventory);
    ui.add_space(8.0);
    render_connections(ui, inventory, show_connections);
    ui.add_space(8.0);
    render_vpn(ui, vpn, &mut actions);

    actions
}

fn render_editor(
    ui: &mut egui::Ui,
    inventory: &RoutingInventory,
    settings: &mut OverlaySettings,
    actions: &mut RoutingActions,
) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(design::card_title("规则草稿"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("保存规则草稿").clicked() {
                    actions.save_drafts = true;
                }
            });
        });
        ui.label(
            RichText::new(
                "草稿只保存到 Mihomo Dock 设置文件；不会写入 Mihomo 配置、重载核心或修改网络状态。",
            )
            .weak()
            .small(),
        );
        ui.horizontal(|ui| {
            if ui.button("添加 AI 服务").clicked() {
                settings.rules.push(OverlayRule {
                    service_id: AI_PRESETS.first().map(|preset| preset.id.to_owned()),
                    domain: String::new(),
                    target: default_target(inventory),
                    enabled: false,
                });
            }
            if ui.button("添加自定义域名").clicked() {
                settings.rules.push(OverlayRule {
                    service_id: None,
                    domain: String::new(),
                    target: default_target(inventory),
                    enabled: false,
                });
            }
        });

        if settings.rules.is_empty() {
            ui.label(RichText::new("尚未添加规则。可从 AI 预设开始，或输入自定义域名。").weak());
            return;
        }

        let mut remove = None;
        let mut move_up = None;
        let mut move_down = None;
        let rule_count = settings.rules.len();
        let available = available_targets(inventory);
        for (index, rule) in settings.rules.iter_mut().enumerate() {
            ui.add_space(6.0);
            design::group_frame(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut rule.enabled, "启用");
                    ui.label(RichText::new(format!("规则 {}", index + 1)).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("删除").clicked() {
                            remove = Some(index);
                        }
                        if ui.small_button("下移").clicked() && index + 1 < rule_count {
                            move_down = Some(index);
                        }
                        if ui.small_button("上移").clicked() && index > 0 {
                            move_up = Some(index);
                        }
                    });
                });

                if preset_id(rule).is_none() {
                    ui.label("自定义域名");
                    ui.text_edit_singleline(&mut rule.domain);
                    ui.label(
                        RichText::new("仅接受纯域名，例如 google.com；不接受 URL、端口或通配符。")
                            .weak()
                            .small(),
                    );
                } else {
                    let mut selected = rule.service_id.clone().unwrap_or_default();
                    let selected_label = preset_for_rule(rule)
                        .map(|preset| preset.label)
                        .unwrap_or("未知预设");
                    let _ = egui::ComboBox::from_id_salt(("overlay-preset", index))
                        .selected_text(selected_label)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for preset in AI_PRESETS {
                                ui.selectable_value(
                                    &mut selected,
                                    preset.id.to_owned(),
                                    preset.label,
                                );
                            }
                        });
                    if rule.service_id.as_deref() != Some(selected.as_str()) {
                        rule.service_id = Some(selected);
                    }
                    if let Some(preset) = preset_for_rule(rule) {
                        ui.label(
                            RichText::new(format!(
                                "{} 个域名 · {}",
                                preset.domains.len(),
                                preset.note
                            ))
                            .weak()
                            .small(),
                        );
                    } else {
                        ui.label(
                            RichText::new("保存的预设 ID 当前不存在；规划时会报告错误。")
                                .small()
                                .color(ui.style().visuals.warn_fg_color),
                        );
                    }
                }

                ui.add_enabled_ui(!available.is_empty(), |ui| {
                    ui.horizontal(|ui| {
                        ui.label("目标");
                        let mut selected = rule.target;
                        let _ = egui::ComboBox::from_id_salt(("overlay-target", index))
                            .selected_text(target_label(rule.target, inventory))
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                for target in &available {
                                    ui.selectable_value(
                                        &mut selected,
                                        *target,
                                        target_label(*target, inventory),
                                    );
                                }
                            });
                        if selected != rule.target {
                            rule.target = selected;
                        }
                    });
                });
                if !available.contains(&rule.target) {
                    ui.label(
                        RichText::new(format!(
                            "{}当前不可用；已有草稿会保留，但不会生成可应用的规则。",
                            rule.target.label()
                        ))
                        .small()
                        .color(ui.style().visuals.warn_fg_color),
                    );
                }
            });
        }

        if let Some(index) = remove {
            settings.rules.remove(index);
        } else if let Some(index) = move_up {
            settings.rules.swap(index, index - 1);
        } else if let Some(index) = move_down {
            settings.rules.swap(index, index + 1);
        }
    });
}

fn render_plan(
    ui: &mut egui::Ui,
    inventory: &RoutingInventory,
    settings: &OverlaySettings,
    actions: &mut RoutingActions,
) {
    let plan = OverlayPlan::build(&settings.rules, inventory);
    card(ui, |ui| {
        ui.label(design::card_title("未应用的规则预览"));
        ui.add_space(4.0);
        for warning in &plan.warnings {
            ui.label(RichText::new(warning).weak().small());
        }
        for error in &plan.errors {
            ui.label(
                RichText::new(error)
                    .small()
                    .color(ui.style().visuals.error_fg_color),
            );
        }
        let Some(yaml) = plan.yaml_snippet() else {
            if plan.errors.is_empty() {
                ui.label("启用至少一条有效规则后，这里会显示纯规划结果。");
            }
            return;
        };
        ui.label(format!(
            "共 {} 条规则；顺序与上方草稿一致。",
            plan.rules.len()
        ));
        let mut preview = yaml.clone();
        ui.add(
            egui::TextEdit::multiline(&mut preview)
                .font(egui::TextStyle::Monospace)
                .interactive(false)
                .desired_width(ui.available_width())
                .desired_rows(8),
        );
        ui.horizontal(|ui| {
            if ui.button("复制 YAML").clicked() {
                actions.copy_yaml = Some(yaml.clone());
            }
            if ui.button("导出 YAML 文件…").clicked() {
                actions.export_yaml = Some(yaml);
            }
        });
    });
}

fn render_current_rules(ui: &mut egui::Ui, inventory: &RoutingInventory) {
    egui::CollapsingHeader::new("当前 Mihomo 规则")
        .default_open(true)
        .show(ui, |ui| {
            if inventory.rules.is_empty() {
                ui.label(RichText::new("当前有效规则列表为空。").weak());
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("routing-current-rules")
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("routing-current-rules-grid")
                        .num_columns(4)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label("规则");
                            ui.label("目标");
                            ui.label("去向");
                            ui.label("顺序");
                            ui.end_row();
                            for (index, rule) in inventory.rules.iter().enumerate() {
                                let text = if rule.kind.eq_ignore_ascii_case("MATCH") {
                                    "MATCH".to_owned()
                                } else {
                                    format!("{},{}", rule.kind, rule.payload)
                                };
                                ui.add(egui::Label::new(text).truncate());
                                ui.add(egui::Label::new(&rule.target).truncate());
                                ui.label(disposition_label(rule.disposition));
                                ui.label((index + 1).to_string());
                                ui.end_row();
                            }
                        });
                });
        });
}

fn render_listeners(ui: &mut egui::Ui, inventory: &RoutingInventory) {
    egui::CollapsingHeader::new("配置中的监听器")
        .default_open(false)
        .show(ui, |ui| {
            if inventory.listeners.is_empty() {
                ui.label(RichText::new("配置中没有可显示的监听器。").weak());
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("routing-listeners")
                .max_height(180.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("routing-listeners-grid")
                        .num_columns(5)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label("名称");
                            ui.label("类型");
                            ui.label("监听");
                            ui.label("端口");
                            ui.label("代理");
                            ui.end_row();
                            for listener in &inventory.listeners {
                                ui.add(egui::Label::new(&listener.name).truncate());
                                ui.label(&listener.kind);
                                ui.add(
                                    egui::Label::new(listener.listen.as_deref().unwrap_or("默认"))
                                        .truncate(),
                                );
                                ui.label(
                                    listener
                                        .port
                                        .map(|port| port.to_string())
                                        .unwrap_or_else(|| "—".to_owned()),
                                );
                                ui.add(
                                    egui::Label::new(listener.proxy.as_deref().unwrap_or("—"))
                                        .truncate(),
                                );
                                ui.end_row();
                            }
                        });
                });
        });
}

fn render_connections(ui: &mut egui::Ui, inventory: &RoutingInventory, show: &mut bool) {
    egui::CollapsingHeader::new("采样连接路由")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "连接明细可能包含目标域名和进程名，默认隐藏；仅显示控制器当前返回的少量样本。",
                )
                .weak()
                .small(),
            );
            let mut requested = *show;
            if ui
                .checkbox(&mut requested, "显示采样连接明细（敏感）")
                .changed()
            {
                *show = requested;
            }
            let summary = &inventory.connection_summary;
            ui.label(format!(
                "控制器活跃连接 {}；当前采样 {} 条（代理 {} / 直连 {} / 拒绝 {} / 未知 {}）。",
                summary.total,
                inventory.connections.len(),
                summary.proxy,
                summary.direct,
                summary.reject,
                summary.unknown,
            ));
            ui.label(
                RichText::new(
                    "分类只基于采样条目，不代表全部连接；未进入 Mihomo 的直连流量不可见。",
                )
                .weak()
                .small(),
            );
            if !*show {
                return;
            }
            if inventory.connections.is_empty() {
                ui.label(RichText::new("当前没有可显示的采样连接。").weak());
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("routing-sampled-connections")
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("routing-sampled-connections-grid")
                        .num_columns(6)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label("进程");
                            ui.label("目标");
                            ui.label("目的地");
                            ui.label("链路");
                            ui.label("规则");
                            ui.label("去向");
                            ui.end_row();
                            for connection in &inventory.connections {
                                ui.add(egui::Label::new(&connection.process).truncate());
                                ui.add(
                                    egui::Label::new(if connection.host.is_empty() {
                                        "—"
                                    } else {
                                        &connection.host
                                    })
                                    .truncate(),
                                );
                                ui.add(egui::Label::new(&connection.destination).truncate());
                                ui.add(egui::Label::new(connection.chain.join(" → ")).truncate());
                                let rule = if connection.rule.is_empty() {
                                    "—".to_owned()
                                } else if connection.payload.is_empty() {
                                    connection.rule.clone()
                                } else {
                                    format!("{},{}", connection.rule, connection.payload)
                                };
                                ui.add(egui::Label::new(rule).truncate());
                                ui.label(connection.disposition().label());
                                ui.end_row();
                            }
                        });
                });
        });
}

fn render_vpn(ui: &mut egui::Ui, vpn: &WorkerVpnState, actions: &mut RoutingActions) {
    egui::CollapsingHeader::new("Windows VPN / 分流可见性")
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!vpn.busy, egui::Button::new("检查 VPN / 分流"))
                    .clicked()
                {
                    actions.request_vpn = true;
                }
                if vpn.busy {
                    ui.label("正在后台查询…");
                } else if !vpn.requested {
                    ui.label(RichText::new("尚未查询；不会在启动或后台自动执行。").weak());
                }
            });
            let Some(inventory) = vpn.inventory.as_ref() else {
                return;
            };
            ui.label(format!(
                "可见性：{} · 来源：{}",
                visibility_label(inventory.visibility),
                inventory.source
            ));
            for warning in &inventory.warnings {
                ui.label(
                    RichText::new(warning)
                        .small()
                        .color(ui.style().visuals.warn_fg_color),
                );
            }

            if !inventory.interfaces.is_empty() {
                ui.add_space(4.0);
                ui.label(design::card_title("接口"));
                egui::ScrollArea::vertical()
                    .id_salt("routing-vpn-interfaces")
                    .max_height(160.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Grid::new("routing-vpn-interfaces-grid")
                            .num_columns(4)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label("名称");
                                ui.label("类型提示");
                                ui.label("已连接");
                                ui.label("IPv4 地址");
                                ui.end_row();
                                for interface in &inventory.interfaces {
                                    ui.add(egui::Label::new(&interface.name).truncate());
                                    ui.label(interface_kind_label(&interface.kind));
                                    ui.label(if interface.connected { "是" } else { "否" });
                                    ui.label(interface.address_count.to_string());
                                    ui.end_row();
                                }
                            });
                    });
            }

            if !inventory.routes.is_empty() {
                ui.add_space(4.0);
                ui.label(design::card_title("IPv4 路由"));
                egui::ScrollArea::vertical()
                    .id_salt("routing-vpn-routes")
                    .max_height(200.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Grid::new("routing-vpn-routes-grid")
                            .num_columns(5)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label("目标网段");
                                ui.label("接口");
                                ui.label("直连");
                                ui.label("类型");
                                ui.label("度量");
                                ui.end_row();
                                for route in &inventory.routes {
                                    ui.label(format!(
                                        "{}/{}",
                                        route.destination, route.prefix_len
                                    ));
                                    ui.add(egui::Label::new(&route.interface).truncate());
                                    ui.label(if route.gateway_is_zero { "是" } else { "否" });
                                    ui.label(route_type_label(&route.route_type));
                                    ui.label(route.metric.to_string());
                                    ui.end_row();
                                }
                            });
                    });
            }

            if inventory.profiles.is_empty() {
                ui.label(
                    RichText::new("未查询 Windows 内置 VPN 连接名称；第三方 VPN 和应用级分流也不在完整覆盖范围内。")
                        .weak()
                        .small(),
                );
            } else {
                for profile in &inventory.profiles {
                    ui.label(format!(
                        "{} · {}",
                        profile.name,
                        if profile.connected { "已连接" } else { "未连接" }
                    ));
                }
            }
        });
}

fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    design::card_frame(ui.style()).show(ui, content);
}

fn property_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(value).truncate());
        });
    });
}

fn preset_id(rule: &OverlayRule) -> Option<&str> {
    rule.service_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

fn preset_for_rule(rule: &OverlayRule) -> Option<&'static presets::PresetService> {
    AI_PRESETS
        .iter()
        .find(|preset| Some(preset.id) == preset_id(rule))
}

fn routing_kind(target: OverlayTarget) -> UpstreamKind {
    match target {
        OverlayTarget::LocalDefault => UpstreamKind::LocalDefault,
        OverlayTarget::Isp => UpstreamKind::Isp,
        OverlayTarget::Residential => UpstreamKind::Residential,
    }
}

fn available_targets(inventory: &RoutingInventory) -> Vec<OverlayTarget> {
    [
        OverlayTarget::LocalDefault,
        OverlayTarget::Isp,
        OverlayTarget::Residential,
    ]
    .into_iter()
    .filter(|target| {
        inventory.upstreams.iter().any(|upstream| {
            upstream.kind == routing_kind(*target)
                && upstream
                    .target
                    .as_deref()
                    .is_some_and(|name| !name.trim().is_empty())
        })
    })
    .collect()
}

fn default_target(inventory: &RoutingInventory) -> OverlayTarget {
    available_targets(inventory)
        .into_iter()
        .next()
        .unwrap_or(OverlayTarget::LocalDefault)
}

fn target_label(target: OverlayTarget, inventory: &RoutingInventory) -> String {
    inventory
        .upstreams
        .iter()
        .find(|upstream| {
            upstream.kind == routing_kind(target)
                && upstream
                    .target
                    .as_deref()
                    .is_some_and(|name| !name.trim().is_empty())
        })
        .and_then(|upstream| upstream.target.as_deref())
        .map(|name| format!("{} · {}", target.label(), name))
        .unwrap_or_else(|| format!("{}（当前不可用）", target.label()))
}

fn disposition_label(disposition: RuleDisposition) -> &'static str {
    match disposition {
        RuleDisposition::Proxy => "代理",
        RuleDisposition::Direct => "直连",
        RuleDisposition::Reject => "拒绝",
    }
}

fn mode_label(mode: &str) -> &str {
    match mode {
        "rule" => "规则模式",
        "global" => "全局模式",
        "direct" => "直连模式",
        other => other,
    }
}

fn visibility_label(visibility: VpnVisibility) -> &'static str {
    match visibility {
        VpnVisibility::Complete => "完整",
        VpnVisibility::Partial => "部分可见",
        VpnVisibility::Unknown => "未知",
        VpnVisibility::Unavailable => "不可用",
    }
}

fn interface_kind_label(kind: &str) -> &str {
    match kind {
        "vpn_candidate" => "VPN 候选",
        "point_to_point" => "点对点",
        "tunnel" => "隧道",
        "other" => "其他/未知",
        other => other,
    }
}

fn route_type_label(kind: &str) -> &str {
    match kind {
        "other" => "其他",
        "invalid" => "无效",
        "direct" => "直连",
        "indirect" => "间接",
        "unknown" => "未知",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{ConnectionDisposition, UpstreamClassification, UpstreamOption};

    fn upstream(kind: UpstreamKind, name: &str) -> UpstreamOption {
        UpstreamOption {
            kind,
            classification: match kind {
                UpstreamKind::LocalDefault => UpstreamClassification::LocalDiscovery,
                UpstreamKind::Isp | UpstreamKind::Residential => UpstreamClassification::NameHint,
            },
            name: name.to_owned(),
            target: Some(name.to_owned()),
            endpoint: None,
            detail: String::new(),
        }
    }

    #[test]
    fn target_choices_include_only_confirmed_available_categories() {
        let inventory = RoutingInventory {
            upstreams: vec![upstream(UpstreamKind::LocalDefault, "DEFAULT")],
            ..RoutingInventory::default()
        };
        assert_eq!(
            available_targets(&inventory),
            vec![OverlayTarget::LocalDefault]
        );
        assert_eq!(default_target(&inventory), OverlayTarget::LocalDefault);
        assert!(target_label(OverlayTarget::Isp, &inventory).contains("当前不可用"));
    }

    #[test]
    fn target_without_an_actual_outbound_name_is_not_selectable() {
        let mut option = upstream(UpstreamKind::Isp, "ISP 显示名");
        option.target = None;
        let inventory = RoutingInventory {
            upstreams: vec![option],
            ..RoutingInventory::default()
        };
        assert!(available_targets(&inventory).is_empty());
        assert!(target_label(OverlayTarget::Isp, &inventory).contains("当前不可用"));
    }

    #[test]
    fn unavailable_draft_target_is_not_silently_rewritten() {
        let inventory = RoutingInventory::default();
        let rule = OverlayRule {
            target: OverlayTarget::Residential,
            ..OverlayRule::default()
        };
        assert!(!available_targets(&inventory).contains(&rule.target));
        assert_eq!(rule.target, OverlayTarget::Residential);
        assert!(target_label(rule.target, &inventory).contains("当前不可用"));
    }

    #[test]
    fn saved_preset_id_resolves_to_its_curated_label() {
        let rule = OverlayRule {
            service_id: Some("openai".to_owned()),
            ..OverlayRule::default()
        };
        let preset = preset_for_rule(&rule).expect("saved preset ID must resolve by ID");
        assert_eq!(preset.id, "openai");
        assert_eq!(preset.label, "OpenAI / ChatGPT");
        assert_eq!(preset.domains.len(), 3);

        let unknown = OverlayRule {
            service_id: Some("openai.com".to_owned()),
            ..OverlayRule::default()
        };
        assert!(preset_for_rule(&unknown).is_none());
    }

    #[test]
    fn sampled_connection_labels_do_not_claim_full_coverage() {
        assert_eq!(ConnectionDisposition::Proxy.label(), "代理");
        assert_eq!(ConnectionDisposition::Direct.label(), "直连");
        assert_eq!(ConnectionDisposition::Reject.label(), "拒绝");
        assert_eq!(ConnectionDisposition::Unknown.label(), "未知");
    }
}
