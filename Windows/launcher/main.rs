#![windows_subsystem = "windows"]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *mut core::ffi::c_void, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain(std::iter::once(0)).collect()
}

fn show_error(message: &str) {
    let text = wide(message);
    let caption = wide("Mihomo 启动失败");
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), 0x10); }
}

fn tail(value: &str) -> String {
    let lines: Vec<&str> = value.lines().filter(|line| !line.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(8);
    lines[start..].join("\n")
}

fn main() {
    let root: PathBuf = match env::current_exe().ok().and_then(|path| path.parent().map(PathBuf::from)) {
        Some(path) => path,
        None => { show_error("无法确定安装目录。"); return; }
    };
    let script = root.join("tools").join("manage.ps1");
    let action = if env::args().any(|arg| arg == "--background") { "LaunchBackground" } else { "Launch" };
    let system_root = match env::var_os("SystemRoot").map(PathBuf::from) {
        Some(path) if path.is_absolute() => path,
        _ => { show_error("无法定位 Windows 系统目录。"); return; }
    };
    let result = Command::new(system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .creation_flags(CREATE_NO_WINDOW)
        .current_dir(&root)
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(script)
        .arg(action)
        .output();
    match result {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let log = format!("[stdout]\n{stdout}\n[stderr]\n{stderr}");
            let log_path = root.join("launcher.log");
            let _ = fs::write(&log_path, &log);
            let detail = tail(&format!("{stdout}\n{stderr}"));
            let code = output.status.code().unwrap_or(-1);
            show_error(&format!(
                "启动器退出，代码 {code}。\n\n{detail}\n\n详细日志：{}",
                log_path.display()
            ));
        }
        Err(error) => show_error(&format!("无法启动控制中心：{error}")),
    }
}
