use crate::endpoint::Endpoint;
use serde::Serialize;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Listener {
    pub address: String,
    pub port: u16,
    pub pid: u32,
    pub process: Option<String>,
    pub executable: Option<String>,
    pub proxy_process: bool,
}

#[derive(Debug, Clone, Copy)]
#[repr(C)]
struct Tcp4Row {
    state: u32,
    local_addr: u32,
    local_port: u32,
    #[allow(dead_code)]
    remote_addr: u32,
    #[allow(dead_code)]
    remote_port: u32,
    pid: u32,
}

#[derive(Debug, Clone, Copy)]
#[repr(C)]
struct Tcp6Row {
    local_addr: [u8; 16],
    #[allow(dead_code)]
    local_scope_id: u32,
    local_port: u32,
    #[allow(dead_code)]
    remote_addr: [u8; 16],
    #[allow(dead_code)]
    remote_scope_id: u32,
    #[allow(dead_code)]
    remote_port: u32,
    state: u32,
    pid: u32,
}

const MIB_TCP_STATE_LISTEN: u32 = 2;
const TCP_TABLE_OWNER_PID_LISTENER: i32 = 3;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

pub fn is_proxy_process(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name == "mihomo-dock.exe" {
        return false;
    }
    [
        "mihomo", "clash", "sing-box", "singbox", "v2ray", "xray", "hiddify", "wmsxwd", "verge",
    ]
    .iter()
    .any(|needle| name.contains(needle))
}

fn process_details(pid: u32) -> (Option<String>, Option<String>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW};

        if pid == 0 {
            return (None, None);
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return (None, None);
            }
            let mut size = 32768u32;
            let mut buffer = vec![0u16; size as usize];
            let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
            let _ = CloseHandle(handle);
            if ok == 0 {
                return (None, None);
            }
            let path = String::from_utf16_lossy(&buffer[..size as usize]);
            let name = Path::new(&path)
                .file_name()
                .and_then(|value| value.to_str())
                .map(str::to_owned);
            (name, Some(path))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        (None, None)
    }
}

#[cfg(windows)]
fn read_table(address_family: u32, class: i32) -> anyhow::Result<Vec<u8>> {
    use std::ffi::c_void;
    use windows_sys::Win32::NetworkManagement::IpHelper::GetExtendedTcpTable;

    let mut size = 0u32;
    let result = unsafe {
        GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, address_family, class, 0)
    };
    if result != ERROR_INSUFFICIENT_BUFFER {
        anyhow::bail!("GetExtendedTcpTable 第一次调用失败：{result}");
    }
    if size == 0 {
        return Ok(Vec::new());
    }

    let mut buffer = vec![0u8; size as usize];
    let result = unsafe {
        GetExtendedTcpTable(
            buffer.as_mut_ptr() as *mut c_void,
            &mut size,
            0,
            address_family,
            class,
            0,
        )
    };
    if result != 0 {
        anyhow::bail!("GetExtendedTcpTable 失败：{result}");
    }
    buffer.truncate(size as usize);
    Ok(buffer)
}

fn network_port(value: u32) -> u16 {
    u16::from_be(value as u16)
}

#[cfg(windows)]
fn ipv4_rows(buffer: &[u8], count: usize) -> impl Iterator<Item = Tcp4Row> + '_ {
    buffer[4..]
        .as_chunks::<{ std::mem::size_of::<Tcp4Row>() }>()
        .0
        .iter()
        .take(count)
        .map(|bytes| unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<Tcp4Row>()) })
}

#[cfg(windows)]
fn ipv4_listeners(buffer: &[u8], count: usize) -> impl Iterator<Item = Tcp4Row> + '_ {
    ipv4_rows(buffer, count).filter(|row| row.state == MIB_TCP_STATE_LISTEN)
}

