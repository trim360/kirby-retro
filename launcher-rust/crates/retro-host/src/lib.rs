//! Hôte libretro dans le processus Retro : le core tourne dans un thread, Retro affiche ses images dans sa propre fenêtre.
//!
//! Périmètre actuel : cœurs à rendu **logiciel** (2D). Pas de fenêtre, pas de processus externe.
//! Extension aux cœurs 3D : la seule porte d'entrée est `ENVIRONMENT_SET_HW_RENDER` dans [`environment`].
//! Aujourd'hui elle est refusée et le type demandé est mémorisé (erreur [`Error::HardwareRender`]).
//! Pour un cœur matériel il faudra un contexte GL/D3D11 fourni par l'hôte et un nouveau variant de [`VideoPath`].
//! Contrainte connue : un seul core à la fois par processus (les callbacks libretro n'ont pas de pointeur utilisateur).
//! Audio : non branché dans ce prototype, les échantillons sont comptés puis jetés.

pub mod input;
pub mod video;

use input::Buttons;
use libretro_sys as sys;
use std::collections::HashMap;
use std::ffi::{c_char, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, LazyLock, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use video::{Frame, PixelFormat};

const API_VERSION: u32 = 1;
const JOYPAD_MASK: c_uint = 256; // RETRO_DEVICE_ID_JOYPAD_MASK (absent de libretro-sys)
const HW_FRAME_BUFFER_VALID: usize = usize::MAX; // RETRO_HW_FRAME_BUFFER_VALID = (void*)-1

#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("un core tourne déjà (un seul à la fois)")]
    Busy,
    #[error("impossible de charger le core : {0}")]
    Load(String),
    #[error("API libretro {0} non prise en charge (attendue : {API_VERSION})")]
    Api(u32),
    #[error("ce core exige un jeu")]
    NeedsContent,
    #[error("ce core exige un rendu matériel (type {0}) : non pris en charge par l'hôte 2D")]
    HardwareRender(u32),
    #[error("le core a refusé le jeu")]
    LoadGame,
    #[error("{0}")]
    Io(String),
    #[error("le thread du core s'est arrêté brutalement")]
    Crashed,
}
pub type Result<T> = std::result::Result<T, Error>;

/// Comment les images arrivent à Retro. Un variant matériel viendra avec les cœurs 3D.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum VideoPath {
    Software,
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub core: PathBuf,
    pub content: Option<PathBuf>,
    pub system_dir: PathBuf,
    pub save_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct CoreInfo {
    pub name: String,
    pub version: String,
    pub extensions: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub sample_rate: f64,
    pub video: VideoPath,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub frames_run: u64,
    pub audio_frames: u64,
    pub input_queries: u64,
    /// Dernière requête d'entrée : (port, device, index, id).
    pub last_input_query: (u32, u32, u32, u32),
}

struct Shared {
    format: PixelFormat,
    frame: Option<Arc<Frame>>,
    frame_id: u64,
    variables: HashMap<String, &'static CStr>,
    system_dir: CString,
    save_dir: CString,
    no_game: bool,
    hw_requested: Option<u32>,
    stats: Stats,
}

impl Shared {
    fn new(system_dir: CString, save_dir: CString) -> Shared {
        Shared {
            format: PixelFormat::Rgb1555,
            frame: None,
            frame_id: 0,
            variables: HashMap::new(),
            system_dir,
            save_dir,
            no_game: false,
            hw_requested: None,
            stats: Stats::default(),
        }
    }
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::new(CString::default(), CString::default())));
static BUTTONS: AtomicU16 = AtomicU16::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Requêtes d'entrée posées par le core, par (device & 0xFF, id) : sert à diagnostiquer un core qui ignore les touches.
static INPUT_QUERIES: AtomicU64 = AtomicU64::new(0);
static LAST_QUERY: AtomicU64 = AtomicU64::new(0);

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// "Description; a|b|c" -> "a" (le premier choix est la valeur par défaut, voir `SET_VARIABLES`).
fn default_option(spec: &str) -> Option<&str> {
    spec.split_once("; ")?.1.split('|').next().filter(|v| !v.is_empty())
}

fn path_cstring(p: &Path) -> Result<CString> {
    CString::new(p.to_string_lossy().as_bytes()).map_err(|_| Error::Io(format!("chemin invalide : {}", p.display())))
}

unsafe fn write<T>(data: *mut c_void, value: T) -> bool {
    if data.is_null() {
        return false;
    }
    *(data as *mut T) = value;
    true
}

