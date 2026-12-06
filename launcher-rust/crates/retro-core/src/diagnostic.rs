//! Texte de diagnostic : ce que le launcher voit (RetroArch, cores, émulateurs, composants).

use crate::config::Config;
use crate::detect::{self, native_path};
use crate::paths;
use std::path::Path;

pub fn report(config: &Config, version: &str, components: &[String]) -> String {
    let configured = config.retroarch.path.trim();
    let cores_configured = config.retroarch.cores_dir.trim();
    let exe = detect::retroarch_executable(configured);
    let detected = detect::find_retroarch(Some(&config.components_path().join("retroarch")));
    let mut lines: Vec<String> = vec![
        "Kirby Retro Launcher — diagnostic".into(),
        format!("Version : {version}"),
        format!("Système : {} ({})", std::env::consts::OS, std::env::consts::ARCH),
        format!("Configuration : {}", native_path(&paths::config_path())),
        format!("Site : {}", config.site_url),
        format!("Dossier ROMs : {}", config.roms_dir),
        format!("Composants : {}", native_path(&config.components_path())),
        String::new(),
        format!(
            "RetroArch choisi : {}",
            exe.clone().unwrap_or_else(|| format!("introuvable — à corriger dans les paramètres (valeur : {configured})"))
        ),
        format!("Détecté automatiquement : {}", detected.unwrap_or_else(|| "(rien trouvé)".into())),
        String::new(),
        "Dossiers de cores :".into(),
    ];
    let dirs = detect::cores_dirs(exe.as_deref().unwrap_or(configured));
    if dirs.is_empty() {
        lines.push("  · (aucun dossier trouvé)".into());
    }
    lines.extend(dirs.iter().map(|d| format!("  · {}", native_path(d))));
    if !cores_configured.is_empty() {
        let state = if Path::new(cores_configured).is_dir() { "ok" } else { "introuvable" };
        lines.push(format!("Dossier choisi à la main : {cores_configured} ({state})"));
    }
    lines.push(String::new());
    lines.push("Cores par console :".into());
    for (system, _) in detect::RETROARCH_CORES {
        let core = detect::resolve_core_path(cores_configured, system);
        lines.push(format!(
            "  · {system} : {}",
            core.and_then(|c| c.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_else(|| "(absent)".into())
        ));
    }
    lines.push(String::new());
    lines.push("Émulateurs natifs :".into());
    let mut native_lines = Vec::new();
    for (system, _) in detect::NATIVE_HINTS {
        let chosen = config.emulators.get(*system).map(|e| e.path.clone()).unwrap_or_default();
        let found = detect::find_native(system);
        if chosen.is_empty() && found.is_none() {
            continue;
        }
        native_lines.push(format!(
            "  · {system} : {}{}",
            if chosen.is_empty() { "(non configuré)".to_string() } else { chosen },
            found.map(|f| format!(" — détecté : {}", native_path(&f))).unwrap_or_default()
        ));
    }
    lines.push(if native_lines.is_empty() { "  · (aucun)".into() } else { native_lines.join("\n") });
    if !components.is_empty() {
        lines.push(String::new());
        lines.push("Composants gérés :".into());
        lines.extend(components.iter().map(|c| format!("  · {c}")));
    }
    lines.push(String::new());
    lines.push("Configuration complète :".into());
    lines.push(serde_json::to_string_pretty(config).unwrap_or_default());
    lines.join("\n")
}
