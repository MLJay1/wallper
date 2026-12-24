use anyhow::Result;
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub mod windows;

pub trait Platform {
    fn enable_dpi_awareness(&self);
    fn preferred_resolution(&self) -> (u32, u32);
    fn set_desktop_wallpaper(&self, path: &Path) -> Result<()>;
    fn set_lockscreen_wallpaper(&self, path: &Path) -> Result<()>;
    fn set_launch_on_startup(&self, enabled: bool) -> Result<()>;
    fn pick_folder(&self, initial_dir: Option<&Path>) -> Result<Option<PathBuf>>;
    fn open_in_shell(&self, target: &str) -> Result<()>;
}

#[cfg(windows)]
pub fn current_platform() -> windows::WindowsPlatform {
    windows::WindowsPlatform
}
