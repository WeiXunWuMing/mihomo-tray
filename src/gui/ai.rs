//! AI routing is live only for applications connected to the Dock entry.
mod config;
pub(crate) mod geosite;
mod migration;
pub(crate) mod mrs;
mod policy;
pub(super) mod relay;
pub(super) mod system;

use super::design;
use super::worker::AppData;
use crate::overlay::OverlayTarget as Target;
use crate::presets::{AI_PRESETS, DOWNLOADS};
use anyhow::{ensure, Context, Result};
use config::{Profile, Routes, LINES};
use eframe::egui::{self, Button, RichText, TextEdit, Ui};
use relay::{Relay, Vpn, ENTRY};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

#[derive(Default)]
struct Card {
    draft: Profile,
    editing: bool,
    test: Option<oneshot::Receiver<Result<Duration>>>,
    latency: Option<Result<Duration>>,
    removing: bool,
}

#[derive(Default)]
pub struct Page {
    verification: Arc<AtomicBool>,
    saved: Arc<Routes>,
    cards: [Card; 2],
    load_error: Option<String>,
    bind_error: Option<String>,
    vpn: Option<Vpn>,
    manual: Option<Vpn>,
    manual_port: String,
    manual_socks: bool,
    last_linked: Option<std::net::SocketAddr>,
    unresolved: [usize; AI_PRESETS.len()],
    assisted: [usize; AI_PRESETS.len()],
    session: Option<system::Session>,
    review: Option<migration::Review>,
    pending: Option<migration::Pending>,
    guard: Option<migration::Guard>,
    system_note: Option<String>,
    confirming: Option<system::State>,
    trial: Option<relay::Trial>,
    copied_trial: bool,
    relay: Option<Relay>,
    runtime: Option<Runtime>,
    pub advanced: bool,
}

impl Page {
    pub fn load() -> Self {
        let mut page = Self::default();
        if let Err(e) = system::recover() {
            page.system_note = Some(format!("恢复系统代理失败：{e}"));
        }
        match Routes::load() {
            Ok(routes) => {
                for (card, line) in page.cards.iter_mut().zip(LINES) {
                    card.draft = routes.profiles.get(&line).cloned().unwrap_or_default();
                }
                page.saved = Arc::new(routes);
                page.sync_relay();
            }
            Err(e) => page.load_error = Some(e.to_string()),
        }
        page
    }

    pub fn discover(
        &mut self,
        report: Option<&crate::discovery::DiscoveryReport>,
        runtime: Option<&crate::routing::RuntimeRoutingSnapshot>,
        upstream: Option<&crate::routing::RuntimeRoutingSnapshot>,
    ) {
        let mut vpn = report
            .and_then(|r| match &self.manual {
                Some(pinned) => Vpn::manual(r, pinned.local.address.port(), pinned.local.socks5)
                    .ok()
                    .filter(|current| current == pinned),
                None => Vpn::discover(r, runtime, upstream),
            })
            .filter(|v| {
                // Loss of a controller must not silently downgrade an existing entry to manual routing.
                v.local.controller.is_some() || self.last_linked != Some(v.local.address)
            });
        if let Some(v) = vpn.as_ref().filter(|v| v.local.controller.is_some()) {
            self.last_linked = Some(v.local.address);
        }
        if let Some(session) = &self.session {
            // Keep AI requests on the relay during a VPN outage, until the original
            // entry recovers or Windows switches to another proxy.
            let valid = self.relay.as_ref().is_some_and(Relay::running)
                && self.guard.as_ref().is_none_or(migration::Guard::running)
                && session.current().unwrap_or(true);
            if !valid {
                self.system_note = Some(match self.disconnect() {
                    Ok(()) => "代理、规则或系统设置变化，已停止系统接入。".into(),
                    Err(e) => format!("无法恢复系统代理：{e}"),
                });
            } else if vpn.as_ref().is_some_and(|v| {
                !session.matches(&v.local) || self.guard.as_ref().is_some_and(|g| !g.matches(v))
            }) {
                vpn = None;
            }
        }
        if self.vpn != vpn {
            fn owner(v: &Vpn) -> Option<(u32, u32, &crate::discovery::ControllerInfo)> {
                let hop = v.first().ok()?;
                Some((v.local.pid, hop.pid, hop.controller.as_ref()?))
            }
            if self.vpn.as_ref().and_then(owner) != vpn.as_ref().and_then(owner) {
                self.verification.store(false, Ordering::Release);
                self.verification = Arc::default();
                Arc::make_mut(&mut self.saved).enhanced = false;
            }
            self.confirming = None;
            self.vpn = vpn;
            for card in &mut self.cards {
                card.test = None;
                card.latency = None;
            }
            self.sync_relay();
        }
    }

    fn policy(&self, host: &str) -> Option<crate::routing::RuleDisposition> {
        if let Some(trial) = &self.trial {
            trial.policy(host, false)
        } else {
            self.vpn.as_ref()?.policy(host)
        }
    }

    pub(super) fn enhanced(&self) -> bool {
        self.saved.enhanced
    }

    fn extra_policy(&self, host: &str) -> Option<crate::routing::RuleDisposition> {
        if !self.enhanced() {
            return None;
        }
        if let Some(trial) = &self.trial {
            trial.policy(host, true)
        } else {
            self.vpn.as_ref()?.enhanced_policy(host)
        }
    }

    fn refresh_policy(&mut self) {
        self.assisted.fill(0);
        self.unresolved = std::array::from_fn(|index| {
            if self
                .vpn
                .as_ref()
                .is_none_or(|v| v.local.controller.is_none())
            {
                return 0;
            }
            let mut unknown = 0;
            for &d in AI_PRESETS[index].domains {
                if self.policy(d).is_none() {
                    match self.extra_policy(d) {
                        Some(crate::routing::RuleDisposition::Proxy) => self.assisted[index] += 1,
                        None => unknown += 1,
                        _ => (),
                    }
                }
            }
            unknown
        });
    }

    fn runtime(&mut self) -> Result<&Runtime> {
        if self.runtime.is_none() {
            self.runtime = Some(relay::runtime()?);
        }
        self.runtime.as_ref().context("无法启动转发线程")
    }

