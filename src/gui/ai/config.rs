use crate::endpoint::Endpoint;
use crate::overlay::OverlayTarget as Target;
use crate::presets::{is_download, normalized_domain};
use crate::settings::{write_atomic, Settings};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

pub const LINES: [Target; 2] = [Target::Isp, Target::Residential];

// Keep proxy credentials out of Debug, normal settings and diagnostics.
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub socks5: bool,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
}

impl Profile {
    pub fn endpoint(&self) -> Result<Endpoint> {
        let port = self.port.trim();
        ensure!(
            port.bytes().all(|b| b.is_ascii_digit()),
            "端口范围为 1–65535"
        );
        let port = port.parse::<u16>().unwrap_or_default();
        let endpoint = Endpoint::new(self.host.trim(), port);
        let host = endpoint.host.as_str();
        let valid = match host.parse::<IpAddr>() {
            Ok(ip) => {
                let ip = ip.to_canonical();
                !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast()
            }
            Err(_) => {
                normalized_domain(host).is_some()
                    && host.contains('.')
                    && !host.to_ascii_lowercase().ends_with(".localhost")
                    && matches!(url::Host::parse(host), Ok(url::Host::Domain(_)))
            }
        };
        ensure!(
            valid && !host.ends_with('.'),
            "请填写代理域名或 IP，不含协议和端口"
        );
        ensure!(port != 0, "端口范围为 1–65535");
        if self.username.is_empty() && self.password.is_empty() {
            return Ok(endpoint);
        }
        ensure!(
            !self.username.trim().is_empty() && !self.password.is_empty(),
            "请同时填写代理用户名和密码，免认证时请两项都留空"
        );
        ensure!(
            self.socks5 || !self.username.contains(':'),
            "HTTP 用户名不能包含冒号"
        );
        for value in [&self.username, &self.password] {
            ensure!(
                value.len() <= 255 && !value.chars().any(char::is_control),
                "代理用户名和密码各限 255 字节，不能含控制字符"
            );
        }
        Ok(endpoint)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routes {
    // The exception is local to the current verified VPN session.
    #[serde(skip)]
    pub enhanced: bool,
    pub profiles: BTreeMap<Target, Profile>,
    pub default: Option<Target>,
    overrides: BTreeMap<String, Target>,
}

impl Routes {
    pub fn put(&mut self, line: Target, profile: Profile) -> Result<()> {
        profile.endpoint()?;
        ensure!(LINES.contains(&line), "未知线路");
        self.profiles.insert(line, profile);
        self.default.get_or_insert(line);
        Ok(())
    }

    pub fn remove(&mut self, line: Target) {
        self.profiles.remove(&line);
        if self.profiles.is_empty() {
            self.enhanced = false;
        }
        if self.default == Some(line) {
            self.default = self.profiles.keys().next().copied();
        }
        self.overrides.retain(|_, target| {
            *target != line && *target != self.default.unwrap_or(Target::LocalDefault)
        });
    }

    pub fn available(&self, line: Target) -> bool {
        line == Target::LocalDefault || self.profiles.contains_key(&line)
    }

    pub fn select(&mut self, service: &str, line: Target) -> Result<()> {
        ensure!(
            crate::presets::AI_PRESETS.iter().any(|s| s.id == service),
            "未知 AI 服务"
        );
        ensure!(self.available(line), "请先保存对应线路");
        if Some(line) == self.default {
            self.overrides.remove(service);
        } else {
            self.overrides.insert(service.to_owned(), line);
        }
        Ok(())
    }

    pub fn selected(&self, service: &str) -> Target {
        self.overrides
            .get(service)
            .copied()
            .or(self.default)
            .unwrap_or(Target::LocalDefault)
    }

    pub fn route(&self, service: Option<&str>, host: &str) -> Target {
        match service {
            Some(id) if !is_download(host) => self.selected(id),
            _ => Target::LocalDefault,
        }
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Settings::data_dir().join("ai-routes.dat"))
    }

    fn load_from(path: &Path) -> Result<Self> {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => bail!("无法读取本机分流配置"),
        };
        let routes: Self = serde_json::from_slice(&dpapi(&data, false)?)
            .map_err(|_| anyhow::anyhow!("无法识别分流配置"))?;
        ensure!(
            routes.profiles.keys().all(|t| LINES.contains(t))
                && routes.default.map_or(routes.profiles.is_empty(), |t| routes
                    .profiles
                    .contains_key(&t))
                && routes.overrides.values().all(|t| routes.available(*t)),
            "分流配置引用了不存在的线路"
        );
        for profile in routes.profiles.values() {
            profile.endpoint()?;
        }
        Ok(routes)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Settings::data_dir().join("ai-routes.dat"))
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        write_atomic(path, &dpapi(&serde_json::to_vec(self)?, true)?)
    }
}