/// Répond aux commandes du core. Règle : `false` pour tout ce qu'on n'implémente pas (le core s'adapte).
unsafe extern "C" fn environment(cmd: c_uint, data: *mut c_void) -> bool {
    let mut s = shared();
    match cmd {
        sys::ENVIRONMENT_GET_CAN_DUPE => write(data, true),
        sys::ENVIRONMENT_SET_PIXEL_FORMAT => {
            if data.is_null() {
                return false;
            }
            match PixelFormat::from_libretro(*(data as *const u32)) {
                Some(f) => {
                    s.format = f;
                    true
                }
                None => false,
            }
        }
        sys::ENVIRONMENT_GET_SYSTEM_DIRECTORY => write(data, s.system_dir.as_ptr()),
        sys::ENVIRONMENT_GET_SAVE_DIRECTORY => write(data, s.save_dir.as_ptr()),
        sys::ENVIRONMENT_SET_VARIABLES => {
            let mut v = data as *const sys::Variable;
            while !v.is_null() && !(*v).key.is_null() {
                let key = CStr::from_ptr((*v).key).to_string_lossy().into_owned();
                let spec = if (*v).value.is_null() { String::new() } else { CStr::from_ptr((*v).value).to_string_lossy().into_owned() };
                if let Some(default) = default_option(&spec).and_then(|d| CString::new(d).ok()) {
                    // shortcut: fuite de quelques octets par option, un core ne redéfinit pas ses options en cours de route.
                    s.variables.insert(key, Box::leak(default.into_boxed_c_str()));
                }
                v = v.add(1);
            }
            true
        }
        sys::ENVIRONMENT_GET_VARIABLE => {
            if data.is_null() {
                return false;
            }
            let var = &mut *(data as *mut sys::Variable);
            let key = if var.key.is_null() { None } else { CStr::from_ptr(var.key).to_str().ok() };
            match key.and_then(|k| s.variables.get(k)) {
                Some(value) => {
                    var.value = value.as_ptr();
                    true
                }
                None => {
                    var.value = std::ptr::null();
                    false
                }
            }
        }
        sys::ENVIRONMENT_GET_VARIABLE_UPDATE => write(data, false),
        sys::ENVIRONMENT_SET_SUPPORT_NO_GAME => {
            s.no_game = !data.is_null() && *(data as *const bool);
            true
        }
        // Point d'extension des cœurs 3D : on mémorise le type demandé (premier champ de retro_hw_render_callback) et on refuse.
        sys::ENVIRONMENT_SET_HW_RENDER => {
            if !data.is_null() {
                s.hw_requested = Some(*(data as *const u32));
            }
            false
        }
        sys::ENVIRONMENT_SET_INPUT_DESCRIPTORS
        | sys::ENVIRONMENT_SET_CONTROLLER_INFO
        | sys::ENVIRONMENT_SET_PERFORMANCE_LEVEL
        | sys::ENVIRONMENT_SET_GEOMETRY => true,
        _ => false,
    }
}

unsafe extern "C" fn video_refresh(data: *const c_void, width: c_uint, height: c_uint, pitch: usize) {
    // NULL = image identique à la précédente (on a répondu GET_CAN_DUPE) ; HW_FRAME_BUFFER_VALID = rendu matériel, non géré.
    if data.is_null() || data as usize == HW_FRAME_BUFFER_VALID || height == 0 {
        return;
    }
    let mut s = shared();
    let (w, h) = (width as usize, height as usize);
    let len = pitch * (h - 1) + w * s.format.bytes_per_pixel();
    let bytes = std::slice::from_raw_parts(data as *const u8, len);
    if let Some(frame) = video::to_rgba(s.format, bytes, w, h, pitch) {
        s.frame = Some(Arc::new(frame));
        s.frame_id += 1;
    }
}

unsafe extern "C" fn audio_sample(_left: i16, _right: i16) {
    shared().stats.audio_frames += 1;
}

unsafe extern "C" fn audio_batch(_data: *const i16, frames: usize) -> usize {
    shared().stats.audio_frames += frames as u64;
    frames
}

unsafe extern "C" fn input_poll() {}

