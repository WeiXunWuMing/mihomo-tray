//! Background Mihomo polling shared by the native GUI.

use crate::discovery::{self, DiscoveryReport};
use crate::mihomo_api::{MihomoClient, VersionResponse};
use crate::settings::Settings;
use crate::system_proxy;
use crate::traffic::{TrafficPoint, TrafficRates};
use anyhow::Result;
use eframe::egui;
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MAX_WAIT: Duration = Duration::from_secs(1);
const API_REQUEST_TIMEOUT: Duration = Duration::from_millis(750);
const API_POLL_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PollKind {
    Discovery,
    Api,
}

#[derive(Debug)]
enum Command {
    RequestDiscovery(u64),
    InspectVpn,
    SetConnectionConsent(bool),
    SetEnhanced(bool),
    Stop,
    Configure(Settings),
}

#[derive(Debug, Clone)]
pub struct WorkerHandle {
    commands: Sender<Command>,
    stopped: Arc<AtomicBool>,
    next_generation: Arc<AtomicU64>,
    connection_consent: Arc<AtomicBool>,
}

impl WorkerHandle {
    /// Return the generation assigned to this explicit refresh request.
    pub fn request_discovery(&self) -> u64 {
        let generation = allocate_generation(&self.next_generation);
        let _ = self.commands.send(Command::RequestDiscovery(generation));
        generation
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.commands.send(Command::Stop);
    }

    pub fn configure(&self, settings: Settings) {
        let _ = self.commands.send(Command::Configure(settings));
    }

    /// Grant or withdraw session-only consent to collect sensitive connection
    /// metadata. Withdrawal before the `/connections` phase prevents that
    /// request. A request already dispatched cannot be recalled; the worker
    /// discards its response and republishes connection details cleared.
    pub fn set_connection_consent(&self, consent: bool) {
        self.connection_consent.store(consent, Ordering::Release);
        let _ = self.commands.send(Command::SetConnectionConsent(consent));
    }

