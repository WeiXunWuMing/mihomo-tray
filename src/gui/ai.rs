//! AI routing is live only for applications connected to the Dock entry.
mod config;
pub(crate) mod geosite;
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
    last_linked: Option<std::net::SocketAddr>,
    unresolved: [usize; AI_PRESETS.len()],
    session: Option<system::Session>,
    system_note: Option<String>,
    confirming: bool,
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
            .and_then(|r| Vpn::discover(r, runtime, upstream))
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
                && session.current().unwrap_or(true);
            if !valid {
                self.system_note = Some(match self.disconnect() {
                    Ok(()) => "代理、规则或系统设置变化，已停止系统接入。".into(),
                    Err(e) => format!("无法恢复系统代理：{e}"),
                });
            } else if vpn.as_ref().is_some_and(|v| !session.matches(&v.local)) {
                vpn = None;
            }
        }
        if self.vpn != vpn {
            fn owner(v: &Vpn) -> Option<(u32, &crate::discovery::ControllerInfo)> {
                let hop = v.first().ok()?;
                Some((hop.pid, hop.controller.as_ref()?))
            }
            if self.vpn.as_ref().and_then(owner) != vpn.as_ref().and_then(owner) {
                self.verification.store(false, Ordering::Release);
                self.verification = Arc::default();
            }
            self.unresolved = std::array::from_fn(|index| {
                let Some(v) = vpn.as_ref().filter(|v| v.local.controller.is_some()) else {
                    return 0;
                };
                AI_PRESETS[index]
                    .domains
                    .iter()
                    .filter(|d| v.policy(d).is_none())
                    .count()
            });
            self.confirming = false;
            self.vpn = vpn;
            for card in &mut self.cards {
                card.test = None;
                card.latency = None;
            }
            self.sync_relay();
        }
    }

    fn runtime(&mut self) -> Result<&Runtime> {
        if self.runtime.is_none() {
            self.runtime = Some(relay::runtime()?);
        }
        self.runtime.as_ref().context("无法启动转发线程")
    }

    fn sync_relay(&mut self) {
        self.bind_error = None;
        if self.saved.profiles.is_empty() {
            self.relay = None;
            self.runtime = None;
        } else if let Some(relay) = self.relay.as_ref().filter(|r| r.running()) {
            relay.update(
                self.saved.clone(),
                self.vpn.clone(),
                self.verification.clone(),
            );
        } else {
            let routes = self.saved.clone();
            let vpn = self.vpn.clone();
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

    fn local_proxy(&self, ui: &mut Ui, data: &AppData) {
        ui.horizontal(|ui| {
            ui.label(design::card_title("本机代理"));
            if let Some(vpn) = &self.vpn {
                let protocol = if vpn.local.socks5 { "SOCKS5" } else { "HTTP" };
                ui.colored_label(
                    design::status_color(ui.ctx(), design::Status::Online),
                    format!("● {protocol}  {}", vpn.local.address),
                )
                .on_hover_text("已检测到本机代理入口，未核验公网出口。");
                if let Ok(Some(hop)) = &vpn.uplink {
                    ui.label(format!("VPN  {}", hop.address.port()))
                        .on_hover_text("二级代理通过此前置入口连接。下载和本机默认仍使用原来的系统入口。");
                }
                if vpn.local.controller.is_some() {
                    let mut allowed = self.verification.load(Ordering::Acquire);
                    if ui.checkbox(&mut allowed, "允许读连接表核验双跳")
                        .on_hover_text("仅本次运行。为每次双跳读取对应 VPN 内核的连接表。只核对当前隧道，不保存记录。核验通过后才发送代理认证。")
                        .changed() {
                        self.verification.store(allowed, Ordering::Release);
                    }
                } else {
                    ui.weak("无法读取规则 · 手动模式");
                }
                if let Some(api) = data
                    .api
                    .as_ref()
                    .filter(|api| vpn.local.controller.is_some() && matches!(vpn.uplink, Ok(None)) && api.error.is_none())
                {
                    ui.weak(super::app::mode_label(&api.mode));
                    if let Some(node) = api.current_node() {
                        ui.add(egui::Label::new(format!("当前选择  {node}")).truncate())
                            .on_hover_text("本机代理组当前的选择，具体连接仍按 VPN 规则分流。");
                    }
                }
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
                ui.weak("未检测到本机代理，请开启 VPN 后重新检测");
            }
        });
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
                    if let Some(result) = ui.push_id(i, |ui| self.card(ui, i)).inner {
                        message = Some(result);
                    }
                });
            }
        });
        ui.add_space(4.0);
        let height = (ui.available_height() - 194.0).max(80.0);
        design::card_frame(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(design::card_title(format!(
                    "AI 服务  ·  {}",
                    AI_PRESETS.len()
                )));
                if self.saved.default.is_some() {
                    ui.weak("切换即保存，对新连接生效");
                }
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
                                            let status = match self
                                                .vpn
                                                .as_ref()
                                                .and_then(|v| v.policy(domain))
                                            {
                                                Some(crate::routing::RuleDisposition::Direct) => {
                                                    "本机直连"
                                                }
                                                Some(crate::routing::RuleDisposition::Reject) => {
                                                    "本机拒绝"
                                                }
                                                Some(crate::routing::RuleDisposition::Proxy) => {
                                                    "本机代理"
                                                }
                                                None if self.vpn.as_ref().is_some_and(|v| {
                                                    v.local.controller.is_some()
                                                }) =>
                                                {
                                                    "未判定，双跳暂停"
                                                }
                                                None => "未判定",
                                            };
                                            ui.weak(format!("{domain}  ·  {status}"));
                                        }
                                    });
                                let unknown = self.unresolved[index];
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
            if let Some(result) = self.status(ui) {
                message = Some(result);
            }
        });
        message
    }

    fn card(&mut self, ui: &mut Ui, i: usize) -> Option<Result<String>> {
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
            if self.saved.default == Some(line) {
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
        if let Some(session) = &self.session {
            session.restore()?;
        }
        self.session = None;
        self.confirming = false;
        Ok(())
    }

    fn connect_system(&mut self) -> Result<String> {
        self.confirming = false;
        self.system_note = None;
        ensure!(
            self.relay.as_ref().is_some_and(Relay::running),
            "请先保存一条代理"
        );
        let vpn = self.vpn.as_ref().context("未检测到本机代理")?;
        self.session = Some(system::Session::start(
            self.runtime.as_ref().context("转发未启动")?,
            &vpn.local,
        )?);
        Ok("已开启系统接入，支持系统自动配置的应用将在新连接使用分流".into())
    }

    fn status(&mut self, ui: &mut Ui) -> Option<Result<String>> {
        let mut message = None;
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
                            v.local.controller.is_some()
                                && !v.local.socks5
                                && v.local.rules.known()
                                && v.uplink.is_ok()
                        });
                    if self.confirming {
                        if ui.button("取消").clicked() {
                            self.confirming = false;
                        }
                        if ui
                            .add_enabled(ready, Button::new("确认开启").selected(true))
                            .clicked()
                        {
                            message = Some(self.connect_system());
                        }
                    } else if ui
                        .add_enabled(ready, Button::new("系统接入"))
                        .on_disabled_hover_text("请检查本机 HTTP 代理、分流规则与双跳核验授权")
                        .on_hover_text("让支持 Windows 自动代理脚本的应用自动使用 AI 分流")
                        .clicked()
                    {
                        self.confirming = true;
                        self.system_note = None;
                    }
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
                            open_edge(&vpn.local).map(|_| "已请求打开独立 Edge 窗口".to_owned())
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
        if self.confirming {
            ui.label("本次运行临时启用 Windows 代理脚本并暂停自动检测，退出时还原。仅接入 AI 的 HTTPS 连接。");
        } else if let Some(note) = &self.system_note {
            ui.colored_label(ui.visuals().error_fg_color, note);
        } else if let Some(Err(reason)) = self.vpn.as_ref().map(|v| &v.uplink) {
            ui.colored_label(ui.visuals().error_fg_color, *reason);
        } else if needs_consent {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "请在上方勾选「允许读连接表核验双跳」。核验前不会发送二级代理认证。",
            );
        } else if self.session.is_some() {
            ui.weak("系统接入中 · 仅限支持 PAC 的应用 · 无法确认双跳时暂停该连接");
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
        } else if let Some(relay) = &self.relay {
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
                        match &hit.elapsed {
                            Ok(elapsed) => {
                                ui.colored_label(
                                    design::status_color(ui.ctx(), design::Status::Online),
                                    format!("隧道已建立 · {} ms", elapsed.as_millis()),
                                );
                            }
                            Err(reason) => {
                                ui.colored_label(ui.visuals().error_fg_color, "连接失败")
                                    .on_hover_text(reason);
                            }
                        }
                        if hit.target == Target::LocalDefault {
                            ui.label(format!("本机代理 → {}（{via}）", hit.service));
                        } else {
                            let entry =
                                hit.port.map(|p| format!("本机 {p} → ")).unwrap_or_default();
                            let proof = if hit.verified {
                                " · 已核验 VPN 节点"
                            } else {
                                ""
                            };
                            ui.label(format!("{entry}{via} → {}{proof}", hit.service));
                        }
                        ui.weak(format!("{} 秒前", hit.when.elapsed().as_secs()));
                    });
                } else if !needs_consent && self.vpn.as_ref().is_some_and(|v| v.uplink.is_ok()) {
                    if self.session.is_some() {
                        ui.weak("等待 AI 连接。已建立的连接可能需要重新打开。");
                    } else if !self.confirming {
                        ui.weak("等待 AI 连接。可开启系统接入、使用分流窗口或复制入口。");
                    }
                }
            });
        }
        message
    }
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

fn open_edge(vpn: &relay::Hop) -> Result<()> {
    let exe = ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|base| std::path::PathBuf::from(base).join(r"Microsoft\Edge\Application\msedge.exe"))
        .find(|path| path.is_file())
        .context("未找到 Edge，请复制入口到应用的 HTTPS 代理设置")?;
    let profile = std::env::var_os("LOCALAPPDATA").context("找不到浏览器数据目录")?;
    let profile = std::path::PathBuf::from(profile).join(r"MihomoDock\Edge");
    let first = if vpn.socks5 { "socks5" } else { "http" };
    std::process::Command::new(exe)
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!(
            "--proxy-server=http={first}://{};https=http://{ENTRY}",
            vpn.address
        ))
        .args(["--no-first-run", "--new-window", "about:blank"])
        .spawn()
        .context("启动 Edge 失败")?;
    Ok(())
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
