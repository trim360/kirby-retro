//! Détection de RetroArch, des cores libretro et des émulateurs natifs.
//! Portage du launcher C++ : mêmes consoles, mêmes emplacements, mêmes préférences.

use crate::paths::home_dir;
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Console (id de l'API) → cores RetroArch acceptables, par ordre de préférence.
pub const RETROARCH_CORES: &[(&str, &[&str])] = &[
    ("nes", &["fceumm_libretro", "mesen2_libretro", "nestopia_libretro", "mesen-s_libretro"]),
    ("snes", &["snes9x_libretro", "bsnes_libretro", "mesen-s_libretro"]),
    ("gb", &["gambatte_libretro", "sameboy_libretro", "gearboy_libretro"]),
    ("gba", &["mgba_libretro", "gpsp_libretro", "vba_next_libretro"]),
    ("n64", &["mupen64plus_next_libretro", "parallel_n64_libretro"]),
    ("nds", &["melondsds_libretro", "melonds_libretro", "desmume_libretro", "desmume2015_libretro"]),
    ("psx", &["pcsx_rearmed_libretro", "swanstation_libretro", "mednafen_psx_libretro", "mednafen_psx_hw_libretro"]),
    ("ps2", &["pcsx2_libretro"]),
    ("psp", &["ppsspp_libretro"]),
    ("segaMD", &["genesis_plus_gx_libretro", "picodrive_libretro"]),
    ("segaMS", &["genesis_plus_gx_libretro", "picodrive_libretro"]),
    ("segaGG", &["genesis_plus_gx_libretro", "picodrive_libretro"]),
    ("segaCD", &["genesis_plus_gx_libretro", "picodrive_libretro"]),
    ("sega32x", &["picodrive_libretro"]),
    ("segaSaturn", &["mednafen_saturn_libretro", "kronos_libretro", "yabause_libretro", "yabasanshiro_libretro"]),
    ("dreamcast", &["flycast_libretro"]),
    ("gamecube", &["dolphin_libretro"]),
    ("wii", &["dolphin_libretro"]),
    ("3ds", &["azahar_libretro", "citra2018_libretro", "citra_libretro"]),
    ("arcade", &["fbneo_libretro", "mame2003_plus_libretro", "mame2003_libretro", "fbalpha2012_libretro"]),
    ("pce", &["mednafen_pce_libretro", "mednafen_pce_fast_libretro", "mednafen_supergrafx_libretro"]),
    ("atari2600", &["stella2014_libretro", "stella_libretro"]),
    ("lynx", &["handy_libretro", "mednafen_lynx_libretro"]),
    ("c64", &["vice_x64sc_libretro", "vice_x64_libretro"]),
    ("vb", &["mednafen_vb_libretro", "beetle_vb_libretro"]),
    ("cpc", &["cap32_libretro", "crocods_libretro"]),
    ("apple2", &["applewin_libretro"]),
    ("pc88", &["quasi88_libretro"]),
    ("pokemini", &["pokemini_libretro"]),
];

/// Console → émulateurs standalone connus (cherchés dans le PATH).
pub const NATIVE_HINTS: &[(&str, &[&str])] = &[
    ("nds", &["melonDS", "melonds", "melonDS-DS"]),
    ("n64", &["simple64-gui", "parallel-launcher", "mupen64plus"]),
    ("psx", &["duckstation-qt", "duckstation"]),
    ("ps2", &["pcsx2-qt", "pcsx2"]),
    ("psp", &["ppsspp-qt", "ppsspp"]),
    ("segaSaturn", &["mednafen"]),
    ("dreamcast", &["flycast", "redream"]),
    ("gamecube", &["dolphin-emu", "dolphin"]),
    ("wii", &["dolphin-emu", "dolphin"]),
    ("snes", &["snes9x-gtk", "snes9x"]),
    ("nes", &["fceux", "mesen"]),
    ("gba", &["mgba-qt", "mgba"]),
    ("gb", &["sameboy", "mgba-qt"]),
    ("cpc", &["caprice32"]),
    ("pc88", &["quasi88"]),
];

const FLATPAK_ID: &str = "org.libretro.RetroArch";

pub fn cores_for(system: &str) -> &'static [&'static str] {
    RETROARCH_CORES.iter().find(|(id, _)| *id == system).map(|(_, c)| *c).unwrap_or(&[])
}

