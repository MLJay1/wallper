use super::{url_encode, WallpaperCandidate, WallpaperProvider};
use anyhow::{anyhow, Context, Result};
use rand::seq::SliceRandom;
use serde::Deserialize;

const UNSPLASH_TOPIC_SLUGS: &[&str] = &[
    "wallpapers",
    "nature",
    "textures-patterns",
    "architecture-interior",
    "3d-renders",
    "travel",
    "street-photography",
    "animals",
    "film",
];

pub struct UnsplashProvider {
    api_key: String,
}

impl UnsplashProvider {
    pub fn new(api_key: String) -> Self {
        Self { api_key }
    }

    fn is_topic_slug(category: &str) -> bool {
        UNSPLASH_TOPIC_SLUGS.contains(&category)
    }

    fn build_sized_url(raw_or_full: &str, width: u32) -> String {
        let clamped_w = width.clamp(1920, 3840);
        let sep = if raw_or_full.contains('?') { '&' } else { '?' };
        format!("{raw_or_full}{sep}w={clamped_w}&q=88&fm=jpg&fit=max")
    }

    fn select_from_photos(
        photos: Vec<UnsplashPhoto>,
        category: &str,
        width: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let eligible: Vec<UnsplashPhoto> = photos
            .into_iter()
            .filter(|p| {
                // Skip Unsplash+ premium watermarked assets
                if p.plus.unwrap_or(false) || p.premium.unwrap_or(false) {
                    return false;
                }
                // Prefer landscape photos of decent resolution
                let w = p.width.unwrap_or(0);
                let h = p.height.unwrap_or(0);
                if w > 0 && h > 0 && (w <= h || w < 1200) {
                    return false;
                }
                let full_id = format!("unsplash:{}", p.id);
                !exclude_ids.iter().any(|x| x == &full_id)
            })
            .collect();

        if eligible.is_empty() {
            return Err(anyhow!(
                "No eligible landscape non-premium Unsplash photos found for '{category}'"
            ));
        }

        let mut rng = rand::thread_rng();
        let chosen = eligible
            .choose(&mut rng)
            .cloned()
            .ok_or_else(|| anyhow!("Failed selecting Unsplash candidate"))?;

        let base_url = chosen
            .urls
            .raw
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| chosen.urls.full.as_deref().filter(|s| !s.is_empty()))
            .or_else(|| chosen.urls.regular.as_deref().filter(|s| !s.is_empty()))
            .ok_or_else(|| anyhow!("Unsplash photo missing image URL"))?;

        let download_url = Self::build_sized_url(base_url, width);
        let author = chosen
            .user
            .and_then(|u| u.name)
            .unwrap_or_else(|| "Unsplash Photographer".to_string());
        let source_url = chosen
            .links
            .as_ref()
            .and_then(|l| l.html.clone())
            .unwrap_or_else(|| format!("https://unsplash.com/photos/{}", chosen.id));
        let download_track_url = chosen.links.and_then(|l| l.download_location);

        Ok(WallpaperCandidate {
            id: chosen.id,
            provider: "unsplash",
            category: category.to_string(),
            author,
            source_url,
            download_url,
            download_track_url,
            local_existing_path: None,
        })
    }

    fn call_random_endpoint(
        &self,
        agent: &ureq::Agent,
        filter_param: &str,
    ) -> Result<Vec<UnsplashPhoto>> {
        let url = format!(
            "https://api.unsplash.com/photos/random?{filter_param}&orientation=landscape&content_filter=high&count=12"
        );
        let resp = agent
            .get(&url)
            .set("Authorization", &format!("Client-ID {}", self.api_key))
            .set("Accept-Version", "v1")
            .set("Accept", "application/json")
            .call()
            .context("Unsplash official API request failed")?;
        let photos: Vec<UnsplashPhoto> = resp
            .into_json()
            .context("Failed parsing Unsplash official API JSON")?;
        Ok(photos)
    }

    fn fetch_official_api(
        &self,
        agent: &ureq::Agent,
        category: &str,
        width: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let photos = if Self::is_topic_slug(category) {
            let topic_param = format!("topics={}", url_encode(category));
            match self.call_random_endpoint(agent, &topic_param) {
                Ok(list) if !list.is_empty() => list,
                _ => {
                    // Fallback to keyword query if topic slug is unavailable
                    let query_param = format!("query={}", url_encode(&category.replace('-', " ")));
                    self.call_random_endpoint(agent, &query_param)?
                }
            }
        } else {
            let query_param = format!("query={}", url_encode(&category.replace('-', " ")));
            self.call_random_endpoint(agent, &query_param)?
        };

        Self::select_from_photos(photos, category, width, exclude_ids)
    }
}

impl WallpaperProvider for UnsplashProvider {
    fn fetch_random(
        &self,
        agent: &ureq::Agent,
        category: &str,
        width: u32,
        _height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        if self.api_key.trim().is_empty() {
            return Err(anyhow!(
                "Unsplash requires a free API Access Key (add one under Sources → Unsplash)"
            ));
        }
        self.fetch_official_api(agent, category, width, exclude_ids)
    }
}

#[derive(Debug, Clone, Deserialize)]
struct UnsplashPhoto {
    id: String,
    width: Option<u32>,
    height: Option<u32>,
    #[serde(default)]
    plus: Option<bool>,
    #[serde(default)]
    premium: Option<bool>,
    urls: UnsplashUrls,
    user: Option<UnsplashUser>,
    links: Option<UnsplashLinks>,
}

#[derive(Debug, Clone, Deserialize)]
struct UnsplashUrls {
    raw: Option<String>,
    full: Option<String>,
    regular: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct UnsplashUser {
    name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct UnsplashLinks {
    html: Option<String>,
    download_location: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_out_portrait_plus_and_recent_photos() {
        let json = r#"[
            {"id":"p1","width":1000,"height":2000,"plus":false,"urls":{"raw":"https://images.unsplash.com/p1"},"user":{"name":"A"}},
            {"id":"p2","width":4000,"height":2600,"plus":true,"urls":{"raw":"https://images.unsplash.com/p2"},"user":{"name":"B"}},
            {"id":"p3","width":4000,"height":2600,"plus":false,"urls":{"raw":"https://images.unsplash.com/p3"},"user":{"name":"C"}},
            {"id":"p4","width":3840,"height":2160,"plus":false,"urls":{"raw":"https://images.unsplash.com/p4?ixid=1"},"user":{"name":"D"}}
        ]"#;
        let photos: Vec<UnsplashPhoto> = serde_json::from_str(json).unwrap();
        let excluded = vec!["unsplash:p3".to_string()];
        let picked = UnsplashProvider::select_from_photos(photos, "nature", 2560, &excluded).unwrap();
        assert_eq!(picked.id, "p4");
        assert_eq!(picked.author, "D");
        assert!(picked.download_url.contains("&w=2560&q=88&fm=jpg&fit=max"));
    }
}
