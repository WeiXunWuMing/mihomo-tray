//! Read-only Windows VPN / split-tunnel visibility, independent of the GUI.
//!
//! [`inspect`] returns a bounded, serializable snapshot obtained through
//! read-only IP Helper MIB queries. It exposes only interface names, adapter
//! type hints, operational status, address counts, and route topology (interface,
//! destination, prefix length, on-link status, route type, and metric). It never
//! collects adapter GUIDs, MAC addresses, user/profile paths, remote VPN server
//! addresses, passwords, keys, certificates, or preshared keys. It does not read
//! Mihomo configuration, registry proxy settings, TUN state, or autostart, and
//! it never contacts a running Mihomo core.
//!
//! # Visibility contract
//!
//! * [`VpnVisibility::Complete`] is reserved for a backend that can prove its
//!   coverage is authoritative. **The current Windows backend never returns it.**
//! * [`VpnVisibility::Partial`] means some network information was obtained, but
//!   the snapshot cannot describe every VPN or split-tunnel policy. Always retain
//!   [`VpnInventory::warnings`] when presenting this state.
//! * [`VpnVisibility::Unknown`] means no network query succeeded; this is not
//!   evidence that no VPN exists.
//! * [`VpnVisibility::Unavailable`] means the module cannot run on this platform
//!   (currently non-Windows). Its lists are empty.
//!
//! Windows exposes no complete, supported list of third-party VPNs. An adapter
//! typed `other` may be a VPN, a virtual machine/container adapter, or a filter
//! driver. Routes can be added by user-mode software or hidden by routing
//! compartments. Consequently `vpn_candidate`, `tunnel`, and `point_to_point`
//! are hints, not authoritative VPN classifications. A default route alone does
//! not prove a particular split-tunnel policy.
//!
//! This implementation uses the older IP Helper MIB APIs available with the
//! project's current `windows-sys` features. It enumerates IPv4 addresses and
//! routes only. Built-in RAS connection names would additionally require the
//! `Win32_NetworkManagement_Rras` Cargo feature and `RasEnumConnectionsW`; that
//! optional query is intentionally not attempted here, so `profiles` is empty.
//!
//! Integration: add `pub mod vpn;` to `src/lib.rs`. No other project changes are
//! required. Inspection performs no GUI work, process creation, registry access,
//! route/profile mutation, or elevation request.

use serde::Serialize;
use std::net::Ipv4Addr;
#[cfg(any(not(windows), test))]
use std::net::Ipv6Addr;

pub const MAX_INTERFACES: usize = 64;
pub const MAX_ROUTES: usize = 256;
pub const MAX_PROFILES: usize = 32;
const MAX_WARNINGS: usize = 8;
const MAX_NATIVE_BUFFER: usize = 16 * 1024 * 1024;
const MAX_QUERY_ATTEMPTS: usize = 3;

/// Exact Cargo feature needed for an optional future RAS connection-name query.
/// The associated read-only APIs are `RasEnumConnectionsW` / `RASCONNW`.
pub const RAS_FEATURE_REQUIREMENT: &str = "Win32_NetworkManagement_Rras";

const COVERAGE_NOTICE: &str =
    "Windows 无法完整枚举所有第三方 VPN 或应用级分流；空列表不代表没有 VPN。";
const IPV4_ONLY_NOTICE: &str =
    "当前仅枚举 IPv4 地址和路由；IPv6、浏览器/应用代理及其他路由 compartment 未覆盖。";
const RAS_NOTICE: &str =
    "未查询 Windows 内置 VPN 连接名称；可选查询需要 Win32_NetworkManagement_Rras 功能，且仍不能覆盖第三方 VPN。";
