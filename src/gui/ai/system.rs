//! Temporary, per-user WinINet PAC. Never replace the static proxy or its bypass list.
use super::relay::{Hop, ENTRY};
use crate::presets::{AI_PRESETS, DOWNLOADS};
use crate::settings::write_atomic;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::net::SocketAddr;
use std::ptr::{null, null_mut};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Networking::WinInet::*;

#[derive(Clone, Default, PartialEq, Eq)]
pub(in crate::gui) struct State {
    flags: u32,
    url: String,
    server: String,
    bypass: String,
}

fn list(options: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        dwOptionCount: options.len() as u32,
        pOptions: options.as_mut_ptr(),
        ..Default::default()
    }
}

pub(in crate::gui) fn read() -> Result<State> {
    let mut options = [
        INTERNET_PER_CONN_FLAGS_UI,
        INTERNET_PER_CONN_AUTOCONFIG_URL,
        INTERNET_PER_CONN_PROXY_SERVER,
        INTERNET_PER_CONN_PROXY_BYPASS,
    ]
    .map(|dw_option| INTERNET_PER_CONN_OPTIONW {
        dwOption: dw_option,
        ..Default::default()
    });
    let mut query = list(&mut options);
    let mut size = query.dwSize;
    // SAFETY: list and option buffers outlive the call. WinINet returns GlobalAlloc
    // NUL-terminated strings for the three string options, including on partial failure.
    unsafe {
        let ok = InternetQueryOptionW(
            null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            (&raw mut query).cast(),
            &mut size,
        );
        let mut strings = [String::new(), String::new(), String::new()];
        for (field, opt) in strings.iter_mut().zip(&options[1..]) {
            let ptr = opt.Value.pszValue;
            if !ptr.is_null() {
                if ok != 0 {
                    let mut len = 0;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    *field = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
                }
                GlobalFree(ptr.cast());
            }
        }
        ensure!(ok != 0, "无法读取 Windows 系统代理");
        let [url, server, bypass] = strings;
        Ok(State {
            flags: options[0].Value.dwValue,
            url,
            server,
            bypass,
        })
    }
}