#[cfg(all(windows, feature = "gui"))]
#[test]
fn connected_loopback_clients_are_grouped_by_pid() {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let _clients = [0; 2].map(|_| std::net::TcpStream::connect(address).unwrap());
    let clients = loopback_clients(address.port()).unwrap();
    assert_eq!(clients.len(), 1);
    assert!(clients[0].ends_with(&format!("({})", std::process::id())));
}

// Only invoked by the migration check. Discard remote addresses and paths here.
#[cfg(all(windows, feature = "gui"))]
pub(crate) fn loopback_clients(port: u16) -> anyhow::Result<Vec<String>> {
    const TCP_TABLE_OWNER_PID_CONNECTIONS: i32 = 4;
    const ESTABLISHED: u32 = 5;
    let table = read_table(AF_INET, TCP_TABLE_OWNER_PID_CONNECTIONS)?;
    anyhow::ensure!(table.len() >= 4, "无法读取 TCP 连接");
    let count = u32::from_ne_bytes(table[..4].try_into()?) as usize;
    anyhow::ensure!(
        count <= (table.len() - 4) / std::mem::size_of::<Tcp4Row>(),
        "TCP 连接表不完整"
    );
    let mut clients = std::collections::BTreeSet::new();
    for row in ipv4_rows(&table, count) {
        if row.state == ESTABLISHED
            && network_port(row.remote_port) == port
            && Ipv4Addr::from(row.remote_addr.to_ne_bytes()) == Ipv4Addr::LOCALHOST
            && Ipv4Addr::from(row.local_addr.to_ne_bytes()).is_loopback()
        {
            clients.insert(row.pid);
        }
    }
    Ok(clients
        .into_iter()
        .map(|pid| {
            let name = process_details(pid).0.unwrap_or_else(|| "未知进程".into());
            format!("{name} ({pid})")
        })
        .collect())
}

// Recheck only local listeners, without opening processes or reading active connections.
#[cfg(all(windows, feature = "gui"))]
pub(crate) fn owns_loopback(address: std::net::SocketAddr, pid: u32) -> anyhow::Result<bool> {
    let family = if address.is_ipv4() { AF_INET } else { AF_INET6 };
    let mut found = false;
    let mut conflict = false;
    visit_listeners(family, |ip, port, owner| {
        if address.port() == port && (ip == address.ip() || ip.is_unspecified()) {
            found = true;
            conflict |= owner != pid;
        }
    })?;
    Ok(address.ip().is_loopback() && found && !conflict)
}

