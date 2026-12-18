use crate::endpoint::{parse_proxy_server_address, Endpoint, ProxyProtocol};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyReadState {
    #[default]
    Unknown,
    Disabled,
    Enabled,
    Invalid,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SystemProxy {
    pub enabled: bool,
    pub server: Option<String>,
    pub endpoint: Option<Endpoint>,
    /// Wire protocol parsed from `ProxyServer`. Windows' per-protocol form only
    /// exposes the selected `http`/`https` server, so that evidence is HTTP even
    /// when the raw value has no scheme. `socks=` is not assumed to be HTTP.
    pub protocol: Option<ProxyProtocol>,
    pub bypass: Option<String>,
    pub read_state: ProxyReadState,
}

impl SystemProxy {
    pub fn status_label(&self) -> &'static str {
        match self.read_state {
            ProxyReadState::Unknown => "状态未知",
            ProxyReadState::Disabled => "已关闭",
            ProxyReadState::Enabled => "已开启",
            ProxyReadState::Invalid => "地址无效",
        }
    }
}

#[cfg(windows)]
pub fn read_system_proxy() -> SystemProxy {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let root = RegKey::predef(HKEY_CURRENT_USER);
    let key = match root.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
    {
        Ok(key) => key,
        Err(_) => return SystemProxy::default(),
    };

    let enabled = match key.get_value::<u32, _>("ProxyEnable") {
        Ok(value) => value != 0,
        Err(_) => {
            return SystemProxy {
                read_state: ProxyReadState::Unknown,
                ..SystemProxy::default()
            }
        }
    };
    let server = key.get_value::<String, _>("ProxyServer").ok();
    let bypass = key.get_value::<String, _>("ProxyOverride").ok();
    let parsed = server.as_deref().and_then(parse_proxy_server_address);
    let endpoint = parsed.as_ref().map(|(endpoint, _)| endpoint.clone());
    let protocol = parsed.and_then(|(_, protocol)| protocol);
    let read_state = if !enabled {
        ProxyReadState::Disabled
    } else if endpoint.is_some() {
        ProxyReadState::Enabled
    } else {
        ProxyReadState::Invalid
    };

    SystemProxy {
        enabled,
        server,
        endpoint,
        protocol,
        bypass,
        read_state,
    }
}

#[cfg(not(windows))]
pub fn read_system_proxy() -> SystemProxy {
    SystemProxy::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_values_are_optional() {
        let _ = SystemProxy::default();
    }
}
