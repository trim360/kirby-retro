//! Catalogue du site (`/api/library`) et validation des chemins de ROM.

use crate::config::Config;
use crate::error::{Error, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Game {
    pub system: String,
    pub file: String,
    pub title: String,
    pub region: String,
    pub cover: String,
    pub year: u32,
    pub size: u64,
}

impl Game {
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { &self.file } else { &self.title }
    }
    pub fn key(&self) -> String {
        format!("{}/{}", self.system, self.file)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SystemInfo {
    pub id: String,
    pub label: String,
    /// Core EmulatorJS du site : vide = console jouable uniquement via le launcher.
    pub web_core: String,
    pub games: Vec<Game>,
}

impl SystemInfo {
    pub fn display_label(&self) -> &str {
        if self.label.is_empty() { &self.id } else { &self.label }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    pub name: String,
    pub total_games: usize,
    pub systems: Vec<SystemInfo>,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn number(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|n| n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))).unwrap_or(0)
}

impl Library {
    pub fn from_json(root: &Value) -> Library {
        let mut library = Library { name: text(root, "name"), total_games: number(root, "totalGames") as usize, systems: Vec::new() };
        for s in root.get("systems").and_then(Value::as_array).into_iter().flatten() {
            let id = text(s, "id");
            let mut system = SystemInfo { id: id.clone(), label: text(s, "label"), web_core: text(s, "core"), games: Vec::new() };
            for g in s.get("games").and_then(Value::as_array).into_iter().flatten() {
                let game_system = text(g, "system");
                system.games.push(Game {
                    system: if game_system.is_empty() { id.clone() } else { game_system },
                    file: text(g, "file"),
                    title: text(g, "title"),
                    region: text(g, "region"),
                    cover: text(g, "cover"),
                    year: number(g, "year") as u32,
                    size: number(g, "size"),
                });
            }
            if !system.id.is_empty() || !system.games.is_empty() {
                library.systems.push(system);
            }
        }
        library
    }

    pub fn fetch(site: &str) -> Result<Library> {
        let url = format!("{}/api/library", site.trim_end_matches('/'));
        let body = crate::http::site_agent().get(&url).header("Accept", "application/json").call()?.into_body().read_to_vec()?;
        let value: Value = serde_json::from_slice(&body).map_err(|e| Error::Http(format!("réponse illisible du site ({e})")))?;
        Ok(Library::from_json(&value))
    }

    pub fn find(&self, system: &str, file: &str) -> Option<&Game> {
        self.systems.iter().flat_map(|s| s.games.iter()).find(|g| g.system == system && g.file == file)
    }

    pub fn system(&self, id: &str) -> Option<&SystemInfo> {
        self.systems.iter().find(|s| s.id == id)
    }
}

/// Un identifiant de console ou un nom de fichier ne doit jamais sortir du dossier des ROMs.
pub fn safe_component(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part.len() <= 512
        && !part.chars().any(|c| c == '/' || c == '\\' || c.is_control())
}

pub fn rom_url(site: &str, system: &str, file: &str) -> String {
    format!("{}/roms/{}/{}", site.trim_end_matches('/'), percent_encode(system), percent_encode(file))
}

pub fn rom_path(roms_dir: &str, system: &str, file: &str) -> Result<PathBuf> {
    if roms_dir.trim().is_empty() {
        return Err(Error::Invalid("Le dossier des ROMs n'est pas défini : ouvre les paramètres.".into()));
    }
    if !safe_component(system) || !safe_component(file) {
        return Err(Error::Invalid("Chemin de ROM invalide.".into()));
    }
    Ok(Path::new(roms_dir.trim()).join(system).join(file))
}

pub fn rom_path_for(config: &Config, game: &Game) -> Result<PathBuf> {
    rom_path(&config.roms_dir, &game.system, &game.file)
}

/// Encodage pourcentage des octets hors `A-Za-z0-9-._~`.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_site_payload_leniently() {
        let json: Value = serde_json::from_str(
            r#"{"name":"Retro","totalGames":2,"systems":[
                {"id":"nes","label":"NES","core":"fceumm","games":[
                  {"file":"A (Europe).zip","title":"A","year":1990.0,"size":1024,"cover":"/c.png"}]},
                {"id":"nds","label":"DS","core":"","games":[{"system":"nds","file":"B.nds"}]}]}"#,
        )
        .unwrap();
        let lib = Library::from_json(&json);
        assert_eq!(lib.systems.len(), 2);
        let game = lib.find("nes", "A (Europe).zip").unwrap();
        assert_eq!((game.year, game.size), (1990, 1024));
        assert!(lib.system("nds").unwrap().web_core.is_empty());
    }

    #[test]
    fn rom_paths_cannot_escape() {
        for bad in ["..", ".", "a/b", "a\\b", "", "a\u{0}b"] {
            assert!(rom_path("C:/roms", "nes", bad).is_err(), "{bad:?}");
            assert!(rom_path("C:/roms", bad, "x.zip").is_err(), "{bad:?}");
        }
        assert!(rom_path("", "nes", "x.zip").is_err());
        assert!(rom_path("C:/roms", "nes", "Mario Bros. (Europe).zip").is_ok());
    }

    #[test]
    fn rom_url_encodes_each_part() {
        assert_eq!(rom_url("https://s.test/", "nes", "Pokémon (FR).zip"), "https://s.test/roms/nes/Pok%C3%A9mon%20%28FR%29.zip");
    }
}
