//! Native tray icon and context menu.

use crate::discovery::DiscoveryReport;
use crate::gui::worker::ApiSnapshot;
use anyhow::{Context, Result};
use eframe::egui;
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    TogglePanel,
    ShowPanel,
    ShowSettings,
    ShowRouting,
    Refresh,
    CopyProxy,
    OpenDashboard,
    Diagnose,
    Quit,
}

pub struct TrayController {
    icon: TrayIcon,
    status: MenuItem,
    copy_proxy: MenuItem,
    dashboard: MenuItem,
    last_summary: Option<String>,
    online: Option<bool>,
    copy_proxy_enabled: bool,
    dashboard_enabled: bool,
}

impl TrayController {
    pub fn new(actions: Sender<Action>, ctx: egui::Context, smoke_test: bool) -> Result<Self> {
        let menu = Menu::new();
        let status = MenuItem::new("Mihomo Dock · 正在发现", false, None);
        let panel = MenuItem::new("显示面板", true, None);
        let settings = MenuItem::new("设置", true, None);
        let routing = MenuItem::new("路由与上游", true, None);
        let refresh = MenuItem::new("立即刷新", true, None);
        let copy_proxy = MenuItem::new("复制代理地址", false, None);
        let dashboard = MenuItem::new("打开控制器页面", false, None);
        let diagnose = MenuItem::new("复制诊断信息", true, None);
        let quit = MenuItem::new("退出", true, None);
        menu.append(&status)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&panel)?;
        menu.append(&settings)?;
        menu.append(&routing)?;
        menu.append(&refresh)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&copy_proxy)?;
        menu.append(&dashboard)?;
        menu.append(&diagnose)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit)?;

        let guid = if smoke_test {
            0x8e4b3f9d_2c61_4a72_b9e5_9d26f7c8a101
        } else {
            0x6d2f9a41_7b53_4ce8_92d1_0f5c3e8b7240
        };
        let icon = TrayIconBuilder::new()
            .with_id("mihomo-dock")
            .with_guid(guid)
            .with_menu(Box::new(menu))
            .with_tooltip("Mihomo Dock · 正在发现代理")
            .with_icon(icon_for(false)?)
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .build()?;

        let controller = Self {
            icon,
            status,
            copy_proxy: copy_proxy.clone(),
            dashboard: dashboard.clone(),
            last_summary: None,
            online: None,
            copy_proxy_enabled: false,
            dashboard_enabled: false,
        };
        controller.install_events(
            panel,
            settings,
            routing,
            refresh,
            copy_proxy.clone(),
            dashboard.clone(),
            diagnose,
            quit,
            actions,
            ctx,
        );
        Ok(controller)
    }

    #[allow(clippy::too_many_arguments)]
    fn install_events(
        &self,
        panel: MenuItem,
        settings: MenuItem,
        routing: MenuItem,
        refresh: MenuItem,
        copy_proxy: MenuItem,
        dashboard: MenuItem,
        diagnose: MenuItem,
        quit: MenuItem,
        actions: Sender<Action>,
        ctx: egui::Context,
    ) {
        let panel_id = panel.id().clone();
        let settings_id = settings.id().clone();
        let routing_id = routing.id().clone();
        let refresh_id = refresh.id().clone();
        let copy_proxy_id = copy_proxy.id().clone();
        let dashboard_id = dashboard.id().clone();
        let diagnose_id = diagnose.id().clone();
        let quit_id = quit.id().clone();
        let menu_actions = Arc::new(actions.clone());
        let menu_ctx = ctx.clone();
        let tray_actions = actions;
        let tray_ctx = ctx;
        let last_click = Arc::new(Mutex::new(None::<Instant>));
        let _ = MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let action = if event.id == panel_id {
                Some(Action::ShowPanel)
            } else if event.id == settings_id {
                Some(Action::ShowSettings)
            } else if event.id == routing_id {
                Some(Action::ShowRouting)
            } else if event.id == refresh_id {
                Some(Action::Refresh)
            } else if event.id == copy_proxy_id {
                Some(Action::CopyProxy)
            } else if event.id == dashboard_id {
                Some(Action::OpenDashboard)
            } else if event.id == diagnose_id {
                Some(Action::Diagnose)
            } else if event.id == quit_id {
                Some(Action::Quit)
            } else {
                None
            };
            if let Some(action) = action {
                let _ = menu_actions.send(action);
                menu_ctx.request_repaint();
            }
        })));

        TrayIconEvent::set_event_handler(Some(move |event| {
            if !matches!(
                event,
                TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                }
            ) {
                return;
            }
            // A double-click emits several click events. Activate on the first
            // click and ignore the rest of the burst instead of toggling twice.
            let now = Instant::now();
            let mut last = last_click.lock().unwrap_or_else(|error| error.into_inner());
            if last
                .is_some_and(|previous| now.duration_since(previous) < Duration::from_millis(350))
            {
                return;
            }
            *last = Some(now);
            drop(last);
            let _ = tray_actions.send(Action::TogglePanel);
            tray_ctx.request_repaint();
        }));
    }

    pub fn update(&mut self, report: &DiscoveryReport, api: Option<&ApiSnapshot>) -> Result<()> {
        let online =
            report.primary_controller().is_some() && api.is_some_and(|api| api.error.is_none());
        let proxy = report
            .selected_proxy
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "未发现".to_owned());
        let summary = match api {
            Some(api) => format!(
                "Mihomo Dock · {} · {} · {}",
                api.mode,
                proxy,
                if api.error.is_some() {
                    "API 异常"
                } else {
                    "在线"
                }
            ),
            None => format!("Mihomo Dock · {proxy}"),
        };
        let mut errors = Vec::new();

        if self.last_summary.as_deref() != Some(summary.as_str()) {
            self.status.set_text(&summary);
            match self
                .icon
                .set_tooltip(Some(summary.as_str()))
                .context("更新托盘提示失败")
            {
                Ok(()) => self.last_summary = Some(summary.clone()),
                Err(error) => errors.push(error),
            }
        }

        if self.online != Some(online) {
            let icon = icon_for(online).context("生成托盘图标失败");
            match icon.and_then(|icon| self.icon.set_icon(Some(icon)).context("更新托盘图标失败"))
            {
                Ok(()) => self.online = Some(online),
                Err(error) => errors.push(error),
            }
        }

        let copy_proxy_enabled = report.selected_proxy.is_some();
        if self.copy_proxy_enabled != copy_proxy_enabled {
            self.copy_proxy.set_enabled(copy_proxy_enabled);
            self.copy_proxy_enabled = copy_proxy_enabled;
        }
        let dashboard_enabled = report.primary_controller().is_some();
        if self.dashboard_enabled != dashboard_enabled {
            self.dashboard.set_enabled(dashboard_enabled);
            self.dashboard_enabled = dashboard_enabled;
        }

        if errors.is_empty() {
            Ok(())
        } else {
            anyhow::bail!(errors
                .into_iter()
                .map(|error| format!("{error:#}"))
                .collect::<Vec<_>>()
                .join("；"))
        }
    }
}

