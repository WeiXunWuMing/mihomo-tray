//! Application lifecycle for the native tray UI.

use super::chart;
use super::design;
use super::routing;
use super::single_instance::{InstanceLock, LaunchDecision};
use super::tray::{Action, TrayController};
use super::worker::{self, AppData, Worker};
use crate::discovery::DiscoveryReport;
use crate::settings::{autostart, egui_theme::Theme, Settings, ThemeChoice, SETTINGS_SCHEMA};
use crate::traffic::format_optional_bytes_per_second;
use anyhow::{Context, Result};
use eframe::egui::{self, Color32, Frame, Margin, RichText, Vec2};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, SetEvent, WaitForMultipleObjects, EVENT_MODIFY_STATE, INFINITE,
    SYNCHRONIZATION_SYNCHRONIZE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

const PANEL_SIZE: Vec2 = Vec2::new(380.0, 580.0);
const SETTINGS_SIZE: Vec2 = Vec2::new(520.0, 640.0);
const ROUTING_SIZE: Vec2 = Vec2::new(720.0, 720.0);
const NOTICE_LIFETIME: Duration = Duration::from_secs(5);
// One pass undoes eframe's forced first-frame show; the second covers a stale
// native minimized observation without turning the hidden state into a poll.
const HIDDEN_VISIBILITY_REASSERT_PASSES: u8 = 2;

/// Wake the native event loop when another Mihomo Dock instance asks to show the panel.
///
/// Hidden eframe windows need an external repaint to run `App::logic`. The named
/// show event stays signaled until the UI consumes it, so a still-pending wake
/// survives a shutdown handoff. A private auto-reset acknowledgment prevents the
/// waiter from spinning on that manual-reset event before the UI catches up.
struct InstanceWake {
    stop_event: HANDLE,
    thread: Option<JoinHandle<()>>,
    show_event: HANDLE,
    acknowledgment_event: HANDLE,
}

impl InstanceWake {
    fn new(ctx: egui::Context) -> Result<Self> {
        Self::with_show_event(ctx, windows_sys::w!("Local\\MihomoDock_Show_Panel"))
    }

    fn with_show_event(ctx: egui::Context, show_event_name: *const u16) -> Result<Self> {
        let stop_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        let create_error = unsafe { GetLastError() };
        if stop_event.is_null() {
            return Err(std::io::Error::from_raw_os_error(create_error as i32))
                .context("无法创建界面停止事件");
        }
        // Open a second handle to the same named, manual-reset event used by
        // `InstanceLock`. Do not reset it here: the UI thread acknowledges the
        // request only when it actually processes `ShowPanel`. If shutdown starts
        // first, the still-signaled event survives into the replacement primary.
        let show_event = unsafe {
            OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE,
                0,
                show_event_name,
            )
        };
        let open_error = unsafe { GetLastError() };
        if show_event.is_null() {
            unsafe {
                CloseHandle(stop_event);
            }
            return Err(std::io::Error::from_raw_os_error(open_error as i32))
                .context("无法打开单实例唤醒事件");
        }
        // This private auto-reset event is signaled only after the UI consumes
        // the manual-reset show event. Waiting for it lets the named request
        // remain latched for a replacement primary without flooding egui with
        // duplicate repaint requests while it is unacknowledged.
        let acknowledgment_event =
            unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        let acknowledgment_error = unsafe { GetLastError() };
        if acknowledgment_event.is_null() {
            unsafe {
                CloseHandle(stop_event);
                CloseHandle(show_event);
            }
            return Err(std::io::Error::from_raw_os_error(
                acknowledgment_error as i32,
            ))
            .context("无法创建界面唤醒确认事件");
        }

        // Raw HANDLE values are not Send; wait on their integer identities in the
        // thread and keep ownership here so all handles outlive the waiter.
        let stop_event_value = stop_event as usize;
        let show_event_value = show_event as usize;
        let acknowledgment_event_value = acknowledgment_event as usize;
        let thread = std::thread::Builder::new()
            .name("mihomo-ui-wake".to_owned())
            .spawn(move || {
                let show_handles = [stop_event_value as HANDLE, show_event_value as HANDLE];
                let acknowledgment_handles = [
                    stop_event_value as HANDLE,
                    acknowledgment_event_value as HANDLE,
                ];
                loop {
                    // Initially, and after each UI acknowledgment, observe the
                    // next named show request exactly once.
                    let show =
                        unsafe { WaitForMultipleObjects(2, show_handles.as_ptr(), 0, INFINITE) };
                    if show == WAIT_OBJECT_0 {
                        break;
                    }
                    if show != WAIT_OBJECT_0 + 1 {
                        let error = std::io::Error::last_os_error();
                        eprintln!("Mihomo Dock 唤醒等待失败：{error}");
                        break;
                    }
                    ctx.request_repaint();

                    // The manual-reset show event remains signaled until the UI
                    // consumes it. Wait for that UI acknowledgment instead of
                    // immediately re-waiting on the same signaled event.
                    let acknowledged = unsafe {
                        WaitForMultipleObjects(2, acknowledgment_handles.as_ptr(), 0, INFINITE)
                    };
                    if acknowledged == WAIT_OBJECT_0 {
                        break;
                    }
                    if acknowledged != WAIT_OBJECT_0 + 1 {
                        let error = std::io::Error::last_os_error();
                        eprintln!("Mihomo Dock 唤醒确认等待失败：{error}");
                        break;
                    }
                }
            })
            .expect("failed to start Mihomo UI wake waiter");
        Ok(Self {
            stop_event,
            thread: Some(thread),
            show_event,
            acknowledgment_event,
        })
    }

    /// Called only after the UI has processed and reset the named show request.
    fn acknowledge(&self) {
        unsafe {
            SetEvent(self.acknowledgment_event);
        }
    }
}

impl Drop for InstanceWake {
    fn drop(&mut self) {
        unsafe {
            SetEvent(self.stop_event);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        unsafe {
            CloseHandle(self.stop_event);
            CloseHandle(self.show_event);
            CloseHandle(self.acknowledgment_event);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Panel,
    Settings,
    Routing,
}

/// Separate an application hide from a native title-bar minimization. eframe can
/// report the previous native state in the same pass that queues a viewport
/// command, so `HidePending` must not mistake that stale `minimized: false` for
/// a user restoring the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelVisibility {
    Visible,
    NativeMinimized,
    HidePending,
    Hidden,
    ShowPending,
}

impl PanelVisibility {
    fn is_hidden(self) -> bool {
        matches!(
            self,
            Self::NativeMinimized | Self::HidePending | Self::Hidden
        )
    }

    /// Apply a native state observation. The bool means the restored window
    /// should now be explicitly shown and focused.
    fn sync_native(self, minimized: Option<bool>) -> (Self, bool) {
        match (self, minimized) {
            (Self::Visible, Some(true)) => (Self::NativeMinimized, false),
            (Self::NativeMinimized, Some(false)) => (Self::Visible, true),
            (Self::HidePending, Some(true)) => (Self::Hidden, false),
            (Self::ShowPending, Some(false)) => (Self::Visible, true),
            _ => (self, false),
        }
    }
}

/// Track physical Escape transitions instead of egui's later `repeat` flag.
/// egui-winit emits every OS auto-repeat with `repeat: false`, so that flag
/// cannot distinguish a held key from a fresh press in `raw_input_hook`.
#[derive(Debug, Default)]
struct EscapePressTracker {
    down: bool,
    /// Focus loss can consume a key-up without delivering it. While this is set,
    /// only observing that the key is physically up can rearm a new press.
    awaiting_physical_release: bool,
}

impl EscapePressTracker {
    fn observe(&mut self, event: &egui::Event, escape_physically_down: bool) -> bool {
        match event {
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => {
                if self.awaiting_physical_release {
                    // Focus loss may have swallowed the release. Until a logic
                    // pass samples Escape as physically up, every press event is
                    // either the still-held key or a stale queued auto-repeat.
                    self.down = escape_physically_down;
                    return false;
                }
                if self.down {
                    return false;
                }
                self.down = true;
                true
            }
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: false,
                ..
            } => {
                self.down = false;
                self.awaiting_physical_release = false;
                false
            }
            egui::Event::WindowFocused(false) => {
                // If Escape was down, focus loss can swallow its release while an
                // auto-repeat remains queued. Latch even when the native sample is
                // already up so that queued repeat cannot look fresh. If the key
                // was already up, a later press in this batch is genuinely fresh.
                self.awaiting_physical_release = self.down || escape_physically_down;
                self.down = escape_physically_down;
                false
            }
            _ => false,
        }
    }
}

/// Remove Escape transitions that the application has already consumed before
/// eframe can retain them for a hidden logic-only pass. egui still receives a
/// fresh press (also when a popup must consume it), but never its release/repeat.
#[derive(Debug, Default)]
struct EscapeInputNormalizer {
    tracker: EscapePressTracker,
    /// An Escape press is retained for a popup until a full UI pass consumes it.
    popup_escape_pending: bool,
}

impl EscapeInputNormalizer {
    fn observe(&mut self, event: &egui::Event, escape_physically_down: bool) -> bool {
        self.tracker.observe(event, escape_physically_down)
    }

    fn sync_physical_state(&mut self, escape_physically_down: bool) {
        self.tracker.sync_physical_state(escape_physically_down);
    }

    fn full_pass_completed(&mut self) {
        self.popup_escape_pending = false;
    }
}

fn is_escape_press(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: egui::Key::Escape,
            pressed: true,
            ..
        }
    )
}

fn is_escape_key(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: egui::Key::Escape,
            ..
        }
    )
}

/// Memory-backed popup state is authoritative in both input phases. The
/// current-pass layer list is cleared before `logic`, but stays stale after a
/// popup closes during `ui`, so neither phase can use it on its own.
fn any_popup_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_any_open(ctx)
}

fn should_handle_application_escape(ctx: &egui::Context, escape_pressed: bool) -> bool {
    escape_pressed && !any_popup_open(ctx)
}

/// Consume application Escape transitions before eframe can retain them for a
/// hidden logic-only pass. A popup keeps exactly one press until a full UI pass
/// can deliver it; all releases and auto-repeats are removed.
fn normalize_escape_input(
    escape_input: &mut EscapeInputNormalizer,
    raw_input: &mut egui::RawInput,
    popup_open: bool,
    escape_physically_down: bool,
) -> bool {
    let popup_was_pending = escape_input.popup_escape_pending;
    let mut pending_popup_press = popup_was_pending;
    let mut kept_popup_escape = false;
    let mut fresh_application_escape = false;

    raw_input.events.retain_mut(|event| {
        let fresh_press = escape_input.observe(event, escape_physically_down);
        if !is_escape_key(event) {
            return true;
        }
        if !is_escape_press(event) {
            // Releases and auto-repeats are consumed before eframe can retain them.
            return false;
        }

        if popup_open {
            // Keep exactly one fresh or retained press for the popup to consume.
            if kept_popup_escape || (!fresh_press && !pending_popup_press) {
                return false;
            }
            kept_popup_escape = true;
            pending_popup_press = false;
            escape_input.popup_escape_pending = true;
            return true;
        }

        // A retained popup press belongs to the popup that was open when it
        // arrived. Never reinterpret it as an application action after that
        // popup closes before a full UI pass could consume it.
        if pending_popup_press {
            pending_popup_press = false;
            return false;
        }

        fresh_application_escape |= fresh_press;
        false
    });

    escape_input.popup_escape_pending = popup_open && kept_popup_escape;
    fresh_application_escape
}

