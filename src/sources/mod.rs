pub mod bing;
pub mod local;
pub mod picsum;
pub mod unsplash;
pub mod wallhaven;
pub mod wikimedia;

use crate::config::SourcesConfig;
use anyhow::{anyhow, Context, Result};
use rand::seq::SliceRandom;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct WallpaperCandidate {
    pub id: String,
    pub provider: &'static str,
    pub category: String,
    pub author: String,
    pub source_url: String,
    pub download_url: String,
    pub download_track_url: Option<String>,
    pub local_existing_path: Option<PathBuf>,
}

impl WallpaperCandidate {
    pub fn full_id(&self) -> String {
        format!("{}:{}", self.provider, self.id)
    }
}

pub trait WallpaperProvider {
    fn fetch_random(
        &self,
        agent: &ureq::Agent,
        category: &str,
        width: u32,
        height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate>;
}

pub fn build_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(25))
        .timeout_write(Duration::from_secs(10))
        .user_agent("Wallper/0.1 (Windows Desktop Wallpaper Changer)")
        .build()
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderKind {
    Unsplash,
    Wallhaven,
    Wikimedia,
    Picsum,
    Bing,
    Local,
}

impl ProviderKind {
    fn label(self) -> &'static str {
        match self {
            Self::Unsplash => "Unsplash",
            Self::Wallhaven => "Wallhaven",
            Self::Wikimedia => "Wikimedia Commons",
            Self::Picsum => "Picsum",
            Self::Bing => "Bing Daily",
            Self::Local => "Local Folder",
        }
    }
}

fn active_providers(sources_cfg: &SourcesConfig) -> Vec<ProviderKind> {
    let mut list = Vec::new();
    if sources_cfg.unsplash_enabled && !sources_cfg.unsplash_api_key.trim().is_empty() {
        list.push(ProviderKind::Unsplash);
    }
    if sources_cfg.wallhaven_enabled {
        list.push(ProviderKind::Wallhaven);
    }
    if sources_cfg.wikimedia_enabled {
        list.push(ProviderKind::Wikimedia);
    }
    if sources_cfg.picsum_enabled {
        list.push(ProviderKind::Picsum);
    }
    if sources_cfg.bing_enabled {
        list.push(ProviderKind::Bing);
    }
    if sources_cfg.local_enabled && !sources_cfg.local_folder.trim().is_empty() {
        list.push(ProviderKind::Local);
    }
    list
}

pub fn fetch_candidate(
    sources_cfg: &SourcesConfig,
    categories: &[String],
    width: u32,
    height: u32,
    exclude_ids: &[String],
    active_paths: &[&str],
) -> Result<WallpaperCandidate> {
    let mut rng = rand::thread_rng();
    let category = categories
        .choose(&mut rng)
        .map(|s| s.as_str())
        .unwrap_or("wallpapers");

    let mut providers = active_providers(sources_cfg);
    if providers.is_empty() {
        if sources_cfg.unsplash_enabled && sources_cfg.unsplash_api_key.trim().is_empty() {
            return Err(anyhow!(
                "Unsplash needs a free API Access Key — add one under Sources or enable another source."
            ));
        }
        if sources_cfg.local_enabled && sources_cfg.local_folder.trim().is_empty() {
            return Err(anyhow!(
                "Choose a Local Folder path under Sources or enable another source."
            ));
        }
        return Err(anyhow!("No wallpaper sources are enabled."));
    }

    // Randomly shuffle enabled sources so every enabled source gets an equal chance,
    // falling back seamlessly through the remaining enabled sources on failure.
    providers.shuffle(&mut rng);

    let agent = build_http_agent();
    let mut errors = Vec::new();

    for kind in providers {
        let res = match kind {
            ProviderKind::Unsplash => {
                let p = unsplash::UnsplashProvider::new(sources_cfg.unsplash_api_key.clone());
                p.fetch_random(&agent, category, width, height, exclude_ids)
            }
            ProviderKind::Wallhaven => {
                wallhaven::WallhavenProvider.fetch_random(&agent, category, width, height, exclude_ids)
            }
            ProviderKind::Wikimedia => {
                wikimedia::WikimediaProvider.fetch_random(&agent, category, width, height, exclude_ids)
            }
            ProviderKind::Picsum => {
                picsum::PicsumProvider.fetch_random(&agent, category, width, height, exclude_ids)
            }
            ProviderKind::Bing => {
                bing::BingProvider.fetch_random(&agent, category, width, height, exclude_ids)
            }
            ProviderKind::Local => local::pick_local_wallpaper(
                Path::new(&sources_cfg.local_folder),
                exclude_ids,
                active_paths,
            ),
        };

        match res {
            Ok(candidate) => return Ok(candidate),
            Err(e) => {
                crate::log_warn!(
                    "{} fetch failed for category '{category}': {e:#}",
                    kind.label()
                );
                errors.push(format!("{}: {e}", kind.label()));
            }
        }
    }

    Err(anyhow!(
        "All enabled wallpaper sources failed ({})",
        errors.join("; ")
    ))
}

