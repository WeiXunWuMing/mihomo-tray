//! Native Windows tray application and compact status panel.

mod ai;
mod app;
mod chart;
mod design;
mod routing;
mod single_instance;
mod tray;
mod worker;

pub use app::run;
pub use single_instance::InstanceLock;
pub use tray::{Action, TrayController};