impl EscapePressTracker {
    fn sync_physical_state(&mut self, escape_physically_down: bool) {
        if !escape_physically_down {
            self.down = false;
            self.awaiting_physical_release = false;
        }
    }
}

fn native_escape_is_down() -> bool {
    // GetAsyncKeyState's high bit means the key is currently physically down.
    // Its low bit (whether it was pressed since the last call) is not useful
    // here and deliberately ignored.
    unsafe { GetAsyncKeyState(VK_ESCAPE as i32) < 0 }
}

pub struct DockApp {
    settings: Settings,
    saved_settings: Settings,
    view: View,
    data: AppData,
    tray: TrayController,
    worker: Worker,
    updates: std::sync::mpsc::Receiver<worker::Update>,
    actions: Receiver<Action>,
    instance_wake: Option<InstanceWake>,
    should_quit: bool,
    hide_on_first_frame: bool,
    panel_visibility: PanelVisibility,
    native_minimized: Option<bool>,
    pending_close: bool,
    pending_escape: bool,
    escape_input: EscapeInputNormalizer,
    native_escape_down: Option<bool>,
    hidden_visibility_reassertions: u8,
    startup_notice: Option<(String, bool, Instant)>,
    system_dark: bool,
    last_design_refresh: Instant,
    notice: Option<(String, bool, Instant)>,
    /// Settings load/schema problems stay visible until a successful reload,
    /// including while the panel is hidden.
    settings_warning: Option<String>,
    show_traffic_table: bool,
    /// Session-only consent for collecting and displaying sensitive connection
    /// metadata. It is never persisted in settings or enabled by default.
    connection_consent: bool,
    routing_inventory: crate::routing::RoutingInventory,
    ai: super::ai::Page,
    /// Generation of the newest manual refresh. A periodic update has generation
    /// zero and must not clear a newer request's busy state.
    requested_refresh_generation: u64,
    /// The last settings acknowledged by the worker, including external edits.
    worker_settings: Settings,
    // Drop this last, after Worker::stop/join and the wake waiter. Until then the
    // mutex remains owned, so a launch during teardown waits for the handoff.
    instance: InstanceLock,
}

impl DockApp {
    fn new(
        settings: Settings,
        instance: InstanceLock,
        start_hidden: bool,
        ctx: &egui::Context,
    ) -> Result<Self> {
        let (actions, receiver) = mpsc::channel();
        let tray = TrayController::new(actions.clone(), ctx.clone(), false)?;
        let instance_wake = InstanceWake::new(ctx.clone())?;
        // Start the worker only after all fallible startup resources exist, so
        // an initialization error cannot leave a busy worker holding the mutex.
        let (worker, updates) = Worker::spawn(settings.clone(), ctx.clone());
        let worker_settings = settings.clone();
        Ok(Self {
            saved_settings: settings.clone(),
            settings,
            view: View::Routing,
            data: AppData::default(),
            tray,
            worker,
            updates,
            actions: receiver,
            instance_wake: Some(instance_wake),
            should_quit: false,
            hide_on_first_frame: start_hidden,
            panel_visibility: if start_hidden {
                PanelVisibility::HidePending
            } else {
                PanelVisibility::Visible
            },
            native_minimized: None,
            native_escape_down: None,
            pending_close: false,
            pending_escape: false,
            escape_input: EscapeInputNormalizer::default(),
            hidden_visibility_reassertions: 0,
            startup_notice: None,
            system_dark: crate::settings::system_prefers_dark(),
            last_design_refresh: Instant::now(),
            notice: None,
            settings_warning: None,
            show_traffic_table: false,
            connection_consent: false,
            routing_inventory: Default::default(),
            ai: super::ai::Page::load(),
            requested_refresh_generation: 0,
            worker_settings,
            instance,
        })
    }

    fn set_notice(&mut self, message: impl Into<String>, error: bool) {
        self.notice = Some((message.into(), error, Instant::now()));
    }

    fn set_startup_notice(&mut self, message: impl Into<String>, error: bool) {
        if self.panel_visibility.is_hidden() {
            self.startup_notice = Some((message.into(), error, Instant::now()));
        } else {
            self.set_notice(message, error);
        }
    }