#[cfg(not(test))]
fn apply(flags: u32, url: &str) -> Result<()> {
    let mut wide = url.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut options = [
        INTERNET_PER_CONN_OPTIONW {
            dwOption: INTERNET_PER_CONN_FLAGS,
            Value: INTERNET_PER_CONN_OPTIONW_0 { dwValue: flags },
        },
        INTERNET_PER_CONN_OPTIONW {
            dwOption: INTERNET_PER_CONN_AUTOCONFIG_URL,
            Value: INTERNET_PER_CONN_OPTIONW_0 {
                pszValue: wide.as_mut_ptr(),
            },
        },
    ];
    let mut change = list(&mut options);
    // SAFETY: WinINet consumes these two options synchronously. Static settings stay untouched.
    unsafe {
        ensure!(
            InternetSetOptionW(
                null(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                (&raw mut change).cast(),
                change.dwSize
            ) != 0,
            "Windows 未接受自动配置更改，请检查系统代理策略"
        );
        InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
        InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
    }
    Ok(())
}

impl State {
    pub(super) fn direct(&self) -> bool {
        self.flags == PROXY_TYPE_DIRECT
    }

    pub(super) fn check_bypass(
        &self,
        rt: &Runtime,
        vpn: &Hop,
    ) -> Result<Option<impl std::future::Future<Output = Result<()>> + use<>>> {
        if self.direct() || self.bypass.trim().is_empty() {
            return Ok(None);
        }
        let (url, task) = host_pac(rt, script(self, vpn.address, vpn.socks5)?)?;
        struct Server(JoinHandle<()>);
        impl Drop for Server {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let server = Server(task);
        Ok(Some(async move {
            let _server = server;
            tokio::task::spawn_blocking(move || {
                evaluate_pac(
                    &url,
                    super::relay::CHECK_HOSTS.map(|host| (format!("https://{host}/"), ENTRY)),
                )
            })
            .await
            .context("PAC 检测中断")?
        }))
    }

    fn active_flags(&self) -> u32 {
        (self.flags & !PROXY_TYPE_AUTO_DETECT) | PROXY_TYPE_AUTO_PROXY_URL
    }

    fn still_owned(&self, current: &State, url: &str) -> bool {
        current.url == url
            && current.flags == self.active_flags()
            && current.server == self.server
            && current.bypass == self.bypass
    }
}

pub(in crate::gui) fn script(state: &State, address: SocketAddr, socks5: bool) -> Result<String> {
    ensure!(
        state.url.is_empty() && state.flags & PROXY_TYPE_AUTO_PROXY_URL == 0,
        "已有自动配置脚本，已保留。可使用独立分流窗口。"
    );
    ensure!(
        address.ip().is_loopback() && address.port() != 0 && address.to_string() != ENTRY,
        "需要独立的本机 VPN 端口"
    );
    let base = if state.direct() {
        // Preserve an explicitly unproxied Windows baseline, never a fallback after a failed hop.
        "DIRECT".to_owned()
    } else {
        ensure!(
            state.flags & PROXY_TYPE_PROXY != 0,
            "无法保留 Windows 自动发现的代理，请使用独立窗口或应用入口"
        );
        ensure!(
            !socks5
                && (state.server == address.to_string()
                    || (address.ip().is_ipv4()
                        && state
                            .server
                            .eq_ignore_ascii_case(&format!("localhost:{}", address.port())))),
            "Windows 手动代理须指向当前 VPN 的单一 HTTP 入口，已保留原设置"
        );
        format!("PROXY {address}")
    };
    let mut bypass = Vec::new();
    let mut local = false;
    let mut loopback_v6 = false;
    for item in state
        .bypass
        .split(';')
        .map(str::trim)
        .filter(|s| !state.direct() && !s.is_empty())
    {
        if item.eq_ignore_ascii_case("<local>") {
            local = true;
        } else if matches!(item, "::1" | "[::1]") {
            loopback_v6 = true;
        } else {
            ensure!(
                item.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".*?-_".contains(&b)),
                "系统绕过清单含复杂表达式，已保留原设置"
            );
            bypass.push(item.to_ascii_lowercase());
        }
    }
    let domains: Vec<_> = AI_PRESETS.iter().flat_map(|s| s.domains).collect();
    // No DNS lookups or fallback list. A failed AI proxy must never try the base route.
    Ok(format!(
        r#"function FindProxyForURL(url, host) {{
 var base = "{base}", ai = {ai}, files = {files}, bypass = {bypass};
 host = host.toLowerCase().replace(/\.$/, "");
 if ({loopback_v6} && (host === "::1" || host === "[::1]")) return "DIRECT";
 if ({local} && host.indexOf(".") < 0 && host.indexOf(":") < 0) return "DIRECT";
 for (var i = 0; i < bypass.length; ++i) if (shExpMatch(host,bypass[i])) return "DIRECT";
 if (!/^(https|wss):\/\/[^\/:?#]+(:[0-9]+)?([\/?#]|$)/i.test(url)) return base;
 function matches(items) {{
   for (var j = 0; j < items.length; ++j)
     if (host === items[j] || host.slice(-items[j].length-1) === "."+items[j]) return true;
   return false;
 }}
 return matches(ai) && !matches(files) ? "PROXY {ENTRY}" : base;
}}"#,
        ai = serde_json::to_string(&domains)?,
        files = serde_json::to_string(DOWNLOADS)?,
        bypass = serde_json::to_string(&bypass)?
    ))
}

async fn serve(socket: TcpStream, path: &str, response: &str) -> Result<()> {
    let mut input = BufReader::new(socket).take(8192);
    let mut line = String::new();
    input.read_line(&mut line).await?;
    ensure!(
        line == format!("GET {path} HTTP/1.1\r\n") || line == format!("GET {path} HTTP/1.0\r\n"),
        "无效的 PAC 请求"
    );
    loop {
        line.clear();
        ensure!(input.read_line(&mut line).await? > 0, "PAC 请求不完整");
        if line == "\r\n" {
            break;
        }
    }
    input
        .into_inner()
        .into_inner()
        .write_all(response.as_bytes())
        .await?;
    Ok(())
}

fn host_pac(runtime: &Runtime, body: String) -> Result<(String, JoinHandle<()>)> {
    let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
    let mut nonce = [0u8; 16];
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    // SAFETY: writable 16-byte array with the system RNG.
    ensure!(
        unsafe {
            BCryptGenRandom(
                null_mut(),
                nonce.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } == 0,
        "无法生成临时地址"
    );
    let path = format!("/mihomo-dock-{:032x}.pac", u128::from_le_bytes(nonce));
    let url = format!("http://{}{path}", listener.local_addr()?);
    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",body.len());
    let server = runtime.spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let _ =
                tokio::time::timeout(Duration::from_secs(2), serve(socket, &path, &response)).await;
        }
    });
    Ok((url, server))
}

