use crate::config::{AppState, Config, SaveConfig, TargetMode, WallpaperRecord};
use crate::ipc::PrunePreview;
use crate::paths::AppPaths;
use crate::platform::{current_platform, Platform};
use crate::sources::{download_candidate, fetch_candidate, sanitize_filename, WallpaperCandidate};
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const RETENTION_COOLDOWN_SECS: u64 = 30;

pub struct AppCore {
    pub paths: AppPaths,
    pub config: Mutex<Config>,
    pub state: Mutex<AppState>,
    rotate_lock: Mutex<()>,
    retention_cooldown_until: Mutex<Option<Instant>>,
}

impl AppCore {
    pub fn new(paths: AppPaths, config: Config, state: AppState) -> Arc<Self> {
        Arc::new(Self {
            paths,
            config: Mutex::new(config),
            state: Mutex::new(state),
            rotate_lock: Mutex::new(()),
            retention_cooldown_until: Mutex::new(None),
        })
    }

    pub fn config_snapshot(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn state_snapshot(&self) -> AppState {
        self.state.lock().unwrap().clone()
    }

    pub fn update_config(&self, mut new_cfg: Config) -> Result<(Config, bool, bool)> {
        new_cfg.sanitize(&self.paths);
        let (tray_changed, startup_changed, retention_changed) = {
            let old = self.config.lock().unwrap();
            let ret_changed = old.save.auto_delete_enabled != new_cfg.save.auto_delete_enabled
                || old.save.auto_delete_after_days_enabled
                    != new_cfg.save.auto_delete_after_days_enabled
                || old.save.auto_delete_after_days != new_cfg.save.auto_delete_after_days
                || old.save.auto_delete_max_files_enabled
                    != new_cfg.save.auto_delete_max_files_enabled
                || old.save.auto_delete_max_files != new_cfg.save.auto_delete_max_files
                || old.save.save_folder != new_cfg.save.save_folder;
            (
                old.behavior.show_tray_icon != new_cfg.behavior.show_tray_icon,
                old.behavior.launch_on_startup != new_cfg.behavior.launch_on_startup,
                ret_changed,
            )
        };

        if startup_changed {
            let platform = current_platform();
            if let Err(e) = platform.set_launch_on_startup(new_cfg.behavior.launch_on_startup) {
                crate::log_warn!("Failed updating Windows startup entry: {e:#}");
            }
        }

        new_cfg.save(&self.paths)?;
        {
            let mut guard = self.config.lock().unwrap();
            *guard = new_cfg.clone();
        }

        // Start a safety cooldown whenever auto-delete settings change so accidental edits never wipe files immediately
        if retention_changed {
            let mut cd = self.retention_cooldown_until.lock().unwrap();
            if new_cfg.save.auto_delete_enabled {
                *cd = Some(Instant::now() + Duration::from_secs(RETENTION_COOLDOWN_SECS));
            } else {
                *cd = None;
            }
        }

        Ok((new_cfg, tray_changed, startup_changed))
    }

    pub fn prune_cooldown_remaining(&self) -> Option<Duration> {
        let mut cd = self.retention_cooldown_until.lock().unwrap();
        if let Some(deadline) = *cd {
            let now = Instant::now();
            if now < deadline {
                return Some(deadline - now);
            }
            *cd = None;
        }
        None
    }

    pub fn toggle_pause(&self) -> Result<bool> {
        let mut cfg = self.config_snapshot();
        cfg.behavior.paused = !cfg.behavior.paused;
        cfg.save(&self.paths)?;
        {
            let mut guard = self.config.lock().unwrap();
            *guard = cfg.clone();
        }
        Ok(cfg.behavior.paused)
    }

    pub fn rotate_now(&self) -> Result<()> {
        let _guard = self.rotate_lock.lock().unwrap();
        let cfg = self.config_snapshot();
        let categories = cfg.all_selected_categories();
        let platform = current_platform();
        let (screen_w, screen_h) = platform.preferred_resolution();

        {
            let mut st = self.state.lock().unwrap();
            st.is_rotating = true;
            st.last_error = None;
        }

        let outcome = self.perform_rotation(&cfg, &categories, screen_w, screen_h, &platform);

        {
            let mut st = self.state.lock().unwrap();
            st.is_rotating = false;
            if let Err(ref err) = outcome {
                st.last_error = Some(format!("{err}"));
                crate::log_error!("Rotation failed: {err:#}");
            }
            let _ = st.save(&self.paths);
        }

        outcome
    }

    fn perform_rotation(
        &self,
        cfg: &Config,
        categories: &[String],
        screen_w: u32,
        screen_h: u32,
        platform: &impl Platform,
    ) -> Result<()> {
        let (mut exclude_ids, active_paths_owned) = {
            let st = self.state.lock().unwrap();
            let mut active = Vec::new();
            if let Some(ref d) = st.current_desktop {
                active.push(d.local_path.clone());
            }
            if let Some(ref l) = st.current_lockscreen {
                active.push(l.local_path.clone());
            }
            (st.recent_ids.clone(), active)
        };
        let active_refs: Vec<&str> = active_paths_owned.iter().map(|s| s.as_str()).collect();

        let fetch_and_download = |exclude: &mut Vec<String>| -> Result<(WallpaperCandidate, PathBuf)> {
            let candidate = fetch_candidate(
                &cfg.sources,
                categories,
                screen_w,
                screen_h,
                exclude,
                &active_refs,
            )?;
            let path = if let Some(ref existing) = candidate.local_existing_path {
                existing.clone()
            } else {
                download_candidate(
                    &candidate,
                    &self.paths.cache_dir,
                    &cfg.sources.unsplash_api_key,
                )?
            };
            exclude.push(candidate.full_id());
            Ok((candidate, path))
        };

        let now = Utc::now();
        let mut partial_warning: Option<String> = None;

        match cfg.target {
            TargetMode::SameForBoth => {
                let (cand, path) = fetch_and_download(&mut exclude_ids)?;
                platform
                    .set_desktop_wallpaper(&path)
                    .context("Failed setting desktop wallpaper")?;
                if let Err(e) = platform.set_lockscreen_wallpaper(&path) {
                    crate::log_warn!("Lock screen update warning: {e:#}");
                    partial_warning = Some(format!("Desktop updated, lock screen warning: {e}"));
                }

                let mut rec = make_record(&cand, &path, now);
                if should_save_immediately(cfg) && rec.provider != "local" {
                    let _ = save_record_to_folder(&mut rec, Path::new(&cfg.save.save_folder));
                }

                let mut st = self.state.lock().unwrap();
                st.remember_id(cand.full_id());
                st.current_desktop = Some(rec.clone());
                st.current_lockscreen = Some(rec);
                st.last_changed_at = Some(now);
                st.last_error = partial_warning;
            }
            TargetMode::Independent => {
                let (desk_cand, desk_path) = fetch_and_download(&mut exclude_ids)?;
                let (lock_cand, lock_path) = fetch_and_download(&mut exclude_ids)?;

                platform
                    .set_desktop_wallpaper(&desk_path)
                    .context("Failed setting desktop wallpaper")?;
                if let Err(e) = platform.set_lockscreen_wallpaper(&lock_path) {
                    crate::log_warn!("Lock screen update warning: {e:#}");
                    partial_warning = Some(format!("Desktop updated, lock screen warning: {e}"));
                }

                let mut desk_rec = make_record(&desk_cand, &desk_path, now);
                let mut lock_rec = make_record(&lock_cand, &lock_path, now);
                if should_save_immediately(cfg) {
                    let save_dir = Path::new(&cfg.save.save_folder);
                    if desk_rec.provider != "local" {
                        let _ = save_record_to_folder(&mut desk_rec, save_dir);
                    }
                    if lock_rec.provider != "local" {
                        let _ = save_record_to_folder(&mut lock_rec, save_dir);
                    }
                }

                let mut st = self.state.lock().unwrap();
                st.remember_id(desk_cand.full_id());
                st.remember_id(lock_cand.full_id());
                st.current_desktop = Some(desk_rec);
                st.current_lockscreen = Some(lock_rec);
                st.last_changed_at = Some(now);
                st.last_error = partial_warning;
            }
            TargetMode::DesktopOnly => {
                let (cand, path) = fetch_and_download(&mut exclude_ids)?;
                platform
                    .set_desktop_wallpaper(&path)
                    .context("Failed setting desktop wallpaper")?;

                let mut rec = make_record(&cand, &path, now);
                if should_save_immediately(cfg) && rec.provider != "local" {
                    let _ = save_record_to_folder(&mut rec, Path::new(&cfg.save.save_folder));
                }

                let mut st = self.state.lock().unwrap();
                st.remember_id(cand.full_id());
                st.current_desktop = Some(rec);
                st.last_changed_at = Some(now);
                st.last_error = None;
            }
            TargetMode::LockScreenOnly => {
                let (cand, path) = fetch_and_download(&mut exclude_ids)?;
                platform
                    .set_lockscreen_wallpaper(&path)
                    .context("Failed setting lock screen wallpaper")?;

                let mut rec = make_record(&cand, &path, now);
                if should_save_immediately(cfg) && rec.provider != "local" {
                    let _ = save_record_to_folder(&mut rec, Path::new(&cfg.save.save_folder));
                }

                let mut st = self.state.lock().unwrap();
                st.remember_id(cand.full_id());
                st.current_lockscreen = Some(rec);
                st.last_changed_at = Some(now);
                st.last_error = None;
            }
        }

        self.prune_cache(cfg.behavior.max_cache_items);
        let _ = self.prune_saved_folder();
        crate::log_info!("Wallpaper rotated successfully ({:?})", cfg.target);
        Ok(())
    }

    pub fn save_current_now(&self) -> Result<Vec<String>> {
        let cfg = self.config_snapshot();
        let save_dir = PathBuf::from(&cfg.save.save_folder);
        let mut saved = Vec::new();
        let mut st = self.state.lock().unwrap();

        let desktop_local = st.current_desktop.as_ref().map(|r| r.local_path.clone());

        if let Some(ref mut desk) = st.current_desktop {
            let dest = save_record_to_folder(desk, &save_dir)?;
            saved.push(dest.to_string_lossy().into_owned());
        }

        if let Some(ref mut lock) = st.current_lockscreen {
            let same_as_desktop = desktop_local
                .as_deref()
                .map(|p| p == lock.local_path)
                .unwrap_or(false);
            if same_as_desktop {
                if let Some(first) = saved.first() {
                    lock.saved_path = Some(first.clone());
                }
            } else {
                let dest = save_record_to_folder(lock, &save_dir)?;
                saved.push(dest.to_string_lossy().into_owned());
            }
        }

        if saved.is_empty() {
            return Err(anyhow!("No active wallpaper to save yet"));
        }

        let _ = st.save(&self.paths);
        drop(st);
        let _ = self.prune_saved_folder();
        Ok(saved)
    }

    /// Checks whether active wallpapers have met the auto-save active-duration threshold.
    /// Returns the remaining duration until the next pending auto-save, if any.
    pub fn process_pending_autosave(&self) -> Option<Duration> {
        let cfg = self.config_snapshot();
        if !cfg.save.auto_save_enabled {
            return None;
        }

        let required_secs: i64 = if cfg.save.min_duration_enabled {
            (cfg.save.min_duration_minutes as i64) * 60
        } else {
            0
        };

        let save_dir = PathBuf::from(&cfg.save.save_folder);
        let now = Utc::now();
        let mut st = self.state.lock().unwrap();
        let mut changed = false;
        let mut next_wait: Option<Duration> = None;

        let desktop_path = st.current_desktop.as_ref().map(|r| r.local_path.clone());
        let mut desktop_saved_path: Option<String> = None;

        if let Some(ref mut desk) = st.current_desktop {
            if desk.provider != "local"
                && desk.saved_path.is_none()
                && Path::new(&desk.local_path).exists()
            {
                let elapsed = now.signed_duration_since(desk.displayed_at).num_seconds();
                if elapsed >= required_secs {
                    match save_record_to_folder(desk, &save_dir) {
                        Ok(dest) => {
                            crate::log_info!("Auto-saved desktop wallpaper to {:?}", dest);
                            desktop_saved_path = Some(dest.to_string_lossy().into_owned());
                            changed = true;
                        }
                        Err(e) => {
                            crate::log_warn!("Auto-save failed for desktop wallpaper: {e:#}");
                        }
                    }
                } else {
                    let rem = Duration::from_secs((required_secs - elapsed).max(1) as u64);
                    next_wait = Some(next_wait.map_or(rem, |prev| prev.min(rem)));
                }
            }
        }

        if let Some(ref mut lock) = st.current_lockscreen {
            let same_as_desktop = desktop_path
                .as_deref()
                .map(|p| p == lock.local_path)
                .unwrap_or(false);

            if same_as_desktop {
                if let Some(ref saved) = desktop_saved_path {
                    lock.saved_path = Some(saved.clone());
                    changed = true;
                }
            } else if lock.provider != "local"
                && lock.saved_path.is_none()
                && Path::new(&lock.local_path).exists()
            {
                let elapsed = now.signed_duration_since(lock.displayed_at).num_seconds();
                if elapsed >= required_secs {
                    match save_record_to_folder(lock, &save_dir) {
                        Ok(dest) => {
                            crate::log_info!("Auto-saved lock screen wallpaper to {:?}", dest);
                            changed = true;
                        }
                        Err(e) => {
                            crate::log_warn!("Auto-save failed for lock screen wallpaper: {e:#}");
                        }
                    }
                } else {
                    let rem = Duration::from_secs((required_secs - elapsed).max(1) as u64);
                    next_wait = Some(next_wait.map_or(rem, |prev| prev.min(rem)));
                }
            }
        }

        if changed {
            let _ = st.save(&self.paths);
        }
        drop(st);
        if changed {
            let _ = self.prune_saved_folder();
        }

        next_wait
    }

    pub fn next_autosave_in_secs(&self) -> Option<u64> {
        let cfg = self.config_snapshot();
        if !cfg.save.auto_save_enabled {
            return None;
        }
        let required_secs: i64 = if cfg.save.min_duration_enabled {
            (cfg.save.min_duration_minutes as i64) * 60
        } else {
            0
        };
        let now = Utc::now();
        let st = self.state.lock().unwrap();
        let mut soonest: Option<u64> = None;

        for rec in [&st.current_desktop, &st.current_lockscreen]
            .into_iter()
            .flatten()
        {
            if rec.provider != "local" && rec.saved_path.is_none() {
                let elapsed = now.signed_duration_since(rec.displayed_at).num_seconds();
                let rem = (required_secs - elapsed).max(0) as u64;
                soonest = Some(soonest.map_or(rem, |prev| prev.min(rem)));
            }
        }

        soonest
    }

    fn prune_cache(&self, max_items: usize) {
        let (keep_desk, keep_lock) = {
            let st = self.state.lock().unwrap();
            (
                st.current_desktop.as_ref().map(|r| PathBuf::from(&r.local_path)),
                st.current_lockscreen.as_ref().map(|r| PathBuf::from(&r.local_path)),
            )
        };

        let Ok(entries) = fs::read_dir(&self.paths.cache_dir) else {
            return;
        };

        let mut files: Vec<(PathBuf, std::time::SystemTime)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .map(|p| {
                let modified = fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                (p, modified)
            })
            .collect();

        files.sort_by(|a, b| b.1.cmp(&a.1));

        for (idx, (path, _)) in files.into_iter().enumerate() {
            if idx < max_items {
                continue;
            }
            if keep_desk.as_deref() == Some(path.as_path())
                || keep_lock.as_deref() == Some(path.as_path())
            {
                continue;
            }
            let _ = fs::remove_file(path);
        }
    }

    /// Dry-run preview of what `prune_saved_folder` would delete for a draft `SaveConfig`.
    pub fn preview_prune(&self, save_cfg: &SaveConfig) -> PrunePreview {
        let cfg = self.config_snapshot();
        let (to_delete, total_files, blocked) =
            self.compute_prune_plan(save_cfg, &cfg.sources.local_folder);
        PrunePreview {
            total_files,
            would_delete: to_delete.len(),
            blocked_by_local_overlap: blocked,
        }
    }

    /// Auto-deletes the oldest saved wallpapers in `save_folder` according to age and/or max-file limits.
    /// Respects a safety cooldown after retention settings change and is guaranteed NEVER to delete
    /// any file inside the user's configured `local_folder`.
    /// Returns `Some(Duration)` if still waiting for the safety cooldown to expire.
    pub fn prune_saved_folder(&self) -> Option<Duration> {
        let cfg = self.config_snapshot();
        if !cfg.save.auto_delete_enabled {
            return None;
        }
        if !cfg.save.auto_delete_after_days_enabled && !cfg.save.auto_delete_max_files_enabled {
            return None;
        }

        if let Some(remaining) = self.prune_cooldown_remaining() {
            return Some(remaining);
        }

        let (to_delete, _total, _blocked) =
            self.compute_prune_plan(&cfg.save, &cfg.sources.local_folder);

        for path in to_delete {
            if fs::remove_file(&path).is_ok() {
                crate::log_info!("Auto-deleted saved wallpaper {:?}", path);
            }
        }
        None
    }

    fn compute_prune_plan(
        &self,
        save_cfg: &SaveConfig,
        local_folder: &str,
    ) -> (Vec<PathBuf>, usize, bool) {
        let save_dir = PathBuf::from(&save_cfg.save_folder);
        if !save_dir.exists() || !save_dir.is_dir() {
            return (Vec::new(), 0, false);
        }

        let total_in_dir = fs::read_dir(&save_dir)
            .ok()
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && is_saved_image_file(p))
                    .count()
            })
            .unwrap_or(0);

        if !save_cfg.auto_delete_enabled
            || (!save_cfg.auto_delete_after_days_enabled && !save_cfg.auto_delete_max_files_enabled)
        {
            return (Vec::new(), total_in_dir, false);
        }

        let protected_local_dir = if !local_folder.trim().is_empty() {
            fs::canonicalize(local_folder).ok()
        } else {
            None
        };

        // Never delete files if save_folder itself is inside or identical to local_folder
        if let (Some(ref local_canon), Ok(save_canon)) =
            (&protected_local_dir, fs::canonicalize(&save_dir))
        {
            if save_canon.starts_with(local_canon) {
                return (Vec::new(), total_in_dir, true);
            }
        }

        let protected_active: Vec<PathBuf> = {
            let st = self.state.lock().unwrap();
            let mut list = Vec::new();
            for rec in [&st.current_desktop, &st.current_lockscreen]
                .into_iter()
                .flatten()
            {
                if let Ok(c) = fs::canonicalize(&rec.local_path) {
                    list.push(c);
                }
                if let Some(ref sp) = rec.saved_path {
                    if let Ok(c) = fs::canonicalize(sp) {
                        list.push(c);
                    }
                }
            }
            list
        };

        let Ok(entries) = fs::read_dir(&save_dir) else {
            return (Vec::new(), total_in_dir, false);
        };

        let mut files: Vec<(PathBuf, std::time::SystemTime)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && is_saved_image_file(p))
            .filter(|p| {
                if let Ok(canon) = fs::canonicalize(p) {
                    if let Some(ref local_canon) = protected_local_dir {
                        if canon.starts_with(local_canon) {
                            return false;
                        }
                    }
                    if protected_active.iter().any(|a| a == &canon) {
                        return false;
                    }
                }
                true
            })
            .map(|p| {
                let ts = fs::metadata(&p)
                    .and_then(|m| m.modified().or_else(|_| m.created()))
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                (p, ts)
            })
            .collect();

        // Sort oldest first
        files.sort_by(|a, b| a.1.cmp(&b.1));

        let now_sys = std::time::SystemTime::now();
        let mut to_delete: Vec<PathBuf> = Vec::new();
        let mut remaining: Vec<(PathBuf, std::time::SystemTime)> = Vec::with_capacity(files.len());

        // Rule 1: Delete files older than `auto_delete_after_days`
        if save_cfg.auto_delete_after_days_enabled {
            let max_age =
                Duration::from_secs(save_cfg.auto_delete_after_days.max(1) as u64 * 86_400);
            for (path, ts) in files {
                let is_expired = now_sys
                    .duration_since(ts)
                    .map(|age| age >= max_age)
                    .unwrap_or(false);
                if is_expired {
                    to_delete.push(path);
                } else {
                    remaining.push((path, ts));
                }
            }
        } else {
            remaining = files;
        }

        // Rule 2: Delete oldest files above `auto_delete_max_files`
        if save_cfg.auto_delete_max_files_enabled {
            let max_allowed = save_cfg.auto_delete_max_files.max(1);
            let remaining_total = total_in_dir.saturating_sub(to_delete.len());
            if remaining_total > max_allowed {
                let extra_to_delete = remaining_total - max_allowed;
                for (path, _) in remaining.into_iter().take(extra_to_delete) {
                    to_delete.push(path);
                }
            }
        }

        (to_delete, total_in_dir, false)
    }
}

