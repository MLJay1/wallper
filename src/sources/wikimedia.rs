use super::{url_encode, WallpaperCandidate, WallpaperProvider};
use anyhow::{anyhow, Context, Result};
use rand::seq::SliceRandom;
use rand::Rng;
use serde::Deserialize;
use std::collections::HashMap;

pub struct WikimediaProvider;

impl WikimediaProvider {
    fn map_category_query(category: &str) -> String {
        match category {
            "wallpapers" => "featured picture landscape".to_string(),
            "nature" => "nature landscape photography".to_string(),
            "textures-patterns" => "abstract texture pattern".to_string(),
            "minimalism" => "minimalist landscape photography".to_string(),
            "architecture-interior" => "architecture building exterior".to_string(),
            "3d-renders" => "3d render fractal".to_string(),
            "travel" => "scenic travel panorama".to_string(),
            "street-photography" => "city street photography".to_string(),
            "animals" => "wildlife animal photography".to_string(),
            "film" => "analog film photography landscape".to_string(),
            "space" => "nebula galaxy space telescope".to_string(),
            "dark" => "night sky stars dark landscape".to_string(),
            other => other.to_string(),
        }
    }

    fn strip_html(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut in_tag = false;
        for ch in raw.chars() {
            match ch {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => out.push(ch),
                _ => {}
            }
        }
        let collapsed: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            "Wikimedia Commons".to_string()
        } else {
            collapsed.chars().take(60).collect()
        }
    }

    fn select_from_response(
        resp: WikimediaResponse,
        category: &str,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let pages = resp
            .query
            .and_then(|q| q.pages)
            .ok_or_else(|| anyhow!("No Wikimedia Commons results for '{category}'"))?;

        let mut eligible = Vec::new();
        for page in pages.into_values() {
            let Some(info) = page.imageinfo.and_then(|mut v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.remove(0))
                }
            }) else {
                continue;
            };

            let mime = info.mime.as_deref().unwrap_or("");
            if mime != "image/jpeg" && mime != "image/png" {
                continue;
            }

            let w = info.width.unwrap_or(0);
            let h = info.height.unwrap_or(0);
            if w < 1400 || h < 800 || w <= h {
                continue;
            }
            // Reject extreme panoramas or tall banners
            let aspect = w as f64 / h as f64;
            if !(1.2..=2.6).contains(&aspect) {
                continue;
            }

            let id_str = page.pageid.to_string();
            let full_id = format!("wikimedia:{id_str}");
            if exclude_ids.iter().any(|x| x == &full_id) {
                continue;
            }

            let download_url = info
                .thumburl
                .filter(|u| !u.is_empty())
                .or(info.url)
                .unwrap_or_default();
            if download_url.is_empty() {
                continue;
            }

            let author = info
                .extmetadata
                .and_then(|m| m.artist)
                .map(|a| Self::strip_html(&a.value))
                .unwrap_or_else(|| "Wikimedia Commons".to_string());

            let source_url = info
                .descriptionurl
                .unwrap_or_else(|| format!("https://commons.wikimedia.org/?curid={id_str}"));

            eligible.push(WallpaperCandidate {
                id: id_str,
                provider: "wikimedia",
                category: category.to_string(),
                author,
                source_url,
                download_url,
                download_track_url: None,
                local_existing_path: None,
            });
        }

        let mut rng = rand::thread_rng();
        eligible
            .choose(&mut rng)
            .cloned()
            .ok_or_else(|| anyhow!("No eligible landscape Wikimedia photos for '{category}'"))
    }
}

impl WallpaperProvider for WikimediaProvider {
    fn fetch_random(
        &self,
        agent: &ureq::Agent,
        category: &str,
        width: u32,
        _height: u32,
        exclude_ids: &[String],
    ) -> Result<WallpaperCandidate> {
        let query = format!("{} filetype:bitmap", Self::map_category_query(category));
        let offset: u32 = rand::thread_rng().gen_range(0..=40);
        let thumb_w = width.clamp(1920, 3840);

        let url = format!(
            "https://commons.wikimedia.org/w/api.php?action=query&generator=search&gsrnamespace=6&gsrsearch={}&gsrlimit=30&gsroffset={}&prop=imageinfo&iiprop=url|size|mime|extmetadata&iiurlwidth={}&format=json",
            url_encode(&query),
            offset,
            thumb_w
        );

        let resp = agent
            .get(&url)
            .set("User-Agent", "Wallper/0.1 (Windows Desktop Wallpaper Changer)")
            .set("Accept", "application/json")
            .call()
            .context("Wikimedia Commons API request failed")?;

        let parsed: WikimediaResponse = resp
            .into_json()
            .context("Failed parsing Wikimedia Commons JSON")?;

        Self::select_from_response(parsed, category, exclude_ids)
    }
}

#[derive(Debug, Deserialize)]
struct WikimediaResponse {
    query: Option<WikimediaQuery>,
}

#[derive(Debug, Deserialize)]
struct WikimediaQuery {
    pages: Option<HashMap<String, WikimediaPage>>,
}

#[derive(Debug, Deserialize)]
struct WikimediaPage {
    pageid: u64,
    imageinfo: Option<Vec<WikimediaImageInfo>>,
}

#[derive(Debug, Deserialize)]
struct WikimediaImageInfo {
    width: Option<u32>,
    height: Option<u32>,
    mime: Option<String>,
    url: Option<String>,
    thumburl: Option<String>,
    descriptionurl: Option<String>,
    extmetadata: Option<WikimediaExtMetadata>,
}

#[derive(Debug, Deserialize)]
struct WikimediaExtMetadata {
    #[serde(rename = "Artist")]
    artist: Option<WikimediaMetaField>,
}

#[derive(Debug, Deserialize)]
struct WikimediaMetaField {
    value: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wikimedia_and_strips_artist_html() {
        let json = r##"{
            "query": {
                "pages": {
                    "101": {
                        "pageid": 101,
                        "imageinfo": [{
                            "width": 3840,
                            "height": 2160,
                            "mime": "image/jpeg",
                            "thumburl": "https://upload.wikimedia.org/thumb/a.jpg",
                            "descriptionurl": "https://commons.wikimedia.org/wiki/File:A.jpg",
                            "extmetadata": {
                                "Artist": { "value": "<a href=\"#\">Jane   Doe</a>" }
                            }
                        }]
                    },
                    "102": {
                        "pageid": 102,
                        "imageinfo": [{
                            "width": 1000,
                            "height": 2000,
                            "mime": "image/jpeg",
                            "thumburl": "https://upload.wikimedia.org/thumb/portrait.jpg"
                        }]
                    }
                }
            }
        }"##;
        let parsed: WikimediaResponse = serde_json::from_str(json).unwrap();
        let picked = WikimediaProvider::select_from_response(parsed, "nature", &[]).unwrap();
        assert_eq!(picked.id, "101");
        assert_eq!(picked.author, "Jane Doe");
        assert_eq!(picked.download_url, "https://upload.wikimedia.org/thumb/a.jpg");
    }
}