    fn sync_relay(&mut self) {
        self.review = None;
        if self.pending.is_some() {
            self.cancel_migration("线路或授权变化");
        }
        // A trial belongs to one immutable rule and profile snapshot.
        if self.trial.take().is_some() {
            self.system_note
                .get_or_insert_with(|| "试用已结束，请关闭试用窗口并移除应用中的临时代理。".into());
        }
        self.refresh_policy();
        self.bind_error = None;
        if self.saved.profiles.is_empty() {
            self.verification.store(false, Ordering::Release);
            self.verification = Arc::default();
            self.relay = None;
            self.runtime = None;
        } else if let Some(relay) = self.relay.as_ref().filter(|r| r.running()) {
            relay.update(
                self.saved.clone(),
                self.forward_vpn(),
                self.verification.clone(),
            );
        } else {
            let routes = self.saved.clone();
            let vpn = self.forward_vpn();
            let consent = self.verification.clone();
            match self
                .runtime()
                .and_then(|rt| Relay::start(rt, routes, vpn, consent))
            {
                Ok(relay) => self.relay = Some(relay),
                Err(e) => self.bind_error = Some(e.to_string()),
            }
        }
    }

    fn commit(&mut self, routes: Routes) -> Result<()> {
        ensure!(self.load_error.is_none(), "配置读取失败，已阻止覆盖");
        if routes.profiles.is_empty() {
            self.disconnect()?;
        }
        routes.save().context("保存失败，原有分流未改变")?;
        self.saved = Arc::new(routes);
        self.sync_relay();
        Ok(())
    }

    fn test(&mut self, index: usize, ctx: egui::Context) -> Result<()> {
        let profile = self.cards[index].draft.clone();
        profile.endpoint()?;
        let vpn = self
            .vpn
            .clone()
            .context("未发现可用的本机 VPN 代理，请先连接 VPN")?;
        let (tx, rx) = oneshot::channel();
        let consent = self.verification.clone();
        self.runtime()?.spawn(async move {
            let result = vpn.test(&profile, &consent).await;
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        self.cards[index].test = Some(rx);
        self.cards[index].latency = None;
        Ok(())
    }

    fn set_verification(&mut self, allowed: bool) {
        self.verification.store(allowed, Ordering::Release);
        if !allowed {
            // A later opt-in must not authorize work started before revocation.
            self.verification = Arc::default();
            Arc::make_mut(&mut self.saved).enhanced = false;
            self.sync_relay();
        } else if self.guard.is_some() {
            self.sync_relay();
        }
    }

    fn set_enhanced(&mut self, enabled: bool) {
        let allowed = self.verification.load(Ordering::Acquire);
        if enabled && (!allowed || self.saved.default.is_none() || self.trial.is_some()) {
            return;
        }
        if !enabled {
            // Retire the old permission for in-flight verification as well.
            self.verification.store(false, Ordering::Release);
            self.verification = Arc::new(AtomicBool::new(allowed));
        }
        Arc::make_mut(&mut self.saved).enhanced = enabled;
        self.sync_relay();
    }

    fn choose_vpn(&mut self, ui: &mut Ui, data: &AppData) {
        let Some(report) = data.discovery.as_ref() else {
            return;
        };
        if self.session.is_some() || self.trial.is_some() || self.pending.is_some() {
            return;
        }
        let mut changed = false;
        if self.manual.is_some() {
            if ui.small_button("恢复自动识别").clicked() {
                self.manual = None;
                changed = true;
            }
        } else {
            ui.menu_button("指定入口", |ui| {
                ui.set_width(310.0);
                ui.label("其他 VPN 的本机代理 · 仅本次运行");
                ui.weak("无法读取此 VPN 的规则。请确认它会通过代理节点连接 ISP 或住宅地址。");
                if let Some(port) = windows_http_port(report) {
                    if ui
                        .small_button(format!("填入 Windows 代理  127.0.0.1:{port}"))
                        .clicked()
                    {
                        self.manual_port = port.to_string();
                        self.manual_socks = false;
                    }
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.manual_socks, false, "HTTP");
                    ui.selectable_value(&mut self.manual_socks, true, "SOCKS5");
                    ui.label("127.0.0.1");
                    ui.add(
                        TextEdit::singleline(&mut self.manual_port)
                            .hint_text("端口")
                            .char_limit(5)
                            .desired_width(58.0),
                    );
                });
                let Ok(port) = self.manual_port.parse::<u16>() else {
                    return;
                };
                let candidate = Vpn::manual(report, port, self.manual_socks).and_then(|v| {
                    ensure!(
                        self.last_linked != Some(v.local.address),
                        "此端口曾关联控制器，请先恢复规则读取"
                    );
                    Ok(v)
                });
                match candidate {
                    Err(err) => {
                        ui.weak(err.to_string());
                    }
                    Ok(vpn) => {
                        let pid = vpn.local.pid;
                        let process = report
                            .listeners
                            .iter()
                            .find(|l| l.pid == pid)
                            .and_then(|l| l.process.as_deref())
                            .unwrap_or("进程名未知");
                        ui.label(format!("请确认是你的 VPN · {process} (PID {pid})"));
                        if ui.button("确认使用该入口").clicked() {
                            self.manual = Some(vpn);
                            changed = true;
                            ui.close();
                        }
                    }
                }
            });
        }
        if changed {
            self.confirming = None;
            self.discover(
                Some(report),
                data.api.as_ref().and_then(|a| a.routing.as_ref()),
                data.api.as_ref().and_then(|a| a.uplink.as_ref()),
            );
        }
    }

