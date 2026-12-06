//! Emplacements des fichiers. Mêmes chemins que le launcher C++ pour que
//! configuration, cache et ROMs existants soient repris sans migration.

use std::env;
use std::path::PathBuf;

pub const APP_DIR: &str = "KirbyRetroLauncher";

pub fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn base(win_var: &str, win_sub: &str, xdg_var: &str, xdg_sub: &str) -> PathBuf {
    if cfg!(windows) {
        env::var_os(win_var).map(PathBuf::from).unwrap_or_else(|| home_dir().join(win_sub))
    } else {
        env::var_os(xdg_var).map(PathBuf::from).unwrap_or_else(|| home_dir().join(xdg_sub))
    }
}

pub fn config_dir() -> PathBuf {
    base("APPDATA", "AppData/Roaming", "XDG_CONFIG_HOME", ".config").join(APP_DIR)
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn cache_dir() -> PathBuf {
    base("LOCALAPPDATA", "AppData/Local", "XDG_CACHE_HOME", ".cache").join(APP_DIR)
}

pub fn default_roms_dir() -> PathBuf {
    home_dir().join("KirbyRetroROMs")
}

/// Dossier des composants gérés (RetroArch, cores…) : à côté du launcher s'il y est
/// inscriptible (installation choisie par l'utilisateur), sinon dans le profil.
pub fn default_components_dir() -> PathBuf {
    if let Some(dir) = env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let candidate = dir.join("components");
        if is_writable_dir(&dir) {
            return candidate;
        }
    }
    base("LOCALAPPDATA", "AppData/Local", "XDG_DATA_HOME", ".local/share").join(APP_DIR).join("components")
}

fn is_writable_dir(dir: &std::path::Path) -> bool {
    let probe = dir.join(".retro-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}
