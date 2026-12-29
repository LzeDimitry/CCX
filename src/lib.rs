use std::path::PathBuf;
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .expect("HOME must be absolute")
}
pub mod app;
pub mod art;
pub mod assistant;
pub mod catalog;
pub mod delivery;
pub mod live;
pub mod mobile;
pub mod mobiledata;
pub mod names;
pub mod planner;
pub mod reports;
pub mod session;
pub mod settings;
pub mod vault;