    fn local_proxy(&mut self, ui: &mut Ui, data: &AppData) {
        let mut change = None;
        ui.horizontal(|ui| {
            ui.label(design::card_title("本机代理"));
            self.choose_vpn(ui, data);
            if let Some(vpn) = &self.vpn {
                let protocol = if vpn.local.socks5 { "SOCKS5" } else { "HTTP" };
                ui.colored_label(
                    design::status_color(ui.ctx(), design::Status::Online),
                    format!("● {protocol}  {}", vpn.local.address),
                )
                .on_hover_text("已检测到本机代理入口，未核验公网出口。");
                if let Ok(Some(hop)) = &vpn.uplink {
                    ui.label(format!("VPN  {}", hop.address.port()))
                        .on_hover_text("二级代理通过此前置入口连接。试用期间，下载和本机默认也交给此前置 VPN。");
                }
                if vpn.local.controller.is_some() {
                    let mut allowed = self.verification.load(Ordering::Acquire);
                    if ui.checkbox(&mut allowed, "允许读连接表核验双跳")
                        .on_hover_text("仅本次运行。为每次双跳读取对应 VPN 内核的连接表。只核对当前隧道，不保存记录。核验通过后才发送代理认证。")
                        .changed() {
                        change = Some(allowed);
                    }
                } else {
                    ui.weak("VPN 选路未核验")
                        .on_hover_text("此 VPN 未关联控制器。请确认二级代理地址在 VPN 中经代理节点转发。");
                }
                if let Some(api) = data
                    .api
                    .as_ref()
                    .filter(|api| vpn.local.controller.is_some() && matches!(vpn.uplink, Ok(None)) && api.error.is_none())
                {
                    ui.weak(super::app::mode_label(&api.mode));
                    if let Some(node) = api.current_node().and_then(relay::node_label) {
                        ui.add(egui::Label::new(format!("当前选择  {node}")).truncate())
                            .on_hover_text("本机代理组当前的选择，具体连接仍按 VPN 规则分流。");
                    }
                }
            } else if self.manual.is_some() {
                ui.colored_label(ui.visuals().warn_fg_color, "指定入口已离线或归属变化，分流暂停");
            } else if data.api.as_ref().is_some_and(|api| api.error.is_none() && api.mode.eq_ignore_ascii_case("direct")) {
                ui.weak("Mihomo 为直连模式，已暂停双跳");
            } else if let Some(label) = data
                .discovery
                .as_ref()
                .and_then(|r| r.selected_proxy_label())
            {
                ui.add(egui::Label::new(format!("{label}  ·  暂不可用于分流")).truncate())
                    .on_hover_text("请确认 VPN 已开启本机 HTTP 或 SOCKS5 代理，并查看运行概览。");
            } else if data.discovery.is_none() || data.discovery_busy {
                ui.weak("正在检测本机代理…");
            } else {
                ui.weak("未检测到代理入口，请开启 VPN 的本机代理或点「指定入口」");
            }
        });
        if let Some(allowed) = change {
            self.set_verification(allowed);
        }
    }

