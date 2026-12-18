use anyhow::Result;
use clap::{Parser, Subcommand};
use mihomo_tray::config::MihomoConfig;
use mihomo_tray::discovery::{
    client_from_config, discover, extract_groups, DiscoveryReport, ProtocolSource,
};
use mihomo_tray::endpoint::{listen_address_matches, Endpoint, ProxyProtocol};
use mihomo_tray::mihomo_api::VersionResponse;
use mihomo_tray::system_proxy::ProxyReadState;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "mihomo-tray",
    version,
    about = "Mihomo 托盘原型：自动发现与诊断"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// 自动发现系统代理、代理端口、Mihomo 控制器和节点
    Detect {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// 检查配置、控制器、代理端口与系统代理是否一致
    Doctor {
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// 持续监测代理端口、控制器和系统代理变化
    Watch {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=60))]
        interval: u64,
    },
    /// 列出代理组、当前节点和节点数量
    Nodes {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// 输出控制器、节点组和连接快照
    Snapshot {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// 调用当前 Mihomo 控制器的只读 API
    Api {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(default_value = "/version")]
        path: String,
        #[arg(long)]
        json: bool,
    },
}

fn print_json(value: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn proxy_protocol_label(protocol: Option<ProxyProtocol>) -> &'static str {
    protocol.map_or("协议未知", ProxyProtocol::label)
}

fn proxy_label(endpoint: &Endpoint, protocol: Option<ProxyProtocol>) -> String {
    format!("{endpoint} ({})", proxy_protocol_label(protocol))
}

fn protocol_source_label(source: Option<ProtocolSource>) -> &'static str {
    match source {
        Some(ProtocolSource::Config) => "配置",
        Some(ProtocolSource::SystemProxy) => "系统代理",
        Some(ProtocolSource::Environment) => "环境变量",
        Some(ProtocolSource::Observed) => "监听观察",
        None => "未知/冲突",
    }
}

fn print_detection(report: &DiscoveryReport) {
    println!("Mihomo Tray 自动发现");
    println!("====================");
    if let Some(path) = &report.config_path {
        println!("配置: {}", path.display());
    }
    let system = if report.system_proxy.read_state == ProxyReadState::Unknown {
        "状态未知".to_owned()
    } else if !report.system_proxy.enabled {
        "关闭".into()
    } else {
        report
            .system_proxy
            .endpoint
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "已开启但地址无效".into())
    };
    println!("系统代理: {system}");
    if let Some(endpoint) = &report.selected_proxy {
        println!(
            "推荐代理端口: {}",
            proxy_label(endpoint, report.selected_protocol)
        );
    } else {
        println!("推荐代理端口: 未发现可用端口");
    }

    if !report.controller_listeners.is_empty() {
        println!("\n控制器监听:");
        for listener in &report.controller_listeners {
            let authenticated = report.controllers.iter().any(|controller| {
                controller.endpoint.port == listener.port
                    && listen_address_matches(&listener.address, &controller.endpoint)
            });
            println!(
                "  {}:{:<6} PID={:<7} {:<12} {}",
                listener.address,
                listener.port,
                listener.pid,
                if authenticated {
                    "API 可访问"
                } else {
                    "未认证/不可达"
                },
                listener.process.as_deref().unwrap_or("未知进程")
            );
        }
    }

    if !report.controllers.is_empty() {
        println!("\n控制器:");
        for controller in &report.controllers {
            println!(
                "  {}  {}",
                controller.endpoint,
                controller.version.as_deref().unwrap_or("版本未知")
            );
        }
    } else {
        println!("\n控制器: 未发现");
    }

    println!("\n代理候选:");
    for candidate in report.proxy_candidates.iter().take(12) {
        let status = if candidate.tcp_ok {
            "可连接"
        } else {
            "不可连接"
        };
        let protocol = proxy_protocol_label(candidate.protocol);
        let source = protocol_source_label(candidate.protocol_source);
        println!(
            "  {:<24} {:<6} 分数={:<3} 协议={:<8} 来源={} {}",
            candidate.endpoint,
            status,
            candidate.score,
            protocol,
            source,
            candidate.reasons.join("、")
        );
    }

    let proxy_listeners: Vec<_> = report
        .listeners
        .iter()
        .filter(|listener| listener.proxy_process)
        .collect();
    if !proxy_listeners.is_empty() {
        println!("\n代理进程监听:");
        for listener in proxy_listeners {
            println!(
                "  {}:{:<6} PID={:<7} {}",
                listener.address,
                listener.port,
                listener.pid,
                listener.process.as_deref().unwrap_or("未知进程")
            );
        }
    }
}

