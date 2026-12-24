use super::{WallpaperCandidate, WallpaperProvider};
use anyhow::{anyhow, Context, Result};
use rand::seq::SliceRandom;
use rand::Rng;
use serde::Deserialize;

pub struct PicsumProvider;

impl PicsumProvider {
    fn select_from_items(
        items: Vec<PicsumItem>,
        width: u32,
        height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let target_w = width.clamp(1920, 3840);
        let target_h = height.clamp(1080, 2160);

        let eligible: Vec<PicsumItem> = items
            .into_iter()
            .filter(|item| {
                if item.width < 1600 || item.height < 900 || item.width <= item.height {
                    return false;
                }
                let full_id = format!("picsum:{}", item.id);
                !exclude_ids.iter().any(|x| x == &full_id)
            })
            .collect();

        let mut rng = rand::thread_rng();
        let chosen = eligible
            .choose(&mut rng)
            .cloned()
            .ok_or_else(|| anyhow!("No eligible landscape Picsum photos found"))?;

        let download_url = format!(
            "https://picsum.photos/id/{}/{}/{}",
            chosen.id, target_w, target_h
        );

        Ok(WallpaperCandidate {
            id: chosen.id,
            provider: "picsum",
            category: "curated".to_string(),
            author: chosen.author,
            source_url: chosen.url,
            download_url,
            download_track_url: None,
            local_existing_path: None,
        })
    }
}

impl WallpaperProvider for PicsumProvider {
    fn fetch_random(
        &self,
        agent: &ureq::Agent,
        _category: &str,
        width: u32,
        height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let page: u32 = rand::thread_rng().gen_range(1..=10);
        let url = format!("https://picsum.photos/v2/list?page={page}&limit=100");

        let resp = agent
            .get(&url)
            .set("Accept", "application/json")
            .call()
            .context("Picsum API request failed")?;

        let items: Vec<PicsumItem> = resp
            .into_json()
            .context("Failed parsing Picsum JSON")?;

        Self::select_from_items(items, width, height, exclude_ids)
    }
}

#[derive(Debug, Clone, Deserialize)]
struct PicsumItem {
    id: String,
    author: String,
    width: u32,
    height: u32,
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_landscape_picsum_photo_with_screen_dimensions() {
        let json = r#"[
            {"id":"1","author":"Portrait","width":1200,"height":1800,"url":"https://unsplash.com/photos/1"},
            {"id":"2","author":"Paul Jarvis","width":2500,"height":1667,"url":"https://unsplash.com/photos/2"}
        ]"#;
        let items: Vec<PicsumItem> = serde_json::from_str(json).unwrap();
        let picked = PicsumProvider::select_from_items(items, 2560, 1440, &[]).unwrap();
        assert_eq!(picked.id, "2");
        assert_eq!(picked.download_url, "https://picsum.photos/id/2/2560/1440");
    }
}