// Only our temporary loopback PAC is fetched. No auto-detection or requests to target sites.
fn evaluate_pac<'a>(url: &str, cases: impl IntoIterator<Item = (String, &'a str)>) -> Result<()> {
    use windows_sys::Win32::Networking::WinHttp::*;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let pac = wide(url);
    let mut options = WINHTTP_AUTOPROXY_OPTIONS {
        dwFlags: WINHTTP_AUTOPROXY_CONFIG_URL,
        lpszAutoConfigUrl: pac.as_ptr(),
        ..Default::default()
    };
    // SAFETY: synchronous calls keep all buffers live. Free both returned strings before checking the result.
    unsafe {
        let handle = WinHttpOpen(null(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0);
        ensure!(!handle.is_null(), "无法初始化 Windows 自动代理检测");
        let result = (|| -> Result<()> {
            ensure!(
                WinHttpSetTimeouts(handle, 2000, 2000, 2000, 2000) != 0,
                "无法设置 PAC 检测超时"
            );
            for (target, expected) in cases {
                let mut info = WINHTTP_PROXY_INFO::default();
                let ok =
                    WinHttpGetProxyForUrl(handle, wide(&target).as_ptr(), &mut options, &mut info);
                let proxy = if info.lpszProxy.is_null() {
                    String::new()
                } else {
                    let mut n = 0;
                    while *info.lpszProxy.add(n) != 0 {
                        n += 1;
                    }
                    let value =
                        String::from_utf16_lossy(std::slice::from_raw_parts(info.lpszProxy, n));
                    GlobalFree(info.lpszProxy.cast());
                    value
                };
                if !info.lpszProxyBypass.is_null() {
                    GlobalFree(info.lpszProxyBypass.cast());
                }
                ensure!(ok != 0, "Windows 无法计算 {target} 的代理");
                let access = if expected.is_empty() {
                    WINHTTP_ACCESS_TYPE_NO_PROXY
                } else {
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY
                };
                ensure!(
                    info.dwAccessType == access && proxy == expected,
                    "{target} 的系统选路与预期不符，请检查 Windows 代理绕过清单"
                );
            }
            Ok(())
        })();
        WinHttpCloseHandle(handle);
        result
    }
}

#[derive(Serialize, Deserialize)]
struct Lease {
    url: String,
    auto_detect: bool,
}

impl Lease {
    fn flags(&self, current: u32) -> u32 {
        (current & !PROXY_TYPE_AUTO_PROXY_URL)
            | if self.auto_detect {
                PROXY_TYPE_AUTO_DETECT
            } else {
                0
            }
    }

    fn restore(&self, current: &State, write: impl FnOnce(u32, &str) -> Result<()>) -> Result<()> {
        // Another app's URL is never ours to restore, even after an abnormal exit.
        if self.url == current.url {
            write(self.flags(current.flags), "")?;
        }
        Ok(())
    }
}

#[cfg(not(test))]
use self::read as session_state;
#[cfg(not(test))]
use std::process::ChildStdin;

#[cfg(not(test))]
fn record() -> std::path::PathBuf {
    crate::settings::Settings::data_dir().join("pac-session.json")
}

// Unit tests cannot write WinINet, run a recovery process or touch the user's lease.
#[cfg(test)]
mod simulated {
    use super::*;
    pub(super) type ChildStdin = ();
    thread_local! {
        static PROXY: std::cell::RefCell<State> = std::cell::RefCell::new(State {
            flags: PROXY_TYPE_DIRECT, ..State::default()
        });
    }
    pub(super) fn session_state() -> Result<State> {
        Ok(PROXY.with_borrow(Clone::clone))
    }
    pub(super) fn apply(flags: u32, url: &str) -> Result<()> {
        PROXY.with_borrow_mut(|s| {
            s.flags = flags;
            s.url = url.to_owned();
        });
        Ok(())
    }
    pub(super) fn record() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "dock-test-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ))
    }
    pub(super) fn watch(_: &str) -> Result<ChildStdin> {
        Ok(())
    }
}
#[cfg(test)]
use simulated::*;

