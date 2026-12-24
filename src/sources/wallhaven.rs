use super::{url_encode, WallpaperCandidate, WallpaperProvider};
use anyhow::{anyhow, Context, Result};
use rand::distributions::Alphanumeric;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::Deserialize;

pub struct WallhavenProvider;

impl WallhavenProvider {
    fn map_category_query(category: &str) -> &str {
        match category {
            "wallpapers" => "",
            "textures-patterns" => "abstract texture",
            "architecture-interior" => "architecture",
            "street-photography" => "street city",
            "3d-renders" => "3d render abstract",
            "minimalism" => "minimalism",
            "dark" => "dark minimal",
            other => other,
        }
    }

    fn select_from_items(
        items: Vec<WallhavenItem>,
        category: &str,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let eligible: Vec<WallhavenItem> = items
            .into_iter()
            .filter(|item| {
                let full_id = format!("wallhaven:{}", item.id);
                !exclude_ids.iter().any(|x| x == &full_id)
            })
            .collect();

        let mut rng = rand::thread_rng();
        let chosen = eligible
            .choose(&mut rng)
            .cloned()
            .ok_or_else(|| anyhow!("No eligible Wallhaven wallpapers found for '{category}'"))?;

        Ok(WallpaperCandidate {
            id: chosen.id,
            provider: "wallhaven",
            category: category.to_string(),
            author: "Wallhaven".to_string(),
            source_url: chosen.url,
            download_url: chosen.path,
            download_track_url: None,
            local_existing_path: None,
        })
    }
}

impl WallpaperProvider for WallhavenProvider {
    fn fetch_random(
        &self,
        agent: &ureq::Agent,
        category: &str,
        width: u32,
        height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let seed: String = rand::thread_rng()
            .sample_iter(&Alphanumeric)
            .take(6)
            .map(char::from)
            .collect();

        let query = Self::map_category_query(category);
        let min_w = width.clamp(1920, 3840);
        let min_h = height.clamp(1080, 2160);

        let mut url = format!(
            "https://wallhaven.cc/api/v1/search?categories=100&purity=100&atleast={min_w}x{min_h}&ratios=16x9,16x10,21x9&sorting=random&seed={seed}"
        );
        if !query.is_empty() {
            url.push_str("&q=");
            url.push_str(&url_encode(query));
        }

        let resp = agent
            .get(&url)
            .set("Accept", "application/json")
            .call()
            .context("Wallhaven API request failed")?;

        let body: WallhavenResponse = resp
            .into_json()
            .context("Failed parsing Wallhaven API JSON")?;

        // If strict resolution returned nothing, retry at 1920x1080
        if body.data.is_empty() && (min_w > 1920 || min_h > 1080) {
            let mut fallback_url = format!(
                "https://wallhaven.cc/api/v1/search?categories=100&purity=100&atleast=1920x1080&ratios=16x9,16x10,21x9&sorting=random&seed={seed}"
            );
            if !query.is_empty() {
                fallback_url.push_str("&q=");
                fallback_url.push_str(&url_encode(query));
            }
            let resp2 = agent
                .get(&fallback_url)
                .set("Accept", "application/json")
                .call()
                .context("Wallhaven fallback API request failed")?;
            let body2: WallhavenResponse = resp2
                .into_json()
                .context("Failed parsing Wallhaven fallback JSON")?;
            return Self::select_from_items(body2.data, category, exclude_ids);
        }

        Self::select_from_items(body.data, category, exclude_ids)
    }
}

#[derive(Debug, Deserialize)]
struct WallhavenResponse {
    data: Vec<WallhavenItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct WallhavenItem {
    id: String,
    url: String,
    path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wallhaven_payload_and_excludes_recent() {
        let json = r#"{
            "data": [
                {"id": "abc123", "url": "https://wallhaven.cc/w/abc123", "path": "https://w.wallhaven.cc/full/ab/wallhaven-abc123.jpg"},
                {"id": "xyz789", "url": "https://wallhaven.cc/w/xyz789", "path": "https://w.wallhaven.cc/full/xy/wallhaven-xyz789.png"}
            ]
        }"#;
        let parsed: WallhavenResponse = serde_json::from_str(json).unwrap();
        let picked = WallhavenProvider::select_from_items(
            parsed.data,
            "nature",
            &["wallhaven:abc123".to_string()],
        )
        .unwrap();
        assert_eq!(picked.id, "xyz789");
        assert!(picked.download_url.ends_with(".png"));
    }
}
