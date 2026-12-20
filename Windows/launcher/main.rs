#![windows_subsystem = "windows"]

use std::env;
use std::ffi::OsStr;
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

fn main() {
    let root: PathBuf = match env::current_exe().ok().and_then(|path| path.parent().map(PathBuf::from)) {
        Some(path) => path,
        None => { show_error("无法确定安装目录。"); return; }
    };
    let script = root.join("tools").join("manage.ps1");
    let action = if env::args().any(|arg| arg == "--background") { "LaunchBackground" } else { "Launch" };
    let result = Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .current_dir(&root)
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(script)
        .arg(action)
        .status();
    match result {
        Ok(status) if status.success() => {}
        Ok(status) => show_error(&format!("启动器退出，代码 {}。请使用 Mihomo.cmd 查看详细错误。", status.code().unwrap_or(-1))),
        Err(error) => show_error(&format!("无法启动控制中心：{error}")),
    }
}