    fn expire_notice(&mut self) {
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, _, created)| created.elapsed() > NOTICE_LIFETIME)
        {
            self.notice = None;
        }
    }

    fn hide_panel(&mut self, ctx: &egui::Context) {
        if self.should_quit {
            return;
        }
        // Do not treat the still-current native `minimized: false` as a user
        // restore while these commands are waiting to reach the window.
        self.panel_visibility = PanelVisibility::HidePending;
        self.hidden_visibility_reassertions = HIDDEN_VISIBILITY_REASSERT_PASSES;
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        ctx.request_repaint();
    }

    fn show_panel(&mut self, ctx: &egui::Context) {
        self.restore_panel(ctx, View::Panel);
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        self.restore_panel(ctx, View::Settings);
    }

    fn show_routing(&mut self, ctx: &egui::Context) {
        self.ai.advanced = false;
        self.restore_panel(ctx, View::Routing);
    }

    fn restore_panel(&mut self, ctx: &egui::Context, view: View) {
        self.panel_visibility = PanelVisibility::ShowPending;
        self.hidden_visibility_reassertions = 0;
        if let Some((message, error, _)) = self.startup_notice.take() {
            self.set_notice(message, error);
        }
        self.view = view;
        self.set_viewport_size(ctx, view_size(view));
        // Restore first: showing a still-minimized window can immediately minimize it
        // again. Keep visibility queued until the native window reports restored, then
        // show/focus it once; a single command ordering cannot span two event-loop turns.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.request_repaint();
    }

    fn set_viewport_size(&self, ctx: &egui::Context, size: Vec2) {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    fn start_shutdown_wake(&mut self, ctx: &egui::Context) {
        if self.instance_wake.is_none() {
            match InstanceWake::new(ctx.clone()) {
                Ok(wake) => self.instance_wake = Some(wake),
                Err(error) => {
                    // The wake thread failed before shutdown was published, so the
                    // UI still polls the event. Report startup recovery honestly.
                    self.set_notice(format!("无法恢复唤醒线程：{error:#}"), true);
                }
            }
        }
    }

    fn sync_native_visibility(&mut self, ctx: &egui::Context) {
        let (next, show) = self.panel_visibility.sync_native(self.native_minimized);
        if next != self.panel_visibility {
            self.panel_visibility = next;
            if next == PanelVisibility::Hidden {
                self.hidden_visibility_reassertions = HIDDEN_VISIBILITY_REASSERT_PASSES;
            }
        }
        if self.hidden_visibility_reassertions > 0
            && self.panel_visibility == PanelVisibility::Hidden
            && self.native_minimized == Some(true)
        {
            self.hidden_visibility_reassertions -= 1;
            // eframe reveals the first painted frame even when it started hidden.
            // Reassert that bounded hide transition, then stay out of the way so
            // a hidden/minimized window does not request another full UI pass.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if show {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
    }

    fn process_updates(&mut self, ctx: &egui::Context) {
        if self.should_quit {
            return;
        }
        let mut discovery_changed = false;
        let mut api_changed = false;
        let mut received = false;
        while let Ok(update) = self.updates.try_recv() {
            received = true;
            if let Some(settings) = update.settings {
                self.settings_warning = None;
                self.adopt_external_settings(settings, ctx);
            }
            if let Some(warning) = update.settings_warning {
                self.settings_warning = Some(warning);
                self.set_notice("设置文件读取失败；仍使用当前设置，请检查设置文件", true);
            }

            let discovery_generation = update.discovery_generation;
            if let Some(report) = update.discovery {
                // Ignore a superseded manual result. Periodic discoveries still
                // refresh the data, but never acknowledge a newer manual request.
                if discovery_generation == 0
                    || discovery_generation == self.requested_refresh_generation
                {
                    self.data.discovery = Some(report);
                    self.data.discovery_error = None;
                    if discovery_generation != 0 {
                        self.data.discovery_busy = false;
                    }
                    self.data.last_discovery = Some(Instant::now());
                    discovery_changed = true;
                }
            }

            let api_generation = update.api_generation;
            if let Some(mut snapshot) = update.api {
                if api_generation == 0 || api_generation == self.requested_refresh_generation {
                    // Final privacy gate: even a worker response that crossed
                    // consent withdrawal in flight must never be retained or
                    // rendered without current session consent.
                    if !self.connection_consent {
                        snapshot.clear_connection_details();
                    }
                    if snapshot.error.is_some() {
                        // Do not leave an old rate looking live after the
                        // controller becomes unreachable.
                        self.data.rates = Default::default();
                    }
                    self.data.api = Some(snapshot);
                    if api_generation != 0 {
                        self.data.api_busy = false;
                    }
                    self.data.last_api = Some(Instant::now());
                    api_changed = true;
                }
            }
            if let Some(rates) = update.traffic {
                self.data.rates = rates;
            }
            if let Some(points) = update.traffic_points {
                self.data.traffic_points = points;
            }
            if let Some(vpn) = update.vpn {
                self.data.vpn = vpn;
            }
        }
        if received {
            ctx.request_repaint();
        }
        if discovery_changed || api_changed {
            self.refresh_routing_inventory();
            if let Some(report) = self.data.discovery.as_ref() {
                if let Err(error) = self.tray.update(report, self.data.api.as_ref()) {
                    self.set_notice(format!("无法更新托盘状态：{error:#}"), true);
                }
            }
        }
    }

    fn refresh_routing_inventory(&mut self) {
        let empty_system_proxy = crate::system_proxy::SystemProxy::default();
        let system_proxy = self
            .data
            .discovery
            .as_ref()
            .map_or(&empty_system_proxy, |report| &report.system_proxy);
        let process_link = self.data.discovery.as_ref().and_then(|report| {
            report
                .primary_controller()
                .map(|controller| crate::routing::ControllerProcessLink {
                    listeners: &report.listeners,
                    controller_endpoint: &controller.endpoint,
                })
        });
        self.routing_inventory = crate::routing::RoutingInventory::from_snapshots(
            self.data
                .discovery
                .as_ref()
                .map(|report| &report.config_routing),
            self.data
                .discovery
                .as_ref()
                .and_then(|report| report.selected_proxy.as_ref()),
            system_proxy,
            self.data.api.as_ref().and_then(|api| api.routing.as_ref()),
            process_link,
        );
        self.routing_inventory.config_error = self
            .data
            .discovery
            .as_ref()
            .and_then(|report| report.config_error.clone());
        self.ai.discover(
            self.data.discovery.as_ref(),
            self.data.api.as_ref().and_then(|api| api.routing.as_ref()),
            self.data.api.as_ref().and_then(|api| api.uplink.as_ref()),
        );
    }

    /// Reconcile a settings file changed outside this process. The file is the
    /// new saved baseline, but any field the user is actively editing remains a
    /// draft instead of being silently discarded.
    fn adopt_external_settings(&mut self, external: Settings, ctx: &egui::Context) {
        let external = external.validated();
        if external == self.worker_settings {
            return;
        }
        let (merged, preserved_drafts) =
            reconcile_external_settings(&self.settings, &self.saved_settings, &external);
        let changed = merged != self.settings;
        self.settings = merged;
        self.saved_settings = external.clone();
        self.worker_settings = external;
        if changed {
            self.apply_theme(ctx);
        }
        if preserved_drafts {
            self.set_notice("设置文件已在外部修改；未保存的修改已保留", false);
        } else if changed {
            self.set_notice("已同步外部设置更改", false);
        }
    }

    fn process_actions(&mut self, ctx: &egui::Context) {
        while let Ok(action) = self.actions.try_recv() {
            match action {
                Action::TogglePanel if self.panel_visibility.is_hidden() => self.show_routing(ctx),
                Action::TogglePanel => self.hide_panel(ctx),
                Action::ShowPanel => self.show_panel(ctx),
                Action::ShowSettings => self.show_settings(ctx),
                Action::ShowRouting => self.show_routing(ctx),
                Action::Refresh => self.request_refresh(ctx),
                Action::CopyProxy => self.copy_proxy(ctx),
                Action::OpenDashboard => self.open_dashboard(ctx),
                Action::Diagnose => self.copy_diagnostics(ctx),
                Action::Quit => {
                    self.should_quit = true;
                    // Hidden/idle windows receive no automatic repaint. Make the
                    // shutdown handshake run even with no worker or controller.
                    ctx.request_repaint();
                }
            }
        }
    }

    fn copy_proxy(&mut self, ctx: &egui::Context) {
        let Some(proxy_url) = self
            .data
            .discovery
            .as_ref()
            .and_then(DiscoveryReport::selected_proxy_url)
        else {
            let has_endpoint = self
                .data
                .discovery
                .as_ref()
                .and_then(|report| report.selected_proxy.as_ref())
                .is_some();
            self.set_notice(
                if has_endpoint {
                    "代理端口可连接，但协议未知或证据冲突；为避免复制错误的 HTTP 地址，已拒绝复制"
                } else {
                    "尚未发现可连接的代理端口"
                },
                true,
            );
            return;
        };
        ctx.copy_text(proxy_url.clone());
        self.set_notice(format!("已复制代理地址 {proxy_url}"), false);
    }

    fn open_dashboard(&mut self, ctx: &egui::Context) {
        let Some(controller) = self
            .data
            .discovery
            .as_ref()
            .and_then(DiscoveryReport::primary_controller)
        else {
            self.set_notice("尚未发现 Mihomo 控制器", true);
            return;
        };
        let url = format!("http://{}", controller.endpoint.display());
        ctx.open_url(egui::OpenUrl::new_tab(url));
        self.set_notice("已在浏览器中打开 Mihomo 控制器页面", false);
    }

    fn copy_diagnostics(&mut self, ctx: &egui::Context) {
        let Some(report) = self.data.discovery.as_ref() else {
            self.set_notice("诊断数据尚未就绪，请稍后刷新", true);
            return;
        };
        match serde_json::to_string_pretty(report) {
            Ok(text) => {
                ctx.copy_text(text);
                self.set_notice("诊断信息已复制（不含 API secret）", false);
            }
            Err(error) => self.set_notice(format!("无法生成诊断信息：{error}"), true),
        }
    }

    fn request_refresh(&mut self, ctx: &egui::Context) {
        let generation = self.worker.request_discovery();
        if generation == 0 {
            self.set_notice("后台刷新已停止，无法提交刷新请求", true);
            return;
        }
        self.requested_refresh_generation = self.requested_refresh_generation.max(generation);
        self.data.discovery_busy = true;
        self.data.api_busy = true;
        ctx.request_repaint();
    }

    fn persist_settings(&mut self) {
        let candidate = self.settings.clone().validated();
        if let Err(error) = candidate.save() {
            self.settings.autostart = self.saved_settings.autostart;
            self.set_notice(format!("设置保存失败：{error:#}"), true);
            return;
        }
        self.settings = candidate.clone();
        self.saved_settings = candidate.clone();
        self.worker.configure(candidate.clone());
        self.worker_settings = candidate;
        self.set_notice("设置已保存", false);
    }

    fn persist_overlay_drafts(&mut self) {
        // Routing drafts must not silently save unrelated settings drafts or
        // invoke the explicit autostart action. Only the overlay field changes.
        let mut candidate = self.saved_settings.clone();
        candidate.overlay = self.settings.overlay.clone();
        let candidate = candidate.validated();
        if let Err(error) = candidate.save() {
            self.set_notice(format!("规则草稿保存失败：{error:#}"), true);
            return;
        }
        self.saved_settings = candidate.clone();
        self.settings.overlay = candidate.overlay.clone();
        self.worker.configure(candidate);
        self.worker_settings = self.saved_settings.clone();
        self.set_notice("规则草稿已保存到 Mihomo Dock 设置；未应用规则", false);
    }

    fn export_overlay_yaml(&mut self, yaml: &str, frame: &eframe::Frame) {
        let directory = Settings::data_dir();
        let directory = if directory.exists() {
            directory
        } else {
            std::env::temp_dir()
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("YAML 规则片段", &["yaml", "yml"])
            .set_directory(directory)
            .set_file_name("mihomo-dock-rules.yaml")
            .set_title("导出未应用的规则片段（不会写入 Mihomo 配置）")
            .set_parent(frame)
            .save_file()
        {
            match write_new_yaml(&path, yaml) {
                Ok(()) => self.set_notice(
                    format!("规则片段已导出到 {}；未应用规则", path.display()),
                    false,
                ),
                Err(error) => self.set_notice(
                    format!("无法导出规则片段到 {}：{error:#}", path.display()),
                    true,
                ),
            }
        }
    }

    fn rollback_autostart(&mut self, previous: bool, save_error: &anyhow::Error, context: &str) {
        match autostart::set_enabled(previous) {
            Ok(()) => {
                self.settings.autostart = previous;
                self.saved_settings.autostart = previous;
                self.set_notice(format!("{context}：{save_error:#}；开机启动已回滚"), true);
            }
            Err(rollback_error) => {
                // Keep the UI honest if compensation failed. The settings file
                // still contains the previous value, so report the registry
                // discrepancy explicitly instead of silently claiming success.
                let actual = autostart::status().unwrap_or(previous);
                self.settings.autostart = actual;
                self.saved_settings.autostart = actual;
                self.set_notice(
                    format!(
                        "{context}：{save_error:#}；开机启动回滚失败：{rollback_error:#}；请检查注册表"
                    ),
                    true,
                );
            }
        }
    }

    fn toggle_autostart(&mut self, enabled: bool) {
        let previous = self.saved_settings.autostart;
        if let Err(error) = autostart::set_enabled(enabled) {
            self.settings.autostart = previous;
            self.set_notice(format!("无法更改开机启动：{error:#}"), true);
            return;
        }

        // Autostart takes effect immediately, but unrelated draft edits must not be saved with it.
        self.settings.autostart = enabled;
        self.saved_settings.autostart = enabled;
        if let Err(error) = self.saved_settings.save() {
            self.rollback_autostart(previous, &error, "开机启动已更改，但设置保存失败");
            return;
        }
        self.worker.configure(self.saved_settings.clone());
        self.worker_settings = self.saved_settings.clone();
        self.set_notice(
            if enabled {
                "已开启开机启动；其他更改仍需保存"
            } else {
                "已关闭开机启动；其他更改仍需保存"
            },
            false,
        );
    }

    fn restore_defaults(&mut self, ctx: &egui::Context) {
        let previous_autostart = self.saved_settings.autostart;
        // Clean up our own canonical entry even when settings.json has drifted
        // out of sync. Foreign or non-string values remain protected.
        if let Err(error) = autostart::set_enabled(false) {
            self.set_notice(format!("无法关闭开机启动，未恢复默认：{error:#}"), true);
            return;
        }
        let defaults = Settings::default();
        if let Err(error) = defaults.save() {
            if previous_autostart {
                self.rollback_autostart(true, &error, "默认设置保存失败");
            } else {
                self.set_notice(format!("默认设置保存失败：{error:#}"), true);
            }
            return;
        }
        self.settings = defaults.clone();
        self.saved_settings = defaults.clone();
        self.worker.configure(defaults.clone());
        self.worker_settings = defaults;
        self.apply_theme(ctx);
        self.set_notice("已恢复默认设置并保存", false);
    }

    fn refresh_system_dark(&mut self, ctx: &egui::Context) {
        if self.settings.theme != ThemeChoice::System {
            return;
        }
        let current = crate::settings::system_prefers_dark();
        if current != self.system_dark {
            self.system_dark = current;
            self.apply_theme(ctx);
        }
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        apply_theme_preference(ctx, self.settings.theme, self.system_dark);
    }

    fn render_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("compact-panel-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.render_status_header(ui);
                ui.add_space(12.0);
                self.render_connection_card(ui);
                ui.add_space(8.0);
                self.render_node_card(ui);
                ui.add_space(8.0);
                self.render_traffic_card(ui);
                ui.add_space(8.0);
                self.render_notice(ui);
                self.render_footer(ui);
            });
    }

    fn render_status_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let online = self
                .data
                .api
                .as_ref()
                .is_some_and(|api| api.error.is_none())
                && self
                    .data
                    .discovery
                    .as_ref()
                    .is_some_and(|report| report.primary_controller().is_some());
            let (status, label) = if online {
                (design::Status::Online, "在线")
            } else if self.data.discovery_busy || self.data.api_busy {
                (design::Status::Connecting, "正在连接")
            } else {
                (design::Status::Offline, "未连接")
            };
            let dot = design::status_color(ui.ctx(), status);
            ui.label(RichText::new("●").color(dot).size(18.0));
            ui.add_space(4.0);
            ui.label(design::page_title(label));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("⚙").on_hover_text("设置").clicked() {
                    self.show_settings(ui.ctx());
                }
                if ui
                    .small_button("AI 分流")
                    .on_hover_text("配置 ISP、住宅代理与 AI 服务线路")
                    .clicked()
                {
                    self.show_routing(ui.ctx());
                }
            });
        });
        let subtitle = self
            .data
            .api
            .as_ref()
            .filter(|api| api.error.is_none())
            .map(|api| format!("Mihomo {} · {}", api.version, mode_label(&api.mode)))
            .unwrap_or_else(|| "自动发现本地 Mihomo 控制器".to_owned());
        ui.label(RichText::new(subtitle).weak().small());
        if let Some(warning) = self
            .data
            .api
            .as_ref()
            .and_then(|api| api.warning.as_deref())
        {
            ui.label(
                RichText::new(format!("部分数据不可用：{warning}"))
                    .small()
                    .color(ui.style().visuals.warn_fg_color),
            );
        }
    }

    fn render_connection_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.label(design::card_title("连接"));
            ui.add_space(4.0);
            let proxy = self
                .data
                .discovery
                .as_ref()
                .and_then(DiscoveryReport::selected_proxy_label)
                .unwrap_or_else(|| "未发现".to_owned());
            property_row(ui, "推荐代理", &proxy);
            let system = self
                .data
                .discovery
                .as_ref()
                .map(|report| report.system_proxy.status_label())
                .unwrap_or("正在读取");
            property_row(ui, "系统代理", system);
            let controller = self
                .data
                .discovery
                .as_ref()
                .and_then(DiscoveryReport::primary_controller)
                .map(|controller| controller.endpoint.to_string())
                .unwrap_or_else(|| "未发现".to_owned());
            property_row(ui, "控制器", &controller);
            if let Some(api) = self.data.api.as_ref().filter(|a| a.error.is_none()) {
                property_row(ui, "当前内核 TUN", tun_label(api.tun_enabled));
                if let Some(front) = &api.uplink {
                    property_row(ui, "前置 VPN TUN", tun_label(front.tun_enabled));
                }
            }
            ui.label(
                RichText::new(
                    "TUN 让 VPN 通过虚拟网卡接收流量。Dock 仅读取状态，AI 分流需单独接入。",
                )
                .weak()
                .small(),
            );
            if let Some(error) = self
                .data
                .discovery
                .as_ref()
                .and_then(|report| report.config_error.as_deref())
            {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(error)
                        .small()
                        .color(ui.style().visuals.warn_fg_color),
                );
            }
        });
    }

    fn render_node_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(design::card_title("当前节点"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(api) = self.data.api.as_ref() {
                        if !api.groups.is_empty() {
                            ui.label(
                                RichText::new(format!("{} 个代理组", api.groups.len()))
                                    .weak()
                                    .small(),
                            );
                        }
                    }
                });
            });
            ui.add_space(4.0);
            if let Some(api) = self.data.api.as_ref().filter(|api| api.error.is_none()) {
                if let Some(group) = api.current_group() {
                    ui.label(RichText::new(&group.name).weak().small());
                    let node = api.current_node().unwrap_or("未选择");
                    ui.label(design::metric(node));
                    ui.label(
                        RichText::new(format!("{} · {} 个节点", group.kind, group.node_count))
                            .weak()
                            .small(),
                    );
                } else {
                    ui.label("未发现代理组");
                }
            } else if let Some(error) = self.data.api.as_ref().and_then(|api| api.error.as_deref())
            {
                ui.label(
                    RichText::new(error)
                        .small()
                        .color(ui.style().visuals.error_fg_color),
                );
            } else {
                ui.label(RichText::new("正在读取节点信息…").weak());
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("打开控制器页面").clicked() {
                    self.open_dashboard(ui.ctx());
                }
                if ui
                    .add_enabled(
                        self.data
                            .discovery
                            .as_ref()
                            .is_some_and(|report| report.selected_proxy.is_some()),
                        egui::Button::new("复制代理地址"),
                    )
                    .clicked()
                {
                    self.copy_proxy(ui.ctx());
                }
            });
        });
    }

    fn render_traffic_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let colors = chart::colors(ui);
            ui.horizontal(|ui| {
                ui.label(design::card_title("实时流量"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("数据")
                        .on_hover_text("查看可访问的数据表")
                        .clicked()
                    {
                        self.show_traffic_table = !self.show_traffic_table;
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                traffic_value(ui, "↓ 下载", self.data.rates.down_bytes_per_sec);
                traffic_value(ui, "↑ 上传", self.data.rates.up_bytes_per_sec);
            });
            chart::draw(ui, &self.data.traffic_points);
            ui.horizontal(|ui| {
                legend_item(ui, colors.down, "下载");
                legend_item(ui, colors.up, "上传");
            });
            if self.show_traffic_table {
                ui.add_space(8.0);
                chart::data_table(ui, &self.data.traffic_points);
            }
            if let Some(api) = self.data.api.as_ref() {
                ui.add_space(4.0);
                if let (Some(connections), Some(memory)) =
                    (api.active_connections, api.memory_bytes)
                {
                    ui.label(
                        RichText::new(format!(
                            "{connections} 个连接 · 核心内存 {}",
                            format_bytes(memory)
                        ))
                        .weak()
                        .small(),
                    );
                } else {
                    ui.label(
                        RichText::new(if api.error.is_some() {
                            "连接数 / 核心内存：读取失败"
                        } else {
                            "连接数 / 核心内存：未知"
                        })
                        .weak()
                        .small(),
                    );
                }
            }
        });
    }

    fn render_notice(&self, ui: &mut egui::Ui) {
        if let Some(warning) = &self.settings_warning {
            ui.label(
                RichText::new(format!("设置文件：{warning}"))
                    .small()
                    .color(ui.style().visuals.error_fg_color),
            );
            ui.add_space(6.0);
        }
        if let Some((message, error, _)) = &self.notice {
            if *error {
                ui.label(
                    RichText::new(message)
                        .small()
                        .color(ui.style().visuals.error_fg_color),
                );
            } else {
                ui.label(RichText::new(format!("✓ {message}")).small());
            }
            ui.add_space(6.0);
        }
    }

    fn render_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("刷新").clicked() {
                self.request_refresh(ui.ctx());
            }
            if ui.button("复制诊断").clicked() {
                self.copy_diagnostics(ui.ctx());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("隐藏到托盘").clicked() {
                    self.hide_panel(ui.ctx());
                }
            });
        });
    }

    fn render_routing(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        ui.horizontal(|ui| {
            ui.label(design::page_title(if self.ai.advanced {
                "高级与诊断"
            } else {
                "AI 分流"
            }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(if self.ai.advanced {
                        "返回 AI 分流"
                    } else {
                        "高级与诊断"
                    })
                    .clicked()
                {
                    self.ai.advanced = !self.ai.advanced;
                }
                if ui.button("运行概览").clicked() {
                    self.show_panel(ui.ctx());
                }
                if !self.ai.advanced {
                    let busy = self.data.discovery_busy || self.data.api_busy;
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(if busy { "检测中…" } else { "重新检测" }),
                        )
                        .on_hover_text("重新读取本机代理端口和节点，不测试远端线路")
                        .clicked()
                    {
                        self.request_refresh(ui.ctx());
                    }
                }
                if !self.ai.advanced && self.settings_warning.is_none() {
                    if let Some((message, false, _)) = &self.notice {
                        ui.add(
                            egui::Label::new(RichText::new(format!("✓ {message}")).small())
                                .truncate(),
                        );
                    }
                }
            });
        });
        ui.add_space(8.0);
        if !self.ai.advanced {
            if self.notice.as_ref().is_some_and(|(_, error, _)| *error)
                || self.settings_warning.is_some()
            {
                self.render_notice(ui);
            }
            if let Some(result) = self.ai.render(ui, &self.data) {
                match result {
                    Ok(message) => self.set_notice(message, false),
                    Err(error) => self.set_notice(format!("{error:#}"), true),
                }
            }
            return;
        }
        self.render_notice(ui);
        let scroll_height = (ui.available_height() - 42.0).max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("routing-page-scroll")
            .auto_shrink([false, false])
            .max_height(scroll_height)
            .show(ui, |ui| {
                let actions = routing::render(
                    ui,
                    &self.routing_inventory,
                    &self.data.vpn,
                    &mut self.settings.overlay,
                    &mut self.connection_consent,
                );
                if let Some(consent) = actions.set_connection_consent {
                    self.connection_consent = consent;
                    self.worker.set_connection_consent(consent);
                    if !consent {
                        self.clear_connection_consent_state();
                    }
                    self.set_notice(
                        if consent {
                            "本次运行将采集连接明细；退出后不会保留此授权"
                        } else {
                            "已停止连接明细采集，并清除界面中的保留样本"
                        },
                        false,
                    );
                }
                if actions.request_vpn {
                    self.worker.request_vpn_inspection();
                }
                if actions.save_drafts {
                    self.persist_overlay_drafts();
                }
                if let Some(yaml) = actions.copy_yaml {
                    ui.ctx().copy_text(yaml);
                    self.set_notice("未应用的 YAML 规则片段已复制", false);
                }
                if let Some(yaml) = actions.export_yaml {
                    self.export_overlay_yaml(&yaml, frame);
                }
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("设置").clicked() {
                self.show_settings(ui.ctx());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("隐藏到托盘").clicked() {
                    self.hide_panel(ui.ctx());
                }
            });
        });
    }

    fn clear_connection_consent_state(&mut self) {
        if let Some(snapshot) = self.data.api.as_mut() {
            snapshot.clear_connection_details();
        }
        self.refresh_routing_inventory();
    }

    fn render_settings(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        ui.horizontal(|ui| {
            if ui.button("← 返回").clicked() {
                self.show_panel(ui.ctx());
            }
            ui.label(design::page_title("设置"));
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new("主题即时预览；开机启动即时生效；其余更改保存后生效。")
                .weak()
                .small(),
        );
        self.render_notice(ui);
        ui.add_space(4.0);
        // Reserve room for the action row before the scroll area consumes all
        // remaining height. A non-resizable viewport cannot reveal a footer that
        // was laid out below the bottom edge.
        let scroll_height = (ui.available_height() - 36.0).max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("settings-scroll")
            .auto_shrink([false, false])
            .max_height(scroll_height)
            .show(ui, |ui| {
                group(ui, "外观", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("主题");
                        let _ = render_theme_choice(ui, &mut self.settings.theme, self.system_dark);
                    });
                    ui.label(
                        RichText::new("界面配色立即生效，保存后写入设置文件。")
                            .weak()
                            .small(),
                    );
                });

                group(ui, "窗口与启动", |ui| {
                    toggle_row(
                        ui,
                        "启动时最小化到托盘",
                        "下次启动时只显示托盘图标。",
                        &mut self.settings.start_minimized,
                    );
                    toggle_row(
                        ui,
                        "关闭时隐藏到托盘",
                        "关闭窗口不会退出；可从托盘菜单退出。",
                        &mut self.settings.close_to_tray,
                    );
                    let autostart_enabled = self.saved_settings.autostart;
                    let autostart_action = if autostart_enabled {
                        "关闭开机启动"
                    } else {
                        "启用开机启动"
                    };
                    if ui.button(autostart_action).clicked() {
                        self.toggle_autostart(!autostart_enabled);
                    }
                    ui.label(
                        RichText::new(
                            "默认关闭；只有点击按钮才会注册当前用户的 Windows 启动项。",
                        )
                        .weak()
                        .small(),
                    );
                    ui.label(
                        RichText::new(if autostart_enabled {
                            "当前状态：已启用（登录后隐藏到托盘）"
                        } else {
                            "当前状态：未启用"
                        })
                        .weak()
                        .small(),
                    );
                });

                group(ui, "监测", |ui| {
                    toggle_row(
                        ui,
                        "自动重新发现",
                        "按间隔重新扫描端口与控制器。",
                        &mut self.settings.auto_discover,
                    );
                    slider_row(
                        ui,
                        "API 刷新间隔",
                        &mut self.settings.refresh_interval_secs,
                        1..=60,
                        "秒",
                    );
                    slider_row(
                        ui,
                        "端口发现间隔",
                        &mut self.settings.discovery_interval_secs,
                        10..=300,
                        "秒",
                    );
                });

                group(ui, "Mihomo 配置", |ui| {
                    ui.label("配置文件路径");
                    let mut config = self.settings.config_path.clone().unwrap_or_default();
                    if ui.text_edit_singleline(&mut config).changed() {
                        self.settings.config_path = if config.trim().is_empty() {
                            None
                        } else {
                            Some(config)
                        };
                    }
                    ui.horizontal(|ui| {
                        if ui.button("选择文件…").clicked() {
                            let configured = self
                                .settings
                                .config_path()
                                .unwrap_or_else(crate::discovery::default_config_path);
                            let directory = configured
                                .parent()
                                .filter(|path| path.is_dir())
                                .unwrap_or_else(|| Path::new("."));
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Mihomo 配置", &["yaml", "yml"])
                                .set_directory(directory)
                                .set_title("选择 Mihomo 配置文件")
                                .set_parent(frame)
                                .pick_file()
                            {
                                match path.to_str() {
                                    Some(path) => {
                                        self.settings.config_path = Some(path.to_owned())
                                    }
                                    None => self.set_notice("配置文件路径不是有效 UTF-8", true),
                                }
                            }
                        }
                        if ui.button("使用自动检测").clicked() {
                            self.settings.config_path = None;
                        }
                    });
                    ui.label(
                        RichText::new(
                            "留空时优先读取 D:\\mihomo\\config.yaml。API secret 仅保存在原配置中，不复制到 Mihomo Dock 设置。",
                        )
                        .weak()
                        .small(),
                    );
                    if let Some(path) = &self.settings.config_path {
                        ui.label(RichText::new(format!("当前：{path}")).weak().small());
                    }
                });
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("保存设置").clicked() {
                self.persist_settings();
            }
            if ui
                .button("恢复默认")
                .on_hover_text("恢复常规设置与规则草稿，保留 ISP、住宅代理和分流设置")
                .clicked()
            {
                self.restore_defaults(ui.ctx());
            }
        });
    }
}

