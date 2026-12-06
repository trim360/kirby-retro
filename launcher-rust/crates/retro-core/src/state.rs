//! Reçus d'installation (`installed.json`) : ce que le launcher a installé,
//! avec taille et SHA-256 de chaque fichier, pour détecter et réparer les dégâts.

use crate::download::sha256_file;
use crate::error::Result;
use crate::extract::FileRecord;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Receipt {
    pub version: String,
    /// Dossier du composant relatif à la racine (« retroarch », « cores »).
    pub dir: String,
    pub installed_at: u64,
    pub files: Vec<FileRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Receipts {
    #[serde(default)]
    pub components: BTreeMap<String, Receipt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub component: String,
    pub path: String,
    pub reason: String,
}

fn file(root: &Path) -> PathBuf {
    root.join("installed.json")
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Receipts {
    pub fn load(root: &Path) -> Receipts {
        fs::read(file(root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        fs::create_dir_all(root)?;
        let tmp = root.join("installed.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&tmp, file(root))?;
        Ok(())
    }

    /// Contrôle un composant. `full` : recalcule les SHA-256 (long) ; sinon présence + taille.
    pub fn check(&self, root: &Path, id: &str, full: bool) -> Vec<Problem> {
        let Some(receipt) = self.components.get(id) else { return Vec::new() };
        let base = root.join(&receipt.dir);
        let mut problems = Vec::new();
        for record in &receipt.files {
            let path = base.join(&record.path);
            let problem = |reason: &str| Problem { component: id.to_string(), path: record.path.clone(), reason: reason.to_string() };
            match fs::metadata(&path) {
                Err(_) => problems.push(problem("fichier manquant")),
                Ok(meta) if meta.len() != record.size => problems.push(problem("taille différente")),
                Ok(_) if full => match sha256_file(&path) {
                    Ok(hash) if hash.eq_ignore_ascii_case(&record.sha256) => {}
                    Ok(_) => problems.push(problem("contenu modifié")),
                    Err(_) => problems.push(problem("illisible")),
                },
                Ok(_) => {}
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn detects_missing_resized_and_modified_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("cores");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.dll"), b"aaaa").unwrap();
        fs::write(dir.join("b.dll"), b"bbbb").unwrap();
        let record = |name: &str, data: &[u8]| FileRecord { path: name.into(), size: data.len() as u64, sha256: hex::encode(Sha256::digest(data)) };
        let mut receipts = Receipts::default();
        receipts.components.insert(
            "c".into(),
            Receipt { version: "1".into(), dir: "cores".into(), installed_at: 0, files: vec![record("a.dll", b"aaaa"), record("b.dll", b"bbbb"), record("gone.dll", b"x")] },
        );
        receipts.save(root.path()).unwrap();
        let loaded = Receipts::load(root.path());
        assert_eq!(loaded, receipts);
        let quick = loaded.check(root.path(), "c", false);
        assert_eq!(quick.len(), 1);
        assert_eq!(quick[0].path, "gone.dll");
        fs::write(dir.join("a.dll"), b"AAAA").unwrap(); // même taille, contenu modifié
        fs::write(dir.join("b.dll"), b"bb").unwrap(); // taille différente
        assert_eq!(loaded.check(root.path(), "c", false).len(), 2);
        let full = loaded.check(root.path(), "c", true);
        assert_eq!(full.len(), 3);
        assert!(full.iter().any(|p| p.reason == "contenu modifié"));
    }
}
