use crate::endpoint::listen_address_endpoints;
use crate::endpoint::Endpoint;
use anyhow::{Context, Result};
use serde::de::{IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct MihomoConfig {
    #[serde(rename = "mixed-port")]
    pub mixed_port: Option<u16>,
    pub port: Option<u16>,
    #[serde(rename = "socks-port")]
    pub socks_port: Option<u16>,
    #[serde(rename = "bind-address")]
    pub bind_address: Option<String>,
    #[serde(rename = "allow-lan")]
    pub allow_lan: Option<bool>,
    #[serde(rename = "external-controller")]
    pub external_controller: Option<String>,
    #[serde(rename = "external-controller-unix")]
    pub external_controller_unix: Option<String>,
    pub secret: Option<serde_yaml::Value>,
    pub mode: Option<String>,
    pub tun: Option<TunConfig>,
    // Routing data is deserialized into allow-listed typed fields. Proxy passwords,
    // UUIDs, private keys, provider URLs, and other credential-bearing YAML never
    // enter this struct in the first place.
    #[serde(flatten)]
    pub routing: RoutingConfig,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RoutingConfig {
    pub proxies: Vec<OptionalEntry<ProxyConfig>>,
    #[serde(rename = "proxy-groups")]
    pub proxy_groups: Vec<OptionalEntry<ProxyGroupConfig>>,
    #[serde(rename = "proxy-providers")]
    pub proxy_providers: BTreeMap<String, OptionalEntry<ProviderConfig>>,
    #[serde(rename = "rule-providers")]
    pub rule_providers: BTreeMap<String, OptionalEntry<ProviderConfig>>,
    pub rules: Vec<OptionalEntry<String>>,
    #[serde(rename = "sub-rules")]
    pub sub_rules: CountedYamlList,
    pub listeners: Vec<OptionalEntry<ListenerConfig>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EndpointConfig {
    pub server: Option<String>,
    pub port: Option<u16>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(flatten)]
    pub endpoint: Option<EndpointConfig>,
    pub disable: Option<bool>,
    pub disabled: Option<bool>,
    #[serde(rename = "dialer-proxy")]
    pub dialer_proxy: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProxyGroupConfig {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub proxies: Vec<OptionalEntry<String>>,
    pub disable: Option<bool>,
    pub disabled: Option<bool>,
    #[serde(rename = "dialer-proxy")]
    pub dialer_proxy: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    #[serde(rename = "type")]
    pub kind: String,
    #[cfg(all(windows, feature = "gui"))]
    pub path: Option<String>,
    pub disable: Option<bool>,
    pub disabled: Option<bool>,
    #[serde(rename = "dialer-proxy")]
    pub dialer_proxy: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ListenerConfig {
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub port: Option<u16>,
    pub listen: Option<String>,
    pub proxy: Option<String>,
}

/// Keep valid entries while counting and discarding malformed YAML values.
#[derive(Clone, Debug)]
pub struct OptionalEntry<T>(pub Option<T>);

impl<'de, T> Deserialize<'de> for OptionalEntry<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Entry<T> {
            Valid(T),
            Ignored(IgnoredAny),
        }
        match Entry::<T>::deserialize(deserializer)? {
            Entry::Valid(value) => Ok(Self(Some(value))),
            Entry::Ignored(_) => Ok(Self(None)),
        }
    }
}

/// Count sub-rules without retaining their contents in memory.
#[derive(Clone, Debug, Default)]
pub struct CountedYamlList(pub usize);

impl<'de> Deserialize<'de> for CountedYamlList {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct CountVisitor;

        impl<'de> Visitor<'de> for CountVisitor {
            type Value = usize;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a YAML sequence")
            }

            fn visit_seq<A>(self, mut sequence: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut count = 0;
                while sequence.next_element::<IgnoredAny>()?.is_some() {
                    count += 1;
                }
                Ok(count)
            }
        }

        deserializer
            .deserialize_seq(CountVisitor)
            .map(CountedYamlList)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TunConfig {
    pub enable: Option<bool>,
}

impl fmt::Debug for MihomoConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MihomoConfig")
            .field("mixed_port", &self.mixed_port)
            .field("port", &self.port)
            .field("socks_port", &self.socks_port)
            .field("bind_address", &self.bind_address)
            .field("allow_lan", &self.allow_lan)
            .field("external_controller", &self.external_controller)
            .field("external_controller_unix", &self.external_controller_unix)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .field("mode", &self.mode)
            .field("tun", &self.tun)
            .finish()
    }
}