fn view_size(view: View) -> Vec2 {
    match view {
        View::Panel => PANEL_SIZE,
        View::Settings => SETTINGS_SIZE,
        View::Routing => ROUTING_SIZE,
    }
}

/// Export only to a new file. Never overwrite an existing path implicitly.
fn write_new_yaml(path: &Path, yaml: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(yaml.as_bytes())
}

pub(super) fn tun_label(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "已开启",
        Some(false) => "已关闭",
        None => "未知",
    }
}

pub(super) fn mode_label(mode: &str) -> &str {
    match mode {
        "rule" => "规则模式",
        "global" => "全局模式",
        "direct" => "直连模式",
        other => other,
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Merge only fields that differ from the last saved value. A settings file
/// written by another process is authoritative for clean fields, not for edits
/// the user has made but not saved here.
fn reconcile_external_settings(
    draft: &Settings,
    saved: &Settings,
    external: &Settings,
) -> (Settings, bool) {
    let mut merged = external.clone();
    let mut preserved_drafts = false;
    macro_rules! preserve_dirty {
        ($field:ident) => {
            if draft.$field != saved.$field {
                merged.$field = draft.$field.clone();
                preserved_drafts = true;
            }
        };
    }
    preserve_dirty!(theme);
    preserve_dirty!(start_minimized);
    preserve_dirty!(close_to_tray);
    preserve_dirty!(autostart);
    preserve_dirty!(auto_discover);
    preserve_dirty!(refresh_interval_secs);
    preserve_dirty!(discovery_interval_secs);
    preserve_dirty!(config_path);
    preserve_dirty!(overlay);
    // The running process can never downgrade a file written by a newer schema.
    merged.schema_version = SETTINGS_SCHEMA;
    (merged, preserved_drafts)
}

fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    design::card_frame(ui.style()).show(ui, content);
}

fn group(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.label(design::card_title(title));
    ui.add_space(4.0);
    design::group_frame(ui.style()).show(ui, content);
    ui.add_space(12.0);
}

fn property_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(value)).truncate());
        });
    });
}