unsafe extern "C" fn input_state(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16 {
    INPUT_QUERIES.fetch_add(1, Ordering::Relaxed);
    LAST_QUERY.store(u64::from(port) << 48 | u64::from(device) << 32 | u64::from(index) << 16 | u64::from(id), Ordering::Relaxed);
    if port != 0 || device & 0xFF != sys::DEVICE_JOYPAD {
        return 0;
    }
    let buttons = Buttons(BUTTONS.load(Ordering::Relaxed));
    if id == JOYPAD_MASK { buttons.0 as i16 } else { buttons.is_pressed(id) as i16 }
}

struct Api {
    set_environment: unsafe extern "C" fn(sys::EnvironmentFn),
    set_video_refresh: unsafe extern "C" fn(sys::VideoRefreshFn),
    set_audio_sample: unsafe extern "C" fn(sys::AudioSampleFn),
    set_audio_sample_batch: unsafe extern "C" fn(sys::AudioSampleBatchFn),
    set_input_poll: unsafe extern "C" fn(sys::InputPollFn),
    set_input_state: unsafe extern "C" fn(sys::InputStateFn),
    init: unsafe extern "C" fn(),
    deinit: unsafe extern "C" fn(),
    api_version: unsafe extern "C" fn() -> c_uint,
    get_system_info: unsafe extern "C" fn(*mut sys::SystemInfo),
    get_system_av_info: unsafe extern "C" fn(*mut sys::SystemAvInfo),
    load_game: unsafe extern "C" fn(*const sys::GameInfo) -> bool,
    unload_game: unsafe extern "C" fn(),
    run: unsafe extern "C" fn(),
}

fn open(path: &Path) -> Result<libloading::Library> {
    // Sous Windows, on cherche les DLL voisines du core (LOAD_WITH_ALTERED_SEARCH_PATH).
    #[cfg(windows)]
    let lib = unsafe { libloading::os::windows::Library::load_with_flags(path, 0x8).map(libloading::Library::from) };
    #[cfg(not(windows))]
    let lib = unsafe { libloading::Library::new(path) };
    lib.map_err(|e| Error::Load(format!("{} : {e}", path.display())))
}

impl Api {
    unsafe fn resolve(lib: &libloading::Library) -> Result<Api> {
        macro_rules! sym {
            ($name:literal) => {
                *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| Error::Load(format!("symbole {} absent : {e}", $name)))?
            };
        }
        Ok(Api {
            set_environment: sym!("retro_set_environment"),
            set_video_refresh: sym!("retro_set_video_refresh"),
            set_audio_sample: sym!("retro_set_audio_sample"),
            set_audio_sample_batch: sym!("retro_set_audio_sample_batch"),
            set_input_poll: sym!("retro_set_input_poll"),
            set_input_state: sym!("retro_set_input_state"),
            init: sym!("retro_init"),
            deinit: sym!("retro_deinit"),
            api_version: sym!("retro_api_version"),
            get_system_info: sym!("retro_get_system_info"),
            get_system_av_info: sym!("retro_get_system_av_info"),
            load_game: sym!("retro_load_game"),
            unload_game: sym!("retro_unload_game"),
            run: sym!("retro_run"),
        })
    }
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() } }
}

/// Libère le slot "un core à la fois" quoi qu'il arrive.
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Ce que `boot` rend : l'API du core, ses infos, et le contenu du jeu qui doit rester vivant pendant toute la partie.
struct Booted {
    api: Api,
    info: CoreInfo,
    _data: Option<Vec<u8>>,
    _path: Option<CString>,
}

/// Charge, initialise et démarre le jeu.
unsafe fn boot(lib: &libloading::Library, cfg: &CoreConfig) -> Result<Booted> {
    let api = Api::resolve(lib)?;
    let version = (api.api_version)();
    if version != API_VERSION {
        return Err(Error::Api(version));
    }
    (api.set_environment)(environment);
    (api.set_video_refresh)(video_refresh);
    (api.set_audio_sample)(audio_sample);
    (api.set_audio_sample_batch)(audio_batch);
    (api.set_input_poll)(input_poll);
    (api.set_input_state)(input_state);
    (api.init)();

    let mut sysinfo: sys::SystemInfo = std::mem::zeroed();
    (api.get_system_info)(&mut sysinfo);

    // Le contenu doit rester vivant pendant toute la partie : le core peut garder le pointeur.
    let (mut data, mut path_c) = (None, None);
    let mut game: Option<sys::GameInfo> = None;
    match &cfg.content {
        Some(path) => {
            let c = path_cstring(path)?;
            let bytes = if sysinfo.need_fullpath { None } else { Some(std::fs::read(path).map_err(|e| Error::Io(format!("{} : {e}", path.display())))?) };
            game = Some(sys::GameInfo {
                path: c.as_ptr(),
                data: bytes.as_ref().map_or(std::ptr::null(), |b| b.as_ptr() as *const c_void),
                size: bytes.as_ref().map_or(0, Vec::len),
                meta: std::ptr::null(),
            });
            (data, path_c) = (bytes, Some(c));
        }
        None if !shared().no_game => {
            (api.deinit)();
            return Err(Error::NeedsContent);
        }
        None => {}
    }
    let loaded = (api.load_game)(game.as_ref().map_or(std::ptr::null(), |g| g as *const _));
    if !loaded {
        let hw = shared().hw_requested;
        (api.deinit)();
        return Err(hw.map_or(Error::LoadGame, Error::HardwareRender));
    }
    let mut av: sys::SystemAvInfo = std::mem::zeroed();
    (api.get_system_av_info)(&mut av);
    let info = CoreInfo {
        name: cstr(sysinfo.library_name),
        version: cstr(sysinfo.library_version),
        extensions: cstr(sysinfo.valid_extensions),
        width: av.geometry.base_width,
        height: av.geometry.base_height,
        fps: if av.timing.fps > 0.0 { av.timing.fps } else { 60.0 },
        sample_rate: av.timing.sample_rate,
        video: VideoPath::Software,
    };
    Ok(Booted { api, info, _data: data, _path: path_c })
}

