//! Manifeste signé publié par le site (`/launcher/manifest.json`) : versions du
//! launcher et de l'installateur, RetroArch épinglé par SHA-256, cores, consoles.

use crate::error::{Error, Result};
use crate::{paths, sign};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;

pub const SCHEMA: u32 = 1;

/// Hôtes tiers autorisés pour les composants (en plus de l'origine du site).
pub const THIRD_PARTY_HOSTS: &[&str] = &["buildbot.libretro.com", "aka.ms", "download.visualstudio.microsoft.com"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Release {
    pub version: String,
    /// Absolu (https) ou relatif au site (`/downloads/…`).
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RetroArchPackage {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Dossier racine de l'archive à retirer à l'extraction (ex. « RetroArch-Win64/ »).
    #[serde(default)]
    pub strip_prefix: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoreSource {
    /// Dossier officiel des cores (celui qu'utilise RetroArch lui-même).
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SystemEntry {
    pub label: String,
    /// Cores libretro acceptables, par ordre de préférence.
    pub cores: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Runtime {
    pub id: String,
    pub name: String,
    /// Page officielle du runtime, proposée à l'utilisateur si une DLL manque.
    pub url: String,
    /// DLL dont l'absence révèle que le runtime est manquant (préfixes en minuscules).
    pub dlls: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub schema: u32,
    /// Croît à chaque publication : refuse qu'un ancien manifeste signé soit rejoué.
    pub sequence: u64,
    pub generated: String,
    pub launcher: Option<Release>,
    pub installer: Option<Release>,
    pub retroarch: Option<RetroArchPackage>,
    pub cores: CoreSource,
    #[serde(default)]
    pub systems: BTreeMap<String, SystemEntry>,
    #[serde(default)]
    pub runtimes: Vec<Runtime>,
}

fn host_of(url: &str) -> Option<&str> {
    url.strip_prefix("https://")?.split(['/', ':', '?']).next()
}

fn check_third_party(url: &str, what: &str) -> Result<()> {
    match host_of(url) {
        Some(host) if THIRD_PARTY_HOSTS.contains(&host) => Ok(()),
        _ => Err(Error::Invalid(format!("{what} : source non autorisée ({url})"))),
    }
}

impl Manifest {
    /// Contrôles de cohérence après vérification de la signature.
    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            return Err(Error::Invalid(format!("version de manifeste non prise en charge ({})", self.schema)));
        }
        if let Some(ra) = &self.retroarch {
            check_third_party(&ra.url, "RetroArch")?;
            if ra.sha256.len() != 64 || !ra.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(Error::Invalid("RetroArch : SHA-256 invalide".into()));
            }
        }
        check_third_party(&self.cores.base_url, "cores")?;
        for runtime in &self.runtimes {
            check_third_party(&runtime.url, &runtime.name)?;
        }
        for release in [&self.launcher, &self.installer].into_iter().flatten() {
            if release.sha256.len() != 64 || !release.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(Error::Invalid(format!("version {} : SHA-256 invalide", release.version)));
            }
        }
        Ok(())
    }

    /// Analyse des octets reçus, après contrôle de la signature.
    pub fn parse_signed(bytes: &[u8], signature_b64: &str) -> Result<Manifest> {
        sign::verify(bytes, signature_b64)?;
        Self::parse_trusted(bytes)
    }

    pub fn parse_trusted(bytes: &[u8]) -> Result<Manifest> {
        let manifest: Manifest = serde_json::from_slice(bytes)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Cores préférés pour une console : manifeste d'abord, valeurs intégrées sinon.
    pub fn cores_for(&self, system: &str) -> Vec<String> {
        match self.systems.get(system) {
            Some(entry) if !entry.cores.is_empty() => entry.cores.clone(),
            _ => crate::detect::cores_for(system).iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Transforme une URL relative en URL absolue sur le site.
pub fn resolve_url(site: &str, url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("{}/{}", site.trim_end_matches('/'), url.trim_start_matches('/'))
    }
}

/// Dernier numéro de séquence accepté (protection contre le rejeu d'un vieux manifeste).
fn sequence_path() -> std::path::PathBuf {
    paths::cache_dir().join("manifest-sequence")
}

pub fn last_sequence() -> u64 {
    fs::read_to_string(sequence_path()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub fn remember_sequence(sequence: u64) {
    let _ = fs::create_dir_all(paths::cache_dir());
    let _ = fs::write(sequence_path(), sequence.to_string());
}

/// Télécharge, vérifie et analyse le manifeste du site. Garde une copie pour le mode hors ligne.
pub fn fetch(site: &str) -> Result<Manifest> {
    let base = format!("{}/launcher/manifest.json", site.trim_end_matches('/'));
    let agent = crate::http::site_agent();
    let bytes = agent.get(&base).call()?.into_body().with_config().limit(1024 * 1024).read_to_vec()?;
    let signature = agent.get(&format!("{base}.sig")).call()?.into_body().with_config().limit(4096).read_to_string()?;
    let manifest = Manifest::parse_signed(&bytes, &signature)?;
    if manifest.sequence < last_sequence() {
        return Err(Error::Signature("manifeste plus ancien que le dernier reçu (rejeu refusé)".into()));
    }
    remember_sequence(manifest.sequence);
    let _ = fs::create_dir_all(paths::cache_dir());
    let _ = fs::write(paths::cache_dir().join("manifest.json"), &bytes);
    let _ = fs::write(paths::cache_dir().join("manifest.json.sig"), signature);
    Ok(manifest)
}

/// Dernier manifeste vérifié conservé localement (hors ligne).
pub fn cached() -> Option<Manifest> {
    let bytes = fs::read(paths::cache_dir().join("manifest.json")).ok()?;
    let signature = fs::read_to_string(paths::cache_dir().join("manifest.json.sig")).ok()?;
    Manifest::parse_signed(&bytes, &signature).ok()
}

#[cfg(test)]
pub fn sample() -> Manifest {
    Manifest {
        schema: SCHEMA,
        sequence: 1,
        generated: "2026-12-05T00:00:00Z".into(),
        launcher: Some(Release { version: "1.0.0".into(), url: "/downloads/l.zip".into(), sha256: "a".repeat(64), size: 1, notes: String::new() }),
        installer: None,
        retroarch: Some(RetroArchPackage { version: "1.22.2".into(), url: "https://buildbot.libretro.com/stable/1.22.2/windows/x86_64/RetroArch.7z".into(), sha256: "b".repeat(64), size: 1, strip_prefix: String::new() }),
        cores: CoreSource { base_url: "https://buildbot.libretro.com/nightly/windows/x86_64/latest/".into() },
        systems: BTreeMap::new(),
        runtimes: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_is_valid_and_round_trips() {
        let m = sample();
        m.validate().unwrap();
        let back = Manifest::parse_trusted(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn rejects_unknown_hosts_plain_http_and_bad_hashes() {
        let mut m = sample();
        m.retroarch.as_mut().unwrap().url = "https://evil.example/RetroArch.7z".into();
        assert!(m.validate().is_err());
        let mut m = sample();
        m.retroarch.as_mut().unwrap().url = "http://buildbot.libretro.com/RetroArch.7z".into();
        assert!(m.validate().is_err());
        let mut m = sample();
        m.cores.base_url = "https://buildbot.libretro.com.evil.example/".into();
        assert!(m.validate().is_err());
        let mut m = sample();
        m.launcher.as_mut().unwrap().sha256 = "zz".into();
        assert!(m.validate().is_err());
        let mut m = sample();
        m.schema = 99;
        assert!(m.validate().is_err());
    }

    #[test]
    fn relative_urls_resolve_against_the_site() {
        assert_eq!(resolve_url("https://s.test/", "/downloads/a.zip"), "https://s.test/downloads/a.zip");
        assert_eq!(resolve_url("https://s.test", "https://x.test/a"), "https://x.test/a");
    }

    #[test]
    fn manifest_falls_back_to_builtin_core_preferences() {
        let mut m = sample();
        assert_eq!(m.cores_for("nes")[0], "fceumm_libretro");
        m.systems.insert("nes".into(), SystemEntry { label: "NES".into(), cores: vec!["nestopia_libretro".into()] });
        assert_eq!(m.cores_for("nes"), vec!["nestopia_libretro"]);
    }
}