impl MihomoConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("无法读取配置：{}", path.display()))?;
        Self::parse(&raw).with_context(|| format!("配置不是有效的 YAML：{}", path.display()))
    }

    fn parse(raw: &str) -> Result<Self> {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let end = ["\n---", "\n..."]
            .into_iter()
            .filter_map(|marker| raw.find(marker))
            .min()
            .unwrap_or(raw.len());
        let first_document = &raw[..end];
        serde_yaml::from_str(first_document).map_err(Into::into)
    }

    pub fn try_load(path: &Path) -> Option<Self> {
        Self::load(path).ok()
    }

    pub fn secret(&self) -> Option<String> {
        match self.secret.as_ref()? {
            serde_yaml::Value::String(value) if !value.trim().is_empty() => {
                Some(value.trim().to_owned())
            }
            _ => None,
        }
    }

    pub fn proxy_ports(&self) -> Vec<u16> {
        [self.mixed_port, self.port, self.socks_port]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Listen addresses used by the top-level proxy ports. They are retained
    /// for controller-link validation, not as unconditional TCP probe targets.
    pub fn top_level_listen_addresses(&self) -> Vec<String> {
        if self.allow_lan.unwrap_or(false) {
            listen_address_endpoints(self.bind_address.as_deref().unwrap_or("*"), 0)
                .into_iter()
                .map(|endpoint| endpoint.host)
                .collect()
        } else {
            vec!["127.0.0.1".to_owned()]
        }
    }

    /// Sanitized listen endpoints declared by the top-level proxy ports and
    /// named listeners. With `allow-lan: false`, top-level ports are loopback
    /// only. Otherwise `bind-address` is used, defaulting to `"*"`; named
    /// listeners use their own `listen` address, defaulting to `0.0.0.0`.
    ///
    /// Wildcard and non-local addresses are retained here for controller-link
    /// validation. Discovery must normalize them before any local TCP probe.
    pub fn proxy_endpoints(&self) -> Vec<Endpoint> {
        let mut endpoints = Vec::new();
        for port in self.proxy_ports() {
            for host in self.top_level_listen_addresses() {
                for endpoint in listen_address_endpoints(&host, port) {
                    if !endpoints.contains(&endpoint) {
                        endpoints.push(endpoint);
                    }
                }
            }
        }
        for entry in &self.routing.listeners {
            let Some(listener) = entry.0.as_ref() else {
                continue;
            };
            let Some(port) = listener.port else {
                continue;
            };
            for endpoint in
                listen_address_endpoints(listener.listen.as_deref().unwrap_or("0.0.0.0"), port)
            {
                if !endpoints.contains(&endpoint) {
                    endpoints.push(endpoint);
                }
            }
        }
        endpoints
    }

    /// Local-only discovery candidates derived from the configured endpoints.
    /// Wildcards become family-preserving loopback addresses; remote hosts are
    /// never returned and no hostname is resolved.
    pub fn proxy_probe_endpoints(&self) -> Vec<Endpoint> {
        self.proxy_endpoints()
            .into_iter()
            .filter_map(|endpoint| endpoint.local_probe_endpoint())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_config() {
        let config: MihomoConfig = serde_yaml::from_str(
            r#"
mixed-port: 7891
external-controller: 127.0.0.1:9090
secret: test-secret
mode: rule
tun:
  enable: false
"#,
        )
        .unwrap();
        assert_eq!(config.mixed_port, Some(7891));
        assert_eq!(
            config.external_controller.as_deref(),
            Some("127.0.0.1:9090")
        );
        assert_eq!(config.secret(), Some("test-secret".into()));
        assert_eq!(config.proxy_ports(), vec![7891]);
    }

    #[test]
    fn parses_first_document_with_bom() {
        let config =
            MihomoConfig::parse("\u{feff}mixed-port: 7891\n---\nmixed-port: 7892\n").unwrap();
        assert_eq!(config.mixed_port, Some(7891));
    }

    #[test]
    fn ignores_null_secret() {
        let config: MihomoConfig = serde_yaml::from_str("secret: null\n").unwrap();
        assert_eq!(config.secret(), None);
    }

    #[test]
    fn configured_listen_endpoints_respect_allow_lan_and_bind_address() {
        let loopback: MihomoConfig =
            serde_yaml::from_str("mixed-port: 7891\nallow-lan: false\nbind-address: '*'\n")
                .unwrap();
        assert_eq!(loopback.proxy_endpoints(), vec![Endpoint::local(7891)]);
        assert_eq!(
            loopback.proxy_probe_endpoints(),
            vec![Endpoint::local(7891)]
        );

        let wildcard: MihomoConfig = serde_yaml::from_str(
            "mixed-port: 7891\nport: 7892\nsocks-port: 7893\nallow-lan: true\n",
        )
        .unwrap();
        assert_eq!(
            wildcard.proxy_endpoints(),
            vec![
                Endpoint::new("0.0.0.0", 7891),
                Endpoint::new("::", 7891),
                Endpoint::new("0.0.0.0", 7892),
                Endpoint::new("::", 7892),
                Endpoint::new("0.0.0.0", 7893),
                Endpoint::new("::", 7893),
            ]
        );
        assert_eq!(
            wildcard.proxy_probe_endpoints(),
            vec![
                Endpoint::local(7891),
                Endpoint::new("::1", 7891),
                Endpoint::local(7892),
                Endpoint::new("::1", 7892),
                Endpoint::local(7893),
                Endpoint::new("::1", 7893),
            ]
        );

        let ipv6: MihomoConfig =
            serde_yaml::from_str("mixed-port: 7891\nallow-lan: true\nbind-address: '::1'\n")
                .unwrap();
        assert_eq!(ipv6.proxy_endpoints(), vec![Endpoint::new("::1", 7891)]);
        assert_eq!(
            ipv6.proxy_probe_endpoints(),
            vec![Endpoint::new("::1", 7891)]
        );
    }

    #[test]
    fn named_listeners_use_their_own_default_and_keep_linkage_hosts() {
        let config: MihomoConfig = serde_yaml::from_str(
            r#"
mixed-port: 7891
listeners:
  - {name: default, type: mixed, port: 7892}
  - {name: ipv6, type: mixed, port: 7893, listen: '::'}
  - {name: wildcard, type: socks5, port: 7894, listen: '*'}
  - {name: remote, type: socks5, port: 7895, listen: 192.0.2.10}
  - malformed
"#,
        )
        .unwrap();
        assert_eq!(
            config.proxy_endpoints(),
            vec![
                Endpoint::local(7891),
                Endpoint::new("0.0.0.0", 7892),
                Endpoint::new("::", 7893),
                Endpoint::new("0.0.0.0", 7894),
                Endpoint::new("::", 7894),
                Endpoint::new("192.0.2.10", 7895),
            ]
        );
        assert_eq!(
            config.proxy_probe_endpoints(),
            vec![
                Endpoint::local(7891),
                Endpoint::local(7892),
                Endpoint::new("::1", 7893),
                Endpoint::local(7894),
                Endpoint::new("::1", 7894),
            ]
        );
    }

    #[test]
    fn debug_output_redacts_secret() {
        let config: MihomoConfig = serde_yaml::from_str("secret: test-secret\n").unwrap();
        let rendered = format!("{config:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("test-secret"));
    }
}
