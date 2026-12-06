//! Lancement d'un jeu : émulateur natif d'abord si la console est dans
//! `prefer_native_for`, sinon RetroArch d'abord (même stratégie que le launcher C++).

use crate::config::Config;
use crate::detect;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct LaunchOutcome {
    pub ok: bool,
    /// Note affichée en cas de succès, sinon l'erreur.
    pub message: String,
}

fn start_detached(command: &[String], working_dir: Option<&Path>) -> Result<(), String> {
    let Some(program) = command.first().filter(|p| !p.is_empty()) else {
        return Err("Commande d'émulateur vide.".into());
    };
    let mut process = Command::new(program);
    process.args(&command[1..]);
    if let Some(dir) = working_dir {
        process.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        process.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    process.spawn().map(|_| ()).map_err(|e| format!("Impossible de lancer :\n{}\n({e})", command.join(" ")))
}

fn try_native(config: &Config, system: &str, rom: &Path) -> LaunchOutcome {
    let mut outcome = LaunchOutcome::default();
    let is_zip = rom.extension().map(|e| e.eq_ignore_ascii_case("zip")).unwrap_or(false);
    if system == "nds" && is_zip {
        outcome.message = "melonDS natif nécessite une ROM .nds décompressée. Installe le core melonDS DS dans RetroArch pour lancer cette archive directement.".into();
        return outcome;
    }
    let Some(entry) = config.emulators.get(system) else { return outcome };
    let path = entry.path.trim();
    if path.is_empty() || !Path::new(path).is_file() {
        return outcome; // pas d'émulateur natif configuré pour cette console
    }
    let rom_text = rom.to_string_lossy().to_string();
    let rom_dir = rom.parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
    let mut command = vec![path.to_string()];
    if entry.args.is_empty() {
        command.push(rom_text);
    } else {
        command.extend(entry.args.iter().map(|a| a.replace("{rom}", &rom_text).replace("{rom_dir}", &rom_dir)));
    }
    match start_detached(&command, None) {
        Ok(()) => {
            outcome.ok = true;
            outcome.message = format!("Lancé dans {}", Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path));
        }
        Err(e) => outcome.message = e,
    }
    outcome
}

fn try_retroarch(config: &Config, system: &str, rom: &Path) -> LaunchOutcome {
    launch_retroarch_with(config, system, rom, &[])
}

/// Lance RetroArch avec des options supplémentaires (jeu en réseau : `-H --port=N`, `-C 127.0.0.1 --port=N`).
pub fn launch_retroarch_with(config: &Config, system: &str, rom: &Path, extra: &[String]) -> LaunchOutcome {
    let mut outcome = LaunchOutcome::default();
    let configured = config.retroarch.path.trim();
    let Some(exe) = detect::retroarch_executable(configured) else {
        let detected = detect::find_retroarch(None);
        outcome.message = if configured.is_empty() {
            "RetroArch n'est pas configuré.\n\nInstalle-le depuis l'onglet « Composants », ou indique « retroarch.exe » dans les paramètres — le diagnostic liste ce que le launcher cherche.".to_string()
        } else {
            format!("RetroArch est introuvable à l'emplacement configuré :\n{configured}\n\nParamètres → RetroArch : choisis « retroarch.exe ».")
        };
        if let Some(found) = detected {
            outcome.message.push_str(&format!("\n\nDétecté : {found}"));
        }
        return outcome; // on essaie quand même l'émulateur natif
    };
    let Some(core) = detect::resolve_core_path(&config.retroarch.cores_dir, system) else {
        let listing: Vec<String> = detect::cores_dirs(&exe).iter().map(|d| format!("  · {}", d.display())).collect();
        outcome.message = format!(
            "Core RetroArch introuvable pour « {system} ».\nCore attendu : {}\nDossiers consultés :\n{}\n\nOuvre l'onglet « Composants » pour l'installer (ou répare l'installation).",
            detect::core_names_for(system),
            if listing.is_empty() { "  (aucun dossier de cores trouvé)".to_string() } else { listing.join("\n") }
        );
        return outcome;
    };
    let mut command = detect::retroarch_command(&exe);
    command.push("-L".into());
    command.push(core.to_string_lossy().to_string());
    command.extend(extra.iter().cloned());
    command.push(rom.to_string_lossy().to_string());
    let working = (!detect::is_flatpak(&exe)).then(|| Path::new(&exe).parent().map(|p| p.to_path_buf())).flatten();
    match start_detached(&command, working.as_deref()) {
        Ok(()) => {
            outcome.ok = true;
            outcome.message = format!("Lancé dans RetroArch (core {})", core.file_stem().and_then(|n| n.to_str()).unwrap_or("?"));
        }
        Err(e) => outcome.message = e,
    }
    outcome
}

pub fn launch_game(config: &Config, system: &str, rom: &Path) -> LaunchOutcome {
    let prefer_native = config.prefer_native_for.iter().any(|s| s == system);
    let mut errors = Vec::new();
    let order: [fn(&Config, &str, &Path) -> LaunchOutcome; 2] =
        if prefer_native { [try_native, try_retroarch] } else { [try_retroarch, try_native] };
    for attempt in order {
        let outcome = attempt(config, system, rom);
        if outcome.ok {
            return outcome;
        }
        if !outcome.message.is_empty() {
            errors.push(outcome.message);
        }
    }
    LaunchOutcome {
        ok: false,
        message: if errors.is_empty() {
            "Aucun émulateur disponible.\n\nInstalle RetroArch depuis l'onglet « Composants » ou configure un émulateur natif dans les paramètres, puis réessaie.".into()
        } else {
            errors.join("\n\n")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_configured_gives_actionable_message() {
        let outcome = launch_game(&Config::default(), "nes", Path::new("x.nes"));
        assert!(!outcome.ok);
        assert!(outcome.message.contains("RetroArch"), "{}", outcome.message);
    }

    #[test]
    fn zipped_ds_rom_is_refused_by_native_emulator() {
        let mut config = Config::default();
        config.emulators.insert("nds".into(), crate::config::Emulator { path: "x".into(), ..Default::default() });
        assert!(!try_native(&config, "nds", Path::new("a.zip")).message.is_empty());
    }
}
