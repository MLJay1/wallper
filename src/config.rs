use crate::paths::AppPaths;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const BUILTIN_CATEGORIES: &[(&str, &str)] = &[
    ("wallpapers", "Wallpapers"),
    ("nature", "Nature"),
    ("textures-patterns", "Abstract & Textures"),
    ("minimalism", "Minimal"),
    ("architecture-interior", "Architecture"),
    ("3d-renders", "3D Renders"),
    ("travel", "Travel"),
    ("street-photography", "Street"),
    ("animals", "Animals"),
    ("film", "Film"),
    ("space", "Space"),
    ("dark", "Dark & Moody"),
];

#[derive(Debug, Clone, Serialize)]
pub struct SourceDescriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub supports_categories: bool,
    pub requires_api_key: bool,
}

pub const SOURCES_CATALOG: &[SourceDescriptor] = &[
    SourceDescriptor {
        id: "unsplash",
        name: "Unsplash",
        description: "High-resolution curated photography via official API (free Access Key required).",
        supports_categories: true,
        requires_api_key: true,
    },
    SourceDescriptor {
        id: "wallhaven",
        name: "Wallhaven",
        description: "Community-curated SFW widescreen wallpapers with resolution filtering. No key needed.",
        supports_categories: true,
        requires_api_key: false,
    },
    SourceDescriptor {
        id: "wikimedia",
        name: "Wikimedia Commons",
        description: "Open-license high-resolution landscape, nature, space, and architecture photography. No key needed.",
        supports_categories: true,
        requires_api_key: false,
    },
    SourceDescriptor {
        id: "picsum",
        name: "Picsum (Unsplash Archive)",
        description: "Random curated Unsplash photos sized to your screen. No key needed, but ignores categories & tags.",
        supports_categories: false,
        requires_api_key: false,
    },
    SourceDescriptor {
        id: "bing",
        name: "Bing Daily",
        description: "Editorial 4K daily landscape photography from Bing's recent archive. No key needed, but ignores categories & tags.",
        supports_categories: false,
        requires_api_key: false,
    },
    SourceDescriptor {
        id: "local",
        name: "Local Folder",
        description: "Randomly selects images from a folder on your PC (read-only; files are never deleted). Ignores categories & tags.",
        supports_categories: false,
        requires_api_key: false,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetMode {
    SameForBoth,
    Independent,
    DesktopOnly,
    LockScreenOnly,
}

impl Default for TargetMode {
    fn default() -> Self {
        Self::SameForBoth
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleMode {
    EveryMinutes,
    EveryHours,
    DailyAt,
    Manual,
}

impl Default for ScheduleMode {
    fn default() -> Self {
        Self::EveryHours
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleConfig {
    pub mode: ScheduleMode,
    pub minutes: u32,
    pub hours: u32,
    pub daily_hour: u8,
    pub daily_minute: u8,
    pub change_on_startup: bool,
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            mode: ScheduleMode::EveryHours,
            minutes: 30,
            hours: 1,
            daily_hour: 8,
            daily_minute: 0,
            change_on_startup: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourcesConfig {
    pub unsplash_enabled: bool,
    pub wallhaven_enabled: bool,
    pub wikimedia_enabled: bool,
    pub picsum_enabled: bool,
    pub bing_enabled: bool,
    pub local_enabled: bool,
    pub local_folder: String,
    pub unsplash_api_key: String,
    pub categories: Vec<String>,
    pub custom_tags: Vec<String>,
}

impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            unsplash_enabled: true,
            wallhaven_enabled: true,
            wikimedia_enabled: true,
            picsum_enabled: false,
            bing_enabled: false,
            local_enabled: false,
            local_folder: String::new(),
            unsplash_api_key: String::new(),
            categories: vec![
                "wallpapers".to_string(),
                "nature".to_string(),
                "textures-patterns".to_string(),
            ],
            custom_tags: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveConfig {
    pub auto_save_enabled: bool,
    pub save_folder: String,
    pub min_duration_enabled: bool,
    pub min_duration_minutes: u32,
    pub auto_delete_enabled: bool,
    pub auto_delete_after_days_enabled: bool,
    pub auto_delete_after_days: u32,
    pub auto_delete_max_files_enabled: bool,
    pub auto_delete_max_files: usize,
}

impl Default for SaveConfig {
    fn default() -> Self {
        let default_dir = AppPaths::resolve()
            .map(|p| p.default_save_dir.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "Pictures\\Wallper".to_string());
        Self {
            auto_save_enabled: false,
            save_folder: default_dir,
            min_duration_enabled: true,
            min_duration_minutes: 5,
            auto_delete_enabled: false,
            auto_delete_after_days_enabled: true,
            auto_delete_after_days: 30,
            auto_delete_max_files_enabled: true,
            auto_delete_max_files: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    pub launch_on_startup: bool,
    pub show_tray_icon: bool,
    pub paused: bool,
    pub max_cache_items: usize,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            launch_on_startup: true,
            show_tray_icon: true,
            paused: false,
            max_cache_items: 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub target: TargetMode,
    pub schedule: ScheduleConfig,
    pub sources: SourcesConfig,
    pub save: SaveConfig,
    pub behavior: BehaviorConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            target: TargetMode::default(),
            schedule: ScheduleConfig::default(),
            sources: SourcesConfig::default(),
            save: SaveConfig::default(),
            behavior: BehaviorConfig::default(),
        }
    }
}

impl Config {
    pub fn sanitize(&mut self, paths: &AppPaths) {
        if self.schedule.minutes < 1 {
            self.schedule.minutes = 1;
        }
        if self.schedule.hours < 1 {
            self.schedule.hours = 1;
        }
        if self.schedule.daily_hour > 23 {
            self.schedule.daily_hour = 8;
        }
        if self.schedule.daily_minute > 59 {
            self.schedule.daily_minute = 0;
        }
        if !self.sources.unsplash_enabled
            && !self.sources.wallhaven_enabled
            && !self.sources.wikimedia_enabled
            && !self.sources.picsum_enabled
            && !self.sources.bing_enabled
            && !self.sources.local_enabled
        {
            self.sources.wallhaven_enabled = true;
        }
        self.sources.local_folder = self.sources.local_folder.trim().to_string();
        self.sources.unsplash_api_key = self.sources.unsplash_api_key.trim().to_string();
        self.sources.categories.retain(|c| !c.trim().is_empty());
        self.sources.custom_tags = self
            .sources
            .custom_tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if self.sources.categories.is_empty() && self.sources.custom_tags.is_empty() {
            self.sources.categories.push("wallpapers".to_string());
        }
        if self.save.save_folder.trim().is_empty() {
            self.save.save_folder = paths.default_save_dir.to_string_lossy().into_owned();
        }
        if self.save.auto_delete_after_days < 1 {
            self.save.auto_delete_after_days = 1;
        }
        if self.save.auto_delete_max_files < 1 {
            self.save.auto_delete_max_files = 1;
        }
        if self.behavior.max_cache_items < 2 {
            self.behavior.max_cache_items = 2;
        }
    }

    pub fn load_or_create(paths: &AppPaths) -> Result<(Self, bool)> {
        paths.ensure_dirs()?;
        if paths.config_file.exists() {
            let raw = fs::read_to_string(&paths.config_file)
                .with_context(|| format!("Failed reading {:?}", paths.config_file))?;
            let mut cfg: Config = toml::from_str(&raw).unwrap_or_default();
            cfg.sanitize(paths);
            Ok((cfg, false))
        } else {
            let mut cfg = Config::default();
            cfg.sanitize(paths);
            cfg.save(paths)?;
            Ok((cfg, true))
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        paths.ensure_dirs()?;
        let body = toml::to_string_pretty(self).context("Failed serializing config")?;
        atomic_write(&paths.config_file, body.as_bytes())
    }

    pub fn all_selected_categories(&self) -> Vec<String> {
        let mut all = self.sources.categories.clone();
        all.extend(self.sources.custom_tags.iter().cloned());
        if all.is_empty() {
            all.push("wallpapers".to_string());
        }
        all
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperRecord {
    pub id: String,
    pub provider: String,
    pub category: String,
    pub author: String,
    pub source_url: String,
    pub local_path: String,
    pub displayed_at: DateTime<Utc>,
    #[serde(default)]
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub last_changed_at: Option<DateTime<Utc>>,
    pub current_desktop: Option<WallpaperRecord>,
    pub current_lockscreen: Option<WallpaperRecord>,
    pub recent_ids: Vec<String>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub is_rotating: bool,
}

impl AppState {
    pub const MAX_RECENT_IDS: usize = 120;

    pub fn load(paths: &AppPaths) -> Self {
        if let Ok(raw) = fs::read_to_string(&paths.state_file) {
            if let Ok(mut state) = serde_json::from_str::<AppState>(&raw) {
                state.is_rotating = false;
                return state;
            }
        }
        Self::default()
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        paths.ensure_dirs()?;
        let body = serde_json::to_string_pretty(self).context("Failed serializing state")?;
        atomic_write(&paths.state_file, body.as_bytes())
    }

    pub fn remember_id(&mut self, full_id: String) {
        self.recent_ids.retain(|id| id != &full_id);
        self.recent_ids.push(full_id);
        if self.recent_ids.len() > Self::MAX_RECENT_IDS {
            let drain_count = self.recent_ids.len() - Self::MAX_RECENT_IDS;
            self.recent_ids.drain(0..drain_count);
        }
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).with_context(|| format!("Failed writing {:?}", tmp))?;
    if fs::rename(&tmp, path).is_err() {
        // On Windows rename fails if destination is briefly locked or exists on some filesystems
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path).with_context(|| format!("Failed renaming {:?} to {:?}", tmp, path))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_sanitize() {
        let root = std::env::temp_dir().join("wallper_cfg_test");
        let paths = AppPaths {
            config_dir: root.join("cfg"),
            data_dir: root.join("data"),
            cache_dir: root.join("data").join("cache"),
            default_save_dir: root.join("Pictures").join("Wallper"),
            config_file: root.join("cfg").join("config.toml"),
            state_file: root.join("data").join("state.json"),
            log_file: root.join("data").join("wallper.log"),
        };
        let mut cfg = Config::default();
        cfg.schedule.minutes = 0;
        cfg.schedule.hours = 0;
        cfg.schedule.daily_hour = 99;
        cfg.sources.unsplash_enabled = false;
        cfg.sources.wallhaven_enabled = false;
        cfg.sources.wikimedia_enabled = false;
        cfg.sources.picsum_enabled = false;
        cfg.sources.bing_enabled = false;
        cfg.sources.categories.clear();
        cfg.save.auto_save_enabled = true;
        cfg.save.min_duration_enabled = true;
        cfg.save.min_duration_minutes = 5;
        cfg.sanitize(&paths);

        assert_eq!(cfg.schedule.minutes, 1);
        assert_eq!(cfg.schedule.hours, 1);
        assert_eq!(cfg.schedule.daily_hour, 8);
        assert!(cfg.sources.wallhaven_enabled);
        assert_eq!(cfg.sources.categories, vec!["wallpapers"]);

        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(cfg, parsed);
    }
}