    /// Queue a read-only VPN inspection for the background worker. Requests
    /// received before an inspection starts coalesce; requests queued during a
    /// running inspection schedule one follow-up after it completes. No
    /// inspection is scheduled automatically.
    pub fn request_vpn_inspection(&self) {
        let _ = self.commands.send(Command::InspectVpn);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiSnapshot {
    pub version: String,
    pub mode: String,
    pub tun_enabled: Option<bool>,
    pub groups: Vec<crate::discovery::GroupInfo>,
    pub node_names: Vec<String>,
    pub active_connections: Option<u64>,
    pub uploaded_total: Option<u64>,
    pub downloaded_total: Option<u64>,
    pub memory_bytes: Option<u64>,
    pub routing: Option<crate::routing::RuntimeRoutingSnapshot>,
    #[serde(skip)]
    pub uplink: Option<crate::routing::RuntimeRoutingSnapshot>,
    pub error: Option<String>,
    pub warning: Option<String>,
}

impl ApiSnapshot {
    fn empty() -> Self {
        Self {
            version: "未知".to_owned(),
            mode: "未知".to_owned(),
            tun_enabled: None,
            groups: Vec::new(),
            node_names: Vec::new(),
            active_connections: None,
            uploaded_total: None,
            downloaded_total: None,
            memory_bytes: None,
            routing: None,
            uplink: None,
            error: None,
            warning: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            error: Some(message.into()),
            ..Self::empty()
        }
    }

    /// Remove every field sourced from sensitive `/connections` metadata.
    /// Aggregate `/traffic` totals and ordinary routing state are preserved.
    pub fn clear_connection_details(&mut self) {
        self.active_connections = None;
        self.memory_bytes = None;
        if let Some(routing) = self.routing.as_mut() {
            routing.connections.clear();
            routing.active_connections = None;
        }
    }

    pub fn current_group(&self) -> Option<&crate::discovery::GroupInfo> {
        let preferred = ["🚀 节点选择", "节点选择", "Proxy", "GLOBAL", "🤖 AI 链路"];
        preferred
            .iter()
            .find_map(|name| self.groups.iter().find(|group| group.name == *name))
            .or_else(|| self.groups.first())
    }

    pub fn current_node(&self) -> Option<&str> {
        self.current_group()?.now.as_deref()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Update {
    pub discovery: Option<DiscoveryReport>,
    pub api: Option<ApiSnapshot>,
    pub traffic: Option<TrafficRates>,
    pub traffic_points: Option<Vec<TrafficPoint>>,
    /// Full settings loaded from an external edit, for safe UI reconciliation.
    pub settings: Option<Settings>,
    /// A settings load/schema error or nonfatal settings-load warning.
    pub settings_warning: Option<String>,
    /// Explicit refresh generation, or zero for periodic/configuration scans.
    pub discovery_generation: u64,
    /// The same generation as the triggering discovery scan, or zero for API-only polls.
    pub api_generation: u64,
    /// Latest explicitly requested, sanitized VPN inventory and its busy state.
    pub vpn: Option<WorkerVpnState>,
}

#[derive(Debug, Clone, Default)]
pub struct AppData {
    pub discovery: Option<DiscoveryReport>,
    pub discovery_error: Option<String>,
    pub discovery_busy: bool,
    pub api: Option<ApiSnapshot>,
    pub api_busy: bool,
    pub rates: TrafficRates,
    pub traffic_points: Vec<TrafficPoint>,
    pub last_discovery: Option<Instant>,
    pub last_api: Option<Instant>,
    pub vpn: WorkerVpnState,
}

#[derive(Debug, Clone, Default)]
pub struct WorkerVpnState {
    pub busy: bool,
    pub inventory: Option<crate::vpn::VpnInventory>,
    pub requested: bool,
}

#[derive(Debug, Default)]
struct VpnRequests {
    pending: bool,
}

impl VpnRequests {
    fn request(&mut self) {
        // Commands are drained between inspections. A request received while the
        // native query runs therefore stays queued and coalesces into exactly one
        // follow-up after that result has been published.
        self.pending = true;
    }

    fn is_pending(&self) -> bool {
        self.pending
    }

    fn take(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

pub struct Worker {
    enhanced: bool,
    handle: WorkerHandle,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(settings: Settings, ctx: egui::Context) -> (Self, Receiver<Update>) {
        let (updates, receiver) = mpsc::channel();
        let (commands, received) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let connection_consent = Arc::new(AtomicBool::new(false));
        let handle = WorkerHandle {
            commands,
            stopped: Arc::clone(&stopped),
            next_generation: Arc::new(AtomicU64::new(0)),
            connection_consent: Arc::clone(&connection_consent),
        };
        let worker_ctx = ctx.clone();
        let thread = std::thread::Builder::new()
            .name("mihomo-poll-worker".to_owned())
            .spawn(move || {
                run(
                    settings,
                    received,
                    updates,
                    stopped,
                    worker_ctx,
                    connection_consent,
                )
            })
            .expect("failed to start Mihomo polling worker");
        (
            Self {
                enhanced: false,
                handle,
                thread: Some(thread),
            },
            receiver,
        )
    }

    /// Return the generation assigned to this explicit refresh request.
    pub fn request_discovery(&self) -> u64 {
        self.handle.request_discovery()
    }

    pub fn configure(&self, settings: Settings) {
        self.handle.configure(settings);
    }

    /// Request an on-demand read-only VPN inspection from the worker thread.
    pub fn request_vpn_inspection(&self) {
        self.handle.request_vpn_inspection();
    }

    /// Grant or withdraw sensitive connection collection for this session only.
    pub fn set_connection_consent(&self, consent: bool) {
        self.handle.set_connection_consent(consent);
    }

    pub fn set_enhanced(&mut self, enabled: bool) {
        if self.enhanced != enabled {
            self.enhanced = enabled;
            let _ = self.handle.commands.send(Command::SetEnhanced(enabled));
        }
    }

    pub fn stop(&mut self) {
        self.handle.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug, Default)]
struct DiscoveryRequests {
    pending: Option<u64>,
}

impl DiscoveryRequests {
    fn request(&mut self, generation: u64) {
        self.pending = Some(
            self.pending
                .map_or(generation, |current| current.max(generation)),
        );
    }

    fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    fn take(&mut self) -> Option<u64> {
        self.pending.take()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MonitoringChange {
    changed: bool,
    rediscover: bool,
    interval_changed: bool,
}

#[derive(Debug, Default)]
struct ExternalSettingsState {
    warning: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Default)]
struct ExternalSettingsReload {
    settings: Option<Settings>,
    settings_warning: Option<String>,
    change: MonitoringChange,
}

fn allocate_generation(counter: &AtomicU64) -> u64 {
    counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

fn monitoring_change(previous: &Settings, next: &Settings) -> MonitoringChange {
    let rediscover =
        previous.config_path != next.config_path || previous.auto_discover != next.auto_discover;
    let interval_changed = previous.discovery_interval_secs != next.discovery_interval_secs;
    MonitoringChange {
        changed: rediscover
            || interval_changed
            || previous.refresh_interval_secs != next.refresh_interval_secs,
        rediscover,
        interval_changed,
    }
}

fn adopt_settings(
    current: &mut Settings,
    next: Settings,
    next_discovery: &mut Instant,
    next_api: &mut Instant,
) -> MonitoringChange {
    let next = next.validated();
    let change = monitoring_change(current, &next);
    *current = next;
    if change.interval_changed {
        *next_discovery = Instant::now() + Duration::from_secs(current.discovery_interval_secs);
    }
    *next_api = Instant::now();
    change
}

/// Apply a settings load result without writing the file. Only monitoring
/// fields affect worker scheduling, but the full external snapshot is reported
/// so the UI can reconcile its own fields without silently losing edits.
fn apply_external_settings(
    current: &mut Settings,
    state: &mut ExternalSettingsState,
    loaded: Result<(Settings, Option<String>), String>,
) -> ExternalSettingsReload {
    match loaded {
        Ok((next, warning)) => {
            let changed = next != *current || warning != state.warning || state.error.is_some();
            let change = monitoring_change(current, &next);
            let settings_warning = if changed { warning.clone() } else { None };
            *current = next.clone();
            state.error = None;
            state.warning = warning;
            ExternalSettingsReload {
                settings: changed.then_some(next),
                settings_warning,
                change,
            }
        }
        Err(message) => {
            let changed = state.error.as_deref() != Some(message.as_str());
            state.error = Some(message.clone());
            ExternalSettingsReload {
                settings_warning: changed.then_some(message),
                ..ExternalSettingsReload::default()
            }
        }
    }
}

fn run(
    settings: Settings,
    commands: Receiver<Command>,
    updates: Sender<Update>,
    stopped: Arc<AtomicBool>,
    ctx: egui::Context,
    connection_consent: Arc<AtomicBool>,
) {
    let mut settings = settings.validated();
    let mut client: Option<MihomoClient> = None;
    let mut uplink = None;
    let mut roots = [None, None];
    let mut sets: Option<[super::ai::mrs::Cache; 2]> = None;
    let mut traffic = crate::traffic::TrafficTracker::default();
    let mut discovery_needed = true;
    let mut discovery_requests = DiscoveryRequests::default();
    let mut vpn_requests = VpnRequests::default();
    let mut vpn = WorkerVpnState::default();
    let mut external_settings = ExternalSettingsState::default();
    let mut next_discovery = Instant::now();
    let mut next_api = Instant::now();
    let mut last_traffic_sample = Instant::now();

    while !stopped.load(Ordering::Acquire) {
        // This check runs before every wait, including the no-client and
        // auto-discovery-disabled idle path. The wait below is capped at one
        // second so external settings edits are never dependent on API polls.
        let reload = apply_external_settings(
            &mut settings,
            &mut external_settings,
            Settings::load().map_err(|error| format!("{error:#}")),
        );
        if reload.change.changed {
            if reload.change.rediscover {
                discovery_needed = true;
            }
            if reload.change.interval_changed {
                next_discovery =
                    Instant::now() + Duration::from_secs(settings.discovery_interval_secs);
            }
            next_api = Instant::now();
        }
        if reload.settings.is_some() || reload.settings_warning.is_some() {
            let update = Update {
                settings: reload.settings,
                settings_warning: reload.settings_warning,
                ..Update::default()
            };
            if !publish_update(update, &updates, &ctx, &stopped) {
                break;
            }
        }

        // Drain queued commands before choosing work so repeated refreshes
        // coalesce to the newest generation instead of queueing duplicate scans.
        loop {
            match commands.try_recv() {
                Ok(Command::RequestDiscovery(generation)) => {
                    discovery_requests.request(generation);
                }
                Ok(Command::Configure(new_settings)) => {
                    let change = adopt_settings(
                        &mut settings,
                        new_settings,
                        &mut next_discovery,
                        &mut next_api,
                    );
                    if change.rediscover {
                        discovery_needed = true;
                    }
                }
                Ok(Command::InspectVpn) => vpn_requests.request(),
                Ok(Command::SetEnhanced(enabled)) => {
                    sets = enabled.then(Default::default);
                    next_api = Instant::now();
                }
                Ok(Command::SetConnectionConsent(consent)) => {
                    connection_consent.store(consent, Ordering::Release);
                    // Apply either choice on the next API poll instead of
                    // waiting for the normal refresh interval.
                    next_api = Instant::now();
                }
                Ok(Command::Stop) | Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }

        // VPN inspection is explicitly user-triggered and runs only here on the
        // worker thread. It is intentionally independent of discovery/API
        // scheduling and is never requested at startup or by periodic polling.
        if vpn_requests.is_pending() {
            vpn_requests.take();
            vpn.busy = true;
            vpn.requested = true;
            if !publish_vpn_state(&vpn, &updates, &ctx, &stopped) {
                break;
            }
            let inventory = crate::vpn::inspect();
            if stopped.load(Ordering::Acquire) {
                break;
            }
            vpn.busy = false;
            vpn.inventory = Some(inventory);
            if !publish_vpn_state(&vpn, &updates, &ctx, &stopped) {
                break;
            }
        }

        let now = Instant::now();
        let discovery_requested = discovery_needed || discovery_requests.is_pending();
        let kind = match poll_kind(
            &settings,
            client.is_some(),
            discovery_requested,
            now,
            next_discovery,
            next_api,
        ) {
            Some(kind) => kind,
            None => {
                let wait = poll_wait(&settings, client.is_some(), now, next_discovery, next_api);
                match commands.recv_timeout(wait) {
                    Ok(Command::RequestDiscovery(generation)) => {
                        discovery_requests.request(generation);
                        continue;
                    }
                    Ok(Command::Configure(new_settings)) => {
                        let change = adopt_settings(
                            &mut settings,
                            new_settings,
                            &mut next_discovery,
                            &mut next_api,
                        );
                        if change.rediscover {
                            discovery_needed = true;
                        }
                        continue;
                    }
                    Ok(Command::InspectVpn) => {
                        vpn_requests.request();
                        continue;
                    }
                    Ok(Command::SetEnhanced(enabled)) => {
                        sets = enabled.then(Default::default);
                        next_api = Instant::now();
                        continue;
                    }
                    Ok(Command::SetConnectionConsent(consent)) => {
                        connection_consent.store(consent, Ordering::Release);
                        next_api = Instant::now();
                        continue;
                    }
                    Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                }
            }
        };

        let generation = match kind {
            PollKind::Discovery => {
                discovery_needed = false;
                next_discovery =
                    Instant::now() + Duration::from_secs(settings.discovery_interval_secs);
                discovery_requests.take().unwrap_or(0)
            }
            PollKind::Api => 0,
        };
        let mut update = Update {
            discovery_generation: if kind == PollKind::Discovery {
                generation
            } else {
                0
            },
            api_generation: generation,
            ..Update::default()
        };

        if kind == PollKind::Discovery {
            match discovery::discover_with_cancellation(settings.config_path(), Some(&stopped)) {
                Ok(mut report) => {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    // Rediscovery may select a different controller. Rebuild the
                    // client so its secret and timeout match the new endpoint, and
                    // never compare cumulative counters from different controllers.
                    let new_client = discovery::client_for_report(&report)
                        .map(|client| client.with_timeout(API_REQUEST_TIMEOUT));
                    let controller_changed = match (client.as_ref(), new_client.as_ref()) {
                        (Some(current), Some(new_client)) => {
                            current.controller() != new_client.controller()
                        }
                        (None, Some(_)) | (Some(_), None) => true,
                        (None, None) => false,
                    };
                    client = new_client;
                    if controller_changed {
                        traffic = crate::traffic::TrafficTracker::default();
                        last_traffic_sample = Instant::now();
                        update.traffic = Some(TrafficRates::default());
                        update.traffic_points = Some(Vec::new());
                    }
                    if client.is_none() {
                        update.api = Some(ApiSnapshot::error("未发现可访问的 Mihomo 控制器"));
                        update.traffic = Some(TrafficRates::default());
                        update.traffic_points = Some(traffic.points().collect());
                    }
                    uplink = uplink_client(&report);
                    roots = [client.as_ref(), uplink.as_ref()]
                        .map(|c| c.and_then(|client| super::ai::mrs::directory(&report, client)));
                    super::ai::geosite::load(&mut report);
                    update.discovery = Some(report);
                }
                Err(error) => {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    update.discovery = Some(error_discovery(
                        settings.config_path(),
                        format!("{error:#}"),
                    ));
                    update.api = Some(ApiSnapshot::error(format!("{error:#}")));
                    client = None;
                    traffic = crate::traffic::TrafficTracker::default();
                    last_traffic_sample = Instant::now();
                    update.traffic = Some(TrafficRates::default());
                    update.traffic_points = Some(Vec::new());
                }
            }
        }

        if let Some(client) = client.as_ref() {
            let deadline = Instant::now() + API_POLL_TIMEOUT;
            let collect_connections = connection_consent.load(Ordering::Acquire);
            match poll_api(
                client,
                &stopped,
                deadline,
                collect_connections,
                Some(connection_consent.as_ref()),
            ) {
                Ok(mut snapshot) => {
                    if let Some(second) = &uplink {
                        snapshot.uplink = poll_uplink(second, &stopped, deadline);
                    }
                    if let Some([primary, front]) = &mut sets {
                        if let Some(rt) = &mut snapshot.routing {
                            primary.refresh(client, rt, roots[0].as_ref());
                        }
                        if let (Some(second), Some(rt)) = (&uplink, &mut snapshot.uplink) {
                            front.refresh(second, rt, roots[1].as_ref());
                        }
                    }
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let sample_now = Instant::now();
                    if let Some(rates) = record_traffic(
                        &mut traffic,
                        &mut last_traffic_sample,
                        &snapshot,
                        sample_now,
                    ) {
                        update.traffic = Some(rates);
                    }
                    update.traffic_points = Some(traffic.points().collect());
                    update.api = Some(snapshot);
                }
                Err(error) => {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    update.api = Some(ApiSnapshot::error(format!("{error:#}")));
                    // The controller is unavailable, so current rates are unknown.
                    // Keep prior points rather than inventing a zero sample.
                    update.traffic = Some(TrafficRates::default());
                    update.traffic_points = Some(traffic.points().collect());
                }
            }
        }
        next_api = Instant::now() + Duration::from_secs(settings.refresh_interval_secs);

        // Withdrawal takes effect even if a `/connections` request was already
        // in flight when the user revoked consent. Never publish those details
        // after the atomic flag has been cleared.
        if !connection_consent.load(Ordering::Acquire) {
            if let Some(snapshot) = update.api.as_mut() {
                snapshot.clear_connection_details();
            }
        }
        if !publish_update(update, &updates, &ctx, &stopped) {
            break;
        }
    }
}

fn publish_update(
    update: Update,
    updates: &Sender<Update>,
    ctx: &egui::Context,
    stopped: &AtomicBool,
) -> bool {
    if stopped.load(Ordering::Acquire) {
        return false;
    }
    if updates.send(update).is_err() {
        return false;
    }
    // `Context` wakes the native event loop when called from this worker.
    ctx.request_repaint();
    true
}

fn publish_vpn_state(
    vpn: &WorkerVpnState,
    updates: &Sender<Update>,
    ctx: &egui::Context,
    stopped: &AtomicBool,
) -> bool {
    publish_update(
        Update {
            vpn: Some(vpn.clone()),
            ..Update::default()
        },
        updates,
        ctx,
        stopped,
    )
}

fn record_traffic(
    traffic: &mut crate::traffic::TrafficTracker,
    last_sample: &mut Instant,
    snapshot: &ApiSnapshot,
    sample_now: Instant,
) -> Option<TrafficRates> {
    let (Some(uploaded_total), Some(downloaded_total)) =
        (snapshot.uploaded_total, snapshot.downloaded_total)
    else {
        // Missing or partial counters cannot produce a rate. Do not advance the
        // baseline or append a history point; only the current rate is unknown.
        return Some(TrafficRates::default());
    };
    if sample_now.duration_since(*last_sample) >= Duration::from_secs(1) || traffic.is_empty() {
        let seconds = sample_now
            .duration_since(*last_sample)
            .as_secs_f32()
            .max(0.1);
        *last_sample = sample_now;
        Some(traffic.record_elapsed(uploaded_total, downloaded_total, seconds))
    } else {
        None
    }
}

fn error_discovery(config_path: Option<PathBuf>, message: String) -> DiscoveryReport {
    DiscoveryReport {
        config_path,
        config_error: Some(message.clone()),
        system_proxy: system_proxy::read_system_proxy(),
        listeners: Vec::new(),
        controller_listeners: Vec::new(),
        proxy_candidates: Vec::new(),
        controllers: Vec::new(),
        configured_controller: None,
        selected_proxy: None,
        selected_protocol: None,
        config_routing: crate::routing::ConfigRoutingSnapshot::default(),
    }
}

fn ensure_running(stopped: &AtomicBool) -> Result<()> {
    if stopped.load(Ordering::Acquire) {
        anyhow::bail!("轮询已取消");
    }
    Ok(())
}

fn poll_endpoint<T>(
    label: &str,
    request: impl FnOnce() -> Result<T>,
    stopped: &AtomicBool,
    deadline: Instant,
    warnings: &mut Vec<String>,
    successes: &mut usize,
) -> std::result::Result<Option<T>, anyhow::Error> {
    ensure_running(stopped)?;
    let now = Instant::now();
    if now >= deadline {
        warnings.push(format!("{label}：轮询超时"));
        return Ok(None);
    }
    let result = request();
    ensure_running(stopped)?;
    match result {
        Ok(value) => {
            *successes += 1;
            Ok(Some(value))
        }
        Err(error) => {
            warnings.push(format!("{label}：{error:#}"));
            Ok(None)
        }
    }
}

fn uplink_client(report: &DiscoveryReport) -> Option<MihomoClient> {
    let link = super::ai::relay::local_dialer(report).ok()??;
    Some(
        MihomoClient::new(
            link.controller.endpoint.clone(),
            link.controller.secret.clone(),
        )
        .with_timeout(Duration::from_millis(400)),
    )
}

// Only a second, explicitly linked core needs another snapshot. No traffic or connections.
fn poll_uplink(
    client: &MihomoClient,
    stopped: &AtomicBool,
    deadline: Instant,
) -> Option<crate::routing::RuntimeRoutingSnapshot> {
    let ready = || !stopped.load(Ordering::Acquire) && Instant::now() < deadline;
    let configs = ready().then(|| client.configs().ok())??;
    let proxies = ready().then(|| client.proxies().ok())??;
    let rules = ready().then(|| client.rules().ok())??;
    Some(runtime_snapshot(
        client,
        Some(&configs),
        Some(&proxies),
        Some(&rules),
    ))
}

fn runtime_snapshot(
    client: &MihomoClient,
    configs: Option<&Value>,
    proxies: Option<&Value>,
    rules: Option<&Value>,
) -> crate::routing::RuntimeRoutingSnapshot {
    let mut runtime_routing = crate::routing::RuntimeRoutingSnapshot {
        controller: Some(client.controller().clone()),
        ..Default::default()
    };
    if let Some(configs) = configs {
        runtime_routing.tun_enabled = configs["tun"]["enable"].as_bool();
        for (key, name) in [
            ("mixed-port", "DEFAULT-MIXED"),
            ("port", "DEFAULT-HTTP"),
            ("socks-port", "DEFAULT-SOCKS"),
        ] {
            if let Some(port) = configs[key]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p > 0)
            {
                runtime_routing.inbounds.insert(port, name);
            }
        }
        runtime_routing.mode = configs
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("未知")
            .to_owned();
    }
    if let Some(proxies) = proxies {
        runtime_routing.definitions = crate::routing::definitions_from_proxies(proxies);
        runtime_routing.proxies_available = proxies
            .get("proxies")
            .is_some_and(serde_json::Value::is_object);
    }
    if let Some(rules) = rules {
        runtime_routing.rules = crate::routing::RoutingRulesSnapshot::from_api(rules);
    } else {
        runtime_routing.rules.error = Some("控制器规则（/rules）不可用".to_owned());
    }
    runtime_routing
}

/// Poll each endpoint independently. Any valid response establishes partial
/// controller success, so a successful `/version` alone keeps `error` unset;
/// other endpoint failures become warnings. Only all attempted requests failing
/// is a total controller failure. `/traffic` supplies aggregate counters without
/// connection metadata. `/connections` is attempted only with explicit consent;
/// missing counters remain unknown values rather than zero. The overall deadline
/// is checked between phases; the per-request timeout bounds any single overrun.
fn poll_api(
    client: &MihomoClient,
    stopped: &AtomicBool,
    deadline: Instant,
    collect_connections: bool,
    connection_consent: Option<&AtomicBool>,
) -> Result<ApiSnapshot> {
    let mut snapshot = ApiSnapshot::empty();
    let mut warnings = Vec::new();
    let mut successes = 0;

    let version = poll_endpoint(
        "/version",
        || client.version::<VersionResponse>(),
        stopped,
        deadline,
        &mut warnings,
        &mut successes,
    )?;
    let configs = poll_endpoint(
        "/configs",
        || client.configs(),
        stopped,
        deadline,
        &mut warnings,
        &mut successes,
    )?;
    let proxies = poll_endpoint(
        "/proxies",
        || client.proxies(),
        stopped,
        deadline,
        &mut warnings,
        &mut successes,
    )?;
    let rules = poll_endpoint(
        "/rules",
        || client.rules(),
        stopped,
        deadline,
        &mut warnings,
        &mut successes,
    )?;
    let traffic = poll_endpoint(
        "/traffic",
        || client.traffic(),
        stopped,
        deadline,
        &mut warnings,
        &mut successes,
    )?;
    // Connection details are opt-in. Do not issue the request at all unless
    // consent is active both when this poll started and when this phase begins.
    let collect_connections = collect_connections
        && connection_consent.is_none_or(|consent| consent.load(Ordering::Acquire));
    let connections = if collect_connections {
        let connections = poll_endpoint(
            "/connections",
            || client.connections(),
            stopped,
            deadline,
            &mut warnings,
            &mut successes,
        )?;
        if connection_consent.is_some_and(|consent| !consent.load(Ordering::Acquire)) {
            // Consent was withdrawn while the request was in flight. Discard
            // the response before it can enter a publishable snapshot.
            None
        } else {
            connections
        }
    } else {
        None
    };

    if successes == 0 {
        anyhow::bail!("所有控制器 API 请求均失败：{}", warnings.join("；"));
    }

    if let Some(version) = version {
        snapshot.version = version.version.unwrap_or_else(|| "未知".to_owned());
    }
    let mut runtime_routing =
        runtime_snapshot(client, configs.as_ref(), proxies.as_ref(), rules.as_ref());
    if configs.is_some() {
        snapshot.mode = runtime_routing.mode.clone();
        snapshot.tun_enabled = runtime_routing.tun_enabled;
    }

    if let Some(proxies) = proxies {
        snapshot.groups = discovery::extract_groups(&proxies);
        snapshot.node_names = proxies
            .get("proxies")
            .and_then(Value::as_object)
            .map(|proxies| proxies.keys().cloned().collect())
            .unwrap_or_default();
    }
    if let Some(traffic) = traffic {
        (snapshot.uploaded_total, snapshot.downloaded_total) = (traffic.up, traffic.down);
    }
    if let Some(connections) = connections {
        runtime_routing.connections = connections
            .get("connections")
            .and_then(Value::as_array)
            .map(|connections| {
                connections
                    .iter()
                    .filter_map(crate::routing::ConnectionRoute::from_api)
                    .take(crate::routing::MAX_CONNECTIONS)
                    .collect()
            })
            .unwrap_or_default();
        snapshot.active_connections = connections
            .get("connections")
            .and_then(Value::as_array)
            .map(|connections| connections.len() as u64);
        runtime_routing.active_connections = snapshot.active_connections;
        snapshot.memory_bytes = connections.get("memory").and_then(Value::as_u64);
    }
    snapshot.routing = Some(runtime_routing);
    snapshot.warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("；"))
    };
    Ok(snapshot)
}

fn poll_kind(
    settings: &Settings,
    client_available: bool,
    discovery_requested: bool,
    now: Instant,
    next_discovery: Instant,
    next_api: Instant,
) -> Option<PollKind> {
    if discovery_requested || (settings.auto_discover && now >= next_discovery) {
        Some(PollKind::Discovery)
    } else if client_available && now >= next_api {
        Some(PollKind::Api)
    } else {
        None
    }
}

fn poll_deadline(
    settings: &Settings,
    client_available: bool,
    now: Instant,
    next_discovery: Instant,
    next_api: Instant,
) -> Option<Instant> {
    let mut deadlines = Vec::new();
    if settings.auto_discover {
        deadlines.push(next_discovery);
    }
    if client_available {
        deadlines.push(next_api);
    }
    deadlines
        .into_iter()
        .filter(|deadline| *deadline > now)
        .min()
}

fn poll_wait(
    settings: &Settings,
    client_available: bool,
    now: Instant,
    next_discovery: Instant,
    next_api: Instant,
) -> Duration {
    poll_deadline(settings, client_available, now, next_discovery, next_api)
        .map_or(MAX_WAIT, |deadline| {
            deadline.saturating_duration_since(now).min(MAX_WAIT)
        })
}

#[cfg(test)]
#[test]
#[ignore = "Read-only check for an explicitly supplied local Mihomo profile; no relay or proxy changes"]
fn inspect_local_policy() {
    use super::ai::{geosite, relay::Vpn, system};
    let path = std::env::var_os("DOCK_CHECK_PROFILE").expect("profile path");
    let mut report = discovery::discover(Some(path.into())).unwrap();
    geosite::load(&mut report);
    let client = discovery::client_for_report(&report).unwrap();
    let mut snapshot = poll_api(
        &client,
        &AtomicBool::new(false),
        Instant::now() + Duration::from_secs(8),
        false,
        None,
    )
    .unwrap();
    if let Some(rt) = &mut snapshot.routing {
        let root = super::ai::mrs::directory(&report, &client);
        super::ai::mrs::Cache::default().refresh(&client, rt, root.as_ref());
    }
    let upstream = uplink_client(&report).and_then(|c| {
        let mut rt = poll_uplink(
            &c,
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(3),
        )?;
        let root = super::ai::mrs::directory(&report, &c);
        super::ai::mrs::Cache::default().refresh(&c, &mut rt, root.as_ref());
        println!("VPN local rule sets verified: {}", rt.rules.sets.len());
        Some(rt)
    });
    let vpn = Vpn::discover(&report, snapshot.routing.as_ref(), upstream.as_ref()).unwrap();
    assert!(vpn.local.controller.is_some());
    system::script(
        &system::read().unwrap(),
        vpn.local.address,
        vpn.local.socks5,
    )
    .unwrap();
    let front = vpn.first().unwrap();
    for (name, rt) in [
        ("system", snapshot.routing.as_ref()),
        ("uplink", upstream.as_ref()),
    ] {
        if let Some(rt) = rt {
            println!(
                "{name}: mode={} tun={:?} rules={} active={}",
                rt.mode,
                rt.tun_enabled,
                rt.rules.total_rules,
                rt.rules.active.len()
            );
        }
    }
    println!(
        "System {} / VPN {} / linked {}",
        vpn.local.address.port(),
        front.address.port(),
        vpn.uplink.as_ref().unwrap().is_some()
    );
    println!(
        "PAC eligible. Local categories: {}",
        report.config_routing.sites.len()
    );
    for host in [
        "chatgpt.com",
        "api.openai.com",
        "claude.ai",
        "gemini.google.com",
        "aistudio.google.com",
        "cursor.com",
        "grok.com",
        "www.baidu.com",
    ] {
        println!(
            "{host} {:?} {:?}",
            vpn.local.rules.lookup(host, 443),
            vpn.policy(host)
        );
    }
    if let Ok(Some(front)) = &vpn.uplink {
        // Replay the Windows handoff against the same live VPN rules, without touching WinINet.
        let old = vpn.local.address.port();
        let entry =
            crate::endpoint::Endpoint::new(front.address.ip().to_string(), front.address.port());
        let protocol = if front.socks5 {
            crate::endpoint::ProxyProtocol::Socks5
        } else {
            crate::endpoint::ProxyProtocol::Http
        };
        report.system_proxy.endpoint = Some(entry.clone());
        report.system_proxy.protocol = Some(protocol);
        report.system_proxy.server = Some(entry.to_string());
        for c in &mut report.proxy_candidates {
            if c.endpoint == entry {
                c.protocol = Some(protocol);
            }
        }
        for stopped in [false, true] {
            if stopped {
                report.listeners.retain(|l| l.pid != vpn.local.pid);
                report
                    .controllers
                    .retain(|c| Some(c) != vpn.local.controller.as_ref());
                report.proxy_candidates.retain(|c| c.endpoint.port != old);
            }
            report.select_proxy();
            let client = discovery::client_for_report(&report).unwrap();
            assert_eq!(
                Some(client.controller()),
                upstream.as_ref().unwrap().controller.as_ref()
            );
            assert!(uplink_client(&report).is_none());
            let solo = Vpn::discover(&report, upstream.as_ref(), None).unwrap();
            assert_eq!(solo.local.address, front.address);
            assert!(matches!(solo.uplink, Ok(None)));
            if stopped {
                use crate::routing::RuleDisposition::Proxy;
                // Compare preset policy with the old controller and its YAML both gone.
                report.config_routing = Default::default();
                report.config_path = None;
                report.configured_controller = None;
                let clean = Vpn::discover(&report, upstream.as_ref(), None).unwrap();
                assert_eq!(clean.local.address, front.address);
                assert!(matches!(clean.uplink, Ok(None)));
                let mut total = 0;
                let mut proxied = 0;
                let mut unknown = Vec::new();
                let mut lost = Vec::new();
                for host in crate::presets::AI_PRESETS.iter().flat_map(|s| s.domains) {
                    total += 1;
                    let action = clean.policy(host);
                    assert_eq!(action, front.rules.lookup(host, 443), "{host}");
                    if action == Some(Proxy) {
                        proxied += 1;
                    } else if action.is_none() {
                        unknown.push(*host);
                        if vpn.local.rules.lookup(host, 443) == Some(Proxy) {
                            lost.push(*host);
                        }
                    }
                }
                println!(
                    "VPN only: {proxied}/{total} proxy, {} unknown: {unknown:?}",
                    unknown.len()
                );
                println!("Old proxy now unknown ({}): {lost:?}", lost.len());
                let added: Vec<_> = unknown
                    .iter()
                    .filter(|host| clean.enhanced_policy(host) == Some(Proxy))
                    .collect();
                let remaining: Vec<_> = unknown
                    .iter()
                    .filter(|host| clean.enhanced_policy(host).is_none())
                    .collect();
                println!("Enhanced candidates: {}, recovered from old: {}/{}, still unknown: {remaining:?}",added.len(),lost.iter().filter(|host|added.contains(host)).count(),lost.len());
            }
            for host in ["chatgpt.com", "api.openai.com"] {
                let decision = solo.policy(host);
                assert_eq!(decision, front.rules.lookup(host, 443));
                println!(
                    "Rehearsal old_stopped={stopped} / VPN {} / {host} {decision:?}",
                    entry.port
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};

    // A hang must not outlive the test binary. All server I/O has its own
    // deadline as well, independently of any request-level timeout in a test.
    const SERVER_TIMEOUT: Duration = Duration::from_secs(10);
    const POLL_TIMEOUT: Duration = Duration::from_secs(3);
    // This is only a coordination window for an in-flight request, not an
    // assertion about how quickly a phase runs. The request is held until this
    // deadline has actually passed, so scheduler speed cannot decide the result.
    const DEADLINE_TEST_TIMEOUT: Duration = Duration::from_secs(1);

    #[derive(Clone, Copy)]
    enum MockReply {
        Response(u16, &'static [u8]),
        ResponseOnRelease(u16, &'static [u8]),
        Stalled,
    }

    struct MockRequest {
        path: &'static str,
        release: Sender<()>,
    }

    impl MockRequest {
        fn release(&self) {
            let _ = self.release.send(());
        }
    }

    struct MockApi {
        endpoint: crate::endpoint::Endpoint,
        requests: Receiver<MockRequest>,
        stop: Arc<AtomicBool>,
        expected_requests: usize,
        server: Option<JoinHandle<usize>>,
    }

    impl MockApi {
        fn new(replies: Vec<(&'static str, MockReply)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = crate::endpoint::Endpoint::new("127.0.0.1", address.port());
            let (requests_tx, requests) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let server_stop = Arc::clone(&stop);
            let expected_requests = replies.len();
            let server = std::thread::Builder::new()
                .name("worker-test-mock-api".to_owned())
                .spawn(move || serve_mock_api(listener, replies, requests_tx, server_stop))
                .unwrap();
            Self {
                endpoint,
                requests,
                stop,
                expected_requests,
                server: Some(server),
            }
        }

        fn client(&self) -> MihomoClient {
            client_for(self.endpoint.clone())
        }

        fn poll_automatic(&mut self) -> Result<ApiSnapshot> {
            self.poll_with_consent(false, None)
        }

        fn poll_with_consent(
            &mut self,
            collect_connections: bool,
            connection_consent: Option<&AtomicBool>,
        ) -> Result<ApiSnapshot> {
            let client = self.client();
            let stopped = AtomicBool::new(false);
            let deadline = Instant::now() + POLL_TIMEOUT;
            std::thread::scope(|scope| {
                let poll = scope.spawn(|| {
                    poll_api(
                        &client,
                        &stopped,
                        deadline,
                        collect_connections,
                        connection_consent,
                    )
                });
                for _ in 0..self.expected_requests {
                    let request = self
                        .requests
                        .recv_timeout(SERVER_TIMEOUT)
                        .expect("mock API did not receive the expected request");
                    request.release();
                }
                poll.join().unwrap()
            })
        }

        fn poll(&mut self) -> Result<ApiSnapshot> {
            self.poll_automatic()
        }

        fn poll_api_with_deadline(&self, deadline: Instant) -> Result<ApiSnapshot> {
            let stopped = AtomicBool::new(false);
            poll_api(&self.client(), &stopped, deadline, false, None)
        }

        fn next_request(&self, expected: &str) -> MockRequest {
            let request = self
                .requests
                .recv_timeout(SERVER_TIMEOUT)
                .expect("mock API did not receive the expected request");
            assert_eq!(
                request.path, expected,
                "expected {expected}, got {}",
                request.path
            );
            request
        }

        fn release_queued_requests(&mut self) {
            while let Ok(request) = self.requests.try_recv() {
                request.release();
            }
        }

        fn finish(mut self) {
            assert!(
                self.requests.try_recv().is_err(),
                "a test-owned request was never consumed"
            );
            self.stop.store(true, Ordering::Release);
            let count = self
                .server
                .take()
                .unwrap()
                .join()
                .expect("mock API server panicked");
            assert_eq!(
                count, self.expected_requests,
                "not all mock requests completed"
            );
        }
    }

    impl Drop for MockApi {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            // Wake an accept loop even when an assertion below failed first.
            let _ = TcpStream::connect(self.endpoint.socket_addr().unwrap());
            self.release_queued_requests();
            if let Some(server) = self.server.take() {
                let _ = server.join();
            }
        }
    }

    fn read_request(stream: &mut TcpStream, path: &str, stop: &AtomicBool) -> String {
        let io_deadline = Instant::now() + SERVER_TIMEOUT;
        stream
            .set_read_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        stream.set_write_timeout(Some(SERVER_TIMEOUT)).unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            assert!(
                !stop.load(Ordering::Acquire),
                "mock API stopped while reading {path}"
            );
            match stream.read(&mut buffer) {
                Ok(0) => panic!("connection closed before request headers for {path}"),
                Ok(read) => request.extend_from_slice(&buffer[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    assert!(
                        Instant::now() < io_deadline,
                        "timed out reading request headers for {path}"
                    );
                }
                Err(error) => panic!("failed reading request headers for {path}: {error}"),
            }
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    fn accept_one(listener: &TcpListener, stop: &AtomicBool) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + SERVER_TIMEOUT;
        loop {
            assert!(
                !stop.load(Ordering::Acquire),
                "mock API stopped before accepting a connection"
            );
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    return stream;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "mock listener timed out waiting for a connection"
                    );
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("mock listener failed: {error}"),
            }
        }
    }

    fn write_response(stream: &mut TcpStream, status: u16, body: &[u8]) {
        let reason = if (200..300).contains(&status) {
            "OK"
        } else {
            "ERROR"
        };
        write!(
            stream,
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
        stream.flush().unwrap();
    }

    fn serve_mock_api(
        listener: TcpListener,
        replies: Vec<(&'static str, MockReply)>,
        requests: Sender<MockRequest>,
        stop: Arc<AtomicBool>,
    ) -> usize {
        let mut completed = 0;
        for (path, reply) in replies {
            let mut stream = accept_one(&listener, &stop);
            let request = read_request(&mut stream, path, &stop);
            assert!(
                request.starts_with(&format!("GET {path} ")),
                "unexpected request: {request}"
            );
            let (release, released) = mpsc::channel();
            requests.send(MockRequest { path, release }).unwrap();
            match reply {
                MockReply::Response(status, body) => write_response(&mut stream, status, body),
                MockReply::ResponseOnRelease(status, body) => {
                    wait_for_release(released, &stop);
                    write_response(&mut stream, status, body);
                }
                MockReply::Stalled => wait_for_release(released, &stop),
            }
            stream.shutdown(Shutdown::Both).ok();
            completed += 1;
        }
        completed
    }

    fn wait_for_release(released: Receiver<()>, stop: &AtomicBool) {
        while !stop.load(Ordering::Acquire) {
            match released.recv_timeout(Duration::from_millis(25)) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn client_for(endpoint: crate::endpoint::Endpoint) -> MihomoClient {
        MihomoClient::new(endpoint, None).with_timeout(API_REQUEST_TIMEOUT)
    }

    fn wait_past(deadline: Instant) {
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }

    fn assert_timeout_warning(warning: &str, expected: &[&str], absent: &[&str]) {
        for path in expected {
            assert!(
                warning.contains(&format!("{path}：轮询超时")),
                "missing deadline warning for {path}: {warning}"
            );
        }
        for path in absent {
            assert!(
                !warning.contains(&format!("{path}：轮询超时")),
                "unexpected deadline warning for {path}: {warning}"
            );
        }
    }

    #[test]
    fn default_poll_uses_traffic_totals_without_connection_metadata() {
        let mut api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"test","meta":true}"#),
            ),
            (
                "/configs",
                MockReply::Response(200, br#"{"mode":"rule","tun":{"enable":false}}"#),
            ),
            ("/proxies", MockReply::Response(200, br#"{"proxies":{}}"#)),
            ("/rules", MockReply::Response(200, br#"{"rules":[]}"#)),
            (
                "/traffic",
                MockReply::Response(200, br#"{"up":111,"down":222}"#),
            ),
        ]);
        let snapshot = api.poll().unwrap();
        assert_eq!(snapshot.version, "test");
        assert_eq!(snapshot.mode, "rule");
        assert_eq!(snapshot.tun_enabled, Some(false));
        assert_eq!(ApiSnapshot::empty().tun_enabled, None);
        assert_eq!(snapshot.uploaded_total, Some(111));
        assert_eq!(snapshot.downloaded_total, Some(222));
        assert_eq!(snapshot.memory_bytes, None);
        assert_eq!(snapshot.active_connections, None);
        let routing = snapshot.routing.as_ref().unwrap();
        assert!(routing.connections.is_empty());
        assert_eq!(routing.active_connections, None);
        assert_eq!(snapshot.error, None);
        assert_eq!(snapshot.warning, None);
        api.finish();
    }

    #[test]
    fn consent_enables_connection_details_without_replacing_traffic_totals() {
        let mut api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"test","meta":true}"#),
            ),
            (
                "/configs",
                MockReply::Response(200, br#"{"mode":"rule","tun":{"enable":true}}"#),
            ),
            ("/proxies", MockReply::Response(200, br#"{"proxies":{}}"#)),
            ("/rules", MockReply::Response(200, br#"{"rules":[]}"#)),
            (
                "/traffic",
                MockReply::Response(200, br#"{"up":111,"down":222}"#),
            ),
            (
                "/connections",
                MockReply::Response(
                    200,
                    br#"{"connections":[{"metadata":{"host":"example.test","process":"private.exe","destinationIP":"192.0.2.1","destinationPort":"443"},"chains":["node-a"],"rule":"Rule","rulePayload":"example.test"}],"memory":4096,"uploadTotal":999,"downloadTotal":888}"#,
                ),
            ),
        ]);
        let snapshot = api.poll_with_consent(true, None).unwrap();
        assert_eq!(snapshot.tun_enabled, Some(true));
        assert_eq!(snapshot.routing.as_ref().unwrap().tun_enabled, Some(true));
        // `/traffic` remains the aggregate source even when details are enabled.
        assert_eq!(snapshot.uploaded_total, Some(111));
        assert_eq!(snapshot.downloaded_total, Some(222));
        assert_eq!(snapshot.memory_bytes, Some(4096));
        assert_eq!(snapshot.active_connections, Some(1));
        let routing = snapshot.routing.as_ref().unwrap();
        assert_eq!(routing.connections.len(), 1);
        assert_eq!(routing.connections[0].host, "example.test");
        assert_eq!(routing.connections[0].process, "private.exe");
        assert_eq!(routing.active_connections, Some(1));
        assert_eq!(snapshot.warning, None);
        api.finish();
    }

    #[test]
    fn withdrawing_consent_before_connections_phase_skips_the_request() {
        let api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"test","meta":true}"#),
            ),
            (
                "/configs",
                MockReply::Response(200, br#"{"mode":"rule","tun":{"enable":false}}"#),
            ),
            ("/proxies", MockReply::Response(200, br#"{"proxies":{}}"#)),
            ("/rules", MockReply::Response(200, br#"{"rules":[]}"#)),
            ("/traffic", MockReply::Stalled),
        ]);
        let consent = std::sync::Arc::new(AtomicBool::new(true));
        let poll_consent = std::sync::Arc::clone(&consent);
        let client = api.client().with_timeout(SERVER_TIMEOUT);
        let poll = std::thread::spawn(move || {
            poll_api(
                &client,
                &AtomicBool::new(false),
                Instant::now() + SERVER_TIMEOUT,
                true,
                Some(&poll_consent),
            )
        });
        for path in ["/version", "/configs", "/proxies", "/rules"] {
            api.next_request(path).release();
        }
        let traffic = api.next_request("/traffic");
        // Revoke while an earlier phase is in flight. The pending /connections
        // phase must observe withdrawal and never reach the server.
        consent.store(false, Ordering::Release);
        traffic.release();
        let snapshot = poll.join().unwrap().unwrap();
        assert_eq!(snapshot.uploaded_total, None);
        assert_eq!(snapshot.downloaded_total, None);
        assert_eq!(snapshot.active_connections, None);
        assert_eq!(snapshot.memory_bytes, None);
        assert!(snapshot.routing.as_ref().unwrap().connections.is_empty());
        assert!(
            snapshot
                .warning
                .as_deref()
                .is_none_or(|warning| !warning.contains("/connections")),
            "withdrawn consent must not attempt /connections: {:?}",
            snapshot.warning
        );
        api.finish();
    }

    #[test]
    fn withdrawing_consent_during_connections_request_discards_the_response() {
        let api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"test","meta":true}"#),
            ),
            (
                "/configs",
                MockReply::Response(200, br#"{"mode":"rule","tun":{"enable":false}}"#),
            ),
            ("/proxies", MockReply::Response(200, br#"{"proxies":{}}"#)),
            ("/rules", MockReply::Response(200, br#"{"rules":[]}"#)),
            (
                "/traffic",
                MockReply::Response(200, br#"{"up":111,"down":222}"#),
            ),
            (
                "/connections",
                MockReply::ResponseOnRelease(
                    200,
                    br#"{"connections":[{"metadata":{"host":"example.test","process":"private.exe","destinationIP":"192.0.2.1","destinationPort":"443"},"chains":["node-a"]}],"memory":4096}"#,
                ),
            ),
        ]);
        let consent = std::sync::Arc::new(AtomicBool::new(true));
        let poll_consent = std::sync::Arc::clone(&consent);
        let client = api.client().with_timeout(SERVER_TIMEOUT);
        let poll = std::thread::spawn(move || {
            poll_api(
                &client,
                &AtomicBool::new(false),
                Instant::now() + SERVER_TIMEOUT,
                true,
                Some(&poll_consent),
            )
        });
        for path in ["/version", "/configs", "/proxies", "/rules", "/traffic"] {
            api.next_request(path).release();
        }
        let connections = api.next_request("/connections");
        // The request has reached the mock, so this exercises withdrawal while
        // the sensitive response is in flight rather than before the phase.
        consent.store(false, Ordering::Release);
        connections.release();
        let snapshot = poll.join().unwrap().unwrap();
        assert_eq!(snapshot.uploaded_total, Some(111));
        assert_eq!(snapshot.downloaded_total, Some(222));
        assert_eq!(snapshot.active_connections, None);
        assert_eq!(snapshot.memory_bytes, None);
        assert!(snapshot.routing.as_ref().unwrap().connections.is_empty());
        assert_eq!(snapshot.warning, None);
        api.finish();
    }
    #[test]
    fn clearing_connection_details_preserves_aggregate_traffic() {
        let mut snapshot = ApiSnapshot {
            version: "test".to_owned(),
            uploaded_total: Some(111),
            downloaded_total: Some(222),
            active_connections: Some(1),
            memory_bytes: Some(4096),
            routing: Some(crate::routing::RuntimeRoutingSnapshot {
                connections: vec![
                    crate::routing::ConnectionRoute::from_api(&serde_json::json!({
                        "metadata": {"host": "example.test", "process": "private.exe"},
                        "chains": ["node-a"]
                    }))
                    .unwrap(),
                ],
                active_connections: Some(1),
                ..crate::routing::RuntimeRoutingSnapshot::default()
            }),
            ..ApiSnapshot::empty()
        };
        snapshot.clear_connection_details();
        assert_eq!(snapshot.version, "test");
        assert_eq!(snapshot.uploaded_total, Some(111));
        assert_eq!(snapshot.downloaded_total, Some(222));
        assert_eq!(snapshot.active_connections, None);
        assert_eq!(snapshot.memory_bytes, None);
        let routing = snapshot.routing.as_ref().unwrap();
        assert!(routing.connections.is_empty());
        assert_eq!(routing.active_connections, None);
    }

    #[test]
    fn partial_api_failure_retains_successful_fields_and_missing_totals() {
        let mut api = MockApi::new(vec![
            ("/version", MockReply::Response(200, br#"{"version":"partial","meta":true}"#)),
            ("/configs", MockReply::Response(500, br#"{"error":"mock"}"#)),
            (
                "/proxies",
                MockReply::Response(200, br#"{"proxies":{"\u8282\u70b9\u9009\u62e9":{"type":"Selector","now":"node-a","all":["node-a","node-b"]},"node-a":{"type":"Shadowsocks"},"node-b":{"type":"Shadowsocks"}}}"#),
            ),
            ("/rules", MockReply::Response(500, br#"{}"#)),
            ("/traffic", MockReply::Response(200, br#"{"up":111}"#)),
        ]);
        let snapshot = api.poll().unwrap();
        assert_eq!(snapshot.version, "partial");
        assert_eq!(snapshot.mode, "未知");
        assert_eq!(snapshot.groups.len(), 1);
        assert_eq!(snapshot.current_node(), Some("node-a"));
        assert_eq!(snapshot.node_names.len(), 3);
        assert_eq!(snapshot.active_connections, None);
        assert_eq!(snapshot.memory_bytes, None);
        assert_eq!(snapshot.uploaded_total, Some(111));
        assert_eq!(snapshot.downloaded_total, None);
        assert_eq!(snapshot.error, None);
        assert!(snapshot.warning.as_deref().unwrap().contains("/configs"));
        assert!(snapshot.warning.as_deref().unwrap().contains("/rules"));
        let routing = snapshot.routing.as_ref().unwrap();
        assert!(routing.proxies_available);
        assert!(!routing.rules.available);
        assert!(routing.rules.error.as_ref().unwrap().contains("规则"));
        api.finish();
    }

    #[test]
    fn successful_version_alone_establishes_partial_controller_success() {
        let mut api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"reachable","meta":true}"#),
            ),
            ("/configs", MockReply::Response(500, br#"{}"#)),
            ("/proxies", MockReply::Response(500, br#"{}"#)),
            ("/rules", MockReply::Response(500, br#"{}"#)),
            ("/traffic", MockReply::Response(500, br#"{}"#)),
        ]);
        let snapshot = api.poll().unwrap();
        assert_eq!(snapshot.version, "reachable");
        assert_eq!(snapshot.error, None);
        let warning = snapshot.warning.unwrap();
        assert!(warning.contains("/configs"));
        assert!(warning.contains("/proxies"));
        assert!(warning.contains("/rules"));
        assert!(warning.contains("/traffic"));
        assert!(!warning.contains("/connections"));
        api.finish();
    }

    #[test]
    fn all_api_requests_failing_is_a_total_controller_failure() {
        let mut api = MockApi::new(vec![
            ("/version", MockReply::Response(500, br#"{}"#)),
            ("/configs", MockReply::Response(500, br#"{}"#)),
            ("/proxies", MockReply::Response(500, br#"{}"#)),
            ("/rules", MockReply::Response(500, br#"{}"#)),
            ("/traffic", MockReply::Response(500, br#"{}"#)),
        ]);
        let error = api.poll().unwrap_err();
        assert!(format!("{error:#}").contains("所有控制器 API 请求均失败"));
        api.finish();
    }

    #[test]
    fn poll_api_stops_between_requests_when_cancelled() {
        let api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"test","meta":true}"#),
            ),
            ("/configs", MockReply::Stalled),
        ]);
        let stopped = std::sync::Arc::new(AtomicBool::new(false));
        let client = api.client().with_timeout(SERVER_TIMEOUT);
        let poll_stopped = std::sync::Arc::clone(&stopped);
        let poll = std::thread::spawn(move || {
            poll_api(
                &client,
                &poll_stopped,
                Instant::now() + SERVER_TIMEOUT,
                false,
                None,
            )
        });

        // The first response is automatic. Cancellation is armed before the
        // second request can block, and checked immediately after that response.
        api.next_request("/version");
        let configs = api.next_request("/configs");
        stopped.store(true, Ordering::Release);
        configs.release();
        let error = poll.join().unwrap().unwrap_err();
        assert!(format!("{error:#}").contains("轮询已取消"));
        api.finish();
    }

    #[test]
    fn poll_deadline_bounds_slow_controller_phases() {
        let api = MockApi::new(vec![("/version", MockReply::Stalled)]);
        let client = api.client().with_timeout(SERVER_TIMEOUT);
        let stopped = AtomicBool::new(false);
        let deadline = Instant::now() + DEADLINE_TEST_TIMEOUT;
        let started = Instant::now();
        let poll = std::thread::spawn(move || poll_api(&client, &stopped, deadline, false, None));

        // The server proves the request reached it before the deadline. Keep it
        // in flight past that deadline, then let the request timeout; later
        // phases must see expiry and must never reach the server.
        let version = api.next_request("/version");
        assert!(
            Instant::now() < deadline,
            "poll did not start /version on time"
        );
        wait_past(deadline);
        version.release();
        let error = poll.join().unwrap().unwrap_err();
        assert!(started.elapsed() < SERVER_TIMEOUT);
        let message = format!("{error:#}");
        assert!(message.contains("所有控制器 API 请求均失败"));
        assert_timeout_warning(
            &message,
            &["/configs", "/proxies", "/rules", "/traffic"],
            &["/version"],
        );
        api.finish();
    }

    #[test]
    fn poll_api_checks_expired_deadline_before_each_phase() {
        // An already-expired deadline is independent of network timing and of
        // any particular client error text. No request may reach the server.
        let api = MockApi::new(Vec::new());
        let error = api
            .poll_api_with_deadline(Instant::now() - Duration::from_secs(1))
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("所有控制器 API 请求均失败"));
        assert_timeout_warning(
            &message,
            &["/version", "/configs", "/proxies", "/rules", "/traffic"],
            &[],
        );
        api.finish();
    }

    #[test]
    fn partial_success_survives_deadline_with_a_warning() {
        let api = MockApi::new(vec![
            (
                "/version",
                MockReply::Response(200, br#"{"version":"fast","meta":true}"#),
            ),
            ("/configs", MockReply::Stalled),
        ]);
        let stopped = AtomicBool::new(false);
        let client = MihomoClient::new(api.endpoint.clone(), None).with_timeout(SERVER_TIMEOUT);
        let deadline = Instant::now() + POLL_TIMEOUT;
        let poll = std::thread::spawn(move || poll_api(&client, &stopped, deadline, false, None));

        let version = api.next_request("/version");
        assert!(
            Instant::now() < deadline,
            "poll did not start /version on time"
        );
        version.release();
        let configs = api.next_request("/configs");
        assert!(
            Instant::now() < deadline,
            "poll did not start /configs on time"
        );
        wait_past(deadline);
        configs.release();
        let snapshot = poll.join().unwrap().unwrap();
        assert_eq!(snapshot.version, "fast");
        assert_eq!(snapshot.error, None);
        let warning = snapshot.warning.unwrap();
        assert_timeout_warning(&warning, &["/proxies", "/rules", "/traffic"], &["/configs"]);
        api.finish();
    }

    #[test]
    fn failed_snapshot_keeps_unknown_metrics_instead_of_zero() {
        let snapshot = ApiSnapshot::error("connection refused");
        assert_eq!(snapshot.active_connections, None);
        assert_eq!(snapshot.memory_bytes, None);
        assert_eq!(snapshot.uploaded_total, None);
        assert_eq!(snapshot.downloaded_total, None);
        assert_eq!(snapshot.error.as_deref(), Some("connection refused"));
        assert_eq!(snapshot.warning, None);
    }

    #[test]
    fn unavailable_totals_emit_unknown_rates_without_erasing_history() {
        let mut traffic = crate::traffic::TrafficTracker::default();
        traffic.record_elapsed(100, 200, 1.0);
        traffic.record_elapsed(200, 400, 1.0);
        let history: Vec<TrafficPoint> = traffic.points().collect();
        let snapshot = ApiSnapshot {
            uploaded_total: Some(300),
            downloaded_total: None,
            ..ApiSnapshot::empty()
        };
        let now = Instant::now();
        let mut last_sample = now;
        let rates = record_traffic(&mut traffic, &mut last_sample, &snapshot, now).unwrap();
        assert_eq!(rates, TrafficRates::default());
        assert_eq!(traffic.points().collect::<Vec<_>>(), history);
    }

    #[test]
    fn baseline_and_counter_reset_emit_unknown_rates() {
        let mut traffic = crate::traffic::TrafficTracker::default();
        let snapshot = ApiSnapshot {
            uploaded_total: Some(100),
            downloaded_total: Some(200),
            ..ApiSnapshot::empty()
        };
        let now = Instant::now();
        let mut last_sample = now;
        assert_eq!(
            record_traffic(&mut traffic, &mut last_sample, &snapshot, now),
            Some(TrafficRates::default())
        );

        let later = now + Duration::from_secs(1);
        assert_eq!(
            record_traffic(&mut traffic, &mut last_sample, &snapshot, later),
            Some(TrafficRates {
                up_bytes_per_sec: Some(0.0),
                down_bytes_per_sec: Some(0.0),
            })
        );
        assert_eq!(traffic.points().count(), 1);
        let reset = ApiSnapshot {
            uploaded_total: Some(10),
            downloaded_total: Some(20),
            ..ApiSnapshot::empty()
        };
        let reset_at = later + Duration::from_secs(1);
        assert_eq!(
            record_traffic(&mut traffic, &mut last_sample, &reset, reset_at),
            Some(TrafficRates::default())
        );
    }

    #[test]
    fn current_node_never_falls_back_to_an_arbitrary_node() {
        let mut snapshot = ApiSnapshot {
            groups: vec![crate::discovery::GroupInfo {
                name: "节点选择".to_owned(),
                kind: "Selector".to_owned(),
                now: None,
                node_count: 2,
            }],
            node_names: vec!["arbitrary-node".to_owned()],
            ..ApiSnapshot::empty()
        };
        assert_eq!(snapshot.current_node(), None);
        snapshot.groups[0].now = Some("selected-node".to_owned());
        assert_eq!(snapshot.current_node(), Some("selected-node"));
    }

    #[test]
    fn disabled_auto_discovery_keeps_only_initial_scan() {
        let settings = Settings {
            auto_discover: false,
            ..Settings::default()
        };
        let now = Instant::now();
        assert_eq!(
            poll_kind(&settings, false, true, now, now, now),
            Some(PollKind::Discovery)
        );
        assert_eq!(
            poll_kind(&settings, true, false, now, now, now),
            Some(PollKind::Api)
        );
        assert_eq!(poll_kind(&settings, false, false, now, now, now), None);
        assert_eq!(
            poll_kind(&settings, false, true, now, now, now),
            Some(PollKind::Discovery)
        );
    }

    #[test]
    fn no_client_polling_respects_discovery_interval() {
        let settings = Settings {
            auto_discover: true,
            discovery_interval_secs: 30,
            ..Settings::default()
        };
        let now = Instant::now();
        let next = now + Duration::from_secs(30);
        assert_eq!(poll_kind(&settings, false, false, now, next, next), None);
        assert_eq!(
            poll_kind(&settings, false, false, next, next, next),
            Some(PollKind::Discovery)
        );
    }

    #[test]
    fn poll_deadline_ignores_disabled_or_unavailable_sources() {
        let settings = Settings {
            auto_discover: false,
            ..Settings::default()
        };
        let now = Instant::now();
        let later = now + Duration::from_secs(30);
        assert_eq!(poll_deadline(&settings, false, now, later, later), None);
        assert_eq!(
            poll_deadline(&settings, true, now, later, later),
            Some(later)
        );
    }

    #[test]
    fn worker_wait_is_bounded_for_external_settings_reload() {
        let settings = Settings {
            auto_discover: false,
            ..Settings::default()
        };
        let now = Instant::now();
        let later = now + Duration::from_secs(30);
        assert_eq!(
            poll_wait(&settings, false, now, later, later),
            Duration::from_secs(1)
        );
        assert_eq!(
            poll_wait(
                &settings,
                true,
                now,
                later,
                now + Duration::from_millis(100)
            ),
            Duration::from_millis(100)
        );
    }

    #[test]
    fn discovery_generations_increase_and_commands_carry_them() {
        let (commands, receiver) = mpsc::channel();
        let handle = WorkerHandle {
            commands,
            stopped: Arc::new(AtomicBool::new(false)),
            next_generation: Arc::new(AtomicU64::new(0)),
            connection_consent: Arc::new(AtomicBool::new(false)),
        };
        assert_eq!(handle.request_discovery(), 1);
        assert_eq!(handle.request_discovery(), 2);
        let Command::RequestDiscovery(first) = receiver.recv().unwrap() else {
            panic!("expected a discovery request");
        };
        let Command::RequestDiscovery(second) = receiver.recv().unwrap() else {
            panic!("expected a discovery request");
        };
        assert_eq!(first, 1);
        assert_eq!(second, 2);
    }

    #[test]
    fn worker_handle_updates_session_consent_and_queues_each_change() {
        let (commands, receiver) = mpsc::channel();
        let consent = Arc::new(AtomicBool::new(false));
        let handle = WorkerHandle {
            commands,
            stopped: Arc::new(AtomicBool::new(false)),
            next_generation: Arc::new(AtomicU64::new(0)),
            connection_consent: Arc::clone(&consent),
        };
        assert!(!consent.load(Ordering::Acquire));

        handle.set_connection_consent(true);
        assert!(consent.load(Ordering::Acquire));
        assert!(matches!(
            receiver.recv().unwrap(),
            Command::SetConnectionConsent(true)
        ));

        handle.set_connection_consent(false);
        assert!(!consent.load(Ordering::Acquire));
        assert!(matches!(
            receiver.recv().unwrap(),
            Command::SetConnectionConsent(false)
        ));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn vpn_requests_coalesce_and_preserve_one_follow_up_during_inspection() {
        let mut requests = VpnRequests::default();
        assert!(!requests.is_pending());
        requests.request();
        requests.request();
        requests.request();
        assert!(requests.is_pending());
        assert!(requests.take());
        assert!(!requests.is_pending());

        // Requests queued while the synchronous native query runs cannot be
        // drained until it completes. They survive as one coalesced follow-up.
        requests.request();
        requests.request();
        assert!(requests.is_pending());
        assert!(requests.take());
        assert!(!requests.is_pending());

        // Once that follow-up starts, no third inspection is implied.
        assert!(!requests.is_pending());
    }

    #[test]
    fn worker_handle_queues_explicit_vpn_inspection() {
        let (commands, receiver) = mpsc::channel();
        let handle = WorkerHandle {
            commands,
            stopped: Arc::new(AtomicBool::new(false)),
            next_generation: Arc::new(AtomicU64::new(0)),
            connection_consent: Arc::new(AtomicBool::new(false)),
        };
        handle.request_vpn_inspection();
        assert!(matches!(receiver.recv().unwrap(), Command::InspectVpn));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn repeated_discovery_requests_coalesce_to_latest_generation() {
        let mut requests = DiscoveryRequests::default();
        requests.request(1);
        requests.request(2);
        requests.request(3);
        assert!(requests.is_pending());
        assert_eq!(requests.take(), Some(3));
        assert!(!requests.is_pending());

        // A request queued during the preceding scan must survive for a follow-up.
        requests.request(4);
        requests.request(2);
        assert_eq!(requests.take(), Some(4));
    }

    #[test]
    fn external_monitoring_settings_are_adopted_and_reported_once() {
        let current = Settings::default();
        let mut state = ExternalSettingsState::default();
        let external = Settings {
            theme: crate::settings::ThemeChoice::Dark,
            auto_discover: false,
            refresh_interval_secs: 2,
            discovery_interval_secs: 45,
            config_path: Some("external.yaml".to_owned()),
            ..Settings::default()
        };
        let reload = apply_external_settings(
            &mut current.clone(),
            &mut state,
            Ok((external.clone(), Some("load warning".to_owned()))),
        );
        assert_eq!(reload.settings, Some(external.clone()));
        assert_eq!(reload.settings_warning.as_deref(), Some("load warning"));
        assert_eq!(
            reload.change,
            MonitoringChange {
                changed: true,
                rediscover: true,
                interval_changed: true,
            }
        );

        let mut adopted = external.clone();
        let repeated = apply_external_settings(
            &mut adopted,
            &mut state,
            Ok((external, Some("load warning".to_owned()))),
        );
        assert_eq!(repeated.settings, None);
        assert_eq!(repeated.settings_warning, None);
        assert_eq!(repeated.change, MonitoringChange::default());
    }

    #[test]
    fn non_monitoring_external_changes_are_reported_without_rescan() {
        let mut current = Settings::default();
        let mut state = ExternalSettingsState::default();
        let external = Settings {
            theme: crate::settings::ThemeChoice::Dark,
            ..Settings::default()
        };
        let reload =
            apply_external_settings(&mut current, &mut state, Ok((external.clone(), None)));
        assert_eq!(reload.settings, Some(external));
        assert_eq!(reload.change, MonitoringChange::default());
        assert_eq!(current.theme, crate::settings::ThemeChoice::Dark);
    }

    #[test]
    fn external_settings_schema_errors_are_surfaced_without_overwriting() {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "mihomo-worker-settings-{}-{id}.json",
            std::process::id()
        ));
        let raw = br#"{"schema_version":99,"theme":"dark"}"#;
        std::fs::write(&path, raw).unwrap();
        let loaded = Settings::load_from(&path).map_err(|error| format!("{error:#}"));
        let mut current = Settings::default();
        let mut state = ExternalSettingsState::default();
        let reload = apply_external_settings(&mut current, &mut state, loaded);
        assert!(reload
            .settings_warning
            .as_deref()
            .unwrap()
            .contains("版本 99"));
        assert_eq!(reload.settings, None);
        assert_eq!(current, Settings::default());
        assert_eq!(std::fs::read(&path).unwrap(), raw);
        std::fs::remove_file(&path).unwrap();
    }
}