fn dpapi(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().context("分流配置过大")?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input stays alive for the call. DPAPI owns the output until LocalFree.
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        let ok = if encrypt {
            CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut output,
            )
        };
        ensure!(
            ok != 0 && !output.pbData.is_null(),
            "当前 Windows 用户无法加解密分流配置"
        );
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets::{find_service, AI_PRESETS, DOWNLOADS};
    use Target::*;

    fn profile() -> Profile {
        Profile {
            host: "proxy.example".into(),
            port: "1080".into(),
            username: "test-user".into(),
            password: "test-password".into(),
            socks5: false,
        }
    }

    #[test]
    fn first_saved_line_wins_in_either_order_and_edits_keep_exceptions() {
        for [first, second] in [[Isp, Residential], [Residential, Isp]] {
            let mut routes = Routes::default();
            assert!(routes.profiles.is_empty());
            assert!(routes.put(first, Profile::default()).is_err());
            assert_eq!(routes.default, None);
            routes.put(first, profile()).unwrap();
            assert!(routes.select("google-gemini", second).is_err());
            routes.put(second, profile()).unwrap();
            assert!(AI_PRESETS
                .iter()
                .all(|service| routes.selected(service.id) == first));
            routes.select("google-gemini", second).unwrap();
            routes.select("anthropic", LocalDefault).unwrap();
            routes.put(first, profile()).unwrap();
            assert_eq!(routes.selected("google-gemini"), second);
            assert_eq!(routes.selected("anthropic"), LocalDefault);
            assert_eq!(routes.selected("openai"), first);
            routes.remove(first);
            assert_eq!(routes.selected("openai"), second);
            assert_eq!(routes.selected("anthropic"), LocalDefault);
            routes.remove(second);
            routes.put(first, profile()).unwrap();
            assert!(AI_PRESETS.iter().all(|s| routes.selected(s.id) == first));
        }
    }

    #[test]
    fn explicit_download_hosts_take_priority_and_shared_domains_are_unaffected() {
        let mut routes = Routes::default();
        routes.put(Isp, profile()).unwrap();
        routes.put(Residential, profile()).unwrap();
        routes.select("google-gemini", Residential).unwrap();
        let choose = |host| routes.route(find_service(host).map(|s| s.id), host);
        for host in DOWNLOADS {
            assert!(find_service(host).is_some(), "{host}");
            assert_eq!(choose(host), LocalDefault);
        }
        assert_eq!(choose("CDN.DOWNLOADS.CLAUDE.AI."), LocalDefault);
        assert_eq!(choose("notdownloads.claude.ai"), Isp);
        assert_eq!(choose("api.openai.com"), Isp);
        assert_eq!(choose("files.oaiusercontent.com"), Isp);
        assert_eq!(choose("antigravity.google.com"), Residential);
        assert_eq!(choose("antigravity-pa.googleapis.com"), Residential);
        for host in [
            "google.com",
            "drive.google.com",
            "openai.com.example",
            "unknown.example",
        ] {
            assert_eq!(choose(host), LocalDefault);
        }
    }

    #[test]
    fn proxy_auth_is_optional_but_rejects_incomplete_credentials() {
        for (username, password, valid) in [
            ("", "", true),
            ("user", "", false),
            ("", "pass", false),
            (" ", "pass", false),
            (" ", "", false),
            ("user", "pass", true),
        ] {
            let profile = Profile {
                username: username.into(),
                password: password.into(),
                ..profile()
            };
            assert_eq!(profile.endpoint().is_ok(), valid);
        }
    }

    #[test]
    fn proxy_validation_rejects_invalid_input_and_preserves_password() {
        for host in [
            "http://host.test",
            "a.test:99",
            "a.test\r\nx",
            "127.0.0.1",
            "localhost",
            "proxy.localhost",
            "0x7f.0.0.1",
            "[::ffff:127.0.0.1]",
            "::",
            "a@b.test",
        ] {
            assert!(Profile {
                host: host.into(),
                ..profile()
            }
            .endpoint()
            .is_err());
        }
        for port in ["0", "-1", "+80", "65536", "", "x"] {
            assert!(Profile {
                port: port.into(),
                ..profile()
            }
            .endpoint()
            .is_err());
        }
        assert!(Profile {
            password: "x".repeat(256),
            ..profile()
        }
        .endpoint()
        .is_err());
        assert!(Profile {
            password: " p: x ".into(),
            ..profile()
        }
        .endpoint()
        .is_ok());
    }

    #[test]
    fn encrypted_file_round_trips_and_rejects_tampering() {
        let path = std::env::temp_dir().join(format!("dock-ai-{}.dat", std::process::id()));
        let mut routes = Routes::default();
        routes.put(Residential, profile()).unwrap();
        routes.select("openai", LocalDefault).unwrap();
        routes.save_to(&path).unwrap();
        routes.put(Isp, profile()).unwrap();
        routes.select("anthropic", Isp).unwrap();
        routes.save_to(&path).unwrap();
        let loaded = Routes::load_from(&path).unwrap();
        assert!(loaded.profiles[&Residential] == profile());
        assert_eq!(loaded.selected("openai"), LocalDefault);
        assert_eq!(loaded.selected("anthropic"), Isp);
        assert_eq!(loaded.selected("google-gemini"), Residential);
        let mut data = std::fs::read(&path).unwrap();
        for field in ["test-password", "test-user", "proxy.example"] {
            assert!(!data
                .windows(field.len())
                .any(|part| part == field.as_bytes()));
        }
        data[0] ^= 1;
        std::fs::write(&path, data).unwrap();
        assert!(Routes::load_from(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