const MAX_IMAGE_BYTES: usize = 30 * 1024 * 1024;

pub fn download_candidate(
    candidate: &WallpaperCandidate,
    cache_dir: &Path,
    unsplash_api_key: &str,
) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    let agent = build_http_agent();

    // Notify download_location per Unsplash official API guidelines
    if let Some(track_url) = &candidate.download_track_url {
        if !unsplash_api_key.is_empty() {
            let _ = agent
                .get(track_url)
                .set("Authorization", &format!("Client-ID {unsplash_api_key}"))
                .call();
        }
    }

    let resp = agent
        .get(&candidate.download_url)
        .call()
        .with_context(|| format!("Failed downloading {}", candidate.download_url))?;

    let mut bytes = Vec::with_capacity(512 * 1024);
    resp.into_reader()
        .take((MAX_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .context("Failed reading image response body")?;

    if bytes.len() < 1024 {
        return Err(anyhow!(
            "Downloaded image is unexpectedly small ({} bytes)",
            bytes.len()
        ));
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(anyhow!(
            "Downloaded image exceeded {} MB limit",
            MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }

    let ext = detect_image_extension(&bytes)
        .ok_or_else(|| anyhow!("Downloaded file is not a valid JPEG or PNG image"))?;

    let safe_id = sanitize_filename(&candidate.id);
    let safe_cat = sanitize_filename(&candidate.category);
    let ts = chrono::Utc::now().timestamp();
    let filename = format!("{}_{}_{}_{}.{}", ts, candidate.provider, safe_id, safe_cat, ext);
    let final_path = cache_dir.join(filename);
    let tmp_path = final_path.with_extension("part");

    {
        let mut f = File::create(&tmp_path)
            .with_context(|| format!("Failed creating temp file {:?}", tmp_path))?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }

    fs::rename(&tmp_path, &final_path)
        .with_context(|| format!("Failed finalizing downloaded image {:?}", final_path))?;

    Ok(final_path)
}

pub fn detect_image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("jpg")
    } else if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else {
        None
    }
}

pub fn sanitize_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "img".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_magic_bytes() {
        assert_eq!(detect_image_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(
            detect_image_extension(b"\x89PNG\r\n\x1a\n\x00\x00"),
            Some("png")
        );
        assert_eq!(detect_image_extension(b"<html>nope</html>"), None);
    }

    #[test]
    fn url_encodes_spaces_and_symbols() {
        assert_eq!(url_encode("dark & moody"), "dark%20%26%20moody");
        assert_eq!(url_encode("textures-patterns"), "textures-patterns");
    }

    #[test]
    fn active_providers_excludes_unsplash_without_key() {
        let mut cfg = SourcesConfig::default();
        cfg.unsplash_enabled = true;
        cfg.unsplash_api_key = String::new();
        cfg.wallhaven_enabled = true;
        cfg.wikimedia_enabled = true;
        cfg.picsum_enabled = false;
        cfg.bing_enabled = false;
        assert_eq!(
            active_providers(&cfg),
            vec![ProviderKind::Wallhaven, ProviderKind::Wikimedia]
        );

        cfg.unsplash_api_key = "demo_key_123".to_string();
        assert_eq!(
            active_providers(&cfg),
            vec![
                ProviderKind::Unsplash,
                ProviderKind::Wallhaven,
                ProviderKind::Wikimedia
            ]
        );
    }
}
