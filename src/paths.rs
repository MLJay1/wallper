use anyhow::Result;
use directories::{BaseDirs, UserDirs};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub default_save_dir: PathBuf,
    pub config_file: PathBuf,
    pub state_file: PathBuf,
    pub log_file: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let (config_base, data_base) = if let Some(base) = BaseDirs::new() {
            (
                base.config_dir().to_path_buf(),
                base.data_local_dir().to_path_buf(),
            )
        } else {
            let fallback_root = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming")))
                .unwrap_or_else(std::env::temp_dir);
            let local_root = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| fallback_root.clone());
            (fallback_root, local_root)
        };

        let config_dir = config_base.join("wallper");
        let data_dir = data_base.join("wallper");
        let cache_dir = data_dir.join("cache");

        let default_save_dir = UserDirs::new()
            .and_then(|u| u.picture_dir().map(|p| p.join("Wallper")))
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|p| PathBuf::from(p).join("Pictures").join("Wallper"))
            })
            .unwrap_or_else(|| data_dir.join("saved"));

        let config_file = config_dir.join("config.toml");
        let state_file = data_dir.join("state.json");
        let log_file = data_dir.join("wallper.log");

        Ok(Self {
            config_dir,
            data_dir,
            cache_dir,
            default_save_dir,
            config_file,
            state_file,
            log_file,
        })
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.config_dir)?;
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.cache_dir)?;
        Ok(())
    }
}
