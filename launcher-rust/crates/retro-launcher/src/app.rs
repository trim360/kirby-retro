//! Fenêtre principale, dans l'esprit DS/DSi du site : fond clair quadrillé, contours marine,
//! bleu d'accent, coins peu arrondis. Tout le travail réseau tourne dans des fils séparés ;
//! l'interface ne fait que lire leurs messages.

use crate::{cli, player, wifi, VERSION};
use eframe::egui::{self, Color32, RichText};

const LOGO: &[u8] = include_bytes!("../../../assets/icon-transparent-512.png");
use retro_core::catalog::{self, Game, Library};
use retro_core::components::{self, ComponentInfo, Event, Status};
use retro_core::config::Config;
use retro_core::download::{self, Expect};
use retro_core::{covers, diagnostic, launch, manifest, setup, update};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use crate::theme::*;
const COVER_W: u32 = 64;
const COVER_H: u32 = 46;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Library,
    Wifi,
    Player,
    Components,
    Downloads,
    Settings,
    Diagnostic,
    Updates,
}

#[derive(Clone, Copy, PartialEq)]
enum SortBy {
    Title,
    Console,
    Year,
    Size,
}

enum Msg {
    Library(Result<Library, String>),
    Cover { key: String, image: egui::ColorImage },
    Scan(Vec<ComponentInfo>, Vec<String>),
    Event(Event),
    InstallDone(Result<(usize, usize), String>),
    Dl { key: String, received: u64, total: Option<u64> },
    DlDone { key: String, system: String, result: Result<PathBuf, String> },
    UpdateChecked(Result<Option<manifest::Release>, String>),
    UpdateApplied(Result<String, String>),
}

struct Download {
    title: String,
    received: u64,
    total: Option<u64>,
    cancel: Arc<AtomicBool>,
}

struct CoverJob {
    key: String,
    system: String,
    file: String,
    cover_url: String,
    roms_dir: String,
    site: String,
}

pub struct App {
    config: Config,
    draft: Config,
    tab: Tab,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    cover_tx: Sender<CoverJob>,
    library: Option<Library>,
    textures: HashMap<String, egui::TextureHandle>,
    requested: HashSet<String>,
    search: String,
    console: String,
    sort: (SortBy, bool),
    selected: Option<String>,
    status: String,
    downloads: HashMap<String, Download>,
    infos: Vec<ComponentInfo>,
    scan_notes: Vec<String>,
    scanning: bool,
    installing: bool,
    install_cancel: Arc<AtomicBool>,
    tracker: setup::Tracker,
    install_log: Vec<String>,
    diag: String,
    wifi: wifi::Wifi,
    player: player::Player,
    logo: Option<egui::TextureHandle>,
    release: Option<manifest::Release>,
    update_note: String,
    autoplay: Option<(String, String)>,
    confirmed: bool,
    popup: Option<(String, String)>,
    #[cfg(debug_assertions)]
    frames: u32,
    #[cfg(debug_assertions)]
    dev_input_frame: u32,
}

pub fn run(autoplay: Option<(String, String)>, notice: Option<String>) -> i32 {
    let mut viewport = egui::ViewportBuilder::default().with_title("Retro Launcher").with_inner_size([1180.0, 740.0]).with_min_inner_size([860.0, 520.0]);
    if let Ok(img) = image::load_from_memory(LOGO) {
        let img = img.thumbnail(256, 256).to_rgba8();
        viewport = viewport.with_icon(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Retro Launcher",
        options,
        Box::new(move |cc| {
            apply(&cc.egui_ctx);
            Ok(Box::new(App::new(cc.egui_ctx.clone(), autoplay, notice)))
        }),
    );
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Impossible d'ouvrir la fenêtre : {e}");
            1
        }
    }
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Cellule de largeur fixe, contenu aligné à gauche et centré verticalement.
fn cell(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(width, COVER_H as f32), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        add(ui);
    });
}