#[cfg(windows)]
fn visit_listeners(family: u32, mut visit: impl FnMut(IpAddr, u16, u32)) -> anyhow::Result<()> {
    let buffer = read_table(family, TCP_TABLE_OWNER_PID_LISTENER)?;
    if buffer.len() < 4 {
        return Ok(());
    }
    let count = u32::from_ne_bytes(buffer[..4].try_into().unwrap()) as usize;
    if family == AF_INET {
        for row in ipv4_listeners(&buffer, count) {
            let address = Ipv4Addr::from(row.local_addr.to_ne_bytes());
            visit(address.into(), network_port(row.local_port), row.pid);
        }
    } else {
        for bytes in buffer[4..]
            .as_chunks::<{ std::mem::size_of::<Tcp6Row>() }>()
            .0
            .iter()
            .take(count)
        {
            // SAFETY: each chunk is one full row of integer fields, possibly unaligned.
            let row = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<Tcp6Row>()) };
            if row.state == MIB_TCP_STATE_LISTEN {
                visit(
                    Ipv6Addr::from(row.local_addr).into(),
                    network_port(row.local_port),
                    row.pid,
                );
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn listeners_for_family(
    address_family: u32,
    process_cache: &mut HashMap<u32, (Option<String>, Option<String>)>,
) -> anyhow::Result<Vec<Listener>> {
    let mut listeners = Vec::new();
    visit_listeners(address_family, |address, port, pid| {
        let (process, executable) = process_cache
            .entry(pid)
            .or_insert_with(|| process_details(pid))
            .clone();
        listeners.push(Listener {
            address: address.to_string(),
            port,
            pid,
            proxy_process: process.as_deref().is_some_and(is_proxy_process),
            process,
            executable,
        });
    })?;
    Ok(listeners)
}

pub fn scan_listeners() -> anyhow::Result<Vec<Listener>> {
    #[cfg(windows)]
    {
        let mut listeners = Vec::new();
        let mut process_cache = HashMap::new();
        listeners.extend(listeners_for_family(AF_INET, &mut process_cache)?);
        listeners.extend(listeners_for_family(AF_INET6, &mut process_cache)?);
        listeners.sort_by(|a, b| {
            a.port
                .cmp(&b.port)
                .then_with(|| a.address.cmp(&b.address))
                .then_with(|| a.pid.cmp(&b.pid))
        });
        Ok(listeners)
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

pub fn listener_endpoints(listeners: &[Listener]) -> Vec<Endpoint> {
    let mut seen = std::collections::BTreeSet::new();
    let mut endpoints = Vec::new();
    for listener in listeners.iter().filter(|item| item.proxy_process) {
        let address: IpAddr = match listener.address.parse() {
            Ok(address) => address,
            Err(_) => continue,
        };
        // A wildcard listener is reachable through loopback. Preserve the family
        // while giving discovery a concrete local address it can probe.
        let address = match address {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            address => address,
        };
        let endpoint = Endpoint::new(address.to_string(), listener.port);
        if seen.insert(endpoint.clone()) {
            endpoints.push(endpoint);
        }
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, feature = "gui"))]
    #[test]
    fn listener_ownership_is_checked_in_the_correct_address_family() {
        for host in ["127.0.0.1:0", "[::1]:0"] {
            let listener = std::net::TcpListener::bind(host).unwrap();
            let addr = listener.local_addr().unwrap();
            assert!(owns_loopback(addr, std::process::id()).unwrap());
            assert!(!owns_loopback(addr, std::process::id() + 1).unwrap());
        }
    }

    #[test]
    fn classifies_known_proxy_processes() {
        assert!(!is_proxy_process("Mihomo-Dock.exe"));
        assert!(is_proxy_process("mihomo.exe"));
        assert!(is_proxy_process("clash-verge.exe"));
        assert!(is_proxy_process("sing-box.exe"));
        assert!(is_proxy_process("wmsxwd.exe"));
        assert!(!is_proxy_process("chrome.exe"));
    }

    #[test]
    fn wildcard_listeners_become_family_preserving_loopback_candidates() {
        let listeners = vec![
            Listener {
                address: "0.0.0.0".to_owned(),
                port: 7890,
                pid: 1,
                process: Some("mihomo.exe".to_owned()),
                executable: None,
                proxy_process: true,
            },
            Listener {
                address: "::".to_owned(),
                port: 7891,
                pid: 1,
                process: Some("mihomo.exe".to_owned()),
                executable: None,
                proxy_process: true,
            },
            Listener {
                address: "192.168.1.10".to_owned(),
                port: 7892,
                pid: 1,
                process: Some("mihomo.exe".to_owned()),
                executable: None,
                proxy_process: false,
            },
        ];

        assert_eq!(
            listener_endpoints(&listeners),
            vec![Endpoint::local(7890), Endpoint::new("::1", 7891)]
        );
    }

    #[test]
    fn tcp_tables_use_windows_row_layouts() {
        assert_eq!(std::mem::size_of::<Tcp4Row>(), 24);
        assert_eq!(std::mem::size_of::<Tcp6Row>(), 56);
        assert_eq!(std::mem::offset_of!(Tcp6Row, state), 48);
        assert_eq!(std::mem::offset_of!(Tcp6Row, pid), 52);
    }

    #[test]
    fn converts_network_byte_order_port() {
        assert_eq!(network_port(0x0000d31e), 7891);
    }
}
