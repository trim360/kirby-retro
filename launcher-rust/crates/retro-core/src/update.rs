//! Mise à jour du launcher : téléchargement vérifié, remplacement avec sauvegarde,
//! confirmation au démarrage suivant et retour arrière automatique en cas d'échec.
//!
//! Sous Windows, un exécutable en cours d'exécution peut être renommé mais pas
//! supprimé : on déplace l'ancien fichier en `.old`, on place le nouveau, et on
//! garde un marqueur tant que la nouvelle version n'a pas démarré correctement.

use crate::download::{self, Expect};
use crate::error::{Error, Result};
use crate::extract;
use crate::manifest::{resolve_url, Release};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const MARKER: &str = "update-pending.json";
const BACKUP_DIR: &str = "update-backup";
/// Démarrages tolérés sans confirmation avant de revenir à la version précédente.
const MAX_ATTEMPTS: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pending {
    pub from: String,
    pub to: String,
    pub attempts: u32,
    /// Fichiers remplacés, relatifs au dossier d'installation.
    pub files: Vec<String>,
    /// Fichiers ajoutés par la mise à jour (à supprimer au retour arrière).
    #[serde(default)]
    pub added: Vec<String>,
}

pub fn parse_version(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, b) = (parse_version(candidate), parse_version(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Télécharge la mise à jour, vérifie son SHA-256 et la prépare dans `staging`.
pub fn stage(site: &str, release: &Release, work: &Path, cancel: &AtomicBool, on_progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<PathBuf> {
    let url = resolve_url(site, &release.url);
    let archive = work.join(format!("launcher-{}.zip", release.version));
    let expect = Expect { sha256: Some(release.sha256.clone()), size: Some(release.size), max_bytes: Some(release.size + 1024) };
    download::download(&crate::http::site_agent(), &url, &archive, &expect, cancel, &mut |p| on_progress(p.received, p.total))?;
    let staging = work.join(format!("launcher-{}", release.version));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    extract::extract_zip_all(&archive, &staging)?;
    let _ = fs::remove_file(&archive);
    Ok(staging)
}

fn list_files(dir: &Path, base: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            list_files(&path, base, out)?;
        } else if let Ok(rel) = path.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

fn restore(install: &Path, pending: &Pending) -> Result<()> {
    let backup = install.join(BACKUP_DIR);
    for rel in &pending.files {
        let target = install.join(rel);
        let saved = backup.join(rel);
        if saved.exists() {
            let old = with_suffix(&target, ".old");
            if target.exists() {
                // Le fichier en cours d'exécution ne peut pas être supprimé : on le met de côté.
                let _ = fs::remove_file(&old);
                fs::rename(&target, &old).or_else(|_| fs::remove_file(&target))?;
            }
            fs::copy(&saved, &target)?;
        }
    }
    for rel in &pending.added {
        let _ = fs::remove_file(install.join(rel));
    }
    let _ = fs::remove_file(install.join(MARKER));
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Installe les fichiers préparés dans le dossier d'installation, en gardant une sauvegarde.
pub fn apply(install: &Path, staging: &Path, from: &str, to: &str) -> Result<Pending> {
    let mut files = Vec::new();
    list_files(staging, staging, &mut files)?;
    if files.is_empty() {
        return Err(Error::Invalid("mise à jour vide".into()));
    }
    let backup = install.join(BACKUP_DIR);
    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }
    fs::create_dir_all(&backup)?;
    let (mut replaced, mut added) = (Vec::new(), Vec::new());
    for rel in &files {
        let target = install.join(rel);
        if target.exists() {
            let saved = backup.join(rel);
            if let Some(dir) = saved.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::copy(&target, &saved)?;
            replaced.push(rel.clone());
        } else {
            added.push(rel.clone());
        }
    }
    let pending = Pending { from: from.into(), to: to.into(), attempts: 0, files: replaced, added };
    fs::write(install.join(MARKER), serde_json::to_vec_pretty(&pending)?)?;
    let outcome = (|| -> Result<()> {
        for rel in &files {
            let target = install.join(rel);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir)?;
            }
            if target.exists() {
                let old = with_suffix(&target, ".old");
                let _ = fs::remove_file(&old);
                fs::rename(&target, &old)?;
            }
            fs::copy(staging.join(rel), &target)?;
        }
        Ok(())
    })();
    if let Err(e) = outcome {
        let _ = restore(install, &pending);
        return Err(e);
    }
    Ok(pending)
}

/// Comme `apply`, puis `check` s'assure que la nouvelle version démarre ; sinon l'ancienne est remise.
pub fn apply_checked(install: &Path, staging: &Path, from: &str, to: &str, check: impl FnOnce(&Path) -> Result<()>) -> Result<Pending> {
    let pending = apply(install, staging, from, to)?;
    if let Err(e) = check(install) {
        restore(install, &pending)?;
        return Err(Error::Invalid(format!("la nouvelle version ne démarre pas, version précédente remise ({e})")));
    }
    Ok(pending)
}

#[derive(Debug, PartialEq)]
pub enum Startup {
    Normal,
    /// Première(s) exécution(s) d'une version fraîchement installée.
    Probation(Pending),
    /// La nouvelle version n'a pas démarré correctement : l'ancienne a été remise.
    RolledBack(Pending),
}

/// À appeler au tout début du programme. Compte le démarrage et déclenche le retour arrière si besoin.
pub fn startup(install: &Path) -> Startup {
    let path = install.join(MARKER);
    let Some(mut pending) = fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Pending>(&b).ok()) else {
        cleanup_old(install);
        return Startup::Normal;
    };
    if pending.attempts >= MAX_ATTEMPTS {
        return match restore(install, &pending) {
            Ok(()) => Startup::RolledBack(pending),
            Err(_) => Startup::Probation(pending),
        };
    }
    pending.attempts += 1;
    let _ = fs::write(&path, serde_json::to_vec_pretty(&pending).unwrap_or_default());
    Startup::Probation(pending)
}

