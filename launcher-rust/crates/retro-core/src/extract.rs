//! Extraction d'archives 7z et zip. Chaque chemin est validé (aucune sortie du
//! dossier cible), chaque fichier est écrit en temporaire puis renommé, et son
//! SHA-256 est calculé pour le reçu d'installation.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileRecord {
    /// Chemin relatif au dossier du composant, avec `/`.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;

/// Nettoie un nom d'entrée d'archive. `Ok(None)` : entrée à ignorer (le préfixe lui-même).
pub fn sanitize(name: &str, strip_prefix: &str) -> Result<Option<String>> {
    let name = name.replace('\\', "/");
    let rest = if strip_prefix.is_empty() { name.as_str() } else { name.strip_prefix(strip_prefix).unwrap_or(name.as_str()) };
    let mut parts = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(Error::Integrity(format!("chemin dangereux dans l'archive : {name}"))),
            p if p.contains(':') || p.chars().any(|c| c.is_control()) => {
                return Err(Error::Integrity(format!("nom invalide dans l'archive : {name}")))
            }
            p => parts.push(p),
        }
    }
    Ok((!parts.is_empty()).then(|| parts.join("/")))
}

fn write_hashed(reader: &mut dyn Read, target: &Path, size_hint: u64) -> Result<FileRecord> {
    if size_hint > MAX_FILE_BYTES {
        return Err(Error::Integrity("fichier trop volumineux dans l'archive".into()));
    }
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut temp = target.as_os_str().to_owned();
    temp.push(".retro-part");
    let temp = PathBuf::from(temp);
    let outcome = (|| -> Result<(u64, String)> {
        let mut out = File::create(&temp)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > MAX_FILE_BYTES {
                return Err(Error::Integrity("fichier trop volumineux dans l'archive".into()));
            }
            hasher.update(&buffer[..n]);
            out.write_all(&buffer[..n])?;
        }
        out.flush()?;
        Ok((size, hex::encode(hasher.finalize())))
    })();
    match outcome {
        Ok((size, sha256)) => {
            if target.exists() {
                fs::remove_file(target)?;
            }
            fs::rename(&temp, target)?;
            Ok(FileRecord { path: String::new(), size, sha256 })
        }
        Err(e) => {
            let _ = fs::remove_file(&temp);
            Err(e)
        }
    }
}

/// Extrait une archive 7z dans `dest`. `protect(rel)` : fichiers utilisateur à ne jamais écraser
/// s'ils existent déjà (configuration, sauvegardes). `on_progress(octets_traités, octets_totaux)`.
pub fn extract_7z(
    archive: &Path,
    dest: &Path,
    strip_prefix: &str,
    protect: &dyn Fn(&str) -> bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<FileRecord>> {
    use sevenz_rust2::{ArchiveReader, Password};
    let mut reader = ArchiveReader::open(archive, Password::empty()).map_err(|e| Error::Integrity(format!("archive 7z illisible : {e}")))?;
    let total: u64 = reader.archive().files.iter().filter(|e| !e.is_directory()).map(|e| e.size()).sum();
    if total > MAX_TOTAL_BYTES {
        return Err(Error::Integrity("archive trop volumineuse".into()));
    }
    let mut done = 0u64;
    let mut records = Vec::new();
    let mut failure: Option<Error> = None;
    fs::create_dir_all(dest)?;
    reader
        .for_each_entries(|entry, stream| {
            if cancel.load(Ordering::Relaxed) {
                failure = Some(Error::Cancelled);
                return Ok(false);
            }
            if entry.is_directory() || entry.is_anti_item() {
                return Ok(true);
            }
            let rel = match sanitize(entry.name(), strip_prefix) {
                Ok(Some(rel)) => rel,
                Ok(None) => return Ok(true),
                Err(e) => {
                    failure = Some(e);
                    return Ok(false);
                }
            };
            let target = dest.join(&rel);
            if protect(&rel) && target.exists() {
                let _ = io::copy(stream, &mut io::sink());
            } else {
                match write_hashed(stream, &target, entry.size()) {
                    Ok(mut record) => {
                        record.path = rel;
                        records.push(record);
                    }
                    Err(e) => {
                        failure = Some(e);
                        return Ok(false);
                    }
                }
            }
            done += entry.size();
            on_progress(done, total);
            Ok(true)
        })
        .map_err(|e| Error::Integrity(format!("extraction 7z : {e}")))?;
    match failure {
        Some(e) => Err(e),
        None => Ok(records),
    }
}

/// Extrait UN fichier de nom exact `wanted` d'un zip (cores libretro : `<nom>.dll`).
pub fn extract_zip_file(archive: &Path, wanted: &str, target: &Path) -> Result<FileRecord> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive)?)).map_err(|e| Error::Integrity(format!("zip illisible : {e}")))?;
    let mut index = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| Error::Integrity(format!("zip illisible : {e}")))?;
        if entry.name().map(|n| n.eq_ignore_ascii_case(wanted)).unwrap_or(false) && !entry.is_dir() {
            index = Some(i);
            break;
        }
    }
    let index = index.ok_or_else(|| Error::Integrity(format!("« {wanted} » absent de l'archive")))?;
    let mut entry = zip.by_index(index).map_err(|e| Error::Integrity(e.to_string()))?;
    let size = entry.size();
    let mut record = write_hashed(&mut entry, target, size)?;
    record.path = wanted.to_string();
    Ok(record)
}

/// Extrait tout un zip dans `dest` (chemins validés, fichiers hachés).
pub fn extract_zip_all(archive: &Path, dest: &Path) -> Result<Vec<FileRecord>> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive)?)).map_err(|e| Error::Integrity(format!("zip illisible : {e}")))?;
    let mut records = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| Error::Integrity(format!("zip illisible : {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| Error::Integrity(e.to_string()))?.to_string();
        let Some(rel) = sanitize(&name, "")? else { continue };
        let size = entry.size();
        let mut record = write_hashed(&mut entry, &dest.join(&rel), size)?;
        record.path = rel;
        records.push(record);
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_prefix_and_refuses_traversal() {
        assert_eq!(sanitize("RetroArch-Win64/cores/a.dll", "RetroArch-Win64/").unwrap(), Some("cores/a.dll".into()));
        assert_eq!(sanitize("RetroArch-Win64/", "RetroArch-Win64/").unwrap(), None);
        assert_eq!(sanitize("a\\b\\c.txt", "").unwrap(), Some("a/b/c.txt".into()));
        for bad in ["../evil.dll", "a/../../evil", "C:/Windows/x", "a/b:c", r"a\..\x"] {
            assert!(sanitize(bad, "").is_err(), "{bad}");
        }
        assert_eq!(sanitize("/abs/x", "").unwrap(), Some("abs/x".into()), "un chemin absolu est ramené sous le dossier cible");
    }

    #[test]
    fn zip_single_file_extraction_hashes_and_rejects_missing() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("core.zip");
        {
            let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
            writer.start_file("fceumm_libretro.dll", zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(b"MZ-fake-core").unwrap();
            writer.finish().unwrap();
        }
        let out = dir.path().join("cores").join("fceumm_libretro.dll");
        let record = extract_zip_file(&archive, "fceumm_libretro.dll", &out).unwrap();
        assert_eq!(record.size, 12);
        assert_eq!(fs::read(&out).unwrap(), b"MZ-fake-core");
        assert!(extract_zip_file(&archive, "other.dll", &out).is_err());
    }
}
