//! Gestion des composants : RetroArch et cores libretro. Détecte l'existant,
//! n'installe que le nécessaire, vérifie chaque téléchargement, tient un reçu
//! de chaque fichier et sait réparer ou mettre à jour sans toucher aux données
//! de l'utilisateur (sauvegardes, états, configuration).

use crate::config::Config;
use crate::detect;
use crate::download::{self, Expect, Progress};
use crate::error::{Error, Result};
use crate::extract::{self, FileRecord};
use crate::manifest::Manifest;
use crate::pe;
use crate::state::{self, Receipt, Receipts};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

pub const RETROARCH_ID: &str = "retroarch";
const CORE_PREFIX: &str = "core:";
/// Fichiers et dossiers de l'utilisateur : jamais écrasés lors d'une mise à jour de RetroArch.
const USER_DATA: &[&str] = &["retroarch.cfg", "saves/", "states/", "config/", "system/", "playlists/", "thumbnails/", "screenshots/", "logs/", "autoconfig/"];

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Missing,
    Ok,
    Outdated,
    Damaged(String),
    /// Présent mais installé par l'utilisateur : utilisé tel quel, non géré.
    External(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    RetroArch,
    Core,
}

#[derive(Debug, Clone)]
pub struct ComponentInfo {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub installed: Option<String>,
    pub available: Option<String>,
    pub status: Status,
    pub systems: Vec<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Installed,
    Skipped(String),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Liste des composants qui vont être traités (pour calculer la progression globale).
    Plan(Vec<String>),
    Step(String),
    Progress { id: String, done: u64, total: Option<u64> },
    Finished { id: String, outcome: Outcome },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CoreEntry {
    pub crc32: u32,
}

/// Index officiel des cores (`.index-extended` : « date crc32 nom.dll.zip »).
#[derive(Debug, Clone, Default)]
pub struct CoreIndex {
    pub entries: BTreeMap<String, CoreEntry>,
}

impl CoreIndex {
    pub fn parse(text: &str) -> CoreIndex {
        let mut entries = BTreeMap::new();
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if let [_, crc, name] = parts[..] {
                if let (Ok(crc32), Some(core)) = (u32::from_str_radix(crc, 16), name.strip_suffix(".dll.zip")) {
                    entries.insert(core.to_string(), CoreEntry { crc32 });
                }
            }
        }
        CoreIndex { entries }
    }

    pub fn fetch(base_url: &str) -> Result<CoreIndex> {
        let url = format!("{}/.index-extended", base_url.trim_end_matches('/'));
        let text = crate::http::secure_agent().get(&url).call()?.into_body().with_config().limit(2 * 1024 * 1024).read_to_string()?;
        let index = CoreIndex::parse(&text);
        if index.entries.is_empty() {
            return Err(Error::Invalid("index des cores vide ou illisible".into()));
        }
        Ok(index)
    }
}

pub struct Context {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub index: Option<CoreIndex>,
    pub config: Config,
}

pub fn retroarch_dir(root: &Path) -> PathBuf {
    root.join("retroarch")
}

fn managed_exe(root: &Path) -> PathBuf {
    retroarch_dir(root).join(if cfg!(windows) { "retroarch.exe" } else { "retroarch" })
}

fn is_user_data(rel: &str) -> bool {
    USER_DATA.iter().any(|p| if p.ends_with('/') { rel.starts_with(p) } else { rel == *p })
}

/// Dossier où ranger les cores : celui de RetroArch géré, sinon un dossier à nous.
pub fn cores_target(root: &Path) -> PathBuf {
    if managed_exe(root).is_file() { retroarch_dir(root).join("cores") } else { root.join("cores") }
}

fn core_id(core: &str) -> String {
    format!("{CORE_PREFIX}{core}")
}

fn core_name(id: &str) -> Option<&str> {
    id.strip_prefix(CORE_PREFIX)
}

/// Core à installer pour une console : le premier du manifeste que l'index officiel propose.
pub fn primary_core(ctx: &Context, system: &str) -> Option<String> {
    let wanted = ctx.manifest.cores_for(system);
    match &ctx.index {
        Some(index) => wanted.into_iter().find(|c| index.entries.contains_key(c)),
        None => wanted.into_iter().next(),
    }
}

fn core_version(crc: u32) -> String {
    format!("{crc:08x}")
}

/// Consoles pour lesquelles ce core est le choix principal.
fn systems_of_core(ctx: &Context, core: &str) -> Vec<String> {
    let mut systems: Vec<String> = ctx.manifest.systems.keys().cloned().chain(detect::RETROARCH_CORES.iter().map(|(id, _)| id.to_string())).collect();
    systems.sort();
    systems.dedup();
    systems.into_iter().filter(|s| primary_core(ctx, s).as_deref() == Some(core)).collect()
}