/// Confirme que la nouvelle version fonctionne : supprime marqueur, sauvegarde et fichiers `.old`.
pub fn confirm(install: &Path) {
    let _ = fs::remove_file(install.join(MARKER));
    let _ = fs::remove_dir_all(install.join(BACKUP_DIR));
    cleanup_old(install);
}

fn cleanup_old(install: &Path) {
    if let Ok(entries) = fs::read_dir(install) {
        for e in entries.flatten() {
            if e.path().extension().map(|x| x == "old").unwrap_or(false) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(install_content: &[(&str, &str)], staged: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        let staging = root.path().join("staging");
        for (dir, files) in [(&install, install_content), (&staging, staged)] {
            fs::create_dir_all(dir).unwrap();
            for (name, data) in files {
                fs::write(dir.join(name), data).unwrap();
            }
        }
        (root, install, staging)
    }

    #[test]
    fn version_ordering() {
        assert!(is_newer("1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("v2.0", "1.9.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("0.9.0", "1.0.0"));
    }

    #[test]
    fn healthy_update_is_confirmed_and_cleaned_up() {
        let (_r, install, staging) = setup(&[("launcher.exe", "v1"), ("keep.txt", "k")], &[("launcher.exe", "v2"), ("new.dat", "n")]);
        let pending = apply(&install, &staging, "1.0.0", "1.1.0").unwrap();
        assert_eq!(pending.files, vec!["launcher.exe"]);
        assert_eq!(pending.added, vec!["new.dat"]);
        assert_eq!(fs::read_to_string(install.join("launcher.exe")).unwrap(), "v2");
        assert_eq!(fs::read_to_string(install.join("keep.txt")).unwrap(), "k");
        assert!(matches!(startup(&install), Startup::Probation(p) if p.attempts == 1));
        confirm(&install);
        assert!(!install.join(MARKER).exists() && !install.join(BACKUP_DIR).exists() && !install.join("launcher.exe.old").exists());
        assert_eq!(startup(&install), Startup::Normal);
    }

    #[test]
    fn unconfirmed_update_rolls_back_after_repeated_failures() {
        let (_r, install, staging) = setup(&[("launcher.exe", "v1")], &[("launcher.exe", "v2"), ("new.dat", "n")]);
        apply(&install, &staging, "1.0.0", "1.1.0").unwrap();
        assert!(matches!(startup(&install), Startup::Probation(_)));
        assert!(matches!(startup(&install), Startup::Probation(_)));
        assert!(matches!(startup(&install), Startup::RolledBack(p) if p.from == "1.0.0"));
        assert_eq!(fs::read_to_string(install.join("launcher.exe")).unwrap(), "v1");
        assert!(!install.join("new.dat").exists());
        assert!(!install.join(MARKER).exists());
    }

    #[test]
    fn update_that_fails_its_startup_check_is_undone_immediately() {
        let (_r, install, staging) = setup(&[("launcher.exe", "v1")], &[("launcher.exe", "broken")]);
        let result = apply_checked(&install, &staging, "1.0.0", "1.1.0", |dir| {
            assert_eq!(fs::read_to_string(dir.join("launcher.exe")).unwrap(), "broken");
            Err(Error::Invalid("ne démarre pas".into()))
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(install.join("launcher.exe")).unwrap(), "v1");
        assert!(!install.join(MARKER).exists());
        let ok = apply_checked(&install, &staging, "1.0.0", "1.1.0", |_| Ok(()));
        assert!(ok.is_ok());
        assert_eq!(fs::read_to_string(install.join("launcher.exe")).unwrap(), "broken");
    }

    #[test]
    fn failed_copy_restores_the_previous_files() {
        let (_r, install, staging) = setup(&[("a.exe", "A1"), ("b.exe", "B1")], &[("a.exe", "A2"), ("b.exe", "B2")]);
        // Un dossier à la place du fichier source rend la copie de b.exe impossible.
        fs::remove_file(staging.join("b.exe")).unwrap();
        fs::create_dir(staging.join("b.exe")).unwrap();
        fs::write(staging.join("b.exe").join("x"), "x").unwrap();
        assert!(apply(&install, &staging, "1.0.0", "1.1.0").is_err());
        assert_eq!(fs::read_to_string(install.join("a.exe")).unwrap(), "A1");
        assert_eq!(fs::read_to_string(install.join("b.exe")).unwrap(), "B1");
        assert!(!install.join(MARKER).exists());
    }
}
