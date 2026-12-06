//! Téléchargement en flux avec vérification d'intégrité : le fichier est écrit
//! en `.part`, contrôlé (taille, SHA-256) puis renommé. Rien d'incomplet ou de
//! non vérifié n'apparaît jamais sous le nom définitif.

use crate::error::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, Default)]
pub struct Progress {
    pub received: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Expect {
    pub sha256: Option<String>,
    pub size: Option<u64>,
    /// Garde-fou contre un flux sans fin ou inattendu.
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Downloaded {
    pub path: PathBuf,
    pub sha256: String,
    pub size: u64,
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

/// Copie `reader` vers `dest` en vérifiant `expect`. Testable sans réseau.
pub fn copy_verified(
    reader: &mut dyn Read,
    dest: &Path,
    total: Option<u64>,
    expect: &Expect,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Downloaded> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = part_path(dest);
    let result = (|| -> Result<Downloaded> {
        let mut out = File::create(&part)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        let mut received = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let n = reader.read(&mut buffer).map_err(|e| Error::Http(e.to_string()))?;
            if n == 0 {
                break;
            }
            received += n as u64;
            if let Some(max) = expect.max_bytes {
                if received > max {
                    return Err(Error::Integrity(format!("le fichier dépasse la taille autorisée ({max} octets)")));
                }
            }
            hasher.update(&buffer[..n]);
            out.write_all(&buffer[..n])?;
            on_progress(Progress { received, total });
        }
        out.flush()?;
        drop(out);
        if let Some(expected) = total {
            if expected != received {
                return Err(Error::Integrity(format!("téléchargement incomplet ({received} sur {expected} octets)")));
            }
        }
        if let Some(size) = expect.size {
            if size != received {
                return Err(Error::Integrity(format!("taille inattendue ({received} octets au lieu de {size})")));
            }
        }
        let digest = hex::encode(hasher.finalize());
        if let Some(wanted) = &expect.sha256 {
            if !wanted.eq_ignore_ascii_case(&digest) {
                return Err(Error::Integrity(format!("SHA-256 différent (attendu {wanted}, reçu {digest})")));
            }
        }
        if dest.exists() {
            fs::remove_file(dest)?;
        }
        fs::rename(&part, dest)?;
        Ok(Downloaded { path: dest.to_path_buf(), sha256: digest, size: received })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Télécharge `url` vers `dest`.
pub fn download(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    expect: &Expect,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Downloaded> {
    let response = agent.get(url).call()?;
    let total = response.body().content_length();
    let mut reader = response.into_body().into_reader();
    copy_verified(&mut reader, dest, total, expect, cancel, on_progress)
}

/// SHA-256 d'un fichier existant (contrôle d'une installation).
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sha(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    #[test]
    fn good_download_is_renamed_and_hashed() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a.bin");
        let data = vec![7u8; 200_000];
        let expect = Expect { sha256: Some(sha(&data)), size: Some(200_000), max_bytes: None };
        let got = copy_verified(&mut Cursor::new(&data), &dest, Some(200_000), &expect, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(got.size, 200_000);
        assert!(dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn wrong_hash_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a.bin");
        let expect = Expect { sha256: Some("00".repeat(32)), ..Default::default() };
        let err = copy_verified(&mut Cursor::new(b"hello"), &dest, None, &expect, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(matches!(err, Error::Integrity(_)));
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn truncated_stream_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a.bin");
        let err = copy_verified(&mut Cursor::new(b"abc"), &dest, Some(10), &Expect::default(), &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(matches!(err, Error::Integrity(_)));
        assert!(!dest.exists());
    }

    #[test]
    fn cancel_and_size_cap_stop_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a.bin");
        let cancelled = AtomicBool::new(true);
        assert!(matches!(copy_verified(&mut Cursor::new(b"abc"), &dest, None, &Expect::default(), &cancelled, &mut |_| {}), Err(Error::Cancelled)));
        let capped = Expect { max_bytes: Some(2), ..Default::default() };
        assert!(matches!(copy_verified(&mut Cursor::new(b"abc"), &dest, None, &capped, &AtomicBool::new(false), &mut |_| {}), Err(Error::Integrity(_))));
        assert!(!part_path(&dest).exists());
    }
}