fn is_saved_image_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png")
}

fn should_save_immediately(cfg: &Config) -> bool {
    cfg.save.auto_save_enabled
        && (!cfg.save.min_duration_enabled || cfg.save.min_duration_minutes == 0)
}

fn make_record(
    cand: &WallpaperCandidate,
    path: &Path,
    now: chrono::DateTime<Utc>,
) -> WallpaperRecord {
    WallpaperRecord {
        id: cand.id.clone(),
        provider: cand.provider.to_string(),
        category: cand.category.clone(),
        author: cand.author.clone(),
        source_url: cand.source_url.clone(),
        local_path: path.to_string_lossy().into_owned(),
        displayed_at: now,
        saved_path: None,
    }
}

pub fn save_record_to_folder(record: &mut WallpaperRecord, save_dir: &Path) -> Result<PathBuf> {
    let src = Path::new(&record.local_path);
    if !src.exists() {
        return Err(anyhow!("Cached wallpaper file no longer exists: {:?}", src));
    }

    fs::create_dir_all(save_dir)
        .with_context(|| format!("Failed creating save folder {:?}", save_dir))?;

    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("jpg");
    let safe_id = sanitize_filename(&record.id);
    let safe_cat = sanitize_filename(&record.category);
    let filename = format!("{}_{}_{}.{}", record.provider, safe_id, safe_cat, ext);
    let dest = save_dir.join(filename);

    if !dest.exists() {
        fs::copy(src, &dest)
            .with_context(|| format!("Failed copying {:?} to {:?}", src, dest))?;
    }

    record.saved_path = Some(dest.to_string_lossy().into_owned());
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    fn test_paths(tag: &str) -> AppPaths {
        let root = std::env::temp_dir().join(format!(
            "wallper_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("cfg"),
            data_dir: root.join("data"),
            cache_dir: root.join("data").join("cache"),
            default_save_dir: root.join("saved"),
            config_file: root.join("cfg").join("config.toml"),
            state_file: root.join("data").join("state.json"),
            log_file: root.join("data").join("wallper.log"),
        };
        paths.ensure_dirs().unwrap();
        paths
    }

    #[test]
    fn delayed_autosave_waits_until_min_duration_elapsed() {
        let paths = test_paths("autosave");
        let cached_img = paths.cache_dir.join("sample.jpg");
        fs::write(&cached_img, b"\xFF\xD8\xFF\xE0fakejpeg").unwrap();

        let mut cfg = Config::default();
        cfg.save.auto_save_enabled = true;
        cfg.save.save_folder = paths.default_save_dir.to_string_lossy().into_owned();
        cfg.save.min_duration_enabled = true;
        cfg.save.min_duration_minutes = 5;

        let mut st = AppState::default();
        st.current_desktop = Some(WallpaperRecord {
            id: "abc123".into(),
            provider: "unsplash".into(),
            category: "nature".into(),
            author: "Tester".into(),
            source_url: "https://unsplash.com/photos/abc123".into(),
            local_path: cached_img.to_string_lossy().into_owned(),
            displayed_at: Utc::now() - ChronoDuration::minutes(2),
            saved_path: None,
        });

        let core = AppCore::new(paths.clone(), cfg, st);

        // Only 2 minutes active -> should NOT save yet, should return ~3 min remaining
        let rem = core.process_pending_autosave().expect("expected pending wait");
        assert!(rem.as_secs() >= 170 && rem.as_secs() <= 190);
        assert!(core.state_snapshot().current_desktop.unwrap().saved_path.is_none());

        // Move displayed_at to 6 minutes ago -> should now permanently save!
        {
            let mut guard = core.state.lock().unwrap();
            guard.current_desktop.as_mut().unwrap().displayed_at =
                Utc::now() - ChronoDuration::minutes(6);
        }
        let rem2 = core.process_pending_autosave();
        assert!(rem2.is_none());
        let saved_path = core
            .state_snapshot()
            .current_desktop
            .unwrap()
            .saved_path
            .expect("expected wallpaper to be auto-saved");
        assert!(Path::new(&saved_path).exists());

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn auto_delete_enforces_max_files_and_never_touches_local_folder() {
        let paths = test_paths("autodelete");
        fs::create_dir_all(&paths.default_save_dir).unwrap();

        // Create 4 saved images with staggered mtimes (f1 oldest -> f4 newest)
        for i in 1..=4 {
            let p = paths.default_save_dir.join(format!("wall_{i}.jpg"));
            fs::write(&p, b"\xFF\xD8\xFF\xE0data").unwrap();
            std::thread::sleep(Duration::from_millis(25));
        }

        let mut cfg = Config::default();
        cfg.save.save_folder = paths.default_save_dir.to_string_lossy().into_owned();
        cfg.save.auto_delete_enabled = true;
        cfg.save.auto_delete_after_days_enabled = false;
        cfg.save.auto_delete_max_files_enabled = true;
        cfg.save.auto_delete_max_files = 2;

        // First: point local_folder to the SAME directory -> safety guard must delete NOTHING!
        cfg.sources.local_enabled = true;
        cfg.sources.local_folder = paths.default_save_dir.to_string_lossy().into_owned();
        let core_protected = AppCore::new(paths.clone(), cfg.clone(), AppState::default());
        core_protected.prune_saved_folder();
        let count_protected = fs::read_dir(&paths.default_save_dir).unwrap().count();
        assert_eq!(count_protected, 4, "Must never delete from local_folder!");

        // Second: point local_folder elsewhere -> oldest 2 deleted, newest 2 remain!
        cfg.sources.local_folder = paths.data_dir.join("separate_local").to_string_lossy().into_owned();
        let core = AppCore::new(paths.clone(), cfg, AppState::default());
        core.prune_saved_folder();

        assert!(!paths.default_save_dir.join("wall_1.jpg").exists());
        assert!(!paths.default_save_dir.join("wall_2.jpg").exists());
        assert!(paths.default_save_dir.join("wall_3.jpg").exists());
        assert!(paths.default_save_dir.join("wall_4.jpg").exists());

        // Third: updating max_files via update_config triggers the safety cooldown,
        // preventing immediate deletion while user might still be editing!
        let mut tighter = core.config_snapshot();
        tighter.save.auto_delete_max_files = 1;
        core.update_config(tighter).unwrap();

        let cooldown = core.prune_saved_folder();
        assert!(cooldown.is_some(), "Expected safety cooldown after retention edit");
        assert!(
            paths.default_save_dir.join("wall_3.jpg").exists(),
            "Cooldown must protect files from immediate deletion"
        );

        // Preview still accurately reports 1 file would be deleted once cooldown finishes
        let preview = core.preview_prune(&core.config_snapshot().save);
        assert_eq!(preview.total_files, 2);
        assert_eq!(preview.would_delete, 1);

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }
}