impl App {
    fn new(ctx: egui::Context, autoplay: Option<(String, String)>, notice: Option<String>) -> App {
        let (tx, rx) = channel();
        let (cover_tx, cover_rx) = channel::<CoverJob>();
        let worker_tx = tx.clone();
        let worker_ctx = ctx.clone();
        thread::spawn(move || {
            for job in cover_rx {
                let path = covers::existing(&job.roms_dir, &job.system, &job.file).or_else(|| {
                    if job.cover_url.is_empty() { None } else { covers::fetch(&job.site, &job.system, &job.file, &job.cover_url).ok() }
                });
                if let Some(image) = path.and_then(|p| image::open(p).ok()) {
                    let thumb = image.thumbnail(COVER_W * 2, COVER_H * 2).to_rgba8();
                    let size = [thumb.width() as usize, thumb.height() as usize];
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, thumb.as_raw());
                    let _ = worker_tx.send(Msg::Cover { key: job.key, image });
                    worker_ctx.request_repaint();
                }
            }
        });
        let config = Config::load();
        let mut app = App {
            draft: config.clone(),
            config,
            tab: Tab::Library,
            tx,
            rx,
            cover_tx,
            library: None,
            textures: HashMap::new(),
            requested: HashSet::new(),
            search: String::new(),
            console: String::new(),
            sort: (SortBy::Title, true),
            selected: None,
            status: notice.clone().unwrap_or_else(|| "Chargement du catalogue…".into()),
            downloads: HashMap::new(),
            infos: Vec::new(),
            scan_notes: Vec::new(),
            scanning: false,
            installing: false,
            install_cancel: Arc::new(AtomicBool::new(false)),
            tracker: setup::Tracker::default(),
            install_log: Vec::new(),
            diag: String::new(),
            wifi: wifi::Wifi::new(),
            player: player::Player::default(),
            logo: image::load_from_memory(LOGO).ok().map(|img| {
                let rgba = img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), egui::TextureOptions::LINEAR)
            }),
            release: None,
            update_note: String::new(),
            autoplay,
            confirmed: false,
            popup: notice.map(|n| ("Mise à jour annulée".to_string(), n)),
            #[cfg(debug_assertions)]
            frames: 0,
            #[cfg(debug_assertions)]
            dev_input_frame: 0,
        };
        #[cfg(debug_assertions)]
        if let Ok(tab) = std::env::var("RETRO_DEV_TAB") {
            app.tab = match tab.as_str() { "wifi" => Tab::Wifi, "player" => Tab::Player, "components" => Tab::Components, "downloads" => Tab::Downloads, "settings" => Tab::Settings, "diagnostic" => Tab::Diagnostic, "updates" => Tab::Updates, _ => Tab::Library };
        }
        // Outil de développement (build debug) : lance directement un core dans l'onglet Lecteur.
        #[cfg(debug_assertions)]
        if let Ok(core) = std::env::var("RETRO_DEV_CORE") {
            app.player.dev_start(&ctx, core.into());
        }
        app.refresh_library(&ctx);
        app.scan(&ctx);
        app.refresh_diag();
        app
    }

    fn refresh_library(&mut self, ctx: &egui::Context) {
        self.status = "Chargement du catalogue…".into();
        let (tx, site, ctx) = (self.tx.clone(), self.config.site().to_string(), ctx.clone());
        thread::spawn(move || {
            let _ = tx.send(Msg::Library(Library::fetch(&site).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    fn scan(&mut self, ctx: &egui::Context) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let (tx, config, ctx) = (self.tx.clone(), self.config.clone(), ctx.clone());
        thread::spawn(move || {
            let msg = match setup::context(&config) {
                Ok((c, systems, notes)) => Msg::Scan(components::scan(&c, &systems), notes),
                Err(e) => Msg::Scan(Vec::new(), vec![format!("Manifeste indisponible : {e}")]),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn refresh_diag(&mut self) {
        let receipts = retro_core::state::Receipts::load(&self.config.components_path());
        let list: Vec<String> = receipts.components.iter().map(|(id, r)| format!("{id} {}", r.version)).collect();
        self.diag = diagnostic::report(&self.config, VERSION, &list);
    }

    fn start_install(&mut self, ctx: &egui::Context, ids: Option<Vec<String>>, update_all: bool) {
        if self.installing {
            return;
        }
        self.installing = true;
        self.install_log.clear();
        self.tracker = setup::Tracker::default();
        self.install_cancel = Arc::new(AtomicBool::new(false));
        let (tx, ctx, cancel, mut config) = (self.tx.clone(), ctx.clone(), self.install_cancel.clone(), self.config.clone());
        thread::spawn(move || {
            let mut on_event = |event: Event| {
                let _ = tx.send(Msg::Event(event));
                ctx.request_repaint();
            };
            let result = match ids {
                Some(ids) => setup::run_ids(&mut config, &ids, &mut on_event, &cancel),
                None => setup::run(&mut config, update_all, &mut on_event, &cancel),
            };
            let _ = tx.send(Msg::InstallDone(result.map(|r| (r.installed(), r.failed().len())).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    fn play(&mut self, ctx: &egui::Context, system: &str, file: &str) {
        let game = Game { system: system.into(), file: file.into(), ..Default::default() };
        let path = match catalog::rom_path_for(&self.config, &game) {
            Ok(p) => p,
            Err(e) => {
                self.popup = Some(("Dossier ROMs manquant".into(), format!("{e}\n\nOuvre « Paramètres » et indique le dossier des ROMs.")));
                return;
            }
        };
        if path.is_file() {
            self.launch(system, &path);
            return;
        }
        if !self.config.download_missing_roms {
            self.popup = Some(("ROM introuvable".into(), format!("Fichier absent :\n{}", path.display())));
            return;
        }
        let key = format!("{system}/{file}");
        if self.downloads.contains_key(&key) {
            return;
        }
        let title = self.library.as_ref().and_then(|l| l.find(system, file)).map(|g| g.display_title().to_string()).unwrap_or_else(|| file.to_string());
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.insert(key.clone(), Download { title: title.clone(), received: 0, total: None, cancel: cancel.clone() });
        self.status = format!("Téléchargement de « {title} »…");
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        let url = catalog::rom_url(self.config.site(), system, file);
        let system = system.to_string();
        thread::spawn(move || {
            let expect = Expect { max_bytes: Some(4 * 1024 * 1024 * 1024), ..Default::default() };
            let progress_tx = tx.clone();
            let progress_key = key.clone();
            let progress_ctx = ctx.clone();
            let result = download::download(&retro_core::http::site_agent(), &url, &path, &expect, &cancel, &mut |p| {
                let _ = progress_tx.send(Msg::Dl { key: progress_key.clone(), received: p.received, total: p.total });
                progress_ctx.request_repaint();
            })
            .map(|d| d.path)
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::DlDone { key, system, result });
            ctx.request_repaint();
        });
    }

    fn launch(&mut self, system: &str, rom: &std::path::Path) {
        let outcome = launch::launch_game(&self.config, system, rom);
        if outcome.ok {
            self.status = outcome.message;
        } else {
            self.status = "Lancement impossible.".into();
            self.popup = Some(("Impossible de lancer le jeu".into(), outcome.message));
        }
    }

    fn handle(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Library(Ok(library)) => {
                self.status = format!("Bibliothèque chargée — {} consoles, {} jeux.", library.systems.len(), library.total_games);
                self.library = Some(library);
                if let Some((system, file)) = self.autoplay.take() {
                    self.play(ctx, &system, &file);
                }
            }
            Msg::Library(Err(e)) => {
                self.status = "Catalogue indisponible.".into();
                self.popup = Some(("Catalogue indisponible".into(), format!("Impossible de charger la bibliothèque depuis le site.\n\n{e}\n\nVérifie la connexion, puis « Rafraîchir ».")));
            }
            Msg::Cover { key, image } => {
                let texture = ctx.load_texture(key.clone(), image, egui::TextureOptions::LINEAR);
                self.textures.insert(key, texture);
            }
            Msg::Scan(infos, notes) => {
                self.infos = infos;
                self.scan_notes = notes;
                self.scanning = false;
            }
            Msg::Event(event) => {
                self.tracker.feed(&event);
                match &event {
                    Event::Step(text) => self.install_log.push(text.clone()),
                    Event::Finished { id, outcome } => self.install_log.push(format!("{id} : {}", setup::describe(outcome))),
                    _ => {}
                }
            }
            Msg::InstallDone(result) => {
                self.installing = false;
                self.config = Config::load();
                self.draft = self.config.clone();
                self.install_log.push(match &result {
                    Ok((ok, failed)) => format!("Terminé : {ok} installé(s), {failed} échec(s)."),
                    Err(e) => format!("Échec : {e}"),
                });
                self.refresh_diag();
                self.scan(ctx);
            }
            Msg::Dl { key, received, total } => {
                if let Some(d) = self.downloads.get_mut(&key) {
                    d.received = received;
                    d.total = total;
                }
            }
            Msg::DlDone { key, system, result } => {
                let title = self.downloads.remove(&key).map(|d| d.title).unwrap_or_default();
                match result {
                    Ok(path) => self.launch(&system, &path),
                    Err(e) => {
                        self.status = format!("Téléchargement de « {title} » interrompu.");
                        if !e.contains("annul") {
                            self.popup = Some(("Téléchargement impossible".into(), e));
                        }
                    }
                }
            }
            Msg::UpdateChecked(Ok(release)) => {
                self.update_note = match &release {
                    Some(r) => format!("Version {} disponible.", r.version),
                    None => format!("Le launcher est à jour ({VERSION})."),
                };
                self.release = release;
            }
            Msg::UpdateChecked(Err(e)) => self.update_note = format!("Vérification impossible : {e}"),
            Msg::UpdateApplied(Ok(v)) => {
                self.release = None;
                self.update_note = format!("Version {v} installée. Ferme puis rouvre le launcher pour l'utiliser.");
            }
            Msg::UpdateApplied(Err(e)) => self.update_note = format!("Mise à jour impossible : {e}"),
        }
    }

    fn visible_games(&self) -> Vec<Game> {
        let Some(library) = &self.library else { return Vec::new() };
        let query = normalize(self.search.trim());
        let mut games: Vec<Game> = library
            .systems
            .iter()
            .filter(|s| self.console.is_empty() || s.id == self.console)
            .flat_map(|s| s.games.iter().map(move |g| Game { system: if g.system.is_empty() { s.id.clone() } else { g.system.clone() }, ..g.clone() }))
            .filter(|g| query.is_empty() || normalize(&format!("{} {}", g.title, g.file)).contains(&query))
            .collect();
        let label = |g: &Game| library.system(&g.system).map(|s| s.display_label().to_lowercase()).unwrap_or_default();
        let (by, asc) = self.sort;
        games.sort_by(|a, b| {
            let ord = match by {
                SortBy::Title => a.display_title().to_lowercase().cmp(&b.display_title().to_lowercase()),
                SortBy::Console => label(a).cmp(&label(b)),
                SortBy::Year => a.year.cmp(&b.year),
                SortBy::Size => a.size.cmp(&b.size),
            };
            if asc { ord } else { ord.reverse() }
        });
        games
    }

    fn library_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            let selected = self.selected.clone();
            if button(ui, "Démarrer", true).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.any()) && !ui.memory(|m| m.focused().is_some()) {
                match selected.as_deref().and_then(|k| k.split_once('/')) {
                    Some((system, file)) => self.play(&ctx, system, file),
                    None => self.status = "Sélectionne un jeu dans la liste.".into(),
                }
            }
            if button(ui, "Rafraîchir", false).clicked() {
                self.refresh_library(&ctx);
            }
            ui.label("Rechercher :");
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("titre ou fichier…").desired_width(220.0));
            ui.label("Console :");
            let current = self.library.as_ref().and_then(|l| l.system(&self.console)).map(|s| s.display_label().to_string()).unwrap_or_else(|| "Toutes les consoles".into());
            egui::ComboBox::from_id_salt("console").selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.console, String::new(), "Toutes les consoles");
                if let Some(library) = &self.library {
                    for s in &library.systems {
                        ui.selectable_value(&mut self.console, s.id.clone(), s.display_label());
                    }
                }
            });
        });
        let games = self.visible_games();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(8.0 + COVER_W as f32 + 8.0);
            for (label, by, width) in [("Titre", SortBy::Title, 300.0), ("Console", SortBy::Console, 160.0), ("Année", SortBy::Year, 60.0), ("Taille", SortBy::Size, 90.0)] {
                let arrow = if self.sort.0 == by { if self.sort.1 { " ^" } else { " v" } } else { "" };
                let mut clicked = false;
                ui.allocate_ui_with_layout(egui::vec2(width, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_width(width);
                    clicked = ui.add(egui::Button::new(RichText::new(format!("{label}{arrow}")).strong()).frame(false)).clicked();
                });
                if clicked {
                    self.sort = if self.sort.0 == by { (by, !self.sort.1) } else { (by, true) };
                }
            }
            ui.label(RichText::new(format!("{} jeu(x)", games.len())).color(MUTED));
        });
        let row_h = COVER_H as f32 + 10.0;
        let mut to_play: Option<(String, String)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, games.len(), |ui, range| {
            for game in &games[range] {
                let key = game.key();
                if !self.textures.contains_key(&key) && self.requested.insert(key.clone()) {
                    let _ = self.cover_tx.send(CoverJob { key: key.clone(), system: game.system.clone(), file: game.file.clone(), cover_url: game.cover.clone(), roms_dir: self.config.roms_dir.clone(), site: self.config.site().to_string() });
                }
                let selected = self.selected.as_deref() == Some(key.as_str());
                let console = self.library.as_ref().and_then(|l| l.system(&game.system)).map(|s| s.display_label().to_string()).unwrap_or_else(|| game.system.clone());
                let frame = egui::Frame::new().fill(if selected { ACCENT_SOFT } else { PAPER }).stroke(egui::Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { ACCENT } else { Color32::from_rgb(0xc9, 0xd5, 0xe4) })).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 4));
                let response = frame
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            cell(ui, COVER_W as f32, |ui| {
                                if let Some(t) = self.textures.get(&key) {
                                    ui.add(egui::Image::new(t).fit_to_exact_size(egui::vec2(COVER_W as f32, COVER_H as f32)));
                                }
                            });
                            cell(ui, 300.0, |ui| {
                                ui.add(egui::Label::new(RichText::new(game.display_title()).strong()).truncate());
                            });
                            cell(ui, 160.0, |ui| {
                                ui.add(egui::Label::new(console).truncate());
                            });
                            cell(ui, 60.0, |ui| {
                                ui.label(if game.year > 0 { game.year.to_string() } else { String::new() });
                            });
                            cell(ui, 90.0, |ui| {
                                ui.label(human_size(game.size));
                            });
                            ui.add(egui::Label::new(RichText::new(&game.file).color(MUTED).small()).truncate());
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if response.clicked() {
                    self.selected = Some(key.clone());
                }
                if response.double_clicked() {
                    to_play = Some((game.system.clone(), game.file.clone()));
                }
            }
        });
        if let Some((system, file)) = to_play {
            self.play(&ctx, &system, &file);
        }
    }

    fn components_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!self.installing, |ui| {
                if button(ui, "Installer ce qui manque", true).clicked() {
                    self.start_install(&ctx, None, false);
                }
                if button(ui, "Tout mettre à jour", false).clicked() {
                    self.start_install(&ctx, None, true);
                }
                if button(ui, "Réparer", false).clicked() {
                    self.start_install(&ctx, None, false);
                }
                if button(ui, "Vérifier", false).clicked() {
                    self.scan(&ctx);
                }
            });
            if self.installing && button(ui, "Annuler", false).clicked() {
                self.install_cancel.store(true, Ordering::Relaxed);
            }
        });
        for note in &self.scan_notes {
            ui.label(RichText::new(note).color(WARN));
        }
        if self.installing || !self.install_log.is_empty() {
            ui.add(egui::ProgressBar::new(self.tracker.percent() as f32 / 100.0).show_percentage());
            egui::ScrollArea::vertical().id_salt("log").max_height(110.0).stick_to_bottom(true).show(ui, |ui| {
                for line in &self.install_log {
                    ui.label(RichText::new(line).small().monospace());
                }
            });
        }
        ui.separator();
        if self.scanning {
            ui.label("Analyse en cours…");
        }
        let mut reinstall: Option<String> = None;
        egui::ScrollArea::vertical().id_salt("components").auto_shrink([false, false]).show(ui, |ui| {
            for info in &self.infos {
                egui::Frame::new().fill(PAPER).stroke(egui::Stroke::new(1.0, Color32::from_rgb(0xc9, 0xd5, 0xe4))).corner_radius(6).inner_margin(8).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&info.name).strong().size(16.0));
                            let versions = format!("Installé : {} · Disponible : {}", info.installed.as_deref().unwrap_or("—"), info.available.as_deref().unwrap_or("—"));
                            ui.label(RichText::new(versions).small().color(MUTED));
                            if !info.systems.is_empty() {
                                ui.label(RichText::new(format!("Consoles : {}", info.systems.join(", "))).small().color(MUTED));
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_enabled_ui(!self.installing, |ui| {
                                let label = match info.status {
                                    Status::Missing => "Installer",
                                    Status::Outdated => "Mettre à jour",
                                    Status::Damaged(_) => "Réparer",
                                    _ => "Réinstaller",
                                };
                                if button(ui, label, matches!(info.status, Status::Missing | Status::Outdated | Status::Damaged(_))).clicked() {
                                    reinstall = Some(info.id.clone());
                                }
                            });
                            let colour = match info.status {
                                Status::Ok => OK,
                                Status::External(_) => ACCENT,
                                Status::Outdated => WARN,
                                Status::Missing | Status::Damaged(_) => BAD,
                            };
                            ui.label(RichText::new(setup::status_label(&info.status)).color(colour).strong());
                        });
                    });
                });
            }
        });
        if let Some(id) = reinstall {
            self.start_install(&ctx, Some(vec![id]), false);
        }
    }

    fn downloads_tab(&mut self, ui: &mut egui::Ui) {
        if self.downloads.is_empty() && !self.installing {
            ui.label("Aucun téléchargement en cours.");
        }
        for d in self.downloads.values() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&d.title).strong());
                let frac = d.total.map(|t| d.received as f32 / t.max(1) as f32).unwrap_or(0.0);
                ui.add(egui::ProgressBar::new(frac).text(format!("{} / {}", human_size(d.received), d.total.map(human_size).unwrap_or_else(|| "?".into()))).desired_width(300.0));
                if button(ui, "Annuler", false).clicked() {
                    d.cancel.store(true, Ordering::Relaxed);
                }
            });
        }
        if self.installing {
            ui.label(RichText::new("Composants").strong());
            ui.add(egui::ProgressBar::new(self.tracker.percent() as f32 / 100.0).show_percentage().desired_width(400.0));
            if let Some(last) = self.install_log.last() {
                ui.label(last);
            }
        }
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("settings").num_columns(3).spacing([10.0, 10.0]).show(ui, |ui| {
            ui.label("Site");
            ui.add(egui::TextEdit::singleline(&mut self.draft.site_url).desired_width(460.0));
            ui.end_row();
            ui.label("Dossier ROMs");
            ui.add(egui::TextEdit::singleline(&mut self.draft.roms_dir).desired_width(460.0));
            if button(ui, "Parcourir…", false).clicked() {
                if let Some(dir) = rfd::FileDialog::new().set_title("Choisis le dossier des ROMs").pick_folder() {
                    self.draft.roms_dir = dir.display().to_string();
                }
            }
            ui.end_row();
            ui.label("RetroArch (retroarch.exe)");
            ui.add(egui::TextEdit::singleline(&mut self.draft.retroarch.path).desired_width(460.0));
            if button(ui, "Parcourir…", false).clicked() {
                if let Some(file) = rfd::FileDialog::new().set_title("Choisis retroarch.exe").pick_file() {
                    self.draft.retroarch.path = file.display().to_string();
                }
            }
            ui.end_row();
            ui.label("Dossier des cores");
            ui.add(egui::TextEdit::singleline(&mut self.draft.retroarch.cores_dir).desired_width(460.0));
            if button(ui, "Parcourir…", false).clicked() {
                if let Some(dir) = rfd::FileDialog::new().set_title("Choisis le dossier des cores").pick_folder() {
                    self.draft.retroarch.cores_dir = dir.display().to_string();
                }
            }
            ui.end_row();
            ui.label("Composants gérés");
            ui.add(egui::TextEdit::singleline(&mut self.draft.components_dir).hint_text("(emplacement par défaut)").desired_width(460.0));
            if button(ui, "Parcourir…", false).clicked() {
                if let Some(dir) = rfd::FileDialog::new().set_title("Choisis le dossier des composants").pick_folder() {
                    self.draft.components_dir = dir.display().to_string();
                }
            }
            ui.end_row();
        });
        ui.checkbox(&mut self.draft.download_missing_roms, "Télécharger les ROMs manquantes depuis le site");
        ui.checkbox(&mut self.draft.auto_sync_saves, "Synchroniser les sauvegardes automatiquement");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if button(ui, "Enregistrer", true).clicked() {
                match self.draft.save() {
                    Ok(()) => {
                        self.config = self.draft.clone();
                        self.status = "Paramètres enregistrés.".into();
                        self.refresh_diag();
                        self.scan(&ui.ctx().clone());
                    }
                    Err(e) => self.popup = Some(("Enregistrement impossible".into(), e.to_string())),
                }
            }
            if button(ui, "Annuler les changements", false).clicked() {
                self.draft = self.config.clone();
            }
        });
    }

    fn diagnostic_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if button(ui, "Copier", true).clicked() {
                ui.ctx().copy_text(self.diag.clone());
                self.status = "Diagnostic copié.".into();
            }
            if button(ui, "Actualiser", false).clicked() {
                self.refresh_diag();
            }
        });
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&self.diag).monospace().size(12.5)).selectable(true));
        });
    }

    fn updates_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(format!("Retro Launcher {VERSION}")).strong().size(18.0));
        ui.label("Les mises à jour sont signées : le launcher refuse tout paquet dont la signature ou l'empreinte ne correspond pas.");
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            if button(ui, "Rechercher une mise à jour", false).clicked() {
                self.update_note = "Recherche…".into();
                let (tx, site, ctx) = (self.tx.clone(), self.config.site().to_string(), ctx.clone());
                thread::spawn(move || {
                    let result = setup::load_manifest(&site).map(|(m, _)| m.launcher.filter(|r| update::is_newer(&r.version, VERSION))).map_err(|e| e.to_string());
                    let _ = tx.send(Msg::UpdateChecked(result));
                    ctx.request_repaint();
                });
            }
            if let Some(release) = self.release.clone() {
                if button(ui, &format!("Installer la {}", release.version), true).clicked() {
                    self.update_note = "Téléchargement…".into();
                    let (tx, site, ctx) = (self.tx.clone(), self.config.site().to_string(), ctx.clone());
                    thread::spawn(move || {
                        let work = retro_core::paths::cache_dir().join("update");
                        let cancel = AtomicBool::new(false);
                        let result = update::stage(&site, &release, &work, &cancel, &mut |_, _| {}).and_then(|dir| update::apply_checked(&cli::install_dir(), &dir, VERSION, &release.version, |d| cli::startup_check(d, &release.version))).map(|_| release.version.clone()).map_err(|e| e.to_string());
                        let _ = tx.send(Msg::UpdateApplied(result));
                        ctx.request_repaint();
                    });
                }
            }
        });
        if !self.update_note.is_empty() {
            ui.label(&self.update_note);
        }
        if let Some(r) = &self.release {
            if !r.notes.is_empty() {
                ui.label(RichText::new(&r.notes).color(MUTED));
            }
        }
    }
}

