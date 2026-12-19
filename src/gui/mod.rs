//! Native Windows tray application and compact status panel.

mod ai;
mod app;
mod chart;
mod design;
mod routing;
mod single_instance;
mod tray;
mod worker;
pub(crate) use ai::geosite::GeoSite;
pub(crate) use ai::mrs::Set as RuleSet;
pub use ai::system::wait_for_pac_owner;

pub use app::run;
pub use single_instance::InstanceLock;
pub use tray::{Action, TrayController};
