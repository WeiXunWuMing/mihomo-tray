use crate::overlay::OverlaySettings;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const SETTINGS_SCHEMA: u32 = 1;
pub const AUTOSTART_VALUE: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const AUTOSTART_NAME: &str = "MihomoDock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub theme: ThemeChoice,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub autostart: bool,
    pub auto_discover: bool,
    pub refresh_interval_secs: u64,
    pub discovery_interval_secs: u64,
    pub config_path: Option<String>,
    /// User-owned overlay drafts. These are persisted only in Mihomo Dock's
    /// settings file; planning never applies them to the Mihomo configuration.
    pub overlay: OverlaySettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA,
            theme: ThemeChoice::System,
            start_minimized: false,
            close_to_tray: true,
            autostart: false,
            auto_discover: true,
            refresh_interval_secs: 5,
            discovery_interval_secs: 30,
            config_path: None,
            overlay: OverlaySettings::default(),
        }
    }
}

impl Settings {
    pub fn validated(mut self) -> Self {
        self.schema_version = SETTINGS_SCHEMA;
        self.refresh_interval_secs = self.refresh_interval_secs.clamp(1, 60);
        self.discovery_interval_secs = self.discovery_interval_secs.clamp(10, 300);
        if self
            .config_path
            .as_deref()
            .is_some_and(|path| path.trim().is_empty())
        {
            self.config_path = None;
        }
        self
    }

    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_path.as_deref().map(PathBuf::from)
    }

    pub fn data_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("MihomoDock")
    }

    pub fn path() -> PathBuf {
        Self::data_dir().join("settings.json")
    }

    pub fn load() -> Result<(Self, Option<String>)> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Result<(Self, Option<String>)> {
        if !path.exists() {
            return Ok((Self::default(), None));
        }
        let bytes =
            fs::read(path).with_context(|| format!("无法读取设置文件：{}", path.display()))?;
        let settings: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("设置文件不是有效 JSON：{}", path.display()))?;
        if settings.schema_version > SETTINGS_SCHEMA {
            bail!(
                "设置文件版本 {} 高于此程序支持的版本 {}；为避免覆盖，请先升级程序",
                settings.schema_version,
                SETTINGS_SCHEMA
            );
        }
        let mut warning = None;
        let mut settings = settings.validated();
        if settings.autostart {
            match autostart::status() {
                Ok(true) => {}
                Ok(false) => {
                    settings.autostart = false;
                    warning = Some("检测到开机启动项被移除，已同步为关闭".to_owned());
                }
                Err(error) => {
                    settings.autostart = false;
                    warning = Some(format!("无法确认开机启动状态：{error}"));
                }
            }
        }
        Ok((settings, warning))
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        // Recheck immediately before replacing the file. A long-running older
        // process must not downgrade a settings file written by a newer schema.
        if path.exists() {
            let existing = fs::read(path)
                .with_context(|| format!("无法读取现有设置文件：{}", path.display()))?;
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&existing) {
                if let Some(schema) = value
                    .get("schema_version")
                    .and_then(serde_json::Value::as_u64)
                {
                    if schema > u64::from(SETTINGS_SCHEMA) {
                        bail!(
                            "设置文件版本 {schema} 高于此程序支持的版本 {SETTINGS_SCHEMA}；为避免覆盖，请先升级程序"
                        );
                    }
                }
            }
        }
        let bytes = serde_json::to_vec_pretty(&self.clone().validated())?;
        write_atomic(path, &bytes)
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("无法创建设置目录：{}", parent.display()))?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let result = (|| -> Result<()> {
        let mut file = fs::File::create(&temp)
            .with_context(|| format!("无法创建设置临时文件：{}", temp.display()))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path).with_context(|| format!("无法替换设置文件：{}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

impl ThemeChoice {
    pub fn resolve(self, system_dark: bool) -> egui_theme::Theme {
        match self {
            Self::System if system_dark => egui_theme::Theme::Dark,
            Self::System | Self::Light => egui_theme::Theme::Light,
            Self::Dark => egui_theme::Theme::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }
}

// Kept free of eframe so CLI-only builds do not depend on the GUI stack.
pub mod egui_theme {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Theme {
        Light,
        Dark,
    }
}

pub fn system_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
            .map(|value| value == 0)
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub mod autostart {
    use super::*;

    pub fn canonical_command() -> Result<String> {
        let executable = std::env::current_exe().context("无法获取当前程序路径")?;
        let executable = executable
            .to_str()
            .context("程序路径不是有效 UTF-8，无法设置开机启动")?;
        Ok(format!("\"{executable}\" --minimized"))
    }

    #[cfg(windows)]
    fn registry_key() -> Result<winreg::RegKey> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(AUTOSTART_VALUE)
            .map(|(key, _)| key)
            .context("无法打开开机启动注册表项")
    }

    /// Return `None` when absent, `Some(true)` when the value is ours, and
    /// `Some(false)` when it belongs to someone else. Read/type failures must
    /// never be mistaken for absence, because enabling would then overwrite it.
    #[cfg(windows)]
    fn classify_existing(key: &winreg::RegKey, canonical: &str) -> Result<Option<bool>> {
        use winreg::enums::RegType;
        use winreg::types::FromRegValue;

        let value = match key.get_raw_value(AUTOSTART_NAME) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => {
                return Err(error).context("无法读取开机启动项；未修改，请检查注册表");
            }
        };
        if !matches!(value.vtype, RegType::REG_SZ | RegType::REG_EXPAND_SZ) {
            bail!("开机启动项不是字符串；未覆盖或删除，请手动检查注册表");
        }
        let command =
            String::from_reg_value(&value).context("无法解码开机启动项；未修改，请检查注册表")?;
        Ok(Some(command.trim() == canonical))
    }

    #[cfg(windows)]
    pub fn status() -> Result<bool> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(AUTOSTART_VALUE)
            .context("无法读取开机启动注册表项")?;
        let canonical = canonical_command()?;
        Ok(classify_existing(&key, &canonical)?.unwrap_or(false))
    }

    #[cfg(not(windows))]
    pub fn status() -> Result<bool> {
        bail!("只有 Windows 支持开机启动")
    }

    #[cfg(windows)]
    pub fn set_enabled(enabled: bool) -> Result<()> {
        let canonical = canonical_command()?;
        let key = registry_key()?;
        match classify_existing(&key, &canonical)? {
            None => {
                if enabled {
                    key.set_value(AUTOSTART_NAME, &canonical)
                        .context("无法写入开机启动项")?;
                }
            }
            Some(true) => {
                if !enabled {
                    key.delete_value(AUTOSTART_NAME)
                        .context("无法删除开机启动项")?;
                }
            }
            Some(false) => {
                bail!("开机启动项不属于此程序；未覆盖或删除，请手动检查注册表");
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn set_enabled(_enabled: bool) -> Result<()> {
        bail!("只有 Windows 支持开机启动")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "mihomo-dock-settings-test-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn settings_path(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_file_uses_safe_defaults() {
        let dir = TestDir::new();
        let (settings, warning) = Settings::load_from(&dir.settings_path()).unwrap();
        assert!(!settings.start_minimized);
        assert!(settings.close_to_tray);
        assert!(!settings.autostart);
        assert!(settings.overlay.rules.is_empty());
        assert!(warning.is_none());
    }

    #[test]
    fn legacy_settings_without_overlay_use_empty_drafts() {
        let dir = TestDir::new();
        fs::write(
            dir.settings_path(),
            br#"{"schema_version":1,"theme":"dark","autostart":false}"#,
        )
        .unwrap();
        let (settings, warning) = Settings::load_from(&dir.settings_path()).unwrap();
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert!(settings.overlay.rules.is_empty());
        assert!(warning.is_none());
    }

    #[test]
    fn loading_settings_never_enables_autostart_implicitly() {
        let dir = TestDir::new();
        let settings = Settings {
            autostart: false,
            ..Settings::default()
        };
        settings.save_to(&dir.settings_path()).unwrap();
        let (loaded, warning) = Settings::load_from(&dir.settings_path()).unwrap();
        assert!(!loaded.autostart);
        assert!(warning.is_none());
    }

    #[test]
    fn round_trip_uses_atomic_json_file() {
        let dir = TestDir::new();
        let overlay = crate::overlay::OverlaySettings {
            rules: vec![crate::overlay::OverlayRule {
                service_id: Some("openai".to_owned()),
                domain: String::new(),
                target: crate::overlay::OverlayTarget::Isp,
                enabled: true,
            }],
        };
        let settings = Settings {
            theme: ThemeChoice::Dark,
            refresh_interval_secs: 2,
            config_path: Some(r"D:\mihomo\config.yaml".to_owned()),
            overlay: overlay.clone(),
            ..Settings::default()
        };
        settings.save_to(&dir.settings_path()).unwrap();
        let (loaded, _) = Settings::load_from(&dir.settings_path()).unwrap();
        assert_eq!(loaded.theme, ThemeChoice::Dark);
        assert_eq!(loaded.refresh_interval_secs, 2);
        assert_eq!(loaded.config_path, settings.config_path);
        assert_eq!(loaded.overlay, overlay);
        assert!(!dir.0.join("settings.json.tmp").exists());
    }

    #[test]
    fn clamps_intervals_and_drops_empty_config() {
        let settings = Settings {
            refresh_interval_secs: 0,
            discovery_interval_secs: 9999,
            config_path: Some("  ".to_owned()),
            ..Settings::default()
        }
        .validated();
        assert_eq!(settings.refresh_interval_secs, 1);
        assert_eq!(settings.discovery_interval_secs, 300);
        assert!(settings.config_path.is_none());
    }

    #[test]
    fn rejects_newer_schema_without_overwriting() {
        let dir = TestDir::new();
        let raw = br#"{"schema_version":99,"theme":"dark"}"#;
        fs::write(dir.settings_path(), raw).unwrap();
        assert!(Settings::load_from(&dir.settings_path()).is_err());
        assert_eq!(fs::read(dir.settings_path()).unwrap(), raw);
    }

    #[test]
    fn save_refuses_to_downgrade_newer_schema() {
        let dir = TestDir::new();
        let raw = br#"{"schema_version":2,"theme":"dark","future_field":true}"#;
        fs::write(dir.settings_path(), raw).unwrap();
        assert!(Settings::default().save_to(&dir.settings_path()).is_err());
        assert_eq!(fs::read(dir.settings_path()).unwrap(), raw);
        assert!(!dir.0.join("settings.json.tmp").exists());
    }

    #[test]
    fn resolves_explicit_theme_before_system() {
        assert_eq!(ThemeChoice::System.resolve(false), egui_theme::Theme::Light);
        assert_eq!(ThemeChoice::System.resolve(true), egui_theme::Theme::Dark);
        assert_eq!(ThemeChoice::Light.resolve(true), egui_theme::Theme::Light);
        assert_eq!(ThemeChoice::Dark.resolve(false), egui_theme::Theme::Dark);
    }
}
