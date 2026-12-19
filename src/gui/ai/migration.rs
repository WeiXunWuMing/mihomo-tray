//! User-initiated migration. No process control, static proxy edits or background scans.
use super::{relay::LEGACY_PORT, system, AppData, Page, Relay, Target, Vpn};
use crate::endpoint::{parse_proxy_server, Endpoint};
use anyhow::{ensure, Context, Result};
use eframe::egui::{self, Button, Ui};
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::{net::TcpListener, task::JoinHandle};

pub(super) struct Review {
    clients: Result<Vec<String>>,
    environment: Vec<&'static str>,
    compatibility: bool,
}

fn legacy_proxy(raw: &str) -> bool {
    parse_proxy_server(raw).is_some_and(|p| p.port == LEGACY_PORT && p.is_local())
}

#[test]
fn detects_only_local_legacy_proxy_variables() {
    assert!(legacy_proxy("http://127.0.0.1:7891"));
    assert!(legacy_proxy("socks5://localhost:7891"));
    assert!(!legacy_proxy("http://127.0.0.1:7890"));
    assert!(!legacy_proxy("https://example.org:7891"));
}

impl Review {
    pub(super) fn inspect() -> Self {
        Self {
            clients: crate::listeners::loopback_clients(LEGACY_PORT),
            environment: ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"]
                .into_iter()
                .filter(|name| std::env::var(name).is_ok_and(|v| legacy_proxy(&v)))
                .collect(),
            compatibility: false,
        }
    }

    fn show(&mut self, ui: &mut Ui, data: &AppData, standalone: bool) {
        let report = data.discovery.as_ref();
        let owner = report.and_then(|r| r.listeners.iter().find(|l| l.port == LEGACY_PORT));
        if let Some(l) = owner {
            ui.label(format!(
                "7891 正由 {}（PID {}）使用，将保留原入口",
                l.process.as_deref().unwrap_or("其他进程"),
                l.pid
            ));
            if report.is_some_and(|r| {
                r.listeners
                    .iter()
                    .any(|s| s.pid == l.pid && matches!(s.port, 7899 | 7900))
            }) {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "旧进程另有 7899 或 7900 监听，需单独保留或迁移。",
                );
            }
        }
        match &self.clients {
            Ok(clients) if clients.is_empty() => {
                ui.label("当前未见连接到 127.0.0.1:7891 的应用");
            }
            Ok(clients) => {
                ui.label(format!("正在使用 7891 的进程 · {}", clients.len()));
                egui::ScrollArea::vertical()
                    .max_height(76.0)
                    .show(ui, |ui| {
                        for name in clients {
                            ui.weak(name);
                        }
                    });
            }
            Err(e) => {
                ui.colored_label(ui.visuals().warn_fg_color, format!("连接检查失败 · {e}"));
            }
        }
        if !self.environment.is_empty() {
            ui.label(format!(
                "Dock 继承的代理变量指向旧入口 · {}",
                self.environment.join("、")
            ));
        }
        ui.weak("仅检查当前 IPv4 TCP 连接，无法识别空闲应用、UDP 或实际协议。请一并核对旧守卫和看护脚本。");
        ui.separator();
        if owner.is_none() && standalone && report.is_some() && self.clients.is_ok() {
            ui.checkbox(
                &mut self.compatibility,
                "本次同时启用 127.0.0.1:7891 兼容入口",
            );
            ui.weak("本机程序均可使用。仅支持域名 HTTPS CONNECT 和 SOCKS5h CONNECT。关闭接入后释放端口。");
        } else {
            self.compatibility = false;
            ui.weak(
                "独立 VPN 就绪、旧端口释放后可选兼容入口。固定使用旧端口的应用不会随 PAC 切换。",
            );
        }
    }
}

// Reconnects may change PID (and require renewed consent), never the pinned endpoints.
pub(super) struct Guard {
    local: Endpoint,
    first: Endpoint,
    address: SocketAddr,
    socks5: bool,
    compatibility: Option<Relay>,
}

impl Guard {
    fn new(vpn: &Vpn) -> Result<Self> {
        let first = vpn.first()?;
        Ok(Self {
            local: vpn
                .local
                .controller
                .as_ref()
                .context("无法读取本机规则")?
                .endpoint
                .clone(),
            first: first
                .controller
                .as_ref()
                .context("无法核验 VPN")?
                .endpoint
                .clone(),
            address: first.address,
            socks5: first.socks5,
            compatibility: None,
        })
    }

    pub(super) fn matches(&self, vpn: &Vpn) -> bool {
        vpn.local
            .controller
            .as_ref()
            .is_some_and(|c| c.endpoint == self.local)
            && vpn.first().is_ok_and(|hop| {
                hop.address == self.address
                    && hop.socks5 == self.socks5
                    && hop
                        .controller
                        .as_ref()
                        .is_some_and(|c| c.endpoint == self.first)
            })
    }

    pub(super) fn running(&self) -> bool {
        self.compatibility.as_ref().is_none_or(Relay::running)
    }

    pub(super) fn status(&self) -> &'static str {
        if self.compatibility.is_some() {
            "系统接入中 · 7891 兼容已开 · 每次双跳核验节点"
        } else if self.first != self.local {
            "系统接入中 · 仍依赖旧托盘 · 每次双跳核验节点"
        } else {
            "系统接入中 · 独立 VPN · 每次双跳核验节点"
        }
    }
}

pub(super) struct Pending {
    original: Option<system::State>,
    reserved: Option<TcpListener>,
    check: JoinHandle<Result<()>>,
    started: Instant,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.check.abort();
    }
}

