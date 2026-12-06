//! Parcours complet « installer / réparer / mettre à jour les composants »,
//! commun à l'interface graphique et à la ligne de commande (`--setup`, `--repair`).

use crate::catalog::Library;
use crate::components::{self, Context, Event, Outcome, Report, Status};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::manifest::{self, Manifest};
use std::sync::atomic::AtomicBool;

/// Consoles équipées quand la bibliothèque du site est injoignable.
pub const FALLBACK_SYSTEMS: &[&str] = &["nes", "snes", "gb", "gbc", "gba", "genesis"];

pub fn load_manifest(site: &str) -> Result<(Manifest, bool)> {
    match manifest::fetch(site) {
        Ok(m) => Ok((m, true)),
        // Hors ligne : on garde le dernier manifeste vérifié. Une signature fausse ou un rejeu
        // ne doivent jamais être masqués par ce repli.
        Err(offline @ (Error::Http(_) | Error::Io(_))) => match manifest::cached() {
            Some(m) => Ok((m, false)),
            None => Err(offline),
        },
        Err(other) => Err(other),
    }
}

/// Prépare le contexte : manifeste vérifié, index officiel des cores, consoles du site.
pub fn context(config: &Config) -> Result<(Context, Vec<String>, Vec<String>)> {
    let mut notes = Vec::new();
    let (manifest, online) = load_manifest(config.site())?;
    if !online {
        notes.push("Site injoignable : manifeste en cache utilisé.".to_string());
    }
    let index = match components::fetch_index(&manifest) {
        Ok(index) => Some(index),
        Err(e) => {
            notes.push(format!("Index officiel des cores injoignable ({e}) : seuls les composants déjà vérifiés sont gérés."));
            None
        }
    };
    let systems = match Library::fetch(config.site()) {
        Ok(lib) => {
            let s = components::systems_from_library(&lib);
            if s.is_empty() { FALLBACK_SYSTEMS.iter().map(|s| s.to_string()).collect() } else { s }
        }
        Err(_) => {
            notes.push("Bibliothèque du site injoignable : consoles courantes proposées.".to_string());
            FALLBACK_SYSTEMS.iter().map(|s| s.to_string()).collect()
        }
    };
    let root = config.components_path();
    Ok((Context { root, manifest, index, config: config.clone() }, systems, notes))
}

/// Installe ce qui manque ou est endommagé ; `update` y ajoute les composants périmés.
/// Met la configuration à jour pour pointer vers les composants gérés.
pub fn run(config: &mut Config, update: bool, events: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Report> {
    let (ctx, systems, notes) = context(config)?;
    for note in notes {
        events(Event::Step(note));
    }
    let infos = components::scan(&ctx, &systems);
    let ids = components::pending_ids(&infos, update);
    events(Event::Plan(ids.clone()));
    let report = if ids.is_empty() {
        Report::default()
    } else {
        components::install(&ctx, &ids, false, events, cancel)?
    };
    if components::apply_to_config(&ctx.root, config) {
        config.save()?;
    }
    if report.failed().len() == report.outcomes.len() && !report.outcomes.is_empty() {
        return Err(Error::Invalid("Aucun composant n'a pu être installé.".into()));
    }
    Ok(report)
}

/// Réinstalle précisément ces composants (même s'ils semblent sains) : bouton « Réparer ».
pub fn run_ids(config: &mut Config, ids: &[String], events: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Report> {
    let (ctx, _systems, notes) = context(config)?;
    for note in notes {
        events(Event::Step(note));
    }
    events(Event::Plan(ids.to_vec()));
    let report = components::install(&ctx, ids, true, events, cancel)?;
    if components::apply_to_config(&ctx.root, config) {
        config.save()?;
    }
    Ok(report)
}

pub fn describe(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Installed => "installé".into(),
        Outcome::Skipped(why) => format!("ignoré ({why})"),
        Outcome::Failed(why) => format!("ÉCHEC : {why}"),
    }
}

pub fn status_label(status: &Status) -> String {
    match status {
        Status::Missing => "absent".into(),
        Status::Ok => "à jour".into(),
        Status::Outdated => "mise à jour disponible".into(),
        Status::Damaged(why) => format!("endommagé ({why})"),
        Status::External(path) => format!("utilisé tel quel ({path})"),
    }
}

/// Progression globale (0-100) d'une installation, pondérée par la taille des composants.
#[derive(Default)]
pub struct Tracker {
    weights: Vec<(String, f64)>,
    fractions: std::collections::HashMap<String, f64>,
}

impl Tracker {
    pub fn feed(&mut self, event: &Event) {
        match event {
            Event::Plan(ids) => {
                self.weights = ids.iter().map(|id| (id.clone(), if id == components::RETROARCH_ID { 100.0 } else { 5.0 })).collect();
                self.fractions.clear();
            }
            Event::Progress { id, done, total: Some(total) } if *total > 0 => {
                // Le téléchargement compte pour 70 %, l'extraction pour 30 % (RetroArch seulement).
                let frac = *done as f64 / *total as f64;
                self.fractions.insert(id.clone(), frac.min(1.0));
            }
            Event::Finished { id, .. } => {
                self.fractions.insert(id.clone(), 1.0);
            }
            _ => {}
        }
    }

    pub fn percent(&self) -> u32 {
        let total: f64 = self.weights.iter().map(|(_, w)| w).sum();
        if total <= 0.0 {
            return 0;
        }
        let done: f64 = self.weights.iter().map(|(id, w)| w * self.fractions.get(id).copied().unwrap_or(0.0)).sum();
        ((done / total) * 100.0).round().clamp(0.0, 100.0) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_weights_big_components_more() {
        let mut t = Tracker::default();
        assert_eq!(t.percent(), 0);
        t.feed(&Event::Plan(vec!["retroarch".into(), "core:a".into()]));
        t.feed(&Event::Progress { id: "retroarch".into(), done: 50, total: Some(100) });
        assert_eq!(t.percent(), 48); // 100*0.5 / 105
        t.feed(&Event::Finished { id: "retroarch".into(), outcome: Outcome::Installed });
        t.feed(&Event::Finished { id: "core:a".into(), outcome: Outcome::Installed });
        assert_eq!(t.percent(), 100);
    }
}