fn pace(next: Instant) {
    // Sleep grossier puis attente active : le sleep de Windows a ~15 ms de granularité.
    let coarse = next.saturating_duration_since(Instant::now()).saturating_sub(Duration::from_millis(2));
    thread::sleep(coarse);
    while Instant::now() < next {
        std::hint::spin_loop();
    }
}

fn core_thread(cfg: CoreConfig, stop: Arc<AtomicBool>, ready: mpsc::Sender<Result<CoreInfo>>) -> Result<()> {
    let _slot = Slot;
    let lib = match open(&cfg.core) {
        Ok(l) => l,
        Err(e) => return Err(report(&ready, e)),
    };
    let Booted { api, info, _data, _path } = match unsafe { boot(&lib, &cfg) } {
        Ok(b) => b,
        Err(e) => return Err(report(&ready, e)),
    };
    let frame_time = Duration::from_secs_f64(1.0 / info.fps);
    let _ = ready.send(Ok(info));
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if PAUSED.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(10));
            next = Instant::now();
            continue;
        }
        unsafe { (api.run)() };
        shared().stats.frames_run += 1;
        next += frame_time;
        if next.saturating_duration_since(Instant::now()).is_zero() && Instant::now() - next > Duration::from_millis(100) {
            next = Instant::now(); // trop en retard : on ne rattrape pas
        }
        pace(next);
    }
    unsafe {
        (api.unload_game)();
        (api.deinit)();
    }
    drop(lib);
    Ok(())
}

fn report(ready: &mpsc::Sender<Result<CoreInfo>>, e: Error) -> Error {
    let _ = ready.send(Err(e.clone()));
    e
}

pub struct Emulator {
    info: CoreInfo,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Emulator {
    /// Charge le core dans un thread dédié (toutes les fonctions libretro doivent partir du même thread) et attend qu'il tourne.
    pub fn start(cfg: CoreConfig) -> Result<Emulator> {
        if RUNNING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            return Err(Error::Busy);
        }
        *shared() = Shared::new(path_cstring(&cfg.system_dir).unwrap_or_default(), path_cstring(&cfg.save_dir).unwrap_or_default());
        BUTTONS.store(0, Ordering::Relaxed);
        PAUSED.store(false, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let flag = stop.clone();
        let thread = thread::Builder::new().name("retro-core".into()).spawn(move || core_thread(cfg, flag, tx)).map_err(|e| {
            RUNNING.store(false, Ordering::SeqCst);
            Error::Io(e.to_string())
        })?;
        match rx.recv() {
            Ok(Ok(info)) => Ok(Emulator { info, stop, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(Error::Crashed)
            }
        }
    }

    pub fn info(&self) -> &CoreInfo {
        &self.info
    }

    /// Dernière image et son numéro (le numéro change à chaque nouvelle image).
    pub fn frame(&self) -> Option<(u64, Arc<Frame>)> {
        let s = shared();
        s.frame.clone().map(|f| (s.frame_id, f))
    }

    pub fn set_buttons(&self, buttons: Buttons) {
        BUTTONS.store(buttons.0, Ordering::Relaxed);
    }

    /// Pause : `retro_run` n'est plus appelé (la plupart des cœurs se figent), reprise sans saut de cadence.
    pub fn set_paused(&self, paused: bool) {
        PAUSED.store(paused, Ordering::Relaxed);
    }

    pub fn stats(&self) -> Stats {
        let q = LAST_QUERY.load(Ordering::Relaxed);
        Stats { input_queries: INPUT_QUERIES.load(Ordering::Relaxed), last_input_query: ((q >> 48) as u32, (q >> 32 & 0xFFFF) as u32, (q >> 16 & 0xFFFF) as u32, (q & 0xFFFF) as u32), ..shared().stats }
    }

    pub fn stop(mut self) -> Result<()> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        match self.thread.take() {
            Some(t) => t.join().map_err(|_| Error::Crashed)?,
            None => Ok(()),
        }
    }
}

impl Drop for Emulator {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::default_option;

    #[test]
    fn first_choice_is_the_default_value() {
        assert_eq!(default_option("Taille de grille; 4|3|5"), Some("4"));
        assert_eq!(default_option("Sans choix"), None);
        assert_eq!(default_option("Vide; "), None);
    }
}