fn run_doctor(report: &DiscoveryReport, config: Option<&MihomoConfig>) -> bool {
    let mut ok = true;
    println!("Mihomo Tray 诊断");
    println!("================");

    let config_ok = config.is_some() && report.config_error.is_none();
    println!("[{}] 配置可读取", if config_ok { "OK" } else { "WARN" });
    if let Some(error) = &report.config_error {
        println!("      {error}");
    }
    if !config_ok {
        ok = false;
    }

    let controller_ok = !report.controllers.is_empty();
    println!(
        "[{}] Mihomo 控制器可访问 ({})",
        if controller_ok { "OK" } else { "FAIL" },
        report.controllers.len()
    );
    ok &= controller_ok;

    let proxy_ok = report.selected_proxy.is_some();
    println!(
        "[{}] 代理端口可连接 {}",
        if proxy_ok { "OK" } else { "FAIL" },
        report
            .selected_proxy
            .as_ref()
            .map(|endpoint| proxy_label(endpoint, report.selected_protocol))
            .unwrap_or_default()
    );
    ok &= proxy_ok;

    let system_proxy_consistent = match (&report.system_proxy.endpoint, &report.selected_proxy) {
        (Some(system), Some(selected)) => report.system_proxy.enabled && system == selected,
        (None, _) => !report.system_proxy.enabled,
        _ => false,
    };
    println!(
        "[{}] 系统代理与推荐端口一致",
        if system_proxy_consistent {
            "OK"
        } else {
            "WARN"
        }
    );

    ok
}

fn run_watch(config_path: Option<PathBuf>, interval: u64) -> Result<()> {
    let started = std::time::Instant::now();
    let mut last = None;
    loop {
        let report = discover(config_path.clone())?;
        let system_proxy = if report.system_proxy.read_state == ProxyReadState::Unknown {
            "unknown".to_owned()
        } else {
            report
                .system_proxy
                .endpoint
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "关闭".into())
        };
        let controllers = report
            .controllers
            .iter()
            .map(|controller| {
                format!(
                    "{}:{}",
                    controller.endpoint,
                    controller.version.as_deref().unwrap_or("unknown")
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let proxy_listeners = report
            .listeners
            .iter()
            .filter(|listener| listener.proxy_process)
            .count();
        let snapshot = format!(
            "proxy={} system={} controllers={} listeners={}",
            report
                .selected_proxy
                .as_ref()
                .map(|endpoint| proxy_label(endpoint, report.selected_protocol))
                .unwrap_or_else(|| "none".into()),
            system_proxy,
            if controllers.is_empty() {
                "none".into()
            } else {
                controllers
            },
            proxy_listeners
        );
        if last.as_deref() != Some(snapshot.as_str()) {
            println!("[+{}s] {}", started.elapsed().as_secs(), snapshot);
            use std::io::Write;
            let _ = std::io::stdout().flush();
            last = Some(snapshot);
        }
        std::thread::sleep(Duration::from_secs(interval));
    }
}

fn run_nodes(config_path: Option<PathBuf>, json: bool) -> Result<()> {
    let client = client_from_config(config_path)?;
    let groups = extract_groups(&client.proxies()?);
    if json {
        print_json(&groups)?;
    } else {
        println!("代理组与当前节点");
        println!("================");
        for group in groups {
            println!(
                "{:<28} {:<9} 当前={:<24} 节点={}",
                group.name,
                group.kind,
                group.now.as_deref().unwrap_or("-"),
                group.node_count
            );
        }
    }
    Ok(())
}

fn run_snapshot(config_path: Option<PathBuf>, json: bool) -> Result<()> {
    let client = client_from_config(config_path)?;
    let version = client.version::<VersionResponse>()?;
    let configs = client.configs()?;
    let proxies = client.proxies()?;
    let connections = client.connections()?;
    let snapshot = serde_json::json!({
        "version": version,
        "configs": configs,
        "proxies": proxies,
        "connections": connections,
    });
    if json {
        print_json(&snapshot)?;
    } else {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
    }
    Ok(())
}

fn is_traffic_path(path: &str) -> bool {
    path.split('?').next() == Some("/traffic")
}

fn run_api(config_path: Option<PathBuf>, path: &str, json: bool) -> Result<()> {
    let client = client_from_config(config_path)?;
    let value = if is_traffic_path(path) {
        serde_json::to_value(client.traffic()?)?
    } else {
        client.get(path)?
    };
    if json {
        print_json(&value)?;
    } else {
        println!("{}", serde_json::to_string_pretty(&value)?);
    }
    Ok(())
}

fn main() -> Result<()> {
    mihomo_tray::panic_output::install();
    let cli = Cli::parse();
    match cli.command {
        Command::Detect { config, json } => {
            let report = discover(config)?;
            if json {
                print_json(&report)?;
            } else {
                print_detection(&report);
            }
        }
        Command::Doctor { config } => {
            let report = discover(config)?;
            let config = report
                .config_path
                .as_deref()
                .and_then(MihomoConfig::try_load);
            if !run_doctor(&report, config.as_ref()) {
                std::process::exit(1);
            }
        }
        Command::Api { config, path, json } => run_api(config, &path, json)?,
        Command::Nodes { config, json } => run_nodes(config, json)?,
        Command::Watch { config, interval } => run_watch(config, interval)?,
        Command::Snapshot { config, json } => run_snapshot(config, json)?,
    }
    Ok(())
}