impl eframe::App for App {
    /// Outil de développement (build debug) : RETRO_DEV_KEYS="60:Enter:1,80:Enter:0" injecte des touches dans le flux d'entrée d'egui
    /// (numéro d'image : touche : 1 = appui, 0 = relâchement), sans toucher au clavier ni au focus de Windows.
    #[cfg(debug_assertions)]
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.dev_input_frame += 1;
        let Ok(script) = std::env::var("RETRO_DEV_KEYS") else { return };
        for step in script.split(',') {
            let mut parts = step.split(':');
            let (Some(at), Some(key), Some(down)) = (parts.next().and_then(|v| v.parse::<u32>().ok()), parts.next().and_then(egui::Key::from_name), parts.next()) else { continue };
            if at == self.dev_input_frame {
                raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: down == "1", repeat: false, modifiers: egui::Modifiers::NONE });
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(debug_assertions)]
        if let Ok(path) = std::env::var("RETRO_DEV_SHOT") {
            // Outil de développement (build debug uniquement) : capture la fenêtre sans toucher à l'écran.
            self.frames += 1;
            if self.frames == std::env::var("RETRO_DEV_SHOT_FRAME").ok().and_then(|v| v.parse().ok()).unwrap_or(90) {
                let close_ctx = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                    let rgba: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                    let _ = image::save_buffer(path, &rgba, image.width() as u32, image.height() as u32, image::ColorType::Rgba8);
                    close_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                })));
            }
            ctx.request_repaint();
        }
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(&ctx, msg);
        }
        if !self.confirmed {
            // Premier affichage réussi : la version fraîchement installée est validée.
            self.confirmed = true;
            update::confirm(&cli::install_dir());
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Q)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh_library(&ctx);
        }
        egui::Panel::left("nav").exact_size(210.0).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(SIDEBAR).inner_margin(egui::Margin::symmetric(12, 14))).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(120.0, 90.0)));
                }
                ui.label(RichText::new("Retro Launcher").strong().size(18.0).color(Color32::WHITE));
                ui.label(RichText::new(format!("version {VERSION}")).small().color(SIDEBAR_TEXT));
            });
            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            for (tab, label) in [(Tab::Library, "Bibliothèque"), (Tab::Wifi, "Wi-Fi virtuel"), (Tab::Player, "Lecteur (test)"), (Tab::Components, "Composants"), (Tab::Downloads, "Téléchargements"), (Tab::Settings, "Paramètres"), (Tab::Diagnostic, "Diagnostic"), (Tab::Updates, "Mises à jour")] {
                if nav_item(ui, label, self.tab == tab).clicked() {
                    self.tab = tab;
                    if tab == Tab::Components {
                        self.scan(&ctx);
                    }
                    if tab == Tab::Diagnostic {
                        self.refresh_diag();
                    }
                }
            }
        });
        egui::Panel::bottom("status").frame(egui::Frame::new().fill(PAPER).stroke(egui::Stroke::new(1.0, LINE)).inner_margin(egui::Margin::symmetric(14, 5))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                if !self.downloads.is_empty() {
                    ui.label(RichText::new(format!("· {} téléchargement(s)", self.downloads.len())).color(ACCENT));
                }
            });
        });
        self.wifi.pump(&ctx);
        self.player.pause(self.tab != Tab::Player);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(GROUND).inner_margin(16)).show(ui, |ui| match self.tab {
            Tab::Library => {
                page_title(ui, "Bibliothèque", "Tes jeux, téléchargés à la demande depuis le site.");
                self.library_tab(ui)
            }
            Tab::Wifi => self.wifi.ui(ui, &self.config, self.library.as_ref()),
            Tab::Player => self.player.ui(ui),
            Tab::Components => self.components_tab(ui),
            Tab::Downloads => self.downloads_tab(ui),
            Tab::Settings => self.settings_tab(ui),
            Tab::Diagnostic => self.diagnostic_tab(ui),
            Tab::Updates => self.updates_tab(ui),
        });
        if let Some((title, body)) = self.popup.clone() {
            let mut open = true;
            egui::Window::new(title).open(&mut open).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(&ctx, |ui| {
                ui.set_max_width(520.0);
                ui.label(&body);
                if button(ui, "OK", true).clicked() {
                    self.popup = None;
                }
            });
            if !open {
                self.popup = None;
            }
        }
        if !self.downloads.is_empty() || self.installing || self.scanning {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}