impl Page {
    pub(super) fn forward_vpn(&self) -> Option<Vpn> {
        let mut vpn = self.vpn.clone()?;
        if let Some(guard) = &self.guard {
            if !guard.matches(&vpn) || !self.verification.load(Ordering::Acquire) {
                return None;
            }
            vpn.local.verify_always = true;
        }
        Some(vpn)
    }

    fn migration_vpn(&self) -> Result<&Vpn> {
        ensure!(
            self.saved.selected("openai") != Target::LocalDefault,
            "请先为 OpenAI 保存并选择 ISP 或住宅代理"
        );
        let vpn = self.vpn.as_ref().context("请先连接 VPN")?;
        ensure!(
            system::Session::eligible(&vpn.local) && vpn.first()?.controller.is_some(),
            "请先恢复可核验的 VPN 入口与规则"
        );
        ensure!(
            self.verification.load(Ordering::Acquire),
            "请先勾选「允许读连接表核验双跳」"
        );
        ensure!(
            self.relay.as_ref().is_some_and(Relay::running),
            "分流入口未启动"
        );
        Ok(vpn)
    }

    pub(super) fn migration_window(&mut self, ui: &mut Ui, data: &AppData) {
        let Some(mut review) = self.review.take() else {
            return;
        };
        let mut open = true;
        let mut start = false;
        egui::Window::new("迁移检查").open(&mut open).collapsible(false)
            .resizable(false).default_width(430.0).show(ui.ctx(), |ui| {
                ui.set_width(430.0);
                let standalone = self.vpn.as_ref().is_some_and(|v| matches!(v.uplink, Ok(None))
                    && v.local.address.port() != LEGACY_PORT && v.local.controller.is_some());
                review.show(ui, data, standalone);
                ui.separator();
                if matches!(self.vpn.as_ref().map(|v| &v.uplink), Some(Ok(Some(_)))) {
                    ui.label("当前仍依赖旧托盘。仅验证独立 VPN 请用「试用单 VPN」。");
                }
                ui.label("接入前后各测一次 ChatGPT 网页与 API 双跳隧道。临时启用 Windows 自动代理脚本，普通网站和下载保持原设置。复核失败自动撤回。");
                let ready = self.migration_vpn();
                if let Err(err) = &ready { ui.colored_label(ui.visuals().warn_fg_color, err.to_string()); }
                ui.horizontal(|ui| {
                    if ui.button("重新检查").clicked() {review = Review::inspect();}
                    start = ui.add_enabled(ready.is_ok(), Button::new("确认检测并接入").selected(true)).clicked();
                });
            });
        if start && open {
            self.system_note = self
                .begin_migration(review.compatibility)
                .err()
                .map(|e| format!("{e:#}"));
            ui.ctx().request_repaint();
        } else if open {
            self.review = Some(review);
        }
    }

    pub(super) fn begin_migration(&mut self, compatibility: bool) -> Result<()> {
        ensure!(
            self.session.is_none() && self.trial.is_none() && self.pending.is_none(),
            "已有接入或试用"
        );
        let vpn = self.migration_vpn()?;
        let original = system::Session::preview(&vpn.local)?;
        let rt = self.runtime.as_ref().context("转发未启动")?;
        let relay = self.relay.as_ref().context("分流入口不可用")?;
        let reserved = compatibility
            .then(|| relay.reserve(rt, LEGACY_PORT))
            .transpose()?;
        let pac = original.check_bypass(rt, &vpn.local)?;
        let tunnels = relay.check_chatgpt();
        self.pending = Some(Pending {
            original: Some(original),
            reserved,
            check: rt.spawn(async move {
                if let Some(pac) = pac {
                    pac.await?;
                }
                tunnels.await
            }),
            started: Instant::now(),
        });
        Ok(())
    }

    pub(super) fn cancel_migration(&mut self, reason: &str) {
        self.pending = None;
        self.system_note = Some(if self.session.is_none() {
            format!("{reason}，未启用系统接入")
        } else {
            match self.disconnect() {
                Ok(()) => format!("{reason}，已撤回本次接入"),
                Err(e) => format!("{reason}，撤回失败，请重试关闭接入 · {e:#}"),
            }
        });
    }

    // Runs even when the main window is hidden or on a different page.
    pub(in crate::gui) fn poll_migration(&mut self, ctx: &egui::Context) {
        let Some(mut pending) = self.pending.take() else {
            return;
        };
        if pending.started.elapsed() > Duration::from_secs(60) {
            self.cancel_migration("验证超时");
            return;
        }
        if !pending.check.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(150));
            self.pending = Some(pending);
            return;
        }
        let result = (|| -> Result<()> {
            let rt = self.runtime.as_ref().context("转发已停止")?;
            let relay = self.relay.as_ref().context("分流入口已停止")?;
            rt.block_on(&mut pending.check).context("双跳检测中断")??;
            let vpn = self.migration_vpn()?;
            if let Some(original) = pending.original.take() {
                let guard = Guard::new(vpn)?;
                let session = system::Session::start(rt, &vpn.local, original)?;
                self.session = Some(session);
                self.guard = Some(guard);
                relay.update(
                    self.saved.clone(),
                    self.forward_vpn(),
                    self.verification.clone(),
                );
                pending.check = rt.spawn(relay.check_chatgpt());
                self.pending = Some(pending);
                ctx.request_repaint();
            } else {
                ensure!(
                    self.session.as_ref().context("接入已停止")?.current()?,
                    "系统设置发生变化"
                );
                let guard = self.guard.as_mut().context("接入保护已停止")?;
                guard.compatibility = pending
                    .reserved
                    .take()
                    .map(|socket| relay.compatibility(rt, socket));
            }
            Ok(())
        })();
        if let Err(err) = result {
            self.cancel_migration(&format!("检测失败 · {err:#}"));
        }
    }
}
