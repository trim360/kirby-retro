//! Commandes sans fenêtre : installation, réparation, diagnostic, protocole, mise à jour.

use crate::{app, VERSION};
use retro_core::components::{self, Event};
use retro_core::config::Config;
use retro_core::{diagnostic, protocol, setup, update};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Rattache la sortie texte au terminal qui a lancé le programme (application « fenêtre » sous Windows).
pub fn attach_console() {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn AttachConsole(process_id: u32) -> i32;
        }
        unsafe {
            AttachConsole(u32::MAX);
        }
    }
}

fn option(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

pub fn install_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

/// Écrit l'avancement pour l'installateur (page de progression) : un petit JSON remplacé à chaque fois.
fn write_progress(file: &Option<String>, percent: u32, step: &str, done: bool, error: Option<&str>) {
    let Some(file) = file else { return };
    let json = serde_json::json!({ "percent": percent, "step": step, "done": done, "error": error });
    let tmp = format!("{file}.tmp");
    if fs::write(&tmp, json.to_string()).is_ok() {
        let _ = fs::rename(&tmp, file);
    }
}

fn components_run(update_all: bool, only: Vec<String>, progress_file: Option<String>) -> i32 {
    let mut config = Config::load();
    let mut tracker = setup::Tracker::default();
    let cancel = AtomicBool::new(false);
    let mut last_step = String::from("Préparation…");
    write_progress(&progress_file, 0, &last_step, false, None);
    let mut on_event = |event: Event| {
        tracker.feed(&event);
        match &event {
            Event::Step(text) => {
                println!("{text}");
                last_step = text.clone();
            }
            Event::Finished { id, outcome } => println!("{id} : {}", setup::describe(outcome)),
            _ => {}
        }
        write_progress(&progress_file, tracker.percent(), &last_step, false, None);
    };
    let result = if only.is_empty() { setup::run(&mut config, update_all, &mut on_event, &cancel) } else { setup::run_ids(&mut config, &only, &mut on_event, &cancel) };
    match result {
        Ok(report) => {
            let failed = report.failed().len();
            println!("Terminé : {} installé(s), {} échec(s).", report.installed(), failed);
            write_progress(&progress_file, 100, "Terminé", true, if failed > 0 { Some("Certains composants n'ont pas pu être installés.") } else { None });
            i32::from(failed > 0)
        }
        Err(e) => {
            eprintln!("Échec : {e}");
            write_progress(&progress_file, tracker.percent(), &last_step, true, Some(&e.to_string()));
            1
        }
    }
}

/// Lance la nouvelle version avec `--version` : elle doit répondre le numéro attendu.
pub fn startup_check(install: &Path, expected: &str) -> retro_core::error::Result<()> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| install.join(n))).unwrap_or_else(|| install.join("retro-launcher.exe"));
    let mut child = Command::new(&exe).arg("--version").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| retro_core::error::Error::Invalid(e.to_string()))?;
    let started = std::time::Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > std::time::Duration::from_secs(15) {
            let _ = child.kill();
            return Err(retro_core::error::Error::Invalid("pas de réponse".into()));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let output = child.wait_with_output()?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() && said == expected { Ok(()) } else { Err(retro_core::error::Error::Invalid(format!("réponse inattendue : « {said} »"))) }
}

fn self_update(check_only: bool) -> i32 {
    let config = Config::load();
    let manifest = match setup::load_manifest(config.site()) {
        Ok((m, _)) => m,
        Err(e) => {
            eprintln!("Manifeste indisponible : {e}");
            return 1;
        }
    };
    let Some(release) = manifest.launcher.clone().filter(|r| update::is_newer(&r.version, VERSION)) else {
        println!("Le launcher est à jour ({VERSION}).");
        return 0;
    };
    println!("Mise à jour disponible : {VERSION} → {}", release.version);
    if check_only {
        return 0;
    }
    let work = retro_core::paths::cache_dir().join("update");
    let cancel = AtomicBool::new(false);
    let staged = update::stage(config.site(), &release, &work, &cancel, &mut |_, _| {});
    let result = staged.and_then(|dir| update::apply_checked(&install_dir(), &dir, VERSION, &release.version, |d| startup_check(d, &release.version)));
    match result {
        Ok(_) => {
            println!("Mise à jour installée : relance le launcher pour l'utiliser.");
            0
        }
        Err(e) => {
            eprintln!("Mise à jour impossible : {e}");
            1
        }
    }
}

pub fn run(args: Vec<String>) -> i32 {
    if has(&args, "--version") {
        println!("{VERSION}");
        return 0;
    }
    if has(&args, "--diagnostic") {
        let config = Config::load();
        let receipts = retro_core::state::Receipts::load(&config.components_path());
        let list: Vec<String> = receipts.components.iter().map(|(id, r)| format!("{id} {}", r.version)).collect();
        println!("{}", diagnostic::report(&config, VERSION, &list));
        return 0;
    }
    if has(&args, "--install-protocol") {
        return match protocol::install_protocol() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        };
    }
    if has(&args, "--uninstall-protocol") {
        return i32::from(protocol::uninstall_protocol().is_err());
    }
    if has(&args, "--setup") || has(&args, "--repair") {
        let only: Vec<String> = args.windows(2).filter(|w| w[0] == "--component").map(|w| w[1].clone()).collect();
        return components_run(has(&args, "--update-components"), only, option(&args, "--progress-file"));
    }
    if has(&args, "--update-components") {
        return components_run(true, Vec::new(), option(&args, "--progress-file"));
    }
    if has(&args, "--verify") {
        let config = Config::load();
        let problems = components::verify(&config.components_path(), true);
        for p in &problems {
            println!("{} : {} ({})", p.component, p.path, p.reason);
        }
        println!("{} problème(s).", problems.len());
        return i32::from(!problems.is_empty());
    }
    if has(&args, "--check-update") {
        return self_update(true);
    }
    if has(&args, "--self-update") {
        return self_update(false);
    }
    // Lien kirbyretro://play?... (ou chemin brut) : ouvre la fenêtre et lance le jeu.
    let autoplay = args.iter().find(|a| protocol::is_game_url(a)).and_then(|a| protocol::parse_game_url(a));
    // Seul le démarrage de la fenêtre compte pour valider (ou annuler) une mise à jour.
    let rolled_back = match update::startup(&install_dir()) {
        update::Startup::RolledBack(p) => Some(format!("La version {} n'a pas démarré correctement : retour à la version {}.", p.to, p.from)),
        update::Startup::Probation(_) | update::Startup::Normal => None,
    };
    app::run(autoplay, rolled_back)
}
