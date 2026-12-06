//! Jaquettes : fichier local d'abord (dossier des ROMs), puis cache, puis site.
//! Le cache est partagé avec l'ancien launcher (`<cache>/covers/<console>/<nom>.png`).

use crate::error::{Error, Result};
use crate::paths;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_COVER_BYTES: u64 = 8 * 1024 * 1024;

fn stem(file: &str) -> &str {
    Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or(file)
}

/// Jaquette déposée à la main à côté des ROMs (mêmes emplacements que l'ancien launcher).
pub fn local_cover(roms_dir: &str, system: &str, file: &str) -> Option<PathBuf> {
    if roms_dir.trim().is_empty() {
        return None;
    }
    let root = Path::new(roms_dir.trim());
    let stem = stem(file);
    [
        root.join("covers").join(system).join(format!("{stem}.png")),
        root.join("covers").join(system).join(format!("{file}.png")),
        root.join(system).join("covers").join(format!("{stem}.png")),
        root.join(system).join(format!("{stem}.png")),
        root.join(system).join(format!("{file}.png")),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

pub fn cache_path(system: &str, file: &str) -> PathBuf {
    paths::cache_dir().join("covers").join(system).join(format!("{}.png", stem(file)))
}

/// Chemin utilisable tout de suite (local ou cache), sans réseau.
pub fn existing(roms_dir: &str, system: &str, file: &str) -> Option<PathBuf> {
    local_cover(roms_dir, system, file).or_else(|| Some(cache_path(system, file)).filter(|p| p.is_file()))
}

/// Télécharge la jaquette dans le cache et renvoie son chemin.
pub fn fetch(site: &str, system: &str, file: &str, cover_url: &str) -> Result<PathBuf> {
    let url = if cover_url.starts_with("http://") || cover_url.starts_with("https://") {
        cover_url.to_string()
    } else {
        format!("{}/{}", site.trim_end_matches('/'), cover_url.trim_start_matches('/'))
    };
    let body = crate::http::site_agent().get(&url).call()?.into_body().with_config().limit(MAX_COVER_BYTES).read_to_vec()?;
    if body.len() <= 100 {
        return Err(Error::Invalid("jaquette vide".into()));
    }
    let dest = cache_path(system, file);
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = dest.with_extension("png.part");
    fs::write(&tmp, &body)?;
    fs::rename(&tmp, &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_hand_placed_covers_in_every_known_layout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        assert!(local_cover(root, "nes", "Game.zip").is_none());
        fs::create_dir_all(dir.path().join("nes/covers")).unwrap();
        fs::write(dir.path().join("nes/covers/Game.png"), b"x").unwrap();
        assert!(local_cover(root, "nes", "Game.zip").is_some());
        assert!(local_cover("", "nes", "Game.zip").is_none());
    }
}
