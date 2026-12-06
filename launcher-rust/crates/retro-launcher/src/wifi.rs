//! Onglet « Wi-Fi » : parties DS en réseau local à distance (tunnel du moteur `retro-vwifi`), salons
//! publics et catalogue de compatibilité. Tout le réseau tourne dans des fils ; l'interface lit leurs messages.

use crate::theme::*;
use eframe::egui::{self, Color32, RichText};
use retro_core::catalog::{self, Game, Library};
use retro_core::config::Config;
use retro_core::download::{self, Expect};
use retro_core::{extract, launch, paths};
use retro_vwifi::gate::Quality;
use retro_vwifi::identity::{format_mac, UserId};
use retro_vwifi::rooms::{CompatEntry, RoomInfo, Rooms, DEFAULT_SERVER};
use retro_vwifi::session::{self, Event};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;

const HOST_PORT: u16 = 55440;
const JOIN_PORT: u16 = 55441;
const MAX_LISTED_GAMES: usize = 150;

enum Msg {
    Event(Event),
    Done(Result<(), String>),
    Rooms(Result<Vec<RoomInfo>, String>),
    Compat(Result<Vec<CompatEntry>, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Host,
    Guest,
}

pub struct Wifi {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    user: UserId,
    server: String,
    host_game: Option<String>,
    join_game: Option<String>,
    host_filter: String,
    join_filter: String,
    code_input: String,
    private: bool,
    rooms: Option<Vec<RoomInfo>>,
    compat: Option<Vec<CompatEntry>>,
    net_note: String,
    stop: Option<Arc<AtomicBool>>,
    role: Role,
    log: Vec<String>,
    code: Option<String>,
    guest: Option<String>,
    link: Option<(Option<f64>, Option<Quality>)>,
    result: Option<String>,
    loaded: bool,
}

fn state_label(state: &str) -> (&'static str, Color32) {
    match state {
        "supported" => ("Supporté", OK),
        "experimental" => ("Expérimental", WARN),
        "lan-only" => ("LAN seulement", ACCENT),
        "unsupported" => ("Non supporté", BAD),
        _ => ("Non testé", MUTED),
    }
}

fn ds_games(library: Option<&Library>) -> Vec<Game> {
    let Some(sys) = library.and_then(|l| l.systems.iter().find(|s| s.id == "nds")) else { return Vec::new() };
    let mut games: Vec<Game> = sys.games.iter().map(|g| Game { system: "nds".into(), ..g.clone() }).collect();
    games.sort_by_key(|g| g.display_title().to_lowercase());
    games
}

/// Liste déroulante filtrée de jeux DS ; renvoie vrai si la sélection a changé.
fn game_picker(ui: &mut egui::Ui, id: &str, games: &[Game], filter: &mut String, selected: &mut Option<String>) {
    ui.add(egui::TextEdit::singleline(filter).hint_text("Filtrer les jeux DS…").desired_width(f32::INFINITY));
    let current = selected.as_deref().and_then(|k| games.iter().find(|g| g.key() == k)).map(|g| g.display_title().to_string()).unwrap_or_else(|| "Choisir un jeu…".into());
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(current).show_ui(ui, |ui| {
        let q = filter.trim().to_lowercase();
        for g in games.iter().filter(|g| q.is_empty() || g.display_title().to_lowercase().contains(&q)).take(MAX_LISTED_GAMES) {
            ui.selectable_value(selected, Some(g.key()), g.display_title());
        }
    });
}

/// Télécharge la ROM si besoin et renvoie un fichier que le core sait ouvrir (un .zip DS est extrait).
fn ensure_rom(config: &Config, game: &Game, stop: &AtomicBool, tx: &Sender<Msg>, ctx: &egui::Context) -> Result<(PathBuf, u32), String> {
    let path = catalog::rom_path_for(config, game).map_err(|e| format!("{e} — indique le dossier des ROMs dans Paramètres."))?;
    if !path.is_file() {
        if !config.download_missing_roms {
            return Err(format!("ROM absente : {}", path.display()));
        }
        let url = catalog::rom_url(config.site(), &game.system, &game.file);
        let expect = Expect { max_bytes: Some(4 * 1024 * 1024 * 1024), ..Default::default() };
        let (tx2, ctx2) = (tx.clone(), ctx.clone());
        download::download(&retro_core::http::site_agent(), &url, &path, &expect, stop, &mut |p| {
            let text = match p.total {
                Some(t) if t > 0 => format!("Téléchargement de la ROM : {} %", p.received * 100 / t),
                _ => format!("Téléchargement de la ROM : {}", human_size(p.received)),
            };
            let _ = tx2.send(Msg::Event(Event::Info(text)));
            ctx2.request_repaint();
        })
        .map_err(|e| e.to_string())?;
    }
    let rom = if path.extension().map(|e| e.eq_ignore_ascii_case("zip")).unwrap_or(false) {
        let dest = paths::cache_dir().join("wifi-rom").join(path.file_stem().and_then(|s| s.to_str()).unwrap_or("rom"));
        let records = extract::extract_zip_all(&path, &dest).map_err(|e| e.to_string())?;
        let nds = records.iter().find(|r| r.path.to_lowercase().ends_with(".nds")).ok_or("Aucun fichier .nds dans l'archive.")?;
        dest.join(&nds.path)
    } else {
        path
    };
    let crc = std::fs::read(&rom).map(|b| crc32fast::hash(&b)).map_err(|e| e.to_string())?;
    Ok((rom, crc))
}

impl Wifi {
    pub fn new() -> Wifi {
        let (tx, rx) = channel();
        Wifi {
            tx, rx,
            user: UserId::load_or_create(&paths::config_dir().join("wifi-id.txt")),
            server: DEFAULT_SERVER.to_string(),
            host_game: None, join_game: None, host_filter: String::new(), join_filter: String::new(),
            code_input: String::new(), private: true, rooms: None, compat: None, net_note: String::new(),
            stop: None, role: Role::Host, log: Vec::new(), code: None, guest: None, link: None, result: None, loaded: false,
        }
    }