fn traffic_value(ui: &mut egui::Ui, label: &str, value: Option<f32>) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).small());
        ui.label(design::metric(format_optional_bytes_per_second(value)));
    });
}

fn legend_item(ui: &mut egui::Ui, color: Color32, label: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(14.0, 12.0), egui::Sense::hover());
        ui.painter().line_segment(
            [rect.left_center(), rect.right_center()],
            egui::Stroke::new(2.0, color),
        );
        ui.label(RichText::new(label).small());
    });
}

fn render_theme_choice(
    ui: &mut egui::Ui,
    choice: &mut ThemeChoice,
    system_dark: bool,
) -> egui::Response {
    // `ComboBox::show_ui` does not mark its button response as changed when its
    // menu closure mutates the selected value. Compare the draft directly. The
    // next frame's root Ui picks up the new global style before painting.
    let previous_choice = *choice;
    let response = egui::ComboBox::from_id_salt("theme-choice")
        .selected_text(choice.label())
        .width(140.0)
        .show_ui(ui, |ui| {
            for value in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
                ui.selectable_value(choice, value, value.label());
            }
        })
        .response;
    if *choice != previous_choice {
        apply_theme_preference(ui.ctx(), *choice, system_dark);
    }
    response
}

fn apply_theme_preference(ctx: &egui::Context, choice: ThemeChoice, system_dark: bool) {
    ctx.set_theme(match choice.resolve(system_dark) {
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    });
    design::apply(ctx);
    ctx.request_repaint();
}

fn toggle_row(ui: &mut egui::Ui, title: &str, description: &str, value: &mut bool) -> bool {
    let changed = ui.checkbox(value, title).changed();
    ui.label(RichText::new(description).weak().small());
    changed
}

fn slider_row(
    ui: &mut egui::Ui,
    title: &str,
    value: &mut u64,
    range: std::ops::RangeInclusive<u64>,
    suffix: &str,
) {
    ui.horizontal(|ui| {
        ui.label(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut shown = *value as i32;
            if ui
                .add(
                    egui::DragValue::new(&mut shown)
                        .speed(1)
                        .suffix(format!(" {suffix}")),
                )
                .changed()
            {
                *value = shown.clamp(*range.start() as i32, *range.end() as i32) as u64;
            }
            if ui
                .add(
                    egui::Slider::new(&mut shown, (*range.start() as i32)..=(*range.end() as i32))
                        .suffix(format!(" {suffix}")),
                )
                .changed()
            {
                *value = shown as u64;
            }
        });
    });
}

impl DockApp {
    fn finish_quit(&mut self, ctx: &egui::Context) -> bool {
        if let Err(error) = self.ai.disconnect() {
            self.should_quit = false;
            self.show_routing(ctx);
            self.set_notice(format!("系统代理未恢复，请重试关闭系统接入：{error}"), true);
            return false;
        }
        // Publish shutdown while the old wake consumer is still armed. A
        // concurrent launch either waits for the handoff or leaves its show event
        // signaled for the replacement primary; no wake is reset and discarded.
        if let Err(error) = self.instance.begin_shutdown() {
            self.should_quit = false;
            self.set_notice(format!("无法进入退出握手：{error:#}"), true);
            self.start_shutdown_wake(ctx);
            ctx.request_repaint();
            return false;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        true
    }
}

impl eframe::App for DockApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.worker.set_enhanced(self.ai.enhanced());
        if self.should_quit && self.finish_quit(ctx) {
            return;
        }

        if self.hide_on_first_frame {
            self.hide_on_first_frame = false;
            // eframe force-shows the window after the first painted frame. Hide
            // it again in the same pass so start-minimized really stays hidden.
            self.hide_panel(ctx);
        }
        if let Some(down) = self.native_escape_down.take() {
            self.escape_input.sync_physical_state(down);
        }

        self.refresh_system_dark(ctx);
        if self.last_design_refresh.elapsed() >= Duration::from_secs(2) {
            self.last_design_refresh = Instant::now();
            if design::refresh(ctx) {
                ctx.request_repaint();
            }
        }
        self.process_updates(ctx);
        self.ai.poll_migration(ctx);
        self.process_actions(ctx);
        if self.should_quit {
            // An action handled this pass requested quit. Publish before the next
            // frame instead of waiting for another worker update to wake us.
            if self.finish_quit(ctx) {
                return;
            }
        }
        match self.instance.poll_show_request() {
            Ok(true) => {
                self.show_routing(ctx);
                if let Some(wake) = self.instance_wake.as_ref() {
                    wake.acknowledge();
                }
            }
            Ok(false) => {}
            Err(error) => self.set_notice(format!("无法检查单实例唤醒：{error:#}"), true),
        }
        self.sync_native_visibility(ctx);
        self.expire_notice();

        let close_requested = std::mem::take(&mut self.pending_close)
            || ctx.input(|input| input.viewport().close_requested());
        let escape_pressed = self.pending_escape;
        self.pending_escape = false;
        if close_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.saved_settings.close_to_tray {
                self.hide_panel(ctx);
            } else {
                self.should_quit = true;
            }
        } else if should_handle_application_escape(ctx, escape_pressed) {
            match self.view {
                View::Routing if self.ai.advanced => self.ai.advanced = false,
                View::Routing => self.hide_panel(ctx),
                View::Panel => self.show_routing(ctx),
                View::Settings => self.show_panel(ctx),
            }
        }
        if self.should_quit {
            self.finish_quit(ctx);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.raw_input_hook_impl(ctx, raw_input, native_escape_is_down());
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // eframe creates the root Ui before `logic`. Pick up any theme or
        // high-contrast style change made there before laying out this frame.
        ui.reset_style();
        Frame::new()
            .fill(ui.style().visuals.panel_fill)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| match self.view {
                View::Panel => self.render_panel(ui),
                View::Settings => self.render_settings(ui, frame),
                View::Routing => self.render_routing(ui, frame),
            });
    }

    fn output_hook(&mut self, _ctx: &egui::Context, _output: &mut egui::FullOutput) {
        // Only a full visible pass interprets UI events. Logic-only passes leave
        // their raw input pending and never call this hook.
        self.escape_input.full_pass_completed();
    }
}

