//! Lecture minimale d'un exécutable PE (DLL de core) : architecture et DLL importées.
//! Sert à savoir, sans exécuter le core, si un runtime Visual C++ est nécessaire.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const MACHINE_X64: u16 = 0x8664;

pub struct PeInfo {
    pub machine: u16,
    pub imports: Vec<String>,
}

fn bad(what: &str) -> Error {
    Error::Integrity(format!("DLL invalide ({what})"))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

struct Section {
    virtual_address: u32,
    virtual_size: u32,
    raw_pointer: u32,
}

fn rva_to_offset(sections: &[Section], rva: u32) -> Option<u64> {
    sections
        .iter()
        .find(|s| rva >= s.virtual_address && rva < s.virtual_address + s.virtual_size.max(1))
        .map(|s| (rva - s.virtual_address + s.raw_pointer) as u64)
}

pub fn inspect(path: &Path) -> Result<PeInfo> {
    let mut file = File::open(path)?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos).map_err(|_| bad("trop court"))?;
    if &dos[..2] != b"MZ" {
        return Err(bad("en-tête MZ absent"));
    }
    let pe_offset = u32_at(&dos, 0x3C) as u64;
    file.seek(SeekFrom::Start(pe_offset))?;
    let mut head = [0u8; 24 + 112 + 16 * 8];
    file.read_exact(&mut head).map_err(|_| bad("en-tête PE tronqué"))?;
    if &head[..4] != b"PE\0\0" {
        return Err(bad("signature PE absente"));
    }
    let machine = u16_at(&head, 4);
    let section_count = u16_at(&head, 6) as usize;
    let optional_size = u16_at(&head, 20) as usize;
    if u16_at(&head, 24) != 0x20B {
        return Err(bad("format non 64 bits"));
    }
    let import_rva = u32_at(&head, 24 + 112 + 8);
    file.seek(SeekFrom::Start(pe_offset + 24 + optional_size as u64))?;
    let mut table = vec![0u8; section_count * 40];
    file.read_exact(&mut table).map_err(|_| bad("sections tronquées"))?;
    let sections: Vec<Section> = (0..section_count)
        .map(|i| Section { virtual_size: u32_at(&table, i * 40 + 8), virtual_address: u32_at(&table, i * 40 + 12), raw_pointer: u32_at(&table, i * 40 + 20) })
        .collect();
    let mut imports = Vec::new();
    if import_rva != 0 {
        let mut offset = rva_to_offset(&sections, import_rva).ok_or_else(|| bad("table d'imports hors sections"))?;
        for _ in 0..512 {
            file.seek(SeekFrom::Start(offset))?;
            let mut descriptor = [0u8; 20];
            file.read_exact(&mut descriptor).map_err(|_| bad("imports tronqués"))?;
            let name_rva = u32_at(&descriptor, 12);
            if name_rva == 0 {
                break;
            }
            let name_offset = rva_to_offset(&sections, name_rva).ok_or_else(|| bad("nom d'import hors sections"))?;
            file.seek(SeekFrom::Start(name_offset))?;
            let mut raw = [0u8; 128];
            let n = file.read(&mut raw)?;
            let end = raw[..n].iter().position(|&b| b == 0).unwrap_or(n);
            imports.push(String::from_utf8_lossy(&raw[..end]).to_string());
            offset += 20;
        }
    }
    Ok(PeInfo { machine, imports })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reads_the_imports_of_a_system_executable() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let info = inspect(&Path::new(&root).join("System32").join("notepad.exe")).unwrap();
        assert_eq!(info.machine, MACHINE_X64);
        assert!(info.imports.iter().any(|n| n.eq_ignore_ascii_case("KERNEL32.dll") || n.to_ascii_lowercase().starts_with("api-ms-win")), "{:?}", info.imports);
    }

    #[test]
    fn rejects_files_that_are_not_pe() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.dll");
        std::fs::write(&file, b"not a pe file at all, just text").unwrap();
        assert!(inspect(&file).is_err());
    }
}