const REQUIRED_NOTICES: [&str; 3] = [COVERAGE_NOTICE, IPV4_ONLY_NOTICE, RAS_NOTICE];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum VpnVisibility {
    Complete,
    Partial,
    #[default]
    Unknown,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VpnInterface {
    pub name: String,
    /// Stable machine-readable hint: `vpn_candidate`, `point_to_point`,
    /// `tunnel`, or `other`. `other` must not be read as "not VPN".
    pub kind: String,
    pub connected: bool,
    /// Number of IPv4 addresses observed for this interface, bounded by the
    /// query limit. IPv6 addresses are not included.
    pub address_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VpnRoute {
    pub interface: String,
    pub destination: String,
    pub prefix_len: u8,
    /// True only for an unspecified (all-zero) next hop. A route's destination
    /// and next hop are parsed independently and neither is inferred from text.
    pub gateway_is_zero: bool,
    /// Stable Win32 MIB route-type token: `other`, `invalid`, `direct`,
    /// `indirect`, or `unknown`. Invalid records are not returned.
    pub route_type: String,
    pub metric: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VpnProfile {
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VpnInventory {
    pub visibility: VpnVisibility,
    pub source: String,
    pub interfaces: Vec<VpnInterface>,
    pub routes: Vec<VpnRoute>,
    /// Empty with the current feature set; see [`RAS_FEATURE_REQUIREMENT`].
    pub profiles: Vec<VpnProfile>,
    /// Chinese, user-facing limitations and query failures. Never discard these
    /// when displaying or serializing a partial snapshot.
    pub warnings: Vec<String>,
}

impl VpnInventory {
    #[cfg(any(not(windows), test))]
    fn unavailable(non_windows: bool) -> Self {
        Self {
            visibility: VpnVisibility::Unavailable,
            source: if non_windows {
                "非 Windows 平台（不可用）".to_owned()
            } else {
                "缺少 Windows API 支持（不可用）".to_owned()
            },
            profiles: Vec::new(),
            warnings: vec![if non_windows {
                "VPN/分流可见性仅支持 Windows；当前未查询本机网络状态。".to_owned()
            } else {
                "当前构建缺少 VPN/分流查询所需的 Windows API 支持；未查询本机网络状态。".to_owned()
            }],
            ..Self::default()
        }
    }

    /// Enforce the public bounds even if a caller populated the vectors itself.
    /// Native query results are bounded before insertion as well.
    pub fn truncate(&mut self) {
        self.interfaces.truncate(MAX_INTERFACES);
        self.routes.truncate(MAX_ROUTES);
        self.profiles.truncate(MAX_PROFILES);
        self.truncate_warnings();
    }

    fn truncate_warnings(&mut self) {
        // Mandatory coverage notices describe the limits of every snapshot.
        // Reserve room for the notices that are present, then keep the earliest
        // query failures. A list containing only ordinary warnings still keeps
        // the full MAX_WARNINGS budget.
        let mut required = Vec::new();
        for warning in &self.warnings {
            if REQUIRED_NOTICES.contains(&warning.as_str()) && !required.contains(warning) {
                required.push(warning.clone());
            }
        }
        let ordinary_limit = MAX_WARNINGS.saturating_sub(required.len());
        let mut retained = Vec::new();
        for warning in std::mem::take(&mut self.warnings) {
            if !REQUIRED_NOTICES.contains(&warning.as_str()) && retained.len() < ordinary_limit {
                retained.push(warning);
            }
        }
        self.warnings = required;
        self.warnings.extend(retained);
    }
}

fn push_warning(inventory: &mut VpnInventory, warning: String) {
    if inventory.warnings.contains(&warning) {
        return;
    }
    if REQUIRED_NOTICES.contains(&warning.as_str()) {
        // Native queries can fill the warning budget before inspect() appends
        // the mandatory notices. Evict ordinary warnings rather than dropping
        // a coverage limitation.
        if inventory.warnings.len() >= MAX_WARNINGS {
            let Some(position) = inventory
                .warnings
                .iter()
                .position(|existing| !REQUIRED_NOTICES.contains(&existing.as_str()))
            else {
                return;
            };
            inventory.warnings.remove(position);
        }
    } else {
        let required_count = inventory
            .warnings
            .iter()
            .filter(|existing| REQUIRED_NOTICES.contains(&existing.as_str()))
            .count();
        if inventory.warnings.len() >= MAX_WARNINGS.saturating_sub(required_count) {
            return;
        }
    }
    inventory.warnings.push(warning);
}

// ---------------------------------------------------------------------------
// Pure parsing / formatting helpers. No native calls in this section.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IpAddress {
    V4([u8; 4]),
    #[cfg(any(not(windows), test))]
    V6([u8; 16]),
}

impl IpAddress {
    #[cfg(any(not(windows), test))]
    fn is_zero(self) -> bool {
        match self {
            Self::V4(bytes) => bytes == [0; 4],
            #[cfg(any(not(windows), test))]
            Self::V6(bytes) => bytes == [0; 16],
        }
    }

    fn text(self) -> String {
        match self {
            Self::V4(bytes) => Ipv4Addr::from(bytes).to_string(),
            #[cfg(any(not(windows), test))]
            Self::V6(bytes) => Ipv6Addr::from(bytes).to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(any(not(windows), test))]
enum AddressFamily {
    Ipv4,
    Ipv6,
}

#[cfg(any(not(windows), test))]
impl AddressFamily {
    #[cfg(any(not(windows), test))]
    const fn max_prefix_len(self) -> u8 {
        match self {
            Self::Ipv4 => 32,
            Self::Ipv6 => 128,
        }
    }
}

/// Parse only the address bytes from a SOCKADDR_INET-like buffer. `available`
/// is the native structure's declared size; the slice supplies the bytes that
/// are actually present. Scope IDs, ports, and all other fields are ignored.
#[cfg(any(not(windows), test))]
fn parse_native_address(family: u16, bytes: &[u8], available: usize) -> Option<IpAddress> {
    match family {
        2 => {
            if available < 8 {
                return None;
            }
            let raw = bytes.get(..8)?;
            Some(IpAddress::V4([raw[4], raw[5], raw[6], raw[7]]))
        }
        23 => {
            if available < 28 {
                return None;
            }
            let raw = bytes.get(..28)?;
            let mut address = [0u8; 16];
            address.copy_from_slice(raw.get(8..24)?);
            Some(IpAddress::V6(address))
        }
        _ => None,
    }
}

#[cfg(any(not(windows), test))]
fn valid_prefix_len(prefix_len: u8, family: AddressFamily) -> bool {
    prefix_len <= family.max_prefix_len()
}

fn mask_prefix_len(mask: u32) -> Option<u8> {
    // Legacy MIB fields contain network-order bytes. Normalize those bytes to
    // a big-endian integer so the check is independent of host endianness.
    let mask = u32::from_be_bytes(mask.to_ne_bytes());
    let prefix_len = mask.leading_ones();
    let expected = match prefix_len {
        0 => 0,
        32 => u32::MAX,
        1..=31 => u32::MAX << (32 - prefix_len),
        _ => return None,
    };
    (mask == expected).then_some(prefix_len as u8)
}

fn ipv4_route_destination(raw_destination: u32, mask: u32) -> Option<(String, u8)> {
    let prefix_len = mask_prefix_len(mask)?;
    // Legacy MIB IPv4 fields are stored in network byte order.
    let destination = IpAddress::V4(raw_destination.to_ne_bytes()).text();
    Some((destination, prefix_len))
}

pub fn destination_with_prefix(destination: &str, prefix_len: u8) -> String {
    let destination = destination.trim();
    if destination.is_empty() || destination.contains('/') {
        destination.to_owned()
    } else {
        format!("{destination}/{prefix_len}")
    }
}

fn route_type_name(raw: u32) -> &'static str {
    match raw {
        1 => "other",
        2 => "invalid",
        3 => "direct",
        4 => "indirect",
        _ => "unknown",
    }
}

fn vpn_interface_kind(native_type: u32) -> &'static str {
    match native_type {
        23 | 108 => "vpn_candidate", // PPP / PPP multilink, often built-in VPN
        131 => "tunnel",             // IF_TYPE_TUNNEL
        22 | 53 => "point_to_point", // serial / proprietary virtual
        _ => "other",
    }
}

fn is_connected_status(oper_status: u32) -> bool {
    // MIB_IFROW::dwOperStatus uses IF_OPER_STATUS values: 4 is connected and 5
    // is operational. In particular, 1 is IF_OPER_STATUS_UNREACHABLE.
    matches!(oper_status, 4 | 5)
}

fn sanitize_name(raw: &[u16], max_chars: usize) -> String {
    let end = raw.iter().position(|unit| *unit == 0).unwrap_or(raw.len());
    let mut result = String::new();
    let mut char_count = 0usize;
    for &unit in &raw[..end] {
        if char_count >= max_chars {
            break;
        }
        if let Some(character) = char::from_u32(unit as u32) {
            // Prevent control/bidi characters in an adapter name from spoofing
            // or obscuring surrounding UI text. Names are never parsed as paths
            // or credentials and are not used to decide whether a VPN exists.
            if character.is_control()
                || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                result.push('\u{fffd}');
            } else {
                result.push(character);
            }
            char_count += 1;
        }
    }
    let trimmed = result.trim();
    if trimmed.is_empty() {
        "未命名网络接口".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn classify_visibility(
    interface_query_ok: bool,
    address_query_ok: bool,
    route_query_ok: bool,
    coverage_is_authoritative: bool,
    degraded: bool,
) -> VpnVisibility {
    if !(interface_query_ok || address_query_ok || route_query_ok) {
        return VpnVisibility::Unknown;
    }
    if coverage_is_authoritative
        && interface_query_ok
        && address_query_ok
        && route_query_ok
        && !degraded
    {
        VpnVisibility::Complete
    } else {
        VpnVisibility::Partial
    }
}

#[derive(Debug, Clone, Copy)]
struct NativeFailure {
    code: u32,
}

impl NativeFailure {
    fn message(self, context: &str) -> String {
        match self.code {
            5 => format!(
                "{context}被 Windows 拒绝访问（错误 5），结果可能不完整；不需要以管理员身份重试。"
            ),
            1314 => format!(
                "{context}缺少当前令牌所需的 Windows 特权（错误 1314），结果可能不完整；仅在明确需要时才考虑提升权限。"
            ),
            50 => format!("{context}不受当前 Windows 版本或运行环境支持，结果可能不完整。"),
            120 => format!("{context}未被当前运行环境实现，结果可能不完整。"),
            1722 | 1723 => format!(
                "{context}所需的系统服务暂不可用（错误 {code}），结果可能不完整。",
                code = self.code
            ),
            code => format!("{context}失败（Windows 错误 {code}），结果可能不完整。", code = code),
        }
    }
}

// ---------------------------------------------------------------------------
// Windows implementation. Only read-only IP Helper MIB APIs are called.
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod native {
    use super::*;
    use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;

    #[derive(Debug)]
    pub(super) struct InterfaceIdentity {
        pub(super) name: String,
        pub(super) native_index: u32,
    }

    struct QueryBuffer {
        bytes: Vec<u8>,
        len: usize,
    }

    impl QueryBuffer {
        fn as_bytes(&self) -> &[u8] {
            &self.bytes[..self.len]
        }
    }

    fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
        let raw: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
        Some(u32::from_ne_bytes(raw))
    }

    fn utf16_at(bytes: &[u8], offset: usize, count: usize) -> Option<Vec<u16>> {
        let byte_len = count.checked_mul(2)?;
        let end = offset.checked_add(byte_len)?;
        let raw = bytes.get(offset..end)?;
        let mut units = Vec::with_capacity(count);
        for pair in raw.as_chunks::<2>().0 {
            units.push(u16::from_ne_bytes([pair[0], pair[1]]));
        }
        Some(units)
    }

    /// Validate the variable-length MIB header before any row is accessed.
    fn table_rows<'a>(
        bytes: &'a [u8],
        count: u32,
        row_len: usize,
        header_len: usize,
        context: &str,
        inventory: &mut VpnInventory,
    ) -> Option<&'a [u8]> {
        let expected = header_len.checked_add((count as usize).checked_mul(row_len)?);
        match expected {
            Some(expected) if expected <= bytes.len() => Some(&bytes[header_len..expected]),
            _ => {
                push_warning(
                    inventory,
                    format!("{context}返回了长度不一致或异常的缓冲区，已忽略该查询。"),
                );
                None
            }
        }
    }

    fn query_buffer(
        context: &str,
        mut query: impl FnMut(*mut u8, *mut u32) -> u32,
        inventory: &mut VpnInventory,
    ) -> Option<QueryBuffer> {
        for _attempt in 0..MAX_QUERY_ATTEMPTS {
            let mut required = 0u32;
            let code = query(std::ptr::null_mut(), &mut required);
            if code != ERROR_INSUFFICIENT_BUFFER {
                push_warning(inventory, NativeFailure { code }.message(context));
                return None;
            }
            if required == 0 || required as usize > MAX_NATIVE_BUFFER {
                push_warning(
                    inventory,
                    format!("{context}返回了异常的缓冲区大小，已停止查询。"),
                );
                return None;
            }

            let mut bytes = Vec::new();
            if bytes.try_reserve_exact(required as usize).is_err() {
                push_warning(inventory, format!("{context}所需内存不足，已停止查询。"));
                return None;
            }
            bytes.resize(required as usize, 0);
            let mut returned = required;
            let code = query(bytes.as_mut_ptr(), &mut returned);
            if code == 0 {
                if returned > required {
                    push_warning(
                        inventory,
                        format!("{context}返回的数据超过声明长度，已忽略该查询。"),
                    );
                    return None;
                }
                return Some(QueryBuffer {
                    bytes,
                    len: returned as usize,
                });
            }
            if code != ERROR_INSUFFICIENT_BUFFER {
                push_warning(inventory, NativeFailure { code }.message(context));
                return None;
            }
            // Routes can change between the sizing call and retrieval. Retry a
            // bounded number of times instead of trusting a stale buffer size.
        }
        push_warning(
            inventory,
            format!("{context}连续返回缓冲区不足，已停止查询。"),
        );
        None
    }

    pub(super) fn interfaces(inventory: &mut VpnInventory) -> (bool, Vec<InterfaceIdentity>) {
        use windows_sys::Win32::NetworkManagement::IpHelper::{GetIfTable, MIB_IFROW, MIB_IFTABLE};
        let Some(buffer) = query_buffer(
            "网络接口枚举",
            |ptr, size| unsafe { GetIfTable(ptr.cast::<MIB_IFTABLE>(), size, 0) },
            inventory,
        ) else {
            return (false, Vec::new());
        };
        let bytes = buffer.as_bytes();
        let Some(count) = u32_at(bytes, 0) else {
            push_warning(
                inventory,
                "网络接口枚举返回的数据不完整，已忽略。".to_owned(),
            );
            return (false, Vec::new());
        };
        let row_len = std::mem::size_of::<MIB_IFROW>();
        let header_len = std::mem::offset_of!(MIB_IFTABLE, table);
        let Some(rows) = table_rows(bytes, count, row_len, header_len, "网络接口枚举", inventory)
        else {
            return (false, Vec::new());
        };
        let mut identities = Vec::new();
        if count as usize > MAX_INTERFACES {
            push_warning(
                inventory,
                format!(
                    "网络接口数量超过 {MAX_INTERFACES} 个上限，仅保留前 {MAX_INTERFACES} 个；结果不完整。"
                ),
            );
        }
        for row in rows.chunks_exact(row_len).take(MAX_INTERFACES) {
            let Some(raw_name) = utf16_at(row, 0, 256) else {
                push_warning(inventory, "部分网络接口记录不完整，已跳过。".to_owned());
                continue;
            };
            let base_name = sanitize_name(&raw_name, 256);
            let Some(native_type) = u32_at(row, std::mem::offset_of!(MIB_IFROW, dwType)) else {
                push_warning(inventory, "部分网络接口记录不完整，已跳过。".to_owned());
                continue;
            };
            let Some(native_index) = u32_at(row, std::mem::offset_of!(MIB_IFROW, dwIndex)) else {
                push_warning(inventory, "部分网络接口记录不完整，已跳过。".to_owned());
                continue;
            };
            let oper_status = u32_at(row, std::mem::offset_of!(MIB_IFROW, dwOperStatus));
            let mut name = base_name.clone();
            if inventory
                .interfaces
                .iter()
                .any(|interface| interface.name == name)
            {
                name = format!("{base_name}（接口 #{native_index}）");
                let mut suffix = 2;
                while inventory
                    .interfaces
                    .iter()
                    .any(|interface| interface.name == name)
                {
                    name = format!("{base_name}（接口 #{native_index}，{suffix}）");
                    suffix += 1;
                }
            }
            inventory.interfaces.push(VpnInterface {
                name: name.clone(),
                kind: vpn_interface_kind(native_type).to_owned(),
                connected: oper_status.is_some_and(is_connected_status),
                address_count: 0,
            });
            identities.push(InterfaceIdentity { name, native_index });
        }
        if identities.len() != count as usize {
            push_warning(
                inventory,
                "部分网络接口记录无法解析或超出上限，结果不完整。".to_owned(),
            );
        }
        (true, identities)
    }

    pub(super) fn addresses(
        inventory: &mut VpnInventory,
        identities: &[InterfaceIdentity],
    ) -> bool {
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            GetIpAddrTable, MIB_IPADDRROW_XP, MIB_IPADDRTABLE,
        };
        let Some(buffer) = query_buffer(
            "IPv4 地址枚举",
            |ptr, size| unsafe { GetIpAddrTable(ptr.cast::<MIB_IPADDRTABLE>(), size, 0) },
            inventory,
        ) else {
            return false;
        };
        let bytes = buffer.as_bytes();
        let Some(count) = u32_at(bytes, 0) else {
            push_warning(
                inventory,
                "IPv4 地址枚举返回的数据不完整，已忽略。".to_owned(),
            );
            return false;
        };
        let row_len = std::mem::size_of::<MIB_IPADDRROW_XP>();
        let header_len = std::mem::offset_of!(MIB_IPADDRTABLE, table);
        let Some(rows) = table_rows(
            bytes,
            count,
            row_len,
            header_len,
            "IPv4 地址枚举",
            inventory,
        ) else {
            return false;
        };
        if count as usize > MAX_ROUTES {
            push_warning(
                inventory,
                format!(
                    "IPv4 地址数量超过 {MAX_ROUTES} 条，仅统计前 {MAX_ROUTES} 条；结果不完整。"
                ),
            );
        }
        let mut malformed = false;
        for row in rows.chunks_exact(row_len).take(MAX_ROUTES) {
            let Some(native_index) = u32_at(row, std::mem::offset_of!(MIB_IPADDRROW_XP, dwIndex))
            else {
                malformed = true;
                continue;
            };
            if let Some(position) = identities
                .iter()
                .position(|identity| identity.native_index == native_index)
            {
                if let Some(interface) = inventory.interfaces.get_mut(position) {
                    interface.address_count = interface.address_count.saturating_add(1);
                } else {
                    malformed = true;
                }
            }
        }
        if malformed {
            push_warning(
                inventory,
                "部分 IPv4 地址记录不完整，结果可能不完整。".to_owned(),
            );
        }
        true
    }

    pub(super) fn routes(inventory: &mut VpnInventory, identities: &[InterfaceIdentity]) -> bool {
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            GetIpForwardTable, MIB_IPFORWARDROW, MIB_IPFORWARDTABLE,
        };
        let Some(buffer) = query_buffer(
            "IPv4 路由枚举",
            |ptr, size| unsafe { GetIpForwardTable(ptr.cast::<MIB_IPFORWARDTABLE>(), size, 0) },
            inventory,
        ) else {
            return false;
        };
        let bytes = buffer.as_bytes();
        let Some(count) = u32_at(bytes, 0) else {
            push_warning(
                inventory,
                "IPv4 路由枚举返回的数据不完整，已忽略。".to_owned(),
            );
            return false;
        };
        let row_len = std::mem::size_of::<MIB_IPFORWARDROW>();
        let header_len = std::mem::offset_of!(MIB_IPFORWARDTABLE, table);
        let Some(rows) = table_rows(
            bytes,
            count,
            row_len,
            header_len,
            "IPv4 路由枚举",
            inventory,
        ) else {
            return false;
        };
        if count as usize > MAX_ROUTES {
            push_warning(
                inventory,
                format!(
                    "IPv4 路由数量超过 {MAX_ROUTES} 条上限，仅保留前 {MAX_ROUTES} 条；结果不完整。"
                ),
            );
        }
        let mut skipped = 0usize;
        for row in rows.chunks_exact(row_len).take(MAX_ROUTES) {
            let Some(route) = parse_route_row(row, identities) else {
                skipped += 1;
                continue;
            };
            inventory.routes.push(route);
        }
        if skipped > 0 {
            push_warning(
                inventory,
                format!("已跳过 {skipped} 条格式异常或无效的 IPv4 路由记录。"),
            );
        }
        true
    }

    fn parse_route_row(row: &[u8], identities: &[InterfaceIdentity]) -> Option<VpnRoute> {
        use windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPFORWARDROW;
        // Legacy MIB_IPFORWARDROW fields are network-order IPv4 addresses and
        // host-order integer fields. Use the documented row layout so truncated
        // or malformed buffers cannot be dereferenced as native structs.
        let (destination, prefix_len) = ipv4_route_destination(
            u32_at(row, std::mem::offset_of!(MIB_IPFORWARDROW, dwForwardDest))?,
            u32_at(row, std::mem::offset_of!(MIB_IPFORWARDROW, dwForwardMask))?,
        )?;
        let next_hop = u32_at(
            row,
            std::mem::offset_of!(MIB_IPFORWARDROW, dwForwardNextHop),
        )?;
        let route_type = u32_at(row, std::mem::offset_of!(MIB_IPFORWARDROW, Anonymous1))?;
        if route_type == 2 {
            return None;
        }
        let native_index = u32_at(
            row,
            std::mem::offset_of!(MIB_IPFORWARDROW, dwForwardIfIndex),
        )?;
        let metric = u32_at(
            row,
            std::mem::offset_of!(MIB_IPFORWARDROW, dwForwardMetric1),
        )?;
        let interface = identities
            .iter()
            .find(|identity| identity.native_index == native_index)
            .map(|identity| identity.name.clone())
            .unwrap_or_else(|| format!("接口 #{native_index}"));
        Some(VpnRoute {
            interface,
            destination: destination_with_prefix(&destination, prefix_len),
            prefix_len,
            gateway_is_zero: next_hop == 0,
            route_type: route_type_name(route_type).to_owned(),
            metric,
        })
    }
}