    fn running(&self) -> bool {
        self.stop.is_some()
    }

    fn reset_session(&mut self, role: Role) {
        self.role = role;
        self.log.clear();
        self.code = None;
        self.guest = None;
        self.link = None;
        self.result = None;
    }

    /// Lit les messages des fils. À appeler à chaque image.
    pub fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Event(e) => match e {
                    Event::Info(t) => {
                        // Les mises à jour de progression remplacent la dernière ligne au lieu de s'empiler.
                        if t.starts_with("Téléchargement de la ROM") && self.log.last().map(|l| l.starts_with("Téléchargement de la ROM")).unwrap_or(false) {
                            self.log.pop();
                        }
                        self.log.push(t)
                    }
                    Event::Code(c) => {
                        self.log.push(format!("Salon créé, code {c}."));
                        self.code = Some(c);
                    }
                    Event::Guest(n) => {
                        self.log.push(format!("{n} a rejoint le salon."));
                        self.guest = Some(n);
                    }
                    Event::Linked { rtt_ms, quality } => {
                        self.log.push(match rtt_ms {
                            Some(ms) => format!("Lien direct établi, latence {ms:.1} ms."),
                            None => "Lien direct établi, latence non mesurée.".into(),
                        });
                        self.link = Some((rtt_ms, quality));
                    }
                    Event::Ready => self.log.push("Lancement de RetroArch…".into()),
                    Event::Ended(t) => self.result = Some(t),
                },
                Msg::Done(r) => {
                    self.stop = None;
                    if let Err(e) = r {
                        self.result = Some(format!("Échec : {e}"));
                    }
                }
                Msg::Rooms(Ok(r)) => {
                    self.rooms = Some(r);
                    self.net_note.clear();
                }
                Msg::Rooms(Err(e)) => self.net_note = format!("Serveur de salons injoignable : {e}"),
                Msg::Compat(Ok(c)) => self.compat = Some(c),
                Msg::Compat(Err(_)) => {}
            }
        }
        let _ = ctx;
    }

    fn fetch_rooms(&self, ctx: &egui::Context) {
        let (tx, server, ctx) = (self.tx.clone(), self.server.clone(), ctx.clone());
        thread::spawn(move || {
            let rooms = Rooms::new(&server);
            let _ = tx.send(Msg::Rooms(rooms.list().map_err(|e| e.to_string())));
            let _ = tx.send(Msg::Compat(rooms.compat().map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    fn start(&mut self, ctx: &egui::Context, config: &Config, role: Role, game: Game, code: String) {
        self.reset_session(role);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let (tx, ctx, config, server, user, private) = (self.tx.clone(), ctx.clone(), config.clone(), self.server.clone(), self.user.clone(), self.private);
        thread::spawn(move || {
            let emit_tx = tx.clone();
            let emit_ctx = ctx.clone();
            let send = move |e: Event| {
                let _ = emit_tx.send(Msg::Event(e));
                emit_ctx.request_repaint();
            };
            let (rom, crc) = match ensure_rom(&config, &game, &stop, &tx, &ctx) {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(Msg::Done(Err(e)));
                    ctx.request_repaint();
                    return;
                }
            };
            let mut params = session::Params { server, user, ra_port: if role == Role::Host { HOST_PORT } else { JOIN_PORT }, endpoint: None };
            let args: Vec<String> = if role == Role::Host { vec!["-H".into(), format!("--port={HOST_PORT}")] } else { vec!["-C".into(), "127.0.0.1".into(), format!("--port={JOIN_PORT}")] };
            let launch_stop = stop.clone();
            let launch_ra = |send: &dyn Fn(Event)| {
                let outcome = launch::launch_retroarch_with(&config, "nds", &rom, &args);
                if !outcome.ok {
                    send(Event::Info(outcome.message));
                    launch_stop.store(true, Ordering::Relaxed);
                }
            };
            let result = if role == Role::Host {
                params.endpoint = None;
                let crc_text = format!("{crc:08x}");
                session::host(&params, game.display_title(), Some(&crc_text), private, &stop, &mut |e| {
                    let first = matches!(e, Event::Code(_));
                    send(e);
                    if first {
                        launch_ra(&send);
                    }
                })
            } else {
                session::join(&params, &code, &stop, &mut |e| {
                    let ready = matches!(e, Event::Ready);
                    send(e);
                    if ready {
                        launch_ra(&send);
                    }
                })
            };
            let _ = tx.send(Msg::Done(result.map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, config: &Config, library: Option<&Library>) {
        let ctx = ui.ctx().clone();
        if !self.loaded {
            self.loaded = true;
            self.fetch_rooms(&ctx);
        }
        let games = ds_games(library);
        page_title(ui, "Wi-Fi virtuel", "Parties DS en réseau local, à distance. Expérimental : réservé aux joueurs proches, avec moins de 18 ms de latence.");
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.running() || self.result.is_some() {
                self.session_card(ui);
            }
            if !self.running() {
                ui.columns(2, |cols| {
                    self.host_card(&mut cols[0], &ctx, config, &games);
                    self.join_card(&mut cols[1], &ctx, config, &games);
                });
            }
            self.rooms_card(ui, &ctx, config, &games);
            self.compat_card(ui);
            ui.label(RichText::new(format!("Identité : {} · MAC virtuelle {}", self.user.network_nick(), format_mac(self.user.virtual_mac()))).color(MUTED).small());
        });
    }

    fn session_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if self.role == Role::Host { "Ton salon" } else { "Salon rejoint" }).strong().size(18.0).color(INK));
                if let Some((ms, q)) = &self.link {
                    let (text, color) = match q {
                        Some(Quality::Good) => ("Latence bonne", OK),
                        Some(Quality::Experimental) => ("Latence limite", WARN),
                        Some(Quality::Blocked) => ("Trop lent", BAD),
                        None => ("Latence inconnue", MUTED),
                    };
                    chip(ui, &format!("{text}{}", ms.map(|m| format!(" · {m:.1} ms")).unwrap_or_default()), color);
                }
            });
            if let Some(code) = self.code.clone() {
                ui.horizontal(|ui| {
                    ui.label("Code à donner :");
                    ui.label(RichText::new(&code).monospace().strong().size(28.0).color(ACCENT));
                    if button(ui, "Copier", false).clicked() {
                        ui.ctx().copy_text(code);
                    }
                });
            }
            for line in self.log.iter().rev().take(6).rev() {
                ui.label(RichText::new(line).color(MUTED));
            }
            if matches!(self.link, Some((_, Some(Quality::Blocked)))) {
                ui.label(RichText::new("Le chemin dépasse la fenêtre de 25 ms du core : la partie risque de ne pas démarrer.").color(BAD));
            }
            if let Some(r) = &self.result {
                ui.label(RichText::new(r).strong());
            }
            if let Some(stop) = &self.stop {
                if button(ui, "Arrêter la session", false).clicked() {
                    stop.store(true, Ordering::Relaxed);
                }
            } else if button(ui, "Fermer", false).clicked() {
                self.result = None;
            }
        });
    }

    fn host_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, config: &Config, games: &[Game]) {
        card(ui, |ui| {
            ui.label(RichText::new("Créer un salon").strong().size(18.0).color(INK));
            ui.label(RichText::new("Tu héberges : RetroArch s'ouvre avec le jeu choisi.").color(MUTED));
            game_picker(ui, "host_game", games, &mut self.host_filter, &mut self.host_game);
            ui.checkbox(&mut self.private, "Salon privé (visible seulement avec le code)");
            let game = self.host_game.as_deref().and_then(|k| games.iter().find(|g| g.key() == k)).cloned();
            ui.add_enabled_ui(game.is_some(), |ui| {
                if button(ui, "Créer le salon", true).clicked() {
                    if let Some(g) = game {
                        self.start(ctx, config, Role::Host, g, String::new());
                    }
                }
            });
        });
    }

    fn join_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, config: &Config, games: &[Game]) {
        card(ui, |ui| {
            ui.label(RichText::new("Rejoindre").strong().size(18.0).color(INK));
            ui.label(RichText::new("Entre le code de l'hôte et choisis le même jeu.").color(MUTED));
            ui.add(egui::TextEdit::singleline(&mut self.code_input).hint_text("CODE à 6 caractères").desired_width(f32::INFINITY));
            game_picker(ui, "join_game", games, &mut self.join_filter, &mut self.join_game);
            let game = self.join_game.as_deref().and_then(|k| games.iter().find(|g| g.key() == k)).cloned();
            let code = self.code_input.trim().to_uppercase();
            ui.add_enabled_ui(game.is_some() && code.len() == 6, |ui| {
                if button(ui, "Rejoindre", true).clicked() {
                    if let Some(g) = game {
                        self.start(ctx, config, Role::Guest, g, code);
                    }
                }
            });
        });
    }

    fn rooms_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, config: &Config, games: &[Game]) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Salons publics").strong().size(18.0).color(INK));
                if button(ui, "Actualiser", false).clicked() {
                    self.fetch_rooms(ctx);
                }
            });
            if !self.net_note.is_empty() {
                ui.label(RichText::new(&self.net_note).color(BAD));
            }
            let Some(rooms) = self.rooms.clone() else {
                ui.label(RichText::new("Chargement…").color(MUTED));
                return;
            };
            if rooms.is_empty() {
                ui.label(RichText::new("Aucun salon public pour le moment.").color(MUTED));
            }
            for r in rooms {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&r.game).strong());
                    ui.label(RichText::new(format!("hôte {}", r.host)).color(MUTED));
                    let (text, color) = state_label(&r.compat);
                    chip(ui, text, color);
                    ui.label(RichText::new(format!("{}/{} · {}", r.players, r.max_players, if r.status == "playing" { "en jeu" } else { "en attente" })).color(MUTED));
                    if let Some(ms) = r.latency_ms {
                        ui.label(RichText::new(format!("{ms:.1} ms")).color(MUTED));
                    }
                    let local = games.iter().find(|g| g.display_title() == r.game).cloned();
                    ui.add_enabled_ui(!self.running() && r.status == "waiting" && local.is_some(), |ui| {
                        if button(ui, "Rejoindre", true).clicked() {
                            if let Some(g) = local.clone() {
                                self.start(ctx, config, Role::Guest, g, r.code.clone());
                            }
                        }
                    });
                    if local.is_none() {
                        ui.label(RichText::new("jeu absent du catalogue").color(MUTED).small());
                    }
                });
            }
        });
    }

    fn compat_card(&self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Compatibilité testée").strong().size(18.0).color(INK));
            ui.label(RichText::new("« Supporté » n'apparaît qu'après des tests réels. Un jeu absent de la liste est « Non testé ».").color(MUTED));
            match &self.compat {
                None => {
                    ui.label(RichText::new("Chargement…").color(MUTED));
                }
                Some(list) => {
                    for c in list {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&c.title).strong());
                            let (text, color) = state_label(&c.state);
                            chip(ui, text, color);
                            ui.label(RichText::new(&c.notes).color(MUTED).small());
                        });
                    }
                }
            }
        });
    }
}
