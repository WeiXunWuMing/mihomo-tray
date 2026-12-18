//! Native tray entry point.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use anyhow::Result;
use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "mihomo-dock", version, about = "Mihomo 原生托盘控制台")]
struct Args {
    /// 启动后隐藏窗口，只保留托盘图标
    #[arg(long)]
    minimized: bool,
    #[arg(long, hide = true)]
    wait_for_pac_owner: bool,
}

fn main() -> Result<()> {
    mihomo_tray::panic_output::install();
    let args = Args::parse();
    if args.wait_for_pac_owner {
        return mihomo_tray::gui::wait_for_pac_owner();
    }
    if let Err(error) = mihomo_tray::gui::run(args.minimized) {
        let message = format!("Mihomo Dock 启动失败：{error:#}");
        eprintln!("{message}");
        if !args.minimized {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Mihomo Dock")
                .set_description(message)
                .show();
        }
        std::process::exit(1);
    }
    Ok(())
}