    pub fn render(&mut self, ui: &mut Ui, data: &AppData) -> Option<Result<String>> {
        self.local_proxy(ui, data);
        ui.add_space(4.0);
        if let Some(error) = &self.load_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("{error}。已暂停分流并保留原文件。"),
            );
            if ui.button("重新读取").clicked() {
                *self = Self::load();
            }
            return None;
        }
        let mut message = None;
        ui.columns(2, |columns| {
            for (i, column) in columns.iter_mut().enumerate() {
                design::card_frame(column.style()).show(column, |ui| {
                    ui.set_min_width(ui.available_width());
                    if let Some(result) = ui.push_id(i, |ui| self.card(ui, i, data)).inner {
                        message = Some(result);
                    }
                });
            }
        });
        ui.add_space(4.0);
        let trial_space = if self.relay.is_some()
            && self
                .vpn
                .as_ref()
                .is_some_and(|v| matches!(v.uplink, Ok(Some(_))))
        {
            34.0
        } else {
            0.0
        };
        let confirm_space = if self.confirming.is_some() { 42.0 } else { 0.0 };
        let height = (ui.available_height() - 194.0 - trial_space - confirm_space).max(80.0);
        design::card_frame(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(design::card_title(format!(
                    "AI 服务  ·  {}",
                    AI_PRESETS.len()
                )));
                if self.trial.is_some() {
                    ui.weak("试用中 · 更改线路将结束试用");
                } else if self.saved.default.is_some() {
                    ui.weak("切换即保存，对新连接生效");
                }
                ui.menu_button(if self.enhanced() {"增强分流 · 开"} else {"分流设置"}, |ui| {
                    ui.set_width(326.0);
                    let api = data.api.as_ref().filter(|api| api.error.is_none());
                    let hop = self.vpn.as_ref().and_then(|v| v.first().ok());
                    let rt = hop.and_then(|h| {
                        let controller = &h.controller.as_ref()?.endpoint;
                        let api = api?;
                        [api.uplink.as_ref(), api.routing.as_ref()].into_iter().flatten()
                            .find(|rt| rt.controller.as_ref() == Some(controller))
                    });
                    if let Some(rt) = rt {
                        ui.label(format!("VPN · {} · TUN {}", super::app::mode_label(&rt.mode), super::app::tun_label(rt.tun_enabled)));
                        if rt.mode.eq_ignore_ascii_case("global") {
                            ui.weak("全局模式由 GLOBAL 组决定出口，不逐条匹配规则。");
                        } else if rt.mode.eq_ignore_ascii_case("rule") && rt.rules.available && rt.rules.invalid_entries==0 {
                            ui.weak(format!("VPN 有 {} 条启用规则。明确直连沿用原线路，拒绝或无法判断时暂停双跳。", rt.rules.active.len()));
                        } else {
                            ui.weak("无法读取当前模式的规则，双跳暂停。");
                        }
                    } else if hop.is_some_and(|h| h.controller.is_none()) {
                        ui.label("普通 VPN · 规则和 TUN 状态未知");
                        ui.weak("Dock 把二级地址交给本机代理，无法确认 VPN 是否用节点连接它。");
                    } else {
                        ui.label("暂无可用的 VPN 分流信息");
                    }
                    let eligible=rt.filter(|r|r.mode.eq_ignore_ascii_case("rule") && r.rules.available && r.rules.invalid_entries==0);
                    if eligible.is_some() || self.enhanced(){
                        ui.separator();
                        let mut enabled=self.enhanced();
                        let ready=self.saved.default.is_some() && self.verification.load(Ordering::Acquire) && self.trial.is_none();
                        if ui.add_enabled(ready || enabled,egui::Checkbox::new(&mut enabled,"增强分流 · 仅本次运行")).changed(){
                            self.set_enhanced(enabled);
                        }
                        ui.weak("读取本机规则集。对已选二跳的 AI 域名，若只剩可能直连的 IP 规则且后续走代理，优先用所选线路。每次双跳先核验 VPN 节点。");
                        if let Some(rt)=eligible {
                            if enabled {
                                ui.weak(format!("已核对 {} 个本机规则集。仅对新连接生效。",rt.rules.sets.len()));
                            }else if !ready{
                                ui.weak("先保存线路、允许核验双跳，并在试用前开启。");
                            }
                        }else{
                            ui.weak("当前无法使用增强分流，仍可取消勾选。");
                        }
                    }
                    ui.separator();
                    ui.weak("VPN 可通过 TUN 虚拟网卡接收流量。只有进入 Dock 的 AI 域名连接才可追加第二跳。悬停服务名可查看域名和判定。");
                });
                right(ui, |ui| {
                    ui.label(RichText::new("下载域名走原线路  ⓘ").weak())
                        .on_hover_ui(|ui| {
                            ui.label(format!(
                                "仅按下载域名识别，无法区分同域 HTTPS 路径。\n{}",
                                DOWNLOADS.join("\n")
                            ));
                        });
                });
            });
            ui.separator();
            if self.saved.default.is_none() {
                ui.vertical_centered(|ui| {
                    ui.set_min_height(height);
                    ui.add_space((height * 0.5 - 52.0).max(0.0));
                    ui.label(design::emphasis("先保存一条代理", 17.0));
                    ui.add_space(4.0);
                    ui.weak("首次保存的代理会用于全部 AI 服务，之后可以逐项切换。");
                    ui.add_space(16.0);
                    ui.colored_label(
                        ui.visuals().hyperlink_color,
                        "本机代理   →   ISP 或住宅代理   →   ChatGPT、Claude、Gemini 等",
                    );
                });
                return;
            }
            let mut change = None;
            egui::ScrollArea::vertical()
                .id_salt("ai-services")
                .auto_shrink([false, false])
                .max_height(height)
                .show(ui, |ui| {
                    for (index, service) in AI_PRESETS.iter().enumerate() {
                        let current = self.saved.selected(service.id);
                        ui.push_id(service.id, |ui| {
                            if index > 0 {
                                let edge = ui.available_rect_before_wrap();
                                ui.painter().hline(
                                    edge.x_range(),
                                    edge.top() - 2.0,
                                    ui.visuals().widgets.noninteractive.bg_stroke,
                                );
                            }
                            ui.horizontal(|ui| {
                                ui.set_min_height(32.0);
                                ui.label(design::emphasis(service.label, 13.0))
                                    .on_hover_ui(|ui| {
                                        ui.label(service.note);
                                        for domain in service.domains {
                                            let original=self.policy(domain);
                                            let extra=original.is_none() && current!=Target::LocalDefault;
                                            let status = match original.or_else(||extra.then(||self.extra_policy(domain)).flatten()) {
                                                Some(crate::routing::RuleDisposition::Direct) => {
                                                    "本机直连"
                                                }
                                                Some(crate::routing::RuleDisposition::Reject) => {
                                                    "本机拒绝"
                                                }
                                                Some(crate::routing::RuleDisposition::Proxy) if extra => "增强分流 · 需核验节点",
                                                Some(crate::routing::RuleDisposition::Proxy) => {
                                                    "本机代理"
                                                }
                                                None if current==Target::LocalDefault && self.vpn.is_some()=> "沿用本机线路",
                                                None if self.vpn.as_ref().is_some_and(|v| {
                                                    v.local.controller.is_some()
                                                }) =>
                                                {
                                                    "未判定，双跳暂停"
                                                }
                                                None if self.vpn.is_some() => "按所选线路转发，VPN 选路不可见",
                                                None => "等待本机代理",
                                            };
                                            ui.weak(format!("{domain}  ·  {status}"));
                                        }
                                    });
                                let unknown = self.unresolved[index];
                                if current!=Target::LocalDefault && self.assisted[index]>0 {
                                    ui.colored_label(ui.visuals().hyperlink_color,format!("增强 {}",self.assisted[index]))
                                        .on_hover_text("这些域名使用增强规则。悬停服务名查看详情。");
                                }
                                if current != Target::LocalDefault && unknown > 0 {
                                    let label = if unknown == service.domains.len() { "待判定" } else { "部分待判定" };
                                    ui.colored_label(ui.visuals().warn_fg_color, label)
                                        .on_hover_text(format!("{unknown} 个预设域名无法确定规则，已暂停这些域名的双跳。悬停服务名查看详情，或选「本机代理」沿用原线路。"));
                                }
                                right(ui, |ui| {
                                    ui.add_space(8.0);
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    for (line, name) in [
                                        (Target::Residential, "住宅"),
                                        (Target::Isp, "ISP"),
                                        (Target::LocalDefault, "本机代理"),
                                    ] {
                                        if !self.saved.available(line) {
                                            continue;
                                        }
                                        let selected = line == current;
                                        let button = if selected
                                            && !design::is_high_contrast(ui.ctx())
                                        {
                                            let accent = ui.visuals().hyperlink_color;
                                            Button::selectable(
                                                true,
                                                RichText::new(format!("✓ {name}")).color(accent),
                                            )
                                            .fill(accent.gamma_multiply(0.12))
                                            .stroke(egui::Stroke::NONE)
                                        } else {
                                            Button::selectable(selected, name)
                                        };
                                        if ui.add_sized([94.0, 26.0], button).clicked() && !selected
                                        {
                                            change = Some((service, line));
                                        }
                                    }
                                });
                            })
                        });
                    }
                });
            if let Some((service, line)) = change {
                let mut candidate = (*self.saved).clone();
                message = Some(
                    candidate
                        .select(service.id, line)
                        .and_then(|_| self.commit(candidate))
                        .map(|_| format!("{} 已切换到 {}，已保存", service.label, line.label())),
                );
            }
        });
        ui.add_space(4.0);
        design::card_frame(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if let Some(result) = self.status(ui, data) {
                message = Some(result);
            }
        });
        message
    }

    fn card(&mut self, ui: &mut Ui, i: usize, data: &AppData) -> Option<Result<String>> {
        let line = LINES[i];
        let saved = self.saved.profiles.get(&line);
        let card = &mut self.cards[i];
        if let Some(rx) = card.test.as_mut() {
            use oneshot::error::TryRecvError;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    card.latency = Some(result.context("检测中断").and_then(|r| r));
                    card.test = None;
                }
            }
        }
        let profile = &mut card.draft;
        let expanded = self.saved.default.is_none() || card.editing;
        let mut edited = false;
        ui.horizontal(|ui| {
            ui.label(design::card_title(if i == 0 {
                "ISP 代理"
            } else {
                "住宅代理"
            }));
            let previous = data
                .discovery
                .as_ref()
                .filter(|_| {
                    self.vpn
                        .as_ref()
                        .is_some_and(|v| matches!(v.uplink, Ok(Some(_))))
                })
                .and_then(|report| prior_proxy(profile, &report.config_routing.proxies));
            if let Some((protocol, port)) = previous {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("原配置 {protocol} {port}"),
                )
                .on_hover_text(
                    "旧配置中同一地址的协议或端口不同。请核对服务商给的参数，测延迟通过后再保存。",
                );
            } else if self.saved.default == Some(line) {
                ui.colored_label(ui.visuals().hyperlink_color, "默认");
            } else if saved.is_some() {
                ui.weak("已保存");
            } else {
                ui.weak("未配置");
            }
            right(ui, |ui| {
                if !expanded {
                    if ui
                        .button(if saved.is_some() {
                            "编辑"
                        } else {
                            "添加代理"
                        })
                        .clicked()
                    {
                        card.editing = true;
                    }
                    return;
                }
                ui.spacing_mut().item_spacing.x = 3.0;
                edited |= ui
                    .selectable_value(&mut profile.socks5, true, "SOCKS5")
                    .changed();
                edited |= ui
                    .selectable_value(&mut profile.socks5, false, "HTTP")
                    .changed();
            });
        });
        if expanded {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let w = ui.available_width() - ui.spacing().item_spacing.x;
                edited |= input(ui, w - 76.0, "代理地址", &mut profile.host, false);
                edited |= input(ui, 76.0, "端口", &mut profile.port, false);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                edited |= input(ui, w, "代理用户名（选填）", &mut profile.username, false);
                edited |= input(ui, w, "代理密码（选填）", &mut profile.password, true);
            });
        } else if saved.is_none() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.weak("可选，添加后保留原有分流");
            });
            return None;
        }
        if edited {
            card.editing = true;
            card.latency = None;
            card.test = None;
            card.removing = false;
        }
        ui.add_space(4.0);
        let mut save = false;
        let mut cancel = false;
        let mut remove = false;
        let mut test = false;
        let dirty = saved.map_or_else(|| *profile != Profile::default(), |p| p != profile);
        ui.horizontal(|ui| {
            if card.removing {
                ui.label(if self.saved.profiles.len() == 1 {"移除并关闭入口？"} else {"移除并重分配？"});
                remove = ui.button("确认移除").clicked();
                if ui.button("取消").clicked() {
                    card.removing = false;
                }
                return;
            }
            let busy = card.test.is_some();
            let complete = if dirty {
                profile.endpoint().is_ok()
            } else {
                saved.is_some()
            };
            test = ui
                .add_enabled(
                    !busy && self.vpn.is_some() && complete,
                    Button::new(if busy { "检测中…" } else { "测延迟" }),
                )
                .on_disabled_hover_text("请先填好代理信息并开启本机 VPN 代理")
                .on_hover_text("使用当前输入，通过本机代理测试到 api.openai.com:443 的隧道，不保存")
                .clicked();
            if let Some(result) = &card.latency {
                match result {
                    Ok(d) => {
                        ui.colored_label(
                            design::status_color(ui.ctx(), design::Status::Online),
                            format!("{} ms", d.as_millis()),
                        );
                    }
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, "失败")
                            .on_hover_text(format!("{e:#}"));
                    }
                }
            }
            right(ui, |ui| {
                if !expanded {
                    ui.weak(if profile.socks5 { "SOCKS5" } else { "HTTP" });
                    return;
                }
                save = ui
                    .add_enabled(dirty, Button::new("保存").selected(dirty))
                    .clicked();
                if self.saved.default.is_some() {
                    cancel = ui.small_button("取消").clicked();
                }
                if saved.is_some()
                    && ui
                        .small_button("移除")
                        .on_hover_text("所用服务改用剩余线路。移除最后一条会关闭入口，请同时取消应用内的代理设置。")
                        .clicked()
                {
                    card.removing = true;
                }
            });
        });
        if cancel {
            *card = Card {
                draft: saved.cloned().unwrap_or_default(),
                ..Card::default()
            };
        }
        if test {
            if let Err(e) = self.test(i, ui.ctx().clone()) {
                return Some(Err(e));
            }
        }
        if save {
            let mut candidate = (*self.saved).clone();
            let first = candidate.default.is_none();
            return Some(
                candidate
                    .put(line, self.cards[i].draft.clone())
                    .and_then(|_| self.commit(candidate))
                    .map(|_| {
                        self.cards[i].editing = false;
                        if first {
                            format!("已保存，全部 AI 服务默认使用 {}", line.label())
                        } else {
                            format!("{} 已保存，原有服务选择已保留", line.label())
                        }
                    }),
            );
        }
        if remove {
            let mut candidate = (*self.saved).clone();
            candidate.remove(line);
            return Some(self.commit(candidate).map(|_| {
                self.cards[i] = Card::default();
                format!("已移除 {}", line.label())
            }));
        }
        None
    }

    pub fn disconnect(&mut self) -> Result<()> {
        self.pending = None;
        self.review = None;
        if let Some(session) = &self.session {
            session.restore()?;
        }
        self.session = None;
        if self.guard.take().is_some() {
            if let Some(relay) = &self.relay {
                relay.update(
                    self.saved.clone(),
                    self.vpn.clone(),
                    self.verification.clone(),
                );
            }
        }
        self.confirming = None;
        Ok(())
    }

    fn connect_system(&mut self) -> Result<String> {
        let original = self.confirming.take().context("请先确认系统接入范围")?;
        self.system_note = None;
        ensure!(
            self.relay.as_ref().is_some_and(Relay::running),
            "请先保存一条代理"
        );
        let vpn = self.vpn.as_ref().context("未检测到本机代理")?;
        self.session = Some(system::Session::start(
            self.runtime.as_ref().context("转发未启动")?,
            &vpn.local,
            original,
        )?);
        Ok("已开启系统接入，支持系统自动配置的应用将在新连接使用分流".into())
    }

    fn trial_controls(&mut self, ui: &mut Ui, port: u16) -> Option<Result<String>> {
        let runtime = self.runtime.as_ref()?;
        let relay = self.relay.as_ref()?;
        if let Some(trial) = &mut self.trial {
            let mut close = false;
            let mut open = false;
            ui.horizontal(|ui| {
                ui.label(design::card_title(format!("试用 · VPN {port}")));
                let url = format!("http://{}", trial.address);
                ui.weak(&url);
                right(ui, |ui| {
                    close = ui
                        .button("结束试用")
                        .on_hover_text("请先关闭试用窗口，移除应用中的临时代理。结束后将断开试用连接。")
                        .clicked();
                    if ui
                        .button(if self.copied_trial {
                            "已复制试用入口"
                        } else {
                            "复制试用入口"
                        })
                        .on_hover_text("仅填入测试应用的 HTTPS 代理，结束试用后移除")
                        .clicked()
                    {
                        ui.ctx().copy_text(url);
                        self.copied_trial = true;
                    }
                    open = ui.button("打开试用窗口")
                        .on_hover_text("用独立的 Edge InPrivate 窗口试用当前 VPN。不会修改系统代理。结束试用前请先关此窗口。")
                        .clicked();
                });
            });
            ui.horizontal(|ui| {
                let busy = trial.testing(runtime);
                if ui.add_enabled(!busy, Button::new(if busy { "检测中…" } else { "测 ChatGPT" }))
                    .on_hover_text("按已保存的 OpenAI 线路建立 chatgpt.com 和 api.openai.com 两条隧道。不会发送网站请求。")
                    .clicked()
                {
                    trial.test_chatgpt(runtime);
                }
                match &trial.result {
                    Some(Ok(())) => {
                        ui.weak("上次检测 · 两条双跳隧道均已建立")
                            .on_hover_text("核验 VPN 节点及二级代理握手，未测试 TLS、网页或账号。");
                    }
                    Some(Err(err)) => {
                        ui.add(egui::Label::new(RichText::new(format!("上次检测 · {err:#}"))
                            .color(ui.visuals().error_fg_color)).truncate())
                            .on_hover_text(format!("{err:#}"));
                    }
                    None => { ui.weak("仅使用前置 VPN 规则，常规入口保持原状"); }
                }
            });
            if close {
                self.trial = None;
                self.refresh_policy();
            } else if open {
                return Some((|| {
                    ensure!(trial.relay.running(), "试用入口已停止，请重新试用");
                    let vpn = self.vpn.as_ref().context("VPN 已离线")?;
                    open_edge(vpn, Some(trial.address))?;
                    Ok("已请求打开 Edge 试用窗口，结束试用前请先关此窗口".into())
                })());
            }
            return None;
        }
        let mut start = false;
        ui.horizontal(|ui| {
            ui.weak(format!("保留旧托盘，单独验证 VPN {port} 的分流"));
            right(ui, |ui| {
                start = ui
                    .add_enabled(
                        self.verification.load(Ordering::Acquire),
                        Button::new("试用单 VPN"),
                    )
                    .on_disabled_hover_text("请先勾选「允许读连接表核验双跳」")
                    .on_hover_text("临时开启独立入口，只用前置 VPN 的规则。不会改系统设置。")
                    .clicked();
            });
        });
        if start {
            match relay::Trial::start(runtime, relay) {
                Ok(trial) => {
                    self.trial = Some(trial);
                    self.refresh_policy();
                    self.copied_trial = false;
                    self.confirming = None;
                }
                Err(err) => return Some(Err(err)),
            }
        }
        None
    }

    fn status(&mut self, ui: &mut Ui, data: &AppData) -> Option<Result<String>> {
        let mut message = None;
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.session.is_some() {
                    "已临时接入 · 复核 ChatGPT 双跳，失败自动撤回"
                } else {
                    "预检 ChatGPT 双跳 · 尚未改动系统设置"
                });
                if ui.button("取消接入").clicked() {
                    self.cancel_migration("已取消");
                }
            });
            return None;
        }
        let running = self.relay.as_ref().is_some_and(Relay::running);
        let needs_consent = !self.verification.load(Ordering::Acquire)
            && self
                .vpn
                .as_ref()
                .and_then(|v| v.first().ok())
                .is_some_and(|hop| {
                    self.saved.profiles.iter().any(|(line, p)| {
                        hop.needs_consent(p)
                            && AI_PRESETS
                                .iter()
                                .any(|s| self.saved.selected(s.id) == *line)
                    })
                });
        ui.horizontal(|ui| {
            if self.trial.is_some() {
                if self.session.is_some() && ui.button("关闭系统接入").clicked() {
                    message = Some(self.disconnect().map(|_| "已关闭系统接入".to_owned()));
                }
                return;
            }
            ui.label(design::card_title("分流入口"));
            if running {
                ui.weak(format!("http://{ENTRY}"));
            } else if self.saved.default.is_none() {
                ui.weak("保存代理后启用");
            }
            right(ui, |ui| {
                if self.session.is_some() {
                    if ui.button("关闭系统接入").clicked() {
                        message = Some(self.disconnect().map(|_| "已关闭系统接入".to_owned()));
                    }
                } else if running {
                    let ready = !needs_consent
                        && self.vpn.as_ref().is_some_and(|v| {
                            system::Session::eligible(&v.local) && v.uplink.is_ok()
                        });
                    if self.confirming.is_some() {
                        if ui.button("取消").clicked() {
                            self.confirming = None;
                        }
                        if ui
                            .add_enabled(ready, Button::new("确认开启").selected(true))
                            .clicked()
                        {
                            message = Some(self.connect_system());
                        }
                    } else if self.review.is_none() && ui
                        .add_enabled(ready, Button::new("系统接入"))
                        .on_disabled_hover_text("请检查本机 VPN 入口、分流规则与核验授权。普通 VPN 需要 IPv4 本机入口。")
                        .on_hover_text("让支持 Windows 自动代理脚本的应用自动使用 AI 分流")
                        .clicked()
                    {
                        if let Some(vpn) = &self.vpn {
                            match system::Session::preview(&vpn.local) {
                                Ok(state) => {
                                    self.confirming = Some(state);
                                    self.system_note = None;
                                }
                                Err(e) => self.system_note = Some(e.to_string()),
                            }
                        }
                    }
                }
                if self.session.is_none() && self.confirming.is_none()
                    && ui.button("迁移检查").on_hover_text("查看 7891 依赖，可选核验后接入").clicked() {
                    self.review = Some(migration::Review::inspect());
                }
                if running {
                    if ui
                        .add_enabled(
                            self.vpn.is_some(),
                            Button::new("打开分流窗口").selected(self.vpn.is_some()),
                        )
                        .on_hover_text(
                            "在独立的 Edge 窗口中使用分流，不更改系统代理或原窗口的站点数据",
                        )
                        .clicked()
                    {
                        message = self.vpn.as_ref().map(|vpn| {
                            open_edge(vpn, None).map(|_| "已请求打开独立 Edge 窗口".to_owned())
                        });
                    }
                    if ui
                        .button("复制入口")
                        .on_hover_text(format!("其他应用的 HTTPS 代理填 http://{ENTRY}"))
                        .clicked()
                    {
                        ui.ctx().copy_text(format!("http://{ENTRY}"));
                        message = Some(Ok("已复制，请粘贴到应用的 HTTPS 代理设置".to_owned()));
                    }
                } else if self.saved.default.is_some() && ui.button("重试").clicked() {
                    self.sync_relay();
                }
            });
        });
        let linked = self
            .vpn
            .as_ref()
            .and_then(|v| v.uplink.as_ref().ok()?.as_ref());
        if let Some(front) =
            linked.filter(|_| running && self.review.is_none() && self.guard.is_none())
        {
            let port = front.address.port();
            if let Some(result) = self.trial_controls(ui, port) {
                message = Some(result);
            }
        }
        self.migration_window(ui, data);
        let plain = self
            .vpn
            .as_ref()
            .is_some_and(|v| v.local.controller.is_none());
        if let Some(state) = &self.confirming {
            ui.label(if state.direct() {
                "临时接入 AI 的 HTTPS 请求。普通网站和下载仍不使用系统代理，退出还原。"
            } else {
                "临时接入 AI 的 HTTPS 请求并暂停自动检测。普通网站和下载沿用原代理，退出还原。"
            });
            if plain {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "无法读取 VPN 规则。AI 按所选线路转发，请确认 VPN 对二级地址走代理。",
                );
            }
        } else if let Some(note) = &self.system_note {
            ui.colored_label(ui.visuals().error_fg_color, note);
        } else if let Some(Err(reason)) = self.vpn.as_ref().map(|v| &v.uplink) {
            ui.colored_label(ui.visuals().error_fg_color, *reason);
        } else if needs_consent
            || (self.guard.is_some()
                && self.vpn.is_some()
                && !self.verification.load(Ordering::Acquire))
        {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "请在上方勾选「允许读连接表核验双跳」。核验前不会发送二级代理认证。",
            );
        } else if self.session.is_some() {
            ui.weak(if plain {
                "系统接入中 · 仅限支持 PAC 的应用 · 已指定本机 VPN，内部选路未核验"
            } else if self.vpn.is_none() {
                "系统入口保留中 · VPN 已离线或进程变化，暂停新连接。更换 VPN 后请关闭接入并重新确认。"
            } else if let Some(guard) = &self.guard {
                guard.status()
            } else {
                "系统接入中 · 仅限支持 PAC 的应用 · 无法确认双跳时暂停该连接"
            });
        }
        if self.saved.default.is_none() {
            ui.weak("保存后可选系统接入或独立窗口。默认保持原有系统设置。");
        } else if !running {
            ui.colored_label(
                ui.visuals().error_fg_color,
                self.bind_error.as_deref().unwrap_or("分流入口未启动"),
            );
        } else if self.vpn.is_none() {
            ui.weak("线路已保存。请开启本机 HTTP 或 SOCKS5 代理，分流入口不会自行直连。");
        } else if let Some(relay) = self
            .trial
            .as_ref()
            .map(|trial| &trial.relay)
            .or(self.relay.as_ref())
        {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            relay.with_hit(|hit| {
                if let Some(hit) = hit {
                    let via = if hit.download {
                        "下载"
                    } else if hit.target == Target::LocalDefault {
                        "原线路"
                    } else {
                        hit.target.label()
                    };
                    ui.horizontal(|ui| {
                        ui.weak(format!("{} 秒前", hit.when.elapsed().as_secs()));
                        match &hit.elapsed {
                            Ok(elapsed) => {
                                ui.colored_label(
                                    design::status_color(ui.ctx(), design::Status::Online),
                                    format!(
                                        "{}隧道已建立 · {} ms",
                                        if self.trial.is_some() { "试用" } else { "" },
                                        elapsed.as_millis()
                                    ),
                                );
                            }
                            Err(reason) => {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    if self.trial.is_some() {
                                        "试用连接失败"
                                    } else {
                                        "连接失败"
                                    },
                                )
                                .on_hover_text(reason);
                            }
                        }
                        if hit.target == Target::LocalDefault {
                            ui.label(format!("本机代理 → {}（{via}）", hit.service));
                        } else {
                            let entry =
                                hit.port.map(|p| format!("本机 {p} → ")).unwrap_or_default();
                            let proof = match (hit.verified, &hit.verified_node) {
                                (true, Some(node)) => format!(" · 已核验 {node}"),
                                (true, None) => " · 已核验 VPN 节点".into(),
                                _ => String::new(),
                            };
                            let source = if hit.enhanced { "增强 · " } else { "" };
                            let route = format!("{source}{entry}{via} → {}{proof}", hit.service);
                            ui.add(egui::Label::new(&route).truncate())
                                .on_hover_text(route);
                        }
                    });
                } else if self.trial.is_some() {
                    ui.weak("等待试用连接。仅显示试用入口的结果，常规入口继续工作。");
                } else if !needs_consent && self.vpn.as_ref().is_some_and(|v| v.uplink.is_ok()) {
                    if self.session.is_some() {
                        ui.weak("等待 AI 连接。已建立的连接可能需要重新打开。");
                    } else if self.confirming.is_none() && self.system_note.is_none() {
                        ui.weak("等待 AI 连接。可开启系统接入、使用分流窗口或复制入口。");
                    }
                }
            });
        }
        message
    }
}