pub fn recover() -> Result<()> {
    recover_owned(None)
}

// The pipe closes on crash as well as normal shutdown. This helper never launches
// the GUI, polls the network, or restores a subsequent session's settings.
pub fn wait_for_pac_owner() -> Result<()> {
    let mut url = String::new();
    std::io::stdin().take(256).read_to_string(&mut url)?;
    if !url.is_empty() {
        recover_owned(Some(&url))?;
    }
    Ok(())
}

#[cfg(not(test))]
fn watch(url: &str) -> Result<ChildStdin> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe()?)
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .arg("--wait-for-pac-owner")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动系统代理恢复进程")?;
    let mut pipe = child.stdin.take().context("无法创建系统代理恢复通道")?;
    pipe.write_all(url.as_bytes())?;
    Ok(pipe)
}

fn recover_owned(expected: Option<&str>) -> Result<()> {
    let path = record();
    let bytes = match std::fs::read(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => bail!("无法读取系统接入恢复记录"),
    };
    let lease: Lease = serde_json::from_slice(&bytes).context("系统接入记录损坏")?;
    if expected.is_some_and(|owner| owner != lease.url) {
        return Ok(());
    }
    let url = url::Url::parse(&lease.url)?;
    ensure!(
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.path().starts_with("/mihomo-dock-")
            && url.path().ends_with(".pac"),
        "接入恢复记录无效"
    );
    lease.restore(&session_state()?, apply)?;
    ensure!(
        session_state()?.url != lease.url,
        "请在 Windows 代理设置中关闭 Dock 自动配置脚本"
    );
    if expected.is_none() {
        std::fs::remove_file(path).context("无法清理系统接入记录")?;
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Entry {
    address: SocketAddr,
    socks5: bool,
    plain_pid: Option<u32>,
}

impl Entry {
    fn from_hop(vpn: &Hop) -> Option<Self> {
        let plain_pid = if vpn.controller.is_some() {
            if !vpn.rules.known() {
                return None;
            }
            None
        } else {
            // Plain entries need the IPv4 listener check in Hop::connect.
            if !vpn.address.is_ipv4() || vpn.pid <= 4 || vpn.pid == std::process::id() {
                return None;
            }
            Some(vpn.pid)
        };
        Some(Self {
            address: vpn.address,
            socks5: vpn.socks5,
            plain_pid,
        })
    }
}

pub struct Session {
    watcher: Option<ChildStdin>,
    lease: Lease,
    original: State,
    entry: Entry,
    server: JoinHandle<()>,
}

impl Session {
    pub fn eligible(vpn: &Hop) -> bool {
        Entry::from_hop(vpn).is_some()
    }

    pub fn preview(vpn: &Hop) -> Result<State> {
        let state = session_state()?;
        script(&state, vpn.address, vpn.socks5)?;
        Ok(state)
    }

    pub fn start(runtime: &Runtime, vpn: &Hop, original: State) -> Result<Self> {
        let entry = Entry::from_hop(vpn).context("请检查本机 VPN 入口和规则")?;
        let body = script(&original, vpn.address, vpn.socks5)?;
        if let (Some(pid), SocketAddr::V4(addr)) = (entry.plain_pid, entry.address) {
            ensure!(
                crate::listeners::owns_loopback(*addr.ip(), addr.port(), pid)?,
                "VPN 端口归属已变化，请重新检测"
            );
        }
        recover()?;
        ensure!(
            session_state()? == original,
            "确认期间 Windows 代理已变化，请重新检测"
        );
        let (url, server) = host_pac(runtime, body)?;
        let lease = Lease {
            url,
            auto_detect: original.flags & PROXY_TYPE_AUTO_DETECT != 0,
        };
        let mut session = Self {
            watcher: None,
            lease,
            original,
            entry,
            server,
        };
        let flags = session.original.active_flags();
        write_atomic(&record(), &serde_json::to_vec(&session.lease)?)?;
        session.watcher = Some(watch(&session.lease.url)?);
        ensure!(
            session_state()? == session.original,
            "系统代理刚刚发生变化，请重新检测"
        );
        apply(flags, &session.lease.url)?;
        ensure!(session.current()?, "系统代理接入没有生效");
        Ok(session)
    }

    pub fn matches(&self, vpn: &Hop) -> bool {
        Entry::from_hop(vpn).as_ref() == Some(&self.entry)
    }

    pub fn current(&self) -> Result<bool> {
        let state = session_state()?;
        Ok(!self.server.is_finished() && self.original.still_owned(&state, &self.lease.url))
    }

    pub fn restore(&self) -> Result<()> {
        self.lease.restore(&session_state()?, apply)?;
        ensure!(
            session_state()?.url != self.lease.url,
            "恢复系统自动配置失败，请重试"
        );
        let _ = std::fs::remove_file(record());
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.restore();
        self.server.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn original() -> State {
        State {
            flags: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY | PROXY_TYPE_AUTO_DETECT,
            server: "127.0.0.1:7891".into(),
            bypass: "localhost;127.*;10.*;[::1];<local>".into(),
            ..Default::default()
        }
    }

    #[test]
    fn refuses_foreign_pac_mismatched_proxy_and_complex_bypass() {
        let addr = "127.0.0.1:7891".parse().unwrap();
        assert!(script(&original(), addr, false).is_ok());
        assert!(script(&original(), addr, true).is_err());
        for wrong in [
            State {
                flags: PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT,
                ..original()
            },
            State {
                flags: 0,
                ..original()
            },
            State {
                url: "https://corp.example/pac".into(),
                ..original()
            },
            State {
                server: "127.0.0.1:7890".into(),
                ..original()
            },
            State {
                bypass: "10.0.0.0/8".into(),
                ..original()
            },
            State {
                bypass: "example\";return 'DIRECT'".into(),
                ..original()
            },
        ] {
            assert!(script(&wrong, addr, false).is_err());
        }
    }

    #[test]
    fn direct_baseline_ignores_inactive_manual_settings_and_keeps_ai_on_dock() {
        let state = State {
            flags: PROXY_TYPE_DIRECT,
            bypass: "*".into(),
            ..original()
        };
        for socks5 in [true, false] {
            let body = script(&state, "127.0.0.1:1080".parse().unwrap(), socks5).unwrap();
            assert!(body.contains("base = \"DIRECT\""));
            assert!(body.contains("bypass = []"));
            assert!(body.contains(&format!("? \"PROXY {ENTRY}\" : base")));
            assert!(!body.contains("7891") && !body.contains("1080"));
        }
        for invalid in [ENTRY, "127.0.0.1:0", "192.0.2.1:1080"] {
            assert!(script(&state, invalid.parse().unwrap(), false).is_err());
        }
    }

    #[test]
    fn plain_session_cannot_follow_another_process_protocol_or_unreadable_controller() {
        use super::super::relay::Vpn;
        use crate::{
            discovery::{ControllerInfo, DiscoveryReport},
            endpoint::Endpoint,
            listeners::Listener,
        };
        let report = DiscoveryReport {
            listeners: vec![Listener {
                address: "127.0.0.1".into(),
                port: 18080,
                pid: 99001,
                process: None,
                executable: None,
                proxy_process: false,
            }],
            ..Default::default()
        };
        let mut hop = Vpn::manual(&report, 18080, false).unwrap().local;
        let approved = Entry::from_hop(&hop);
        assert!(approved.is_some());
        hop.pid += 1;
        assert!(Entry::from_hop(&hop) != approved);
        hop.pid -= 1;
        hop.socks5 = true;
        assert!(Entry::from_hop(&hop) != approved);
        hop.socks5 = false;
        hop.controller = Some(ControllerInfo {
            endpoint: Endpoint::local(9090),
            secret: None,
            version: None,
        });
        assert!(!Session::eligible(&hop));
    }

    #[test]
    fn session_preserves_manual_mode_and_rejects_external_changes() {
        for state in [
            original(),
            State {
                flags: PROXY_TYPE_DIRECT,
                ..original()
            },
        ] {
            let mut active = State {
                url: "ours".into(),
                flags: state.active_flags(),
                server: state.server.clone(),
                bypass: state.bypass.clone(),
            };
            let lease = Lease {
                url: active.url.clone(),
                auto_detect: state.flags & PROXY_TYPE_AUTO_DETECT != 0,
            };
            assert!(state.still_owned(&active, "ours"));
            assert!(!state.still_owned(&active, "other"));
            assert_eq!(lease.flags(active.flags), state.flags);
            active.flags ^= PROXY_TYPE_PROXY;
            assert!(!state.still_owned(&active, "ours"));
            active.flags ^= PROXY_TYPE_PROXY;
            active.server.push('1');
            assert!(!state.still_owned(&active, "ours"));
        }
    }

    #[test]
    fn rollback_only_owns_its_url_and_preserves_new_manual_flags() {
        let lease = Lease {
            url: "owned".into(),
            auto_detect: true,
        };
        for url in ["", "someone-else"] {
            lease
                .restore(
                    &State {
                        url: url.into(),
                        ..original()
                    },
                    |_, _| panic!("foreign write"),
                )
                .unwrap();
        }
        let mut restored = None;
        let state = State {
            url: lease.url.clone(),
            flags: PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL,
            ..original()
        };
        lease
            .restore(&state, |flags, url| {
                restored = Some((flags, url.to_string()));
                Ok(())
            })
            .unwrap();
        assert_eq!(
            restored,
            Some((PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT, String::new()))
        );
    }

    #[test]
    fn pac_serves_only_the_random_local_path() {
        use std::io::{Read, Write};
        let rt = crate::gui::ai::relay::runtime().unwrap();
        let (url, task) = host_pac(&rt, "script-body".into()).unwrap();
        let url = url::Url::parse(&url).unwrap();
        for path in ["/wrong.pac", url.path()] {
            let mut peer =
                std::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            write!(peer, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = String::new();
            let _ = peer.read_to_string(&mut response);
            assert_eq!(
                response.ends_with("\r\n\r\nscript-body"),
                path == url.path()
            );
        }
        task.abort();
    }

    #[test]
    #[ignore = "Requires the Windows AutoProxy service. Evaluates only a loopback PAC without changing system settings."]
    fn windows_evaluates_generated_script() {
        for server in ["127.0.0.1:7891", "127.0.0.1:7890"] {
            evaluate_script(server, false);
        }
        evaluate_script("", false);
        evaluate_script("", true);
        let rt = crate::gui::ai::relay::runtime().unwrap();
        let state = State {
            bypass: "localhost;*.openai.com".into(),
            ..original()
        };
        let (url, task) = host_pac(
            &rt,
            script(&state, "127.0.0.1:7891".parse().unwrap(), false).unwrap(),
        )
        .unwrap();
        let conflict = evaluate_pac(
            &url,
            super::super::relay::CHECK_HOSTS.map(|host| (format!("https://{host}/"), ENTRY)),
        )
        .unwrap_err();
        assert!(
            conflict.to_string().contains("api.openai.com")
                && conflict.to_string().contains("绕过")
        );
        task.abort();
    }

    fn evaluate_script(server: &str, socks5: bool) {
        let rt = crate::gui::ai::relay::runtime().unwrap();
        let (state, addr) = if server.is_empty() {
            (
                State {
                    flags: PROXY_TYPE_DIRECT,
                    ..original()
                },
                "127.0.0.1:1080",
            )
        } else {
            (
                State {
                    server: server.into(),
                    ..original()
                },
                server,
            )
        };
        let (url, task) =
            host_pac(&rt, script(&state, addr.parse().unwrap(), socks5).unwrap()).unwrap();
        let cases = [
            ("https://api.openai.com/", ENTRY),
            ("https://chatgpt.com:443/", ENTRY),
            ("https://files.oaiusercontent.com/", ENTRY),
            ("https://cdn.downloads.chatgpt.com/", server),
            ("https://notopenai.com/", server),
            ("https://chatgpt.com.example.org/", server),
            ("http://chatgpt.com/", server),
            ("https://openai.com:8443/", ENTRY),
            ("https://openai.com/", ENTRY),
            ("https://api.openai.com:8443/", ENTRY),
            ("https://example.org/", server),
            ("https://10.1.2.3/", ""),
            ("https://[::1]/", ""),
            ("https://intranet/", ""),
        ];
        let services = AI_PRESETS
            .iter()
            .flat_map(|s| s.domains)
            .map(|host| (format!("https://{host}/"), ENTRY));
        let downloads = DOWNLOADS
            .iter()
            .map(|host| (format!("https://{host}/"), server));
        evaluate_pac(
            &url,
            cases
                .into_iter()
                .map(|(url, route)| (url.to_owned(), route))
                .chain(services)
                .chain(downloads),
        )
        .unwrap();
        task.abort();
    }
}