/// État de RetroArch et des cores utiles aux `systems` demandés.
pub fn scan(ctx: &Context, systems: &[String]) -> Vec<ComponentInfo> {
    let receipts = Receipts::load(&ctx.root);
    let mut out = Vec::new();

    let wanted_ra = ctx.manifest.retroarch.as_ref();
    let (installed, status) = match receipts.components.get(RETROARCH_ID) {
        Some(receipt) => {
            let problems = receipts.check(&ctx.root, RETROARCH_ID, false);
            let status = if let Some(p) = problems.first() {
                Status::Damaged(format!("{} : {}", p.path, p.reason))
            } else if wanted_ra.map(|w| w.version != receipt.version).unwrap_or(false) {
                Status::Outdated
            } else {
                Status::Ok
            };
            (Some(receipt.version.clone()), status)
        }
        None => match detect::retroarch_executable(&ctx.config.retroarch.path).or_else(|| detect::find_retroarch(None)) {
            Some(path) => (None, Status::External(path)),
            None => (None, Status::Missing),
        },
    };
    out.push(ComponentInfo {
        id: RETROARCH_ID.into(),
        name: "RetroArch".into(),
        kind: Kind::RetroArch,
        installed,
        available: wanted_ra.map(|w| w.version.clone()),
        status,
        systems: Vec::new(),
        size: wanted_ra.map(|w| w.size),
    });

    let mut cores: Vec<String> = systems.iter().filter_map(|s| primary_core(ctx, s)).collect();
    cores.extend(receipts.components.keys().filter_map(|id| core_name(id).map(String::from)));
    cores.sort();
    cores.dedup();
    for core in cores {
        let id = core_id(&core);
        let entry = ctx.index.as_ref().and_then(|i| i.entries.get(&core));
        let covers = systems_of_core(ctx, &core);
        let (installed, status) = match receipts.components.get(&id) {
            Some(receipt) => {
                let problems = receipts.check(&ctx.root, &id, false);
                let status = if let Some(p) = problems.first() {
                    Status::Damaged(format!("{} : {}", p.path, p.reason))
                } else if entry.map(|e| core_version(e.crc32) != receipt.version).unwrap_or(false) {
                    Status::Outdated
                } else {
                    Status::Ok
                };
                (Some(receipt.version.clone()), status)
            }
            None => {
                let wanted_systems: Vec<&String> = covers.iter().filter(|s| systems.contains(s)).collect();
                let satisfied = wanted_systems.iter().find_map(|s| detect::resolve_core_path(&ctx.config.retroarch.cores_dir, s));
                match satisfied {
                    Some(path) => (None, Status::External(detect::native_path(&path))),
                    None => (None, Status::Missing),
                }
            }
        };
        out.push(ComponentInfo {
            id,
            name: core.trim_end_matches("_libretro").to_string(),
            kind: Kind::Core,
            installed,
            available: entry.map(|e| core_version(e.crc32)),
            status,
            systems: covers,
            size: None,
        });
    }
    out
}

/// Identifiants à (ré)installer selon l'état : manquants, endommagés, et — si demandé — périmés.
pub fn pending_ids(infos: &[ComponentInfo], include_outdated: bool) -> Vec<String> {
    infos
        .iter()
        .filter(|c| match &c.status {
            Status::Missing | Status::Damaged(_) => true,
            Status::Outdated => include_outdated,
            Status::Ok | Status::External(_) => false,
        })
        .map(|c| c.id.clone())
        .collect()
}

