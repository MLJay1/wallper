use super::WallpaperCandidate;
use anyhow::{anyhow, Result};
use rand::seq::SliceRandom;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SCAN_DEPTH: usize = 3;
const MAX_SCANNED_FILES: usize = 5000;

pub fn pick_local_wallpaper(
    folder: &Path,
    exclude_ids: &[String],
    active_paths: &[&str],
) -> Result<WallpaperCandidate> {
    if !folder.exists() || !folder.is_dir() {
        return Err(anyhow!(
            "Local wallpaper folder does not exist: {}",
            folder.display()
        ));
    }

    let mut files = Vec::new();
    collect_images(folder, 0, &mut files);

    if files.is_empty() {
        return Err(anyhow!(
            "No supported images (.jpg, .png, .bmp) found in {}",
            folder.display()
        ));
    }

    let mut rng = rand::thread_rng();

    // Prefer images not in recent_ids
    let unseen: Vec<&PathBuf> = files
        .iter()
        .filter(|p| {
            let id = make_local_id(folder, p);
            let full_id = format!("local:{id}");
            !exclude_ids.iter().any(|x| x == &full_id)
        })
        .collect();

    let chosen_path = if !unseen.is_empty() {
        (*unseen.choose(&mut rng).unwrap()).clone()
    } else {
        // All local images were recently shown; avoid repeating the currently active one if possible
        let not_active: Vec<&PathBuf> = files
            .iter()
            .filter(|p| {
                let s = p.to_string_lossy();
                !active_paths.iter().any(|a| *a == s.as_ref())
            })
            .collect();
        if !not_active.is_empty() {
            (*not_active.choose(&mut rng).unwrap()).clone()
        } else {
            files.choose(&mut rng).unwrap().clone()
        }
    };

    let id = make_local_id(folder, &chosen_path);
    let display_name = chosen_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Local Image")
        .to_string();

    Ok(WallpaperCandidate {
        id,
        provider: "local",
        category: "local".to_string(),
        author: display_name,
        source_url: String::new(),
        download_url: String::new(),
        download_track_url: None,
        local_existing_path: Some(chosen_path),
    })
}

fn make_local_id(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn is_supported_image(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "bmp"
    )
}

fn collect_images(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCANNED_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCANNED_FILES {
            break;
        }
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.starts_with('.') {
                continue;
            }
        }
        if path.is_dir() {
            collect_images(&path, depth + 1, out);
        } else if path.is_file() && is_supported_image(&path) {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_unseen_local_image_and_wraps_around_cleanly() {
        let dir = std::env::temp_dir().join(format!("wallper_local_src_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("a.jpg");
        let f2 = dir.join("b.png");
        let f3 = dir.join("notes.txt");
        fs::write(&f1, b"jpg").unwrap();
        fs::write(&f2, b"png").unwrap();
        fs::write(&f3, b"ignore").unwrap();

        // Excluding a.jpg forces picking b.png
        let picked = pick_local_wallpaper(&dir, &["local:a.jpg".to_string()], &[]).unwrap();
        assert_eq!(picked.id, "b.png");
        assert_eq!(picked.local_existing_path.as_deref(), Some(f2.as_path()));

        // Excluding both still works by avoiding the currently active path
        let picked2 = pick_local_wallpaper(
            &dir,
            &["local:a.jpg".to_string(), "local:b.png".to_string()],
            &[f2.to_string_lossy().as_ref()],
        )
        .unwrap();
        assert_eq!(picked2.id, "a.jpg");

        let _ = fs::remove_dir_all(&dir);
    }
}
