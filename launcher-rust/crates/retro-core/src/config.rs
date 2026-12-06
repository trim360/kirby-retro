//! Configuration `config.json`, compatible avec celle du launcher C++ :
//! les clés inconnues sont conservées à l'écriture (aucune perte de réglages).

use crate::error::Result;
use crate::paths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const DEFAULT_SITE: &str = "https://retro.kirbytrim.buzz";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RetroArchCfg {
    pub path: String,
    pub cores_dir: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for RetroArchCfg {
    fn default() -> Self {
        Self { path: String::new(), cores_dir: String::new(), extra: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Emulator {
    pub path: String,
    pub args: Vec<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Netplay {
    pub nickname: String,
    pub port: u16,
    pub last_host: String,
    pub use_relay: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Netplay {
    fn default() -> Self {
        Self { nickname: String::new(), port: 55435, last_host: String::new(), use_relay: false, extra: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub site_url: String,
    pub roms_dir: String,
    pub download_missing_roms: bool,
    pub auto_sync_saves: bool,
    pub retroarch: RetroArchCfg,
    pub emulators: BTreeMap<String, Emulator>,
    pub prefer_native_for: Vec<String>,
    pub netplay: Netplay,
    /// Dossier des composants gérés par le launcher (vide = emplacement par défaut).
    pub components_dir: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            site_url: DEFAULT_SITE.into(),
            roms_dir: String::new(),
            download_missing_roms: true,
            auto_sync_saves: true,
            retroarch: RetroArchCfg::default(),
            emulators: BTreeMap::new(),
            prefer_native_for: vec!["nds".into(), "n64".into(), "psx".into()],
            netplay: Netplay::default(),
            components_dir: String::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Charge la configuration ; un fichier absent ou illisible donne les valeurs par défaut.
    pub fn load() -> Config {
        Self::load_from(&paths::config_path())
    }

    pub fn load_from(path: &Path) -> Config {
        fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Écriture atomique (fichier temporaire puis renommage) avec une copie `.bak`.
    pub fn save(&self) -> Result<()> {
        self.save_to(&paths::config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        if path.exists() {
            let _ = fs::copy(path, path.with_extension("json.bak"));
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn components_path(&self) -> std::path::PathBuf {
        if self.components_dir.trim().is_empty() {
            paths::default_components_dir()
        } else {
            self.components_dir.trim().into()
        }
    }

    pub fn site(&self) -> &str {
        self.site_url.trim().trim_end_matches('/')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        fs::write(&file, r#"{"site_url":"https://x.test/","python_only":{"a":1},"retroarch":{"path":"C:/ra","legacy":true}}"#).unwrap();
        let config = Config::load_from(&file);
        assert_eq!(config.site(), "https://x.test");
        assert!(config.download_missing_roms, "valeur par défaut conservée");
        config.save_to(&file).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["python_only"]["a"], 1);
        assert_eq!(saved["retroarch"]["legacy"], true);
        assert!(file.with_extension("json.bak").exists());
    }

    #[test]
    fn garbage_file_falls_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        fs::write(&file, "pas du json").unwrap();
        assert_eq!(Config::load_from(&file), Config::default());
    }
}
