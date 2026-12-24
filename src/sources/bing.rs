use super::{WallpaperCandidate, WallpaperProvider};
use anyhow::{anyhow, Result};
use rand::seq::SliceRandom;
use serde::Deserialize;

pub struct BingProvider;

impl BingProvider {
    fn extract_author(copyright: &str) -> String {
        if let Some(start) = copyright.rfind('(') {
            let inside = copyright[start + 1..].trim_end_matches(')').trim();
            if !inside.is_empty() {
                return inside.to_string();
            }
        }
        if copyright.trim().is_empty() {
            "Bing Daily".to_string()
        } else {
            copyright.chars().take(60).collect()
        }
    }

    fn select_from_images(
        images: Vec<BingImage>,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let eligible: Vec<BingImage> = images
            .into_iter()
            .filter(|img| {
                if img.urlbase.is_empty() {
                    return false;
                }
                let full_id = format!("bing:{}", img.startdate);
                !exclude_ids.iter().any(|x| x == &full_id)
            })
            .collect();

        let mut rng = rand::thread_rng();
        let chosen = eligible
            .choose(&mut rng)
            .cloned()
            .ok_or_else(|| anyhow!("No unseen Bing Daily wallpapers left in recent archive"))?;

        let download_url = format!("https://www.bing.com{}_UHD.jpg", chosen.urlbase);
        let source_url = if chosen.copyrightlink.starts_with("http") {
            chosen.copyrightlink
        } else {
            "https://www.bing.com/".to_string()
        };

        Ok(WallpaperCandidate {
            id: chosen.startdate,
            provider: "bing",
            category: "daily".to_string(),
            author: Self::extract_author(&chosen.copyright),
            source_url,
            download_url,
            download_track_url: None,
            local_existing_path: None,
        })
    }
}

impl WallpaperProvider for BingProvider {
    fn fetch_random(
        &self,
        agent: &ureq::Agent,
        _category: &str,
        _width: u32,
        _height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        // Bing exposes the last ~15 daily wallpapers across idx=0 (n=8) and idx=7 (n=8)
        let mut all_images = Vec::new();
        for idx in [0, 7] {
            let url = format!(
                "https://www.bing.com/HPImageArchive.aspx?format=js&idx={idx}&n=8&mkt=en-US"
            );
            if let Ok(resp) = agent.get(&url).set("Accept", "application/json").call() {
                if let Ok(parsed) = resp.into_json::<BingResponse>() {
                    all_images.extend(parsed.images);
                }
            }
        }

        if all_images.is_empty() {
            return Err(anyhow!("Bing Daily API returned no images"));
        }

        // Deduplicate by startdate across the overlapping window
        all_images.sort_by(|a, b| a.startdate.cmp(&b.startdate));
        all_images.dedup_by(|a, b| a.startdate == b.startdate);

        Self::select_from_images(all_images, exclude_ids)
    }
}

#[derive(Debug, Deserialize)]
struct BingResponse {
    images: Vec<BingImage>,
}

#[derive(Debug, Clone, Deserialize)]
struct BingImage {
    startdate: String,
    urlbase: String,
    #[serde(default)]
    copyright: String,
    #[serde(default)]
    copyrightlink: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bing_and_builds_uhd_url() {
        let json = r#"{
            "images": [
                {
                    "startdate": "20261224",
                    "urlbase": "/th?id=OHR.AlpsWinter_EN-US1234",
                    "copyright": "Snowy peaks in the Alps (© Hans Mueller/Getty Images)",
                    "copyrightlink": "https://www.bing.com/search?q=Alps"
                }
            ]
        }"#;
        let parsed: BingResponse = serde_json::from_str(json).unwrap();
        let picked = BingProvider::select_from_images(parsed.images, &[]).unwrap();
        assert_eq!(picked.id, "20261224");
        assert_eq!(picked.author, "© Hans Mueller/Getty Images");
        assert_eq!(
            picked.download_url,
            "https://www.bing.com/th?id=OHR.AlpsWinter_EN-US1234_UHD.jpg"
        );
    }
}