pub fn native_hints_for(system: &str) -> &'static [&'static str] {
    NATIVE_HINTS.iter().find(|(id, _)| *id == system).map(|(_, c)| *c).unwrap_or(&[])
}

pub fn core_names_for(system: &str) -> String {
    let names = cores_for(system);
    if names.is_empty() { "?".into() } else { names.join(" / ") }
}

pub fn is_flatpak(path: &str) -> bool {
    path.trim().starts_with("flatpak")
}

fn core_extension() -> &'static str {
    if cfg!(windows) { ".dll" } else if cfg!(target_os = "macos") { ".dylib" } else { ".so" }
}

/// Normalisation lexicale (sans toucher au disque, sans préfixe `\\?\`).
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Chemin dans la convention du système (Windows : `\`) pour l'affichage et le lancement.
pub fn native_path(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    if cfg!(windows) { text.replace('/', "\\") } else { text }
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let extensions: Vec<String> = if cfg!(windows) {
        let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into());
        std::iter::once(String::new()).chain(pathext.split(';').map(|s| s.to_string())).collect()
    } else {
        vec![String::new()]
    };
    for dir in env::split_paths(&env::var_os("PATH")?) {
        for ext in &extensions {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn directory_of(path: &str) -> PathBuf {
    let p = Path::new(path.trim());
    if p.is_dir() { p.to_path_buf() } else { p.parent().map(|d| d.to_path_buf()).unwrap_or_default() }
}

fn flatpak_cores_dir() -> PathBuf {
    home_dir().join(".var/app").join(FLATPAK_ID).join("config/retroarch/cores")
}

/// Remplace `%APPDATA%`, `%LOCALAPPDATA%`… et `$HOME` dans une valeur de `retroarch.cfg`.
fn expand_variables(value: &str) -> String {
    let mut value = value.to_string();
    for key in ["APPDATA", "LOCALAPPDATA", "USERPROFILE", "ProgramFiles", "HOME"] {
        let Ok(variable) = env::var(key) else { continue };
        if variable.is_empty() {
            continue;
        }
        let needle = format!("%{}%", key.to_ascii_lowercase());
        while let Some(at) = value.to_ascii_lowercase().find(&needle) {
            value.replace_range(at..at + needle.len(), &variable);
        }
        value = value.replace(&format!("${key}"), &variable);
    }
    value
}

/// Interprète un chemin de `retroarch.cfg` : `~/…`, `%APPDATA%\…`, `:/cores` (à côté de l'exécutable) ou relatif.
fn resolve_cfg_path(raw: &str, exe_dir: Option<&Path>) -> Option<PathBuf> {
    let mut value = expand_variables(raw.trim());
    if value.is_empty() || value == "default" || value == ":" || value == ":/" {
        return None;
    }
    if value.starts_with(':') {
        let rest = value.trim_start_matches(|c| c == ':' || c == '/' || c == '\\').to_string();
        return exe_dir.map(|d| clean(&d.join(rest)));
    }
    if let Some(rest) = value.strip_prefix('~') {
        value = format!("{}{}", home_dir().display(), rest);
    }
    let path = PathBuf::from(&value);
    if path.is_relative() {
        return exe_dir.map(|d| clean(&d.join(path)));
    }
    Some(clean(&path))
}

fn cfg_candidates(retroarch_path: &str) -> Vec<PathBuf> {
    let home = home_dir();
    let mut paths = Vec::new();
    if !retroarch_path.trim().is_empty() {
        paths.push(directory_of(retroarch_path).join("retroarch.cfg"));
    }
    paths.push(home.join(".config/retroarch/retroarch.cfg"));
    paths.push(home.join(".retroarch/retroarch.cfg"));
    paths.push(home.join(".var/app").join(FLATPAK_ID).join("config/retroarch/retroarch.cfg"));
    paths.push(home.join("snap/retroarch/current/.config/retroarch/retroarch.cfg"));
    if cfg!(windows) {
        for key in ["APPDATA", "LOCALAPPDATA"] {
            if let Ok(v) = env::var(key) {
                paths.push(Path::new(&v).join("RetroArch/retroarch.cfg"));
            }
        }
    }
    paths
}

/// Dossier de cores déclaré par RetroArch lui-même (`libretro_directory`).
pub fn cfg_libretro_directory(retroarch_path: &str) -> Option<PathBuf> {
    let exe_dir = (!retroarch_path.trim().is_empty()).then(|| directory_of(retroarch_path));
    for file in cfg_candidates(retroarch_path) {
        let Ok(text) = fs::read_to_string(&file) else { continue };
        for line in text.lines() {
            let line = line.trim();
            if !line.starts_with("libretro_directory") {
                continue;
            }
            let Some((_, value)) = line.split_once('=') else { continue };
            let value = value.trim().trim_matches('"');
            if let Some(resolved) = resolve_cfg_path(value, exe_dir.as_deref()) {
                if resolved.is_dir() {
                    return Some(resolved);
                }
            }
        }
    }
    None
}

/// Chemin de l'exécutable RetroArch ; accepte aussi un dossier qui le contient.
pub fn retroarch_executable(path: &str) -> Option<String> {
    let value = path.trim();
    if value.is_empty() {
        return None;
    }
    if is_flatpak(value) {
        return find_in_path("flatpak").map(|_| value.to_string());
    }
    let p = Path::new(value);
    if p.is_file() {
        return Some(native_path(p));
    }
    if p.is_dir() {
        for name in ["retroarch.exe", "retroarch", "RetroArch.AppImage"] {
            let candidate = p.join(name);
            if candidate.is_file() {
                return Some(native_path(&candidate));
            }
        }
    }
    None
}

fn flatpak_installed() -> bool {
    let home = home_dir();
    if Path::new("/var/lib/flatpak/app").join(FLATPAK_ID).exists() || home.join(".local/share/flatpak/app").join(FLATPAK_ID).exists() {
        return true;
    }
    find_in_path("flatpak").is_some()
        && std::process::Command::new("flatpak").args(["info", FLATPAK_ID]).output().map(|o| o.status.success()).unwrap_or(false)
}

/// Cherche RetroArch. `managed` : dossier d'un RetroArch installé par le launcher, essayé en premier.
pub fn find_retroarch(managed: Option<&Path>) -> Option<String> {
    if let Some(dir) = managed {
        let exe = dir.join(if cfg!(windows) { "retroarch.exe" } else { "retroarch" });
        if exe.is_file() {
            return Some(native_path(&exe));
        }
    }
    if let Some(found) = find_in_path("retroarch") {
        return Some(native_path(&found));
    }
    if !cfg!(windows) && flatpak_installed() {
        return Some(format!("flatpak run {FLATPAK_ID}"));
    }
    let home = home_dir();
    let mut candidates: Vec<PathBuf> = vec![
        "/usr/bin/retroarch".into(),
        "/usr/local/bin/retroarch".into(),
        home.join(".local/bin/retroarch"),
        home.join("Applications/RetroArch.AppImage"),
        "/snap/bin/retroarch".into(),
    ];
    if cfg!(windows) {
        // L'installateur officiel de retroarch.com se pose dans « C:\RetroArch-Win64 » :
        // on balaie les dossiers de base classiques, la racine de C: et le voisinage du launcher.
        let mut roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA", "USERPROFILE", "APPDATA"]
            .iter()
            .filter_map(|k| env::var_os(k).map(PathBuf::from))
            .collect();
        roots.push(home.clone());
        roots.push("C:/".into());
        for root in &roots {
            for name in ["RetroArch/retroarch.exe", "RetroArch-Win64/retroarch.exe", "Steam/steamapps/common/RetroArch/retroarch.exe", "Programs/RetroArch/retroarch.exe"] {
                candidates.push(root.join(name));
            }
        }
        if let Some(beside) = env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            candidates.push(beside.join("retroarch/retroarch.exe"));
            candidates.push(beside.join("retroarch.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file()).map(|p| native_path(&p))
}

/// Dossiers de cores existants, du plus pertinent au moins pertinent (sans doublon).
pub fn cores_dirs(retroarch_path: &str) -> Vec<PathBuf> {
    let home = home_dir();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if is_flatpak(retroarch_path) {
        dirs.push(flatpak_cores_dir());
    } else if !retroarch_path.trim().is_empty() {
        dirs.push(directory_of(retroarch_path).join("cores"));
    }
    if let Some(dir) = cfg_libretro_directory(retroarch_path) {
        dirs.push(dir);
    }
    if cfg!(windows) {
        for key in ["APPDATA", "LOCALAPPDATA"] {
            if let Ok(v) = env::var(key) {
                dirs.push(Path::new(&v).join("RetroArch/cores"));
            }
        }
    } else {
        for d in [
            home.join(".config/retroarch/cores"),
            home.join(".retroarch/cores"),
            home.join("snap/retroarch/current/.config/retroarch/cores"),
            "/snap/retroarch/current/usr/lib/libretro".into(),
            "/usr/lib/libretro".into(),
            "/usr/lib64/libretro".into(),
            "/usr/lib/x86_64-linux-gnu/libretro".into(),
            "/usr/share/libretro/cores".into(),
            flatpak_cores_dir(),
        ] {
            dirs.push(d);
        }
    }
    let mut seen = BTreeSet::new();
    dirs.into_iter().filter(|d| d.is_dir() && seen.insert(d.clone())).collect()
}

pub fn default_cores_dir(retroarch_path: &str) -> Option<PathBuf> {
    cores_dirs(retroarch_path).into_iter().next()
}

/// Trouve le core d'une console : noms exacts d'abord, puis correspondance approximative.
pub fn resolve_core_path(cores_dir: &str, system: &str) -> Option<PathBuf> {
    let names = cores_for(system);
    if names.is_empty() {
        return None;
    }
    let mut search: Vec<PathBuf> = Vec::new();
    let chosen = Path::new(cores_dir.trim());
    if !cores_dir.trim().is_empty() && chosen.is_dir() {
        search.push(chosen.to_path_buf());
    }
    for dir in cores_dirs("") {
        if !search.contains(&dir) {
            search.push(dir);
        }
    }
    for name in names {
        for base in &search {
            for ext in [core_extension(), ".so", ".dll"] {
                let candidate = base.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for name in names {
        let stem = name.replace("_libretro", "").to_lowercase();
        for base in &search {
            let Ok(entries) = fs::read_dir(base) else { continue };
            let mut files: Vec<String> = entries.flatten().filter(|e| e.path().is_file()).filter_map(|e| e.file_name().into_string().ok()).collect();
            files.sort();
            if let Some(f) = files.iter().find(|f| {
                let lower = f.to_lowercase();
                lower.contains(&stem) && lower.contains("libretro")
            }) {
                return Some(base.join(f));
            }
        }
    }
    None
}

pub fn find_native(system: &str) -> Option<PathBuf> {
    native_hints_for(system).iter().find_map(|name| find_in_path(name))
}

pub fn retroarch_command(path: &str) -> Vec<String> {
    if is_flatpak(path) { vec!["flatpak".into(), "run".into(), FLATPAK_ID.into()] } else { vec![path.to_string()] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_site_system_has_cores_and_unknown_ones_do_not() {
        assert_eq!(core_names_for("nds"), "melondsds_libretro / melonds_libretro / desmume_libretro / desmume2015_libretro");
        assert_eq!(core_names_for("inconnu"), "?");
    }

    #[test]
    fn executable_accepts_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(retroarch_executable(dir.path().to_str().unwrap()).is_none());
        fs::write(dir.path().join("retroarch.exe"), b"").unwrap();
        assert!(retroarch_executable(dir.path().to_str().unwrap()).unwrap().ends_with("retroarch.exe"));
    }

    #[test]
    fn core_resolution_prefers_exact_then_fuzzy() {
        let dir = tempfile::tempdir().unwrap();
        let cores = dir.path().to_str().unwrap();
        assert!(resolve_core_path(cores, "nes").is_none());
        fs::write(dir.path().join("fceumm_libretro.dll"), b"").unwrap();
        assert!(resolve_core_path(cores, "nes").unwrap().ends_with("fceumm_libretro.dll"));
        fs::write(dir.path().join("MelonDS-DS_libretro.so"), b"").unwrap();
        assert!(resolve_core_path(cores, "nds").unwrap().to_string_lossy().to_lowercase().contains("melonds"));
    }

    #[test]
    fn cfg_paths_resolve_next_to_the_executable() {
        let exe = Path::new("C:/RA");
        assert_eq!(resolve_cfg_path(":/cores", Some(exe)).unwrap(), clean(&exe.join("cores")));
        assert!(resolve_cfg_path("default", Some(exe)).is_none());
        assert_eq!(resolve_cfg_path("cores", Some(exe)).unwrap(), clean(&exe.join("cores")));
    }
}
