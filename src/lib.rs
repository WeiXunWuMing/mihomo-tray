pub mod config;
pub mod discovery;
pub mod endpoint;
pub mod listeners;
pub mod mihomo_api;
pub mod overlay;
pub mod panic_output;
pub mod presets;
pub mod routing;
pub mod settings;
pub mod system_proxy;
pub mod traffic;
pub mod vpn;

#[cfg(all(windows, feature = "gui"))]
pub mod gui;