/// Inspect the current machine using read-only Windows queries.
///
/// The returned snapshot is a point-in-time view, not a live subscription. On
/// non-Windows platforms it returns [`VpnVisibility::Unavailable`] without
/// touching machine state. On Windows, access-denied and other query failures
/// become Chinese warnings and produce `partial` or `unknown`, never a false
/// claim of complete VPN coverage.
pub fn inspect() -> VpnInventory {
    #[cfg(not(windows))]
    {
        VpnInventory::unavailable(true)
    }

    #[cfg(windows)]
    {
        let mut inventory = VpnInventory {
            source: "Windows IP Helper（只读接口/地址/路由）".to_owned(),
            profiles: Vec::new(),
            ..VpnInventory::default()
        };
        let (interfaces_ok, identities) = native::interfaces(&mut inventory);
        let addresses_ok = native::addresses(&mut inventory, &identities);
        let routes_ok = native::routes(&mut inventory, &identities);
        let degraded = !inventory.warnings.is_empty();
        inventory.visibility = classify_visibility(
            interfaces_ok,
            addresses_ok,
            routes_ok,
            false, // IP Helper + optional RAS cannot prove complete VPN coverage.
            degraded,
        );
        for notice in REQUIRED_NOTICES {
            push_warning(&mut inventory, notice.to_owned());
        }
        inventory.truncate();
        inventory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_serializes_as_kebab_case() {
        assert_eq!(
            serde_json::to_string(&VpnVisibility::Complete).unwrap(),
            "\"complete\""
        );
        assert_eq!(
            serde_json::to_string(&VpnVisibility::Partial).unwrap(),
            "\"partial\""
        );
        assert_eq!(
            serde_json::to_string(&VpnVisibility::Unknown).unwrap(),
            "\"unknown\""
        );
        assert_eq!(
            serde_json::to_string(&VpnVisibility::Unavailable).unwrap(),
            "\"unavailable\""
        );
    }

    #[test]
    fn ipv4_route_formatting_handles_network_byte_order() {
        // The bytes in memory are [10, 1, 2, 0], read as a little-endian u32.
        let (destination, prefix) = ipv4_route_destination(0x0002_010A, 0x00FF_FFFF).unwrap();
        assert_eq!(destination, "10.1.2.0");
        assert_eq!(prefix, 24);
        assert_eq!(destination_with_prefix(&destination, prefix), "10.1.2.0/24");
        assert_eq!(
            ipv4_route_destination(0, 0).unwrap(),
            ("0.0.0.0".to_owned(), 0)
        );
        assert_eq!(
            ipv4_route_destination(u32::MAX, u32::MAX).unwrap(),
            ("255.255.255.255".to_owned(), 32)
        );
    }

    #[test]
    fn ipv6_formatting_is_canonical_and_prefix_is_bounded() {
        let mut bytes = [0u8; 16];
        bytes[0..2].copy_from_slice(&0x2001u16.to_be_bytes());
        bytes[2..4].copy_from_slice(&0x0db8u16.to_be_bytes());
        bytes[14..].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(IpAddress::V6(bytes).text(), "2001:db8::1");
        assert!(valid_prefix_len(0, AddressFamily::Ipv6));
        assert!(valid_prefix_len(128, AddressFamily::Ipv6));
        assert!(!valid_prefix_len(129, AddressFamily::Ipv6));
        assert!(valid_prefix_len(32, AddressFamily::Ipv4));
        assert!(!valid_prefix_len(33, AddressFamily::Ipv4));
    }

    #[test]
    fn malformed_masks_are_rejected_instead_of_guessed() {
        // Native little-endian representations of network-order subnet masks.
        assert_eq!(mask_prefix_len(0x00FF_FFFF), Some(24)); // 255.255.255.0
        assert_eq!(mask_prefix_len(0x0000_FFFF), Some(16)); // 255.255.0.0
        assert_eq!(mask_prefix_len(0), Some(0));
        assert_eq!(mask_prefix_len(u32::MAX), Some(32));
        assert_eq!(mask_prefix_len(0x00FF_00FF), None); // 255.0.255.0
        assert_eq!(mask_prefix_len(0x0100_0000), None); // 0.0.0.1
        assert!(ipv4_route_destination(0x0002_010A, 0x00FF_00FF).is_none());
    }

    #[test]
    fn mask_prefix_len_accepts_only_contiguous_native_masks() {
        // Values are the in-memory little-endian representations of the
        // network-order masks Windows returns, not dotted-decimal integers.
        assert_eq!(mask_prefix_len(0x00FF_00FF), None); // 255.0.255.0
        assert_eq!(mask_prefix_len(0x0000_FFFF), Some(16)); // 255.255.0.0
        assert_eq!(mask_prefix_len(0x00FF_FFFF), Some(24)); // 255.255.255.0
        assert_eq!(mask_prefix_len(0), Some(0));
        assert_eq!(mask_prefix_len(u32::MAX), Some(32)); // 255.255.255.255
    }

    #[test]
    fn destination_prefix_is_not_duplicated() {
        assert_eq!(destination_with_prefix(" 192.0.2.0 ", 24), "192.0.2.0/24");
        assert_eq!(destination_with_prefix("192.0.2.0/24", 24), "192.0.2.0/24");
        assert_eq!(
            destination_with_prefix("2001:db8::/32", 32),
            "2001:db8::/32"
        );
        assert_eq!(destination_with_prefix("   ", 0), "");
    }

    #[test]
    fn native_address_parser_ignores_scope_and_rejects_truncation() {
        let mut v4 = [0u8; 16];
        v4[0..2].copy_from_slice(&2u16.to_ne_bytes());
        v4[4..8].copy_from_slice(&[192, 0, 2, 1]);
        assert_eq!(
            parse_native_address(2, &v4, 16),
            Some(IpAddress::V4([192, 0, 2, 1]))
        );

        let mut v6 = [0u8; 28];
        v6[0..2].copy_from_slice(&23u16.to_ne_bytes());
        v6[8..10].copy_from_slice(&0x2001u16.to_be_bytes());
        v6[10..12].copy_from_slice(&0x0db8u16.to_be_bytes());
        v6[22..24].copy_from_slice(&1u16.to_be_bytes());
        v6[24..28].copy_from_slice(&42u32.to_ne_bytes());
        let parsed = parse_native_address(23, &v6, 28).unwrap();
        assert_eq!(parsed.text(), "2001:db8::1");
        assert!(!parsed.text().contains("42"));

        for len in 0..8 {
            assert!(parse_native_address(2, &v4[..len], 16).is_none());
        }
        for len in 0..28 {
            assert!(parse_native_address(23, &v6[..len], 28).is_none());
        }
        assert!(parse_native_address(2, &v4, 7).is_none());
        assert!(parse_native_address(23, &v6, 27).is_none());
        assert!(parse_native_address(99, &v6, 28).is_none());
    }

    #[test]
    fn route_and_interface_types_are_stable_hints_not_verdicts() {
        assert_eq!(route_type_name(1), "other");
        assert_eq!(route_type_name(2), "invalid");
        assert_eq!(route_type_name(3), "direct");
        assert_eq!(route_type_name(4), "indirect");
        assert_eq!(route_type_name(99), "unknown");
        assert_eq!(vpn_interface_kind(23), "vpn_candidate");
        assert_eq!(vpn_interface_kind(108), "vpn_candidate");
        assert_eq!(vpn_interface_kind(131), "tunnel");
        assert_eq!(vpn_interface_kind(53), "point_to_point");
        assert_eq!(vpn_interface_kind(6), "other");
        assert_eq!(vpn_interface_kind(999), "other");
    }

    #[test]
    fn connection_status_does_not_treat_unreachable_or_admin_up_as_connected() {
        assert!(is_connected_status(4));
        assert!(is_connected_status(5));
        for status in [0, 1, 2, 3, 99] {
            assert!(!is_connected_status(status));
        }
    }

    #[test]
    fn zero_gateway_detection_is_family_aware() {
        assert!(IpAddress::V4([0; 4]).is_zero());
        assert!(IpAddress::V6([0; 16]).is_zero());
        assert!(!IpAddress::V4([0, 0, 0, 1]).is_zero());
        let mut ipv6 = [0u8; 16];
        ipv6[15] = 1;
        assert!(!IpAddress::V6(ipv6).is_zero());
    }

    #[test]
    fn visibility_is_unknown_without_evidence_and_partial_without_authority() {
        assert_eq!(
            classify_visibility(false, false, false, true, false),
            VpnVisibility::Unknown
        );
        assert_eq!(
            classify_visibility(false, false, true, false, false),
            VpnVisibility::Partial
        );
        assert_eq!(
            classify_visibility(true, true, true, false, false),
            VpnVisibility::Partial
        );
        assert_eq!(
            classify_visibility(true, true, true, true, true),
            VpnVisibility::Partial
        );
        assert_eq!(
            classify_visibility(true, false, true, true, false),
            VpnVisibility::Partial
        );
        assert_eq!(
            classify_visibility(true, true, true, true, false),
            VpnVisibility::Complete
        );
    }

    #[test]
    fn access_denied_and_missing_privilege_warnings_are_distinct() {
        let denied = NativeFailure { code: 5 }.message("网络接口枚举");
        assert!(denied.contains("拒绝访问"));
        assert!(denied.contains("结果可能不完整"));
        assert!(denied.contains("不需要以管理员身份重试"));
        assert!(!denied.contains("请以管理员身份运行"));
        assert!(!denied.contains("需要管理员权限"));

        let missing_privilege = NativeFailure { code: 1314 }.message("路由枚举");
        assert!(missing_privilege.contains("特权"));
        assert!(missing_privilege.contains("1314"));
        assert!(!missing_privilege.contains("不需要以管理员身份重试"));
        assert!(NativeFailure { code: 50 }
            .message("地址枚举")
            .contains("支持"));
    }

    #[test]
    fn names_are_bounded_and_control_characters_are_neutralized() {
        let name: Vec<u16> = "  VPN\u{202e}恶意\r\n名称  "
            .encode_utf16()
            .chain(std::iter::once(0))
            .chain("不可见后缀".encode_utf16())
            .collect();
        let sanitized = sanitize_name(&name, 256);
        assert!(!sanitized.contains('\u{202e}'));
        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains("不可见后缀"));
        assert!(sanitized.starts_with("VPN"));
        assert_eq!(sanitize_name(&[0; 4], 256), "未命名网络接口");
        let long: Vec<u16> = "界".encode_utf16().cycle().take(300).collect();
        assert_eq!(sanitize_name(&long, 256).chars().count(), 256);
    }

    #[test]
    fn inventory_bounds_and_unavailable_contract_are_enforced() {
        let mut inventory = VpnInventory {
            interfaces: vec![
                VpnInterface {
                    name: "测试".to_owned(),
                    kind: "other".to_owned(),
                    connected: false,
                    address_count: 0,
                };
                MAX_INTERFACES + 1
            ],
            routes: vec![
                VpnRoute {
                    interface: "测试".to_owned(),
                    destination: "0.0.0.0/0".to_owned(),
                    prefix_len: 0,
                    gateway_is_zero: true,
                    route_type: "other".to_owned(),
                    metric: 0,
                };
                MAX_ROUTES + 1
            ],
            profiles: vec![
                VpnProfile {
                    name: "测试".to_owned(),
                    connected: false,
                };
                MAX_PROFILES + 1
            ],
            warnings: vec!["测试".to_owned(); MAX_WARNINGS + 1],
            ..VpnInventory::default()
        };
        inventory.truncate();
        assert_eq!(inventory.interfaces.len(), MAX_INTERFACES);
        assert_eq!(inventory.routes.len(), MAX_ROUTES);
        assert_eq!(inventory.profiles.len(), MAX_PROFILES);
        assert_eq!(inventory.warnings.len(), MAX_WARNINGS);

        let unavailable = VpnInventory::unavailable(true);
        assert_eq!(unavailable.visibility, VpnVisibility::Unavailable);
        assert!(unavailable.interfaces.is_empty());
        assert!(unavailable.routes.is_empty());
        assert!(unavailable.profiles.is_empty());
        assert!(unavailable.warnings[0].contains("仅支持 Windows"));
    }

    #[test]
    fn mandatory_notices_survive_native_warning_pressure() {
        let mut inventory = VpnInventory {
            warnings: (0..MAX_WARNINGS)
                .map(|index| format!("native-warning-{index}"))
                .collect(),
            ..VpnInventory::default()
        };
        // Exercise the same insertion path as inspect(): native warnings have
        // already filled the budget when the mandatory notices are appended.
        for notice in REQUIRED_NOTICES {
            push_warning(&mut inventory, notice.to_owned());
        }
        inventory.truncate();
        assert_eq!(inventory.warnings.len(), MAX_WARNINGS);
        for notice in REQUIRED_NOTICES {
            assert_eq!(
                inventory
                    .warnings
                    .iter()
                    .filter(|warning| warning.as_str() == notice)
                    .count(),
                1,
                "missing or duplicated mandatory notice: {notice}"
            );
        }
        assert_eq!(
            inventory
                .warnings
                .iter()
                .filter(|warning| !REQUIRED_NOTICES.contains(&warning.as_str()))
                .count(),
            MAX_WARNINGS - REQUIRED_NOTICES.len()
        );
    }

    #[test]
    fn mandatory_notices_are_retained_after_native_warnings_are_truncated() {
        let mut inventory = VpnInventory {
            warnings: (0..MAX_WARNINGS)
                .map(|index| format!("native-warning-{index}"))
                .collect(),
            ..VpnInventory::default()
        };
        inventory.truncate();
        for notice in REQUIRED_NOTICES {
            push_warning(&mut inventory, notice.to_owned());
        }
        inventory.truncate();
        for notice in REQUIRED_NOTICES {
            assert!(inventory.warnings.iter().any(|warning| warning == notice));
        }
        assert_eq!(inventory.warnings.len(), MAX_WARNINGS);
    }

    #[test]
    fn serialized_snapshot_contains_only_allowlisted_fields() {
        let inventory = VpnInventory {
            visibility: VpnVisibility::Partial,
            source: "测试来源".to_owned(),
            interfaces: vec![VpnInterface {
                name: "测试接口".to_owned(),
                kind: "tunnel".to_owned(),
                connected: true,
                address_count: 1,
            }],
            routes: vec![VpnRoute {
                interface: "测试接口".to_owned(),
                destination: "0.0.0.0/0".to_owned(),
                prefix_len: 0,
                gateway_is_zero: true,
                route_type: "direct".to_owned(),
                metric: 1,
            }],
            profiles: Vec::new(),
            warnings: vec!["测试警告".to_owned()],
        };
        let json = serde_json::to_value(&inventory).unwrap();
        let object = json.as_object().unwrap();
        assert_eq!(object.len(), 6);
        for forbidden in [
            "guid",
            "mac",
            "password",
            "server",
            "path",
            "certificate",
            "key",
        ] {
            assert!(!object.keys().any(|key| key.contains(forbidden)));
        }
        assert_eq!(object["visibility"], "partial");
        assert_eq!(object["routes"][0]["destination"], "0.0.0.0/0");
    }
}