impl DockApp {
    fn raw_input_hook_impl(
        &mut self,
        ctx: &egui::Context,
        raw_input: &mut egui::RawInput,
        escape_physically_down: bool,
    ) {
        // `RawInput::append` keeps the newest viewport metadata while retaining
        // events from hidden logic-only passes. Read the native state here, not
        // through `ctx.input`, which still refers to the last full UI pass.
        self.native_minimized = raw_input.viewport().minimized;
        self.native_escape_down = Some(escape_physically_down);

        // `run_logic` updates viewport metadata but deliberately leaves egui's UI
        // input at the previous full pass. Capture this pass's real key presses
        // so a held/repeated Escape cannot re-hide a panel we just reopened.
        let popup_open = any_popup_open(ctx);
        let fresh_application_escape = normalize_escape_input(
            &mut self.escape_input,
            raw_input,
            popup_open,
            escape_physically_down,
        );
        self.pending_escape |= fresh_application_escape;

        // eframe still enforces Close after logic. Leave a close caused by our
        // own `ViewportCommand::Close` intact; a user close is always canceled
        // and handled as hide-to-tray (or an explicit quit when that is allowed).
        let close_requested = raw_input.viewport().close_requested();
        self.pending_close |= close_requested;
        if close_requested && !self.should_quit {
            raw_input
                .viewports
                .get_mut(&raw_input.viewport_id)
                .expect("the active viewport must exist")
                .events
                .retain(|event| *event != egui::ViewportEvent::Close);
        }
    }
}