pub fn icon_for(online: bool) -> Result<Icon> {
    let (rgba, size) = icon_rgba(online);
    Icon::from_rgba(rgba, size, size).map_err(Into::into)
}

fn icon_rgba(online: bool) -> (Vec<u8>, u32) {
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = 16.0f32;
    let radius = 14.0f32;
    let background: [u8; 3] = if online {
        [36, 154, 67]
    } else {
        [107, 114, 128]
    };
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let index = ((y * size + x) * 4) as usize;
            if distance <= radius {
                rgba[index..index + 4].copy_from_slice(&[
                    background[0],
                    background[1],
                    background[2],
                    255,
                ]);
                let left = dx > -10.0 && dx < -7.0 && dy > -5.0 && dy < 9.0;
                let right = dx > 7.0 && dx < 10.0 && dy > -5.0 && dy < 9.0;
                let diag_a = (dx + dy * 0.85).abs() < 1.35 && dy < 1.0 && dy > -8.0;
                let diag_b = (dx - dy * 0.85).abs() < 1.35 && dy < 1.0 && dy > -8.0;
                let down = dx.abs() < 1.5 && (-1.0..9.0).contains(&dy);
                if left || right || diag_a || diag_b || down {
                    rgba[index..index + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            } else if distance <= radius + 1.0 {
                let alpha = ((radius + 1.0 - distance) * 255.0) as u8;
                rgba[index..index + 4].copy_from_slice(&[
                    background[0],
                    background[1],
                    background[2],
                    alpha,
                ]);
            }
        }
    }
    (rgba, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_distinct_online_and_offline_icons() {
        let (offline, size) = icon_rgba(false);
        let (online, online_size) = icon_rgba(true);
        assert_eq!(size, 32);
        assert_eq!(online_size, size);
        assert_eq!(offline.len(), (size * size * 4) as usize);
        assert_eq!(online.len(), offline.len());
        assert_ne!(offline, online);
        assert_eq!(&offline[3..4], &[0], "corner must be transparent");
        assert_eq!(&online[3..4], &[0], "corner must be transparent");
        let center = ((12 * size + 16) * 4) as usize;
        assert_eq!(offline[center..center + 4], [107, 114, 128, 255]);
        assert_eq!(online[center..center + 4], [36, 154, 67, 255]);
    }
}