// Show only a unique same-host reference. Never import or probe the old account.
fn prior_proxy(
    profile: &Profile,
    proxies: &[crate::routing::UpstreamDefinition],
) -> Option<(&'static str, u16)> {
    let current = profile.endpoint().ok()?;
    let mut candidates = proxies.iter().filter(|p| {
        !p.disabled
            && !p.is_group
            && p.dialer_proxy.is_some()
            && p.endpoint
                .as_ref()
                .is_some_and(|e| e.host.eq_ignore_ascii_case(&current.host))
    });
    let proxy = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let socks = match proxy.kind.to_ascii_lowercase().as_str() {
        "socks5" => true,
        "http" => false,
        _ => return None,
    };
    let port = proxy.endpoint.as_ref()?.port;
    (socks != profile.socks5 || port != current.port)
        .then_some((if socks { "SOCKS5" } else { "HTTP" }, port))
}

fn windows_http_port(report: &crate::discovery::DiscoveryReport) -> Option<u16> {
    let system = &report.system_proxy;
    let endpoint = system.endpoint.as_ref()?;
    (system.enabled
        && system.protocol == Some(crate::endpoint::ProxyProtocol::Http)
        && endpoint.host == "127.0.0.1"
        && Vpn::manual(report, endpoint.port, false).is_ok())
    .then_some(endpoint.port)
}