pub fn run(minimized: bool) -> Result<()> {
    // A second launch must be able to wake the primary even when this user's
    // settings file is corrupt or was written by a newer program version.
    let (instance, decision) = InstanceLock::acquire()?;
    if decision == LaunchDecision::Secondary {
        return Ok(());
    }
    let (settings, warning) = Settings::load().context("无法读取 Mihomo Dock 设置")?;
    let start_hidden = minimized || settings.start_minimized;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder {
            title: Some("Mihomo Dock".to_owned()),
            inner_size: Some(ROUTING_SIZE),
            min_inner_size: Some(Vec2::new(340.0, 460.0)),
            resizable: Some(false),
            visible: Some(!start_hidden),
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        "Mihomo Dock",
        options,
        Box::new(move |cc| {
            let mut app = DockApp::new(settings, instance, start_hidden, &cc.egui_ctx)?;
            if let Some(warning) = warning {
                app.set_startup_notice(warning, true);
            }
            app.apply_theme(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("无法启动 Mihomo Dock 界面：{error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{ResetEvent, SetEvent, WaitForSingleObject};

    static NEXT_EVENT: AtomicU64 = AtomicU64::new(0);

    fn unique_event_name(suffix: &str) -> Vec<u16> {
        let id = NEXT_EVENT.fetch_add(1, Ordering::Relaxed);
        format!(
            "Local\\MihomoDock_AppTest_{}_{}_{suffix}",
            std::process::id(),
            id
        )
        .encode_utf16()
        .chain(Some(0))
        .collect()
    }

    fn observe_repaint_requests(ctx: &egui::Context) -> Arc<AtomicU64> {
        let requests = Arc::new(AtomicU64::new(0));
        let observed = Arc::clone(&requests);
        ctx.set_repaint_observer(move |_| {
            observed.fetch_add(1, Ordering::Relaxed);
        });
        requests
    }

    fn wait_for_repaint_requests(requests: &AtomicU64, expected: u64) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while requests.load(Ordering::Relaxed) < expected && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            requests.load(Ordering::Relaxed) >= expected,
            "expected at least {expected} repaint requests"
        );
    }

    struct TestEvent(HANDLE);

    impl Drop for TestEvent {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct TestDirectory(std::path::PathBuf);

    impl TestDirectory {
        fn new(label: &str) -> Self {
            let id = NEXT_EVENT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("mihomo-dock-{}-{id}-{label}", std::process::id()));
            std::fs::create_dir(&path).expect("create unique test directory");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn routing_view_uses_its_dedicated_size() {
        assert_eq!(view_size(View::Routing), Vec2::new(720.0, 720.0));
        assert_eq!(view_size(View::Panel), Vec2::new(380.0, 580.0));
        assert_eq!(view_size(View::Settings), Vec2::new(520.0, 640.0));
    }

    #[test]
    fn yaml_export_creates_only_new_files() {
        let directory = TestDirectory::new("yaml-export");
        let path = directory.0.join("rules.yaml");
        let yaml = "- DOMAIN-SUFFIX,openai.com,ISP\n- MATCH,本机默认代理\n";

        write_new_yaml(&path, yaml).expect("write a new YAML export");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);

        let error = write_new_yaml(&path, "replacement\n").expect_err("must not overwrite");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            yaml,
            "a refused export must leave the original file unchanged"
        );
    }

    #[test]
    fn stalled_discovery_shutdown_preserves_pending_wake() {
        use std::io::Read;
        use std::net::TcpListener;
        use std::sync::atomic::AtomicBool;

        let name = unique_event_name("StalledShutdown");
        let show_event = TestEvent(unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) });
        assert!(!show_event.0.is_null());

        // The request is signaled before teardown begins and never consumed or
        // reset by discovery or the wake waiter. It must remain available for a
        // replacement primary throughout the bounded shutdown sequence.
        assert_ne!(unsafe { SetEvent(show_event.0) }, 0);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled controller");
        let controller = listener.local_addr().unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "controller probe never reached the stalled endpoint"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("mock controller accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                assert_ne!(read, 0, "controller closed before a request arrived");
                request.extend_from_slice(&buffer[..read]);
            }
            started_tx.send(()).unwrap();
            release_rx
                .recv_timeout(Duration::from_secs(3))
                .expect("test must release the stalled controller");
            // Drop the connection without a response. Discovery's bounded probe
            // timeout must let cancellation finish shutdown instead of hanging.
        });

        let ctx = egui::Context::default();
        let wake = InstanceWake::with_show_event(ctx, name.as_ptr()).expect("open test wake event");

        let stopped = Arc::new(AtomicBool::new(false));
        let discovery_stopped = Arc::clone(&stopped);
        let discovery = std::thread::spawn(move || {
            crate::discovery::probe_controllers_for_test(
                crate::endpoint::Endpoint::new("127.0.0.1", controller.port()),
                &discovery_stopped,
            )
        });
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the controller probe must reach the stalled endpoint");

        // Match DockApp's teardown order: stop/join the worker-equivalent discovery
        // first, then stop the wake waiter. Neither consumes the pending wake, so
        // the named event survives for the replacement primary's startup scan.
        let shutdown_started = Instant::now();
        stopped.store(true, Ordering::Release);
        let probed = discovery.join().unwrap();
        assert!(
            probed.is_empty(),
            "a cancelled controller probe must not report a usable controller"
        );
        drop(wake);
        assert!(
            shutdown_started.elapsed() < Duration::from_secs(2),
            "stalled discovery must not block shutdown indefinitely"
        );
        assert_eq!(
            unsafe { WaitForSingleObject(show_event.0, 0) },
            WAIT_OBJECT_0,
            "shutdown handoff must preserve the unacknowledged wake"
        );

        release_tx.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn panel_visibility_distinguishes_native_and_application_transitions() {
        use PanelVisibility::*;

        // An application hide must ignore the old, pre-command native state.
        let state = HidePending.sync_native(Some(false)).0;
        let (state, show) = state.sync_native(Some(true));
        assert_eq!(state, Hidden);
        assert!(!show);
        assert!(state.is_hidden());

        // A native minimize remains logically hidden until the user restores it.
        let (state, show) = Visible.sync_native(Some(true));
        assert_eq!(state, NativeMinimized);
        assert!(!show);
        assert!(state.is_hidden());
        let (state, show) = state.sync_native(Some(false));
        assert_eq!(state, Visible);
        assert!(show);
        assert!(!state.is_hidden());

        // Showing also waits for the real restore before becoming visible.
        let state = ShowPending;
        assert!(!state.is_hidden());
        let (state, show) = state.sync_native(Some(true));
        assert_eq!(state, ShowPending);
        assert!(!show);
        let (state, show) = state.sync_native(Some(false));
        assert_eq!(state, Visible);
        assert!(show);

        // Unknown native state cannot prematurely complete either transition.
        assert_eq!(HidePending.sync_native(None).0, HidePending);
        assert_eq!(ShowPending.sync_native(None).0, ShowPending);
        assert_eq!(Hidden.sync_native(Some(false)).0, Hidden);
    }

    #[test]
    fn escape_releases_rearm_only_on_fresh_presses() {
        let mut tracker = EscapePressTracker::default();
        let event = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let release = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Default::default(),
        };
        assert!(tracker.observe(&event, true));
        assert!(!tracker.observe(&event, true));
        assert!(!tracker.observe(&release, false));
        assert!(tracker.observe(&event, true));
        assert!(!tracker.observe(&egui::Event::WindowFocused(false), true));
        assert!(
            !tracker.observe(&event, true),
            "a held key must stay consumed after focus loss and refocus"
        );
        assert!(!tracker.observe(&event, true));
        assert!(
            !tracker.observe(&event, false),
            "a stale repeat after physical release must not become a fresh press"
        );
        tracker.sync_physical_state(false);
        assert!(tracker.observe(&event, true));
        assert!(!tracker.observe(&egui::Event::WindowFocused(true), true));
        assert!(!tracker.observe(&release, false));
        assert!(tracker.observe(&event, true));
    }

    #[test]
    fn escape_focus_loss_waits_for_physical_release() {
        let mut tracker = EscapePressTracker::default();
        let event = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        assert!(tracker.observe(&event, true));
        assert!(!tracker.observe(&egui::Event::WindowFocused(false), true));
        assert!(!tracker.observe(&egui::Event::WindowFocused(true), true));
        assert!(!tracker.observe(&event, true));

        // No key-up reached the app while it was unfocused. Sampling the real
        // key as up must rearm the next genuine transition.
        tracker.sync_physical_state(false);
        assert!(tracker.observe(&event, true));
    }

    #[test]
    fn escape_focus_loss_latches_through_stale_same_batch_repeats() {
        let mut normalizer = EscapeInputNormalizer::default();
        let mut input = egui::RawInput::default();
        input.events.extend([
            escape_event(true),
            egui::Event::WindowFocused(false),
            // Focus recovery and OS auto-repeat can share a native input batch.
            // The first press is handled; none of the later repeats are fresh.
            escape_event(true),
            egui::Event::WindowFocused(true),
            escape_event(true),
        ]);
        assert!(apply_escape_input(
            &mut normalizer,
            &mut input,
            false,
            false,
        ));
        assert_eq!(
            input.events,
            vec![
                egui::Event::WindowFocused(false),
                egui::Event::WindowFocused(true),
            ]
        );

        // Logic observes a stable release, then a later genuine press works.
        normalizer.sync_physical_state(false);
        let mut next = egui::RawInput::default();
        next.events.push(escape_event(true));
        assert!(apply_escape_input(&mut normalizer, &mut next, false, true));
        assert!(next.events.is_empty());
    }

    struct TestVisibility {
        panel_visibility: PanelVisibility,
        native_minimized: Option<bool>,
        hidden_visibility_reassertions: u8,
    }

    impl TestVisibility {
        fn sync_native_visibility(&mut self, ctx: &egui::Context) {
            let (next, show) = self.panel_visibility.sync_native(self.native_minimized);
            if next != self.panel_visibility {
                self.panel_visibility = next;
                if next == PanelVisibility::Hidden {
                    self.hidden_visibility_reassertions = HIDDEN_VISIBILITY_REASSERT_PASSES;
                }
            }
            if self.hidden_visibility_reassertions > 0
                && self.panel_visibility == PanelVisibility::Hidden
                && self.native_minimized == Some(true)
            {
                self.hidden_visibility_reassertions -= 1;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            if show {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ctx.request_repaint();
            }
        }
    }

    fn take_viewport_commands(ctx: &egui::Context) -> Vec<egui::ViewportCommand> {
        let output = ctx.run_pass(egui::RawInput::default(), |_| {});
        let commands = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|output| output.commands.clone())
            .unwrap_or_default();
        output.drop_without_applying_deltas();
        commands
    }

    fn clear_initial_repaint_request(ctx: &egui::Context) {
        // A fresh egui context requests initial passes. Drain those without
        // running UI, which can itself issue one-time theme viewport commands.
        assert!(ctx.has_requested_repaint());
        for _ in 0..8 {
            if !ctx.has_requested_repaint() {
                break;
            }
            let _ = ctx.run_logic(&egui::RawInput::default(), |_| {});
        }
        assert!(!ctx.has_requested_repaint());
    }

    #[test]
    fn hidden_visibility_reasserts_only_for_a_bounded_transition() {
        let ctx = egui::Context::default();
        clear_initial_repaint_request(&ctx);
        let mut visibility = TestVisibility {
            panel_visibility: PanelVisibility::HidePending,
            native_minimized: Some(false),
            hidden_visibility_reassertions: 0,
        };
        visibility.sync_native_visibility(&ctx);
        assert!(!ctx.has_requested_repaint());

        // The first stale native observation cannot complete the hide.
        visibility.sync_native_visibility(&ctx);
        assert_eq!(visibility.panel_visibility, PanelVisibility::HidePending);

        visibility.native_minimized = Some(true);
        visibility.sync_native_visibility(&ctx);
        assert_eq!(visibility.panel_visibility, PanelVisibility::Hidden);
        assert!(ctx.has_requested_repaint());
        assert_eq!(
            take_viewport_commands(&ctx)
                .iter()
                .filter(|command| **command == egui::ViewportCommand::Visible(false))
                .count(),
            1
        );

        // One necessary post-first-frame hide, then no more viewport commands.
        visibility.sync_native_visibility(&ctx);
        assert_eq!(
            take_viewport_commands(&ctx)
                .iter()
                .filter(|command| **command == egui::ViewportCommand::Visible(false))
                .count(),
            1
        );
        visibility.sync_native_visibility(&ctx);
        // The bounded counter, not egui's two-pass repaint settling, is the
        // lifecycle invariant: no additional viewport commands may be queued.
        assert_eq!(visibility.hidden_visibility_reassertions, 0);
        assert_eq!(take_viewport_commands(&ctx), vec![]);

        // Native restore still wakes and focuses the panel.
        visibility.native_minimized = Some(false);
        visibility.panel_visibility = PanelVisibility::NativeMinimized;
        visibility.sync_native_visibility(&ctx);
        assert!(ctx.has_requested_repaint());
        let commands = take_viewport_commands(&ctx);
        assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
        assert!(commands.contains(&egui::ViewportCommand::Focus));
    }

    fn escape_event(pressed: bool) -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    fn apply_escape_input(
        escape_input: &mut EscapeInputNormalizer,
        raw_input: &mut egui::RawInput,
        popup_open: bool,
        escape_physically_down: bool,
    ) -> bool {
        normalize_escape_input(escape_input, raw_input, popup_open, escape_physically_down)
    }

    #[test]
    fn escape_normalization_does_not_replay_retained_logic_only_input() {
        let mut normalizer = EscapeInputNormalizer::default();
        let mut pending = egui::RawInput::default();
        pending.events.push(escape_event(true));
        assert!(apply_escape_input(
            &mut normalizer,
            &mut pending,
            false,
            true
        ));
        assert!(pending.events.is_empty());

        // eframe retains non-Escape events, but not the consumed Escape press.
        let text = egui::Event::Text("a".to_owned());
        pending.events.push(text.clone());
        for _ in 0..3 {
            let newer = egui::RawInput {
                focused: true,
                ..Default::default()
            };
            pending.append(newer);
            assert!(!apply_escape_input(
                &mut normalizer,
                &mut pending,
                false,
                true
            ));
            assert_eq!(pending.events, vec![text.clone()]);
        }

        pending.events.push(escape_event(false));
        assert!(!apply_escape_input(
            &mut normalizer,
            &mut pending,
            false,
            false
        ));
        assert_eq!(pending.events, vec![text]);

        pending.events.push(escape_event(true));
        assert!(apply_escape_input(
            &mut normalizer,
            &mut pending,
            false,
            true
        ));
        assert_eq!(pending.events.len(), 1, "only the unrelated text remains");
    }

    const THEME_TEST_MARKER: egui::Rect = egui::Rect {
        min: egui::Pos2::new(24.0, 520.0),
        max: egui::Pos2::new(144.0, 552.0),
    };

    fn theme_test_input(time: f64) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            time: Some(time),
            focused: true,
            ..Default::default()
        }
    }

    fn theme_test_frame_with_input(
        ctx: &egui::Context,
        choice: &mut ThemeChoice,
        input: egui::RawInput,
    ) -> (egui::FullOutput, egui::Response) {
        let mut response = None;
        let mut output = ctx.run_ui(input, |ui| {
            // Match eframe: the root Ui exists before application logic and UI.
            ui.reset_style();
            response = Some(render_theme_choice(ui, choice, false));
            ui.painter()
                .rect_filled(THEME_TEST_MARKER, 0, ui.style().visuals.panel_fill);
        });
        // This test inspects paint primitives, not textures. Clear the delta so
        // dropping a frame during assertion cleanup cannot trigger a second panic.
        output.textures_delta.clear();
        (output, response.expect("theme control was not laid out"))
    }

    fn theme_test_frame(
        ctx: &egui::Context,
        choice: &mut ThemeChoice,
        time: f64,
    ) -> (egui::FullOutput, egui::Response) {
        theme_test_frame_with_input(ctx, choice, theme_test_input(time))
    }

    fn pointer_click_input(time: f64, pos: egui::Pos2) -> egui::RawInput {
        let mut input = theme_test_input(time);
        input.events.extend([
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ]);
        input
    }

    fn text_shape_rect(output: &egui::FullOutput, text: &str) -> egui::Rect {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) if shape.galley.job.text == text => {
                    Some(shape.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("text shape {text:?} was not painted"))
    }

    fn theme_marker_fill(output: &egui::FullOutput) -> Color32 {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Rect(shape) if shape.rect == THEME_TEST_MARKER => {
                    Some(shape.fill)
                }
                _ => None,
            })
            .expect("theme test marker was not painted")
    }

    #[test]
    fn theme_combo_box_previews_dark_light_and_system_immediately() {
        let ctx = egui::Context::default();
        apply_theme_preference(&ctx, ThemeChoice::Light, false);
        clear_initial_repaint_request(&ctx);
        let requests = observe_repaint_requests(&ctx);
        let mut choice = ThemeChoice::Light;

        let (initial, control) = theme_test_frame(&ctx, &mut choice, 0.0);
        assert_eq!(theme_marker_fill(&initial), design::palette(false).canvas);
        let _ = theme_test_frame_with_input(
            &ctx,
            &mut choice,
            pointer_click_input(0.1, control.rect.center()),
        );
        assert!(egui::Popup::is_any_open(&ctx));
        for time in [0.2, 0.3] {
            theme_test_frame(&ctx, &mut choice, time);
            assert!(egui::Popup::is_any_open(&ctx));
        }
        let (open, _) = theme_test_frame(&ctx, &mut choice, 0.4);
        let dark_rect = text_shape_rect(&open, ThemeChoice::Dark.label());
        let requests_before_selection = requests.load(Ordering::Relaxed);

        let (selected, response) = theme_test_frame_with_input(
            &ctx,
            &mut choice,
            pointer_click_input(0.5, dark_rect.center()),
        );
        assert_eq!(choice, ThemeChoice::Dark);
        assert!(
            !response.changed(),
            "the regression must exercise a menu mutation the button response does not report"
        );
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert!(!egui::Popup::is_any_open(&ctx));
        assert_eq!(
            theme_marker_fill(&selected),
            design::palette(false).canvas,
            "the current root Ui captured the previous global style"
        );
        assert!(requests.load(Ordering::Relaxed) > requests_before_selection);

        // The following real frame must retain the selected global theme and
        // selected label, rather than reverting to the previous light style.
        let (next, _) = theme_test_frame(&ctx, &mut choice, 0.6);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert_eq!(theme_marker_fill(&next), design::palette(true).canvas);
        assert!(text_shape_rect(&next, ThemeChoice::Dark.label()).width() > 0.0);

        // Follow-system resolves against the supplied system preference, not
        // against the previously selected explicit theme.
        let (_, control) = theme_test_frame(&ctx, &mut choice, 0.7);
        theme_test_frame_with_input(
            &ctx,
            &mut choice,
            pointer_click_input(0.8, control.rect.center()),
        );
        for time in [0.9, 1.0] {
            theme_test_frame(&ctx, &mut choice, time);
        }
        let (open, _) = theme_test_frame(&ctx, &mut choice, 1.1);
        let system_rect = text_shape_rect(&open, ThemeChoice::System.label());
        let (selected, _) = theme_test_frame_with_input(
            &ctx,
            &mut choice,
            pointer_click_input(1.2, system_rect.center()),
        );
        assert_eq!(choice, ThemeChoice::System);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert_eq!(
            theme_marker_fill(&selected),
            design::palette(true).canvas,
            "the current root Ui captured the previous dark global style"
        );
        let (next, _) = theme_test_frame(&ctx, &mut choice, 1.3);
        assert_eq!(theme_marker_fill(&next), design::palette(false).canvas);
    }

    #[test]
    fn combo_box_escape_after_begin_pass_closes_only_popup() {
        let ctx = egui::Context::default();
        let choices = ["跟随系统", "浅色", "深色"];
        let mut selected = 0;
        let menu_runs = std::cell::Cell::new(0);
        let render_theme = |ui: &mut egui::Ui, selected: &mut usize| {
            egui::ComboBox::from_id_salt("theme-choice")
                .selected_text(choices[*selected])
                .width(140.0)
                .show_ui(ui, |ui| {
                    menu_runs.set(menu_runs.get() + 1);
                    for (index, choice) in choices.iter().enumerate() {
                        ui.selectable_value(selected, index, *choice);
                    }
                })
        };

        let input = |time| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            time: Some(time),
            focused: true,
            ..Default::default()
        };

        // First render the closed control through egui's normal frame lifecycle,
        // then open the real ComboBox with the same pointer events winit sends.
        let mut combo_box_rect = None;
        ctx.run_ui(input(0.0), |ui| {
            combo_box_rect = Some(render_theme(ui, &mut selected).response.rect);
        })
        .drop_without_applying_deltas();
        let combo_box_rect = combo_box_rect.expect("ComboBox was not laid out");
        let center = combo_box_rect.center();
        let mut click = input(0.1);
        click.events.extend([
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ]);
        ctx.run_ui(click, |ui| {
            assert_eq!(
                render_theme(ui, &mut selected).response.rect,
                combo_box_rect
            );
        })
        .drop_without_applying_deltas();
        assert!(
            egui::Popup::is_any_open(&ctx),
            "pointer click did not open the ComboBox popup"
        );
        // Popup opening includes an initial invisible sizing pass. Drive normal
        // frames until the menu is visible and its open state has settled.
        for time in [0.2, 0.3] {
            ctx.run_ui(input(time), |ui| {
                render_theme(ui, &mut selected);
            })
            .drop_without_applying_deltas();
            assert!(egui::Popup::is_any_open(&ctx));
        }
        ctx.run_ui(input(0.4), |ui| {
            render_theme(ui, &mut selected);
        })
        .drop_without_applying_deltas();
        assert!(egui::Popup::is_any_open(&ctx));

        let menu_runs_before_escape = menu_runs.get();
        let mut normalizer = EscapeInputNormalizer::default();
        let mut escape = input(0.5);
        escape
            .events
            .extend([escape_event(true), escape_event(false)]);
        assert!(!apply_escape_input(
            &mut normalizer,
            &mut escape,
            any_popup_open(&ctx),
            true
        ));
        assert_eq!(escape.events, vec![escape_event(true)]);

        let output = ctx.run_ui(escape, |ui| {
            // eframe calls `logic` here: `begin_pass` has already cleared the
            // per-pass layer list, while the ComboBox remains open in memory.
            assert!(!ui.ctx().any_popup_open());
            assert!(egui::Popup::is_any_open(ui.ctx()));
            assert!(!should_handle_application_escape(ui.ctx(), true));

            // `ui` runs after `logic` and consumes the retained Escape.
            render_theme(ui, &mut selected);
        });
        assert!(!egui::Popup::is_any_open(&ctx));
        assert!(
            menu_runs.get() > menu_runs_before_escape,
            "Escape did not reach the real ComboBox menu"
        );
        assert_eq!(selected, 0, "Escape must not change the theme");
        assert!(!output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(
                command,
                egui::ViewportCommand::Visible(_)
                    | egui::ViewportCommand::Minimized(_)
                    | egui::ViewportCommand::Close
            )));
        output.drop_without_applying_deltas();
        normalizer.full_pass_completed();

        // A subsequent, genuinely fresh Escape with no popup is an application
        // action again; closing the popup must not consume the next press.
        let mut next = egui::RawInput::default();
        next.events
            .extend([escape_event(false), escape_event(true)]);
        let next_popup_open = any_popup_open(&ctx);
        let next_application_escape =
            apply_escape_input(&mut normalizer, &mut next, next_popup_open, true);
        assert!(next_application_escape);
        assert!(should_handle_application_escape(&ctx, true));
    }

    #[test]
    fn popup_escape_is_forwarded_once_without_application_action() {
        let ctx = egui::Context::default();
        let popup_id = egui::Id::unique("escape-test-popup");
        egui::Popup::open_id(&ctx, popup_id);
        assert!(egui::Popup::is_id_open(&ctx, popup_id));

        let mut normalizer = EscapeInputNormalizer::default();
        let mut input = egui::RawInput::default();
        input
            .events
            .extend([escape_event(true), escape_event(true), escape_event(false)]);
        assert!(!apply_escape_input(&mut normalizer, &mut input, true, true));
        assert_eq!(input.events, vec![escape_event(true)]);
        assert!(normalizer.popup_escape_pending);

        // Logic-only passes replay retained input but do not run UI or
        // `output_hook`. Keep exactly one popup Escape until a full UI pass.
        for _ in 0..2 {
            input.append(egui::RawInput::default());
            assert!(!apply_escape_input(&mut normalizer, &mut input, true, true));
            assert_eq!(input.events, vec![escape_event(true)]);
            assert!(normalizer.popup_escape_pending);
        }

        let output = ctx.run_ui(input, |ui| {
            egui::Popup::new(
                popup_id,
                ui.ctx().clone(),
                egui::Pos2::new(20.0, 20.0),
                egui::LayerId::background(),
            )
            .open_memory(None::<egui::SetOpenCommand>)
            .show(|ui| {
                ui.label("Escape closes only this popup");
            });
        });
        assert!(!egui::Popup::is_id_open(&ctx, popup_id));
        assert!(!output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(
                command,
                egui::ViewportCommand::Visible(_) | egui::ViewportCommand::Close
            )));
        output.drop_without_applying_deltas();
        normalizer.full_pass_completed();
        assert!(!normalizer.popup_escape_pending);

        // Replaying the consumed press after the full pass cannot re-arm either
        // the popup or an application-level Escape action.
        let mut replay = egui::RawInput::default();
        replay.events.push(escape_event(true));
        replay.append(egui::RawInput::default());
        assert!(!apply_escape_input(
            &mut normalizer,
            &mut replay,
            false,
            true
        ));
        assert!(replay.events.is_empty());

        // A real release still rearms a subsequent fresh Escape.
        let mut release = egui::RawInput::default();
        release.events.push(escape_event(false));
        assert!(!apply_escape_input(
            &mut normalizer,
            &mut release,
            false,
            false
        ));
        release.events.push(escape_event(true));
        assert!(apply_escape_input(
            &mut normalizer,
            &mut release,
            false,
            true
        ));
    }

    #[test]
    fn external_settings_replace_clean_fields() {
        let saved = Settings::default();
        let draft = saved.clone();
        let external = Settings {
            theme: ThemeChoice::Dark,
            refresh_interval_secs: 12,
            config_path: Some(r"E:\configs\mihomo.yaml".to_owned()),
            ..Settings::default()
        };
        let (merged, preserved) = reconcile_external_settings(&draft, &saved, &external);
        assert_eq!(merged, external);
        assert!(!preserved);
    }

    #[test]
    fn external_settings_preserve_only_dirty_drafts() {
        let saved = Settings::default();
        let draft = Settings {
            theme: ThemeChoice::Light,
            refresh_interval_secs: 9,
            ..Settings::default()
        };
        let external = Settings {
            theme: ThemeChoice::Dark,
            refresh_interval_secs: 12,
            discovery_interval_secs: 45,
            ..Settings::default()
        };
        let (merged, preserved) = reconcile_external_settings(&draft, &saved, &external);
        assert_eq!(merged.theme, ThemeChoice::Light);
        assert_eq!(merged.refresh_interval_secs, 9);
        assert_eq!(merged.discovery_interval_secs, 45);
        assert!(preserved);
    }

    #[test]
    fn saved_draft_is_replaced_by_a_new_external_value() {
        let saved = Settings::default();
        let draft = saved.clone();
        let external = Settings {
            close_to_tray: false,
            auto_discover: false,
            ..Settings::default()
        };
        let (merged, preserved) = reconcile_external_settings(&draft, &saved, &external);
        assert_eq!(merged, external);
        assert!(!preserved);
    }

    #[test]
    fn external_settings_preserve_dirty_overlay_drafts() {
        let saved = Settings::default();
        let draft = Settings {
            overlay: crate::overlay::OverlaySettings {
                rules: vec![crate::overlay::OverlayRule {
                    service_id: Some("openai".to_owned()),
                    target: crate::overlay::OverlayTarget::Isp,
                    enabled: true,
                    ..crate::overlay::OverlayRule::default()
                }],
            },
            ..Settings::default()
        };
        let external = Settings {
            overlay: crate::overlay::OverlaySettings {
                rules: vec![crate::overlay::OverlayRule {
                    domain: "example.com".to_owned(),
                    target: crate::overlay::OverlayTarget::Residential,
                    enabled: true,
                    ..crate::overlay::OverlayRule::default()
                }],
            },
            ..Settings::default()
        };
        let (merged, preserved) = reconcile_external_settings(&draft, &saved, &external);
        assert_eq!(merged.overlay, draft.overlay);
        assert!(preserved);
    }

    #[test]
    fn external_settings_replace_clean_overlay_drafts() {
        let saved = Settings::default();
        let draft = saved.clone();
        let external = Settings {
            overlay: crate::overlay::OverlaySettings {
                rules: vec![crate::overlay::OverlayRule {
                    domain: "example.com".to_owned(),
                    enabled: true,
                    ..crate::overlay::OverlayRule::default()
                }],
            },
            ..Settings::default()
        };
        let (merged, preserved) = reconcile_external_settings(&draft, &saved, &external);
        assert_eq!(merged, external);
        assert!(!preserved);
    }

    #[test]
    fn instance_wake_coalesces_requests_and_rearms_after_ui_acknowledgment() {
        let name = unique_event_name("InstanceWake");
        let show_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        assert!(!show_event.is_null());
        let ctx = egui::Context::default();
        let requests = observe_repaint_requests(&ctx);
        let wake = InstanceWake::with_show_event(ctx.clone(), name.as_ptr())
            .expect("test show event should open");

        assert_ne!(unsafe { SetEvent(show_event) }, 0);
        wait_for_repaint_requests(&requests, 1);
        assert_eq!(
            unsafe { WaitForSingleObject(show_event, 0) },
            WAIT_OBJECT_0,
            "the wake waiter must leave the request for the UI thread to acknowledge"
        );

        // An unacknowledged manual-reset event must not make the waiter spin.
        let after_first = requests.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(requests.load(Ordering::Relaxed), after_first);

        // Acknowledge exactly as DockApp does. A later second-instance launch
        // must rearm the waiter without requiring another process or UI pass.
        assert_ne!(unsafe { ResetEvent(show_event) }, 0);
        wake.acknowledge();
        assert_ne!(unsafe { SetEvent(show_event) }, 0);
        wait_for_repaint_requests(&requests, after_first + 1);
        assert_eq!(
            unsafe { WaitForSingleObject(show_event, 0) },
            WAIT_OBJECT_0,
            "the replacement request must remain pending for the UI"
        );

        // Dropping the wake waiter must not consume or reset the named request;
        // a replacement primary still sees the pending second-instance launch.
        drop(wake);
        assert_eq!(
            unsafe { WaitForSingleObject(show_event, 0) },
            WAIT_OBJECT_0,
            "shutdown handoff must preserve the unacknowledged wake"
        );
        unsafe {
            CloseHandle(show_event);
        }
    }
}