struct Lock(PathBuf);
impl Lock {
    fn acquire(root: &Path) -> Result<Lock> {
        fs::create_dir_all(root)?;
        let path = root.join(".lock");
        if let Ok(age) = fs::metadata(&path).and_then(|m| m.modified()).map(|t| t.elapsed().unwrap_or_default()) {
            if age > Duration::from_secs(2 * 3600) {
                let _ = fs::remove_file(&path); // verrou abandonné
            }
        }
        fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_| Error::Invalid("Une autre installation est déjà en cours.".into()))?;
        Ok(Lock(path))
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Lance `retroarch --version` et vérifie qu'il répond.
pub fn health_check(exe: &Path) -> Result<String> {
    let mut child = Command::new(exe)
        .arg("--version")
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Invalid(format!("RetroArch ne démarre pas : {e}")))?;
    let started = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if started.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            return Err(Error::Invalid("RetroArch ne répond pas (--version)".into()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let output = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    if text.contains("RetroArch") {
        Ok(text.lines().find(|l| l.starts_with("Version")).unwrap_or("RetroArch").trim().to_string())
    } else {
        Err(Error::Invalid("RetroArch a répondu de façon inattendue".into()))
    }
}

/// Crée les dossiers et un `retroarch.cfg` minimal si absent (jamais modifié ensuite).
fn prepare_retroarch(dir: &Path) -> Result<()> {
    for sub in ["cores", "saves", "states", "system", "config", "screenshots"] {
        fs::create_dir_all(dir.join(sub))?;
    }
    let cfg = dir.join("retroarch.cfg");
    if !cfg.exists() {
        fs::write(&cfg, "libretro_directory = \":\\cores\"\nsavefile_directory = \":\\saves\"\nsavestate_directory = \":\\states\"\nsystem_directory = \":\\system\"\nscreenshot_directory = \":\\screenshots\"\nconfig_save_on_exit = \"true\"\n")?;
    }
    Ok(())
}

/// DLL importées par un core mais introuvables (ni dans Windows ni à côté de RetroArch).
pub fn missing_dependencies(ctx: &Context, dll: &Path) -> Vec<String> {
    let Ok(info) = pe::inspect(dll) else { return Vec::new() };
    let system32 = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32"));
    let ra = retroarch_dir(&ctx.root);
    info.imports
        .into_iter()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            !(lower.starts_with("api-ms-win")
                || lower.starts_with("ext-ms-win")
                || system32.as_ref().map(|s| s.join(name).exists()).unwrap_or(true)
                || ra.join(name).exists()
                || dll.parent().map(|d| d.join(name).exists()).unwrap_or(false))
        })
        .collect()
}

fn emit(events: &mut dyn FnMut(Event), event: Event) {
    events(event);
}