fn right(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), draw);
}

fn input(ui: &mut Ui, width: f32, label: &'static str, value: &mut String, password: bool) -> bool {
    ui.add_sized(
        [width, 28.0],
        TextEdit::singleline(value)
            .id_salt(label)
            .password(password)
            .hint_text(label)
            .desired_width(width)
            .char_limit(255),
    )
    .on_hover_text(label)
    .changed()
}

fn open_edge(vpn: &Vpn, trial: Option<std::net::SocketAddr>) -> Result<()> {
    let exe = ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|base| std::path::PathBuf::from(base).join(r"Microsoft\Edge\Application\msedge.exe"))
        .find(|path| path.is_file())
        .context("未找到 Edge，请复制入口到应用的 HTTPS 代理设置")?;
    edge_command(&exe, vpn, trial)?
        .spawn()
        .context("启动 Edge 失败")?;
    Ok(())
}

fn edge_command(
    exe: &std::path::Path,
    vpn: &Vpn,
    trial: Option<std::net::SocketAddr>,
) -> Result<std::process::Command> {
    let mut cmd = std::process::Command::new(exe);
    let (profile, entry) = if let Some(address) = trial {
        // Edge can reuse an existing profile's process and ignore a changed proxy.
        ensure!(
            address.ip().is_loopback() && address.port() != 0,
            "试用入口无效"
        );
        cmd.args(["--inprivate", "--disable-background-mode", "--disable-quic"]);
        let dir = format!("MihomoDock-Trial-{}-{}", std::process::id(), address.port());
        (std::env::temp_dir().join(dir), address.to_string())
    } else {
        let profile = std::env::var_os("LOCALAPPDATA").context("找不到浏览器数据目录")?;
        (
            std::path::PathBuf::from(profile).join(r"MihomoDock\Edge"),
            ENTRY.to_owned(),
        )
    };
    let hop = if trial.is_some() {
        vpn.first()?
    } else {
        &vpn.local
    };
    let first = if hop.socks5 { "socks5" } else { "http" };
    cmd.arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!(
            "--proxy-server=http={first}://{};https=http://{entry}",
            hop.address
        ))
        .args(["--no-first-run", "--new-window", "about:blank"]);
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionData, ActionRequest, Role, TreeId};

    #[test]
    fn first_run_has_two_independent_forms_and_typing_never_saves() {
        let ctx = egui::Context::default();
        design::apply(&ctx);
        ctx.enable_accesskit();
        let mut page = Page::default();
        let mut frame = |events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(696.0, 650.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(page.render(ui, &AppData::default()).is_none());
                    assert!(ui.min_rect().bottom() <= 650.0);
                },
            );
            out.textures_delta.clear();
            out.platform_output.accesskit_update.unwrap().nodes
        };
        let nodes = frame(vec![]);
        assert!(!nodes
            .iter()
            .any(|(_, n)| n.label() == Some("OpenAI / ChatGPT")));
        assert_eq!(
            nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::TextInput)
                .count(),
            6
        );
        let fields: Vec<_> = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::PasswordInput)
            .collect();
        assert_eq!(fields.len(), 2);
        assert_ne!(fields[0].0, fields[1].0);
        let updated = frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: fields[0].0,
            data: Some(ActionData::Value("test-only-secret".into())),
        })]);
        assert!(!updated
            .iter()
            .any(|(_, n)| n.value().is_some_and(|v| v.contains("test-only-secret"))));
        assert_eq!(
            page.cards
                .iter()
                .filter(|c| c.draft.password == "test-only-secret")
                .count(),
            1
        );
        assert!(page.saved.profiles.is_empty());
        assert!(page.runtime.is_none() && page.relay.is_none());
    }
}