fn install_retroarch(ctx: &Context, force: bool, receipts: &mut Receipts, events: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Outcome> {
    let pkg = ctx.manifest.retroarch.as_ref().ok_or_else(|| Error::Invalid("Le manifeste ne propose pas RetroArch.".into()))?;
    let dir = retroarch_dir(&ctx.root);
    let healthy = receipts.components.get(RETROARCH_ID).map(|r| r.version == pkg.version && receipts.check(&ctx.root, RETROARCH_ID, false).is_empty()).unwrap_or(false);
    if healthy && !force {
        return Ok(Outcome::Skipped(format!("RetroArch {} est déjà installé", pkg.version)));
    }
    let archive = ctx.root.join("downloads").join(format!("RetroArch-{}.7z", pkg.version));
    let expect = Expect { sha256: Some(pkg.sha256.clone()), size: Some(pkg.size), max_bytes: Some(pkg.size + 1024) };
    let cached = archive.is_file() && download::sha256_file(&archive).map(|h| h.eq_ignore_ascii_case(&pkg.sha256)).unwrap_or(false);
    if !cached {
        emit(events, Event::Step(format!("Téléchargement de RetroArch {}…", pkg.version)));
        let id = RETROARCH_ID.to_string();
        download::download(&crate::http::secure_agent(), &pkg.url, &archive, &expect, cancel, &mut |p: Progress| {
            events(Event::Progress { id: id.clone(), done: p.received, total: p.total })
        })?;
    }
    emit(events, Event::Step("Extraction de RetroArch…".into()));
    let id = RETROARCH_ID.to_string();
    let records = extract::extract_7z(&archive, &dir, &pkg.strip_prefix, &is_user_data, cancel, &mut |done, total| {
        events(Event::Progress { id: id.clone(), done, total: Some(total) })
    })?;
    prepare_retroarch(&dir)?;
    emit(events, Event::Step("Vérification de RetroArch…".into()));
    let exe = managed_exe(&ctx.root);
    if !exe.is_file() {
        return Err(Error::Integrity("retroarch.exe absent après l'extraction".into()));
    }
    let version = health_check(&exe)?;
    let _ = version;
    receipts.components.insert(RETROARCH_ID.into(), Receipt { version: pkg.version.clone(), dir: "retroarch".into(), installed_at: state::now(), files: records });
    receipts.save(&ctx.root)?;
    let _ = fs::remove_file(&archive);
    Ok(Outcome::Installed)
}

fn install_core(ctx: &Context, core: &str, force: bool, receipts: &mut Receipts, events: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Outcome> {
    let id = core_id(core);
    let entry = ctx.index.as_ref().and_then(|i| i.entries.get(core)).ok_or_else(|| Error::Invalid(format!("Le core « {core} » n'est pas proposé par la source officielle.")))?;
    let version = core_version(entry.crc32);
    let healthy = receipts.components.get(&id).map(|r| r.version == version && receipts.check(&ctx.root, &id, false).is_empty()).unwrap_or(false);
    if healthy && !force {
        return Ok(Outcome::Skipped("déjà à jour".into()));
    }
    let dll_name = format!("{core}.dll");
    let zip = ctx.root.join("downloads").join(format!("{core}.dll.zip"));
    emit(events, Event::Step(format!("Téléchargement du core {core}…")));
    let url = format!("{}/{core}.dll.zip", ctx.manifest.cores.base_url.trim_end_matches('/'));
    let progress_id = id.clone();
    download::download(&crate::http::secure_agent(), &url, &zip, &Expect { max_bytes: Some(400 * 1024 * 1024), ..Default::default() }, cancel, &mut |p| {
        events(Event::Progress { id: progress_id.clone(), done: p.received, total: p.total })
    })?;
    let target_dir = cores_target(&ctx.root);
    fs::create_dir_all(&target_dir)?;
    let target = target_dir.join(&dll_name);
    let staged = target_dir.join(format!("{dll_name}.new"));
    let result = (|| -> Result<FileRecord> {
        let mut record = extract::extract_zip_file(&zip, &dll_name, &staged)?;
        let bytes = fs::read(&staged)?;
        let crc = crc32fast::hash(&bytes);
        if crc != entry.crc32 {
            return Err(Error::Integrity(format!("CRC32 du core différent de l'index officiel ({crc:08x} au lieu de {:08x})", entry.crc32)));
        }
        let info = pe::inspect(&staged)?;
        if info.machine != pe::MACHINE_X64 {
            return Err(Error::Integrity("le core n'est pas une DLL 64 bits".into()));
        }
        if target.exists() {
            fs::remove_file(&target)?;
        }
        fs::rename(&staged, &target)?;
        record.path = dll_name.clone();
        Ok(record)
    })();
    let _ = fs::remove_file(&zip);
    let record = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = fs::remove_file(&staged);
            return Err(e);
        }
    };
    let rel_dir = target_dir.strip_prefix(&ctx.root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    receipts.components.insert(id, Receipt { version, dir: rel_dir, installed_at: state::now(), files: vec![record] });
    receipts.save(&ctx.root)?;
    let missing = missing_dependencies(ctx, &target);
    if missing.is_empty() {
        Ok(Outcome::Installed)
    } else {
        Ok(Outcome::Failed(format!("installé, mais ces DLL système manquent : {} (installe le runtime Microsoft Visual C++ x64)", missing.join(", "))))
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub outcomes: Vec<(String, Outcome)>,
}

impl Report {
    pub fn failed(&self) -> Vec<&(String, Outcome)> {
        self.outcomes.iter().filter(|(_, o)| matches!(o, Outcome::Failed(_))).collect()
    }
    pub fn installed(&self) -> usize {
        self.outcomes.iter().filter(|(_, o)| *o == Outcome::Installed).count()
    }
}

/// Installe, met à jour ou répare les composants `ids`. Un échec n'empêche pas les suivants.
pub fn install(ctx: &Context, ids: &[String], force: bool, events: &mut dyn FnMut(Event), cancel: &AtomicBool) -> Result<Report> {
    let _lock = Lock::acquire(&ctx.root)?;
    let mut receipts = Receipts::load(&ctx.root);
    let mut report = Report::default();
    // RetroArch d'abord : les cores s'installent dans son dossier.
    let mut ordered: Vec<&String> = ids.iter().filter(|i| i.as_str() == RETROARCH_ID).collect();
    ordered.extend(ids.iter().filter(|i| i.as_str() != RETROARCH_ID));
    for id in ordered {
        let result = match core_name(id) {
            None if id == RETROARCH_ID => install_retroarch(ctx, force, &mut receipts, events, cancel),
            Some(core) => install_core(ctx, core, force, &mut receipts, events, cancel),
            None => Err(Error::Invalid(format!("composant inconnu : {id}"))),
        };
        let outcome = match result {
            Ok(o) => o,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => Outcome::Failed(e.to_string()),
        };
        events(Event::Finished { id: id.clone(), outcome: outcome.clone() });
        report.outcomes.push((id.clone(), outcome));
    }
    Ok(report)
}

/// Pointe la configuration vers les composants gérés (RetroArch et dossier de cores).
pub fn apply_to_config(root: &Path, config: &mut Config) -> bool {
    let before = config.clone();
    let exe = managed_exe(root);
    if exe.is_file() {
        config.retroarch.path = detect::native_path(&exe);
        config.retroarch.cores_dir = detect::native_path(&retroarch_dir(root).join("cores"));
    } else {
        // RetroArch installé par l'utilisateur : on l'utilise tel quel, nos cores restent dans notre dossier.
        if detect::retroarch_executable(&config.retroarch.path).is_none() {
            if let Some(found) = detect::find_retroarch(None) {
                config.retroarch.path = found;
            }
        }
        if root.join("cores").is_dir() {
            config.retroarch.cores_dir = detect::native_path(&root.join("cores"));
        }
    }
    *config != before
}

/// Contrôle d'intégrité de toute l'installation. `full` recalcule les SHA-256.
pub fn verify(root: &Path, full: bool) -> Vec<state::Problem> {
    let receipts = Receipts::load(root);
    receipts.components.keys().flat_map(|id| receipts.check(root, id, full)).collect()
}

/// Consoles à équiper : celles de la bibliothèque du site qui contiennent des jeux.
pub fn systems_from_library(library: &crate::catalog::Library) -> Vec<String> {
    library.systems.iter().filter(|s| !s.games.is_empty()).map(|s| s.id.clone()).collect()
}

pub fn fetch_index(manifest: &Manifest) -> Result<CoreIndex> {
    CoreIndex::fetch(&manifest.cores.base_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;
    use std::sync::atomic::AtomicBool;

    fn ctx(root: &Path, index_text: &str) -> Context {
        Context { root: root.to_path_buf(), manifest: manifest::sample(), index: Some(CoreIndex::parse(index_text)), config: Config::default() }
    }

    #[test]
    fn parses_the_official_index_format() {
        let index = CoreIndex::parse("2026-12-05 73c1b592 fceumm_libretro.dll.zip\n2026-12-05 0c3badd4 melonds_libretro.dll.zip\nligne invalide\n");
        assert_eq!(index.entries.len(), 2);
        assert_eq!(index.entries["fceumm_libretro"].crc32, 0x73c1b592);
    }

    #[test]
    fn primary_core_skips_cores_the_source_does_not_offer() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), "2026-12-05 0c3badd4 melonds_libretro.dll.zip\n");
        assert_eq!(primary_core(&c, "nds").as_deref(), Some("melonds_libretro"), "melondsds absent de l'index → suivant");
        assert_eq!(primary_core(&c, "nes"), None);
    }

    #[test]
    fn scan_reports_missing_then_plan_lists_only_what_is_needed() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), "2026-12-05 73c1b592 fceumm_libretro.dll.zip\n");
        let infos = scan(&c, &["nes".into()]);
        let core = infos.iter().find(|i| i.id == "core:fceumm_libretro").unwrap();
        assert!(matches!(core.status, Status::Missing | Status::External(_)));
        let ra = infos.iter().find(|i| i.id == RETROARCH_ID).unwrap();
        assert_eq!(ra.available.as_deref(), Some("1.22.2"));
        let pending = pending_ids(&infos, false);
        assert!(pending.contains(&"core:fceumm_libretro".to_string()) || matches!(core.status, Status::External(_)));
    }

    #[test]
    fn unknown_component_and_busy_lock_are_reported_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), "");
        let report = install(&c, &["bogus".into()], false, &mut |_| {}, &AtomicBool::new(false)).unwrap();
        assert!(matches!(report.outcomes[0].1, Outcome::Failed(_)));
        let _held = Lock::acquire(dir.path()).unwrap();
        assert!(install(&c, &[], false, &mut |_| {}, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn user_data_is_protected_from_overwrites() {
        for p in ["retroarch.cfg", "saves/a.srm", "states/x.state", "config/y.cfg", "system/bios.bin"] {
            assert!(is_user_data(p), "{p}");
        }
        for p in ["retroarch.exe", "assets/ozone/a.png", "cores/x.dll"] {
            assert!(!is_user_data(p), "{p}");
        }
    }

    #[test]
    fn apply_to_config_prefers_the_managed_install() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        // Un RetroArch du système (selon la machine) peut être repris tel quel ; le géré a priorité.
        apply_to_config(dir.path(), &mut config);
        fs::create_dir_all(retroarch_dir(dir.path())).unwrap();
        fs::write(managed_exe(dir.path()), b"").unwrap();
        assert!(apply_to_config(dir.path(), &mut config));
        assert!(config.retroarch.path.ends_with("retroarch.exe"));
        assert!(config.retroarch.cores_dir.ends_with("cores"));
    }
}
