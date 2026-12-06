//! Test réel avec un core logiciel (2048 du buildbot libretro, sans ROM) : image reçue, touches transmises, arrêt et relance propres.
//! CORE_2048=<chemin de 2048_libretro.dll> cargo test -p retro-host --test core2d -- --ignored --nocapture
use retro_host::input::{Button, Buttons};
use retro_host::{CoreConfig, Emulator, Error};
use std::collections::HashSet;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

fn config() -> Option<CoreConfig> {
    let core = PathBuf::from(std::env::var_os("CORE_2048")?);
    // Dossier neuf à chaque exécution : le core sauvegarde sa partie, une reprise fausserait le test (écran-titre attendu).
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let dir = std::env::temp_dir().join(format!("retro-host-test-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    Some(CoreConfig { core, content: None, system_dir: dir.clone(), save_dir: dir })
}

fn dump(name: &str, f: &retro_host::video::Frame) {
    let Some(dir) = std::env::var_os("DUMP_FRAMES") else { return };
    let mut out = format!("P6
{} {}
255
", f.width, f.height).into_bytes();
    out.extend(f.rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]));
    std::fs::write(PathBuf::from(dir).join(name), out).unwrap();
}

fn wait_frame(emu: &Emulator, after: u64) -> (u64, std::sync::Arc<retro_host::video::Frame>) {
    let start = Instant::now();
    loop {
        if let Some((id, f)) = emu.frame() {
            if id > after {
                return (id, f);
            }
        }
        assert!(start.elapsed() < Duration::from_secs(5), "aucune image en 5 s");
        sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "demande CORE_2048 : voir l'en-tête"]
fn software_core_runs_renders_and_reacts_to_input() {
    let Some(cfg) = config() else { return eprintln!("CORE_2048 absent : test ignoré") };
    let emu = Emulator::start(cfg.clone()).expect("démarrage");
    let info = emu.info().clone();
    println!("core: {} {} | {}x{} @ {:.2} fps | audio {} Hz", info.name, info.version, info.width, info.height, info.fps, info.sample_rate);
    assert!(info.name.to_lowercase().contains("2048"));

    let (mut id, first) = wait_frame(&emu, 0);
    assert_eq!((first.width as u32, first.height as u32), (info.width, info.height).clone(), "taille de l'image = taille annoncée");
    dump("first.ppm", &first);
    let colors: HashSet<[u8; 4]> = first.rgba.as_chunks::<4>().0.iter().copied().collect();
    assert!(colors.len() > 2, "image non uniforme ({} couleurs)", colors.len());

    // Cadence : ~fps images par seconde (marge large, c'est un prototype tournant dans un test).
    let before = emu.stats().frames_run;
    sleep(Duration::from_secs(2));
    let ran = emu.stats().frames_run - before;
    println!("{ran} retro_run en 2 s (attendu ~{:.0})", info.fps * 2.0);
    assert!(ran as f64 > info.fps * 2.0 * 0.8 && (ran as f64) < info.fps * 2.0 * 1.2, "cadence hors de ±20 %");

    let st = emu.stats();
    println!("requêtes d'entrée: {} ; dernière (port,device,index,id) = {:?}", st.input_queries, st.last_input_query);
    // Entrée 1 : l'écran-titre attend START (vu sur l'image : « PRESS START »).
    emu.set_buttons(Buttons::default().with(Button::Start, true));
    sleep(Duration::from_millis(150));
    emu.set_buttons(Buttons::default());
    sleep(Duration::from_millis(300));
    let (start_id, board) = wait_frame(&emu, id);
    dump("board.ppm", &board);
    assert_ne!(board.rgba, first.rgba, "START n'a pas fait quitter l'écran-titre : l'entrée n'arrive pas au core");
    id = start_id;

    // Entrée 2 : des directions doivent faire bouger les tuiles.
    let mut changed = false;
    for dir in [Button::Left, Button::Up, Button::Right, Button::Down].into_iter().cycle().take(12) {
        emu.set_buttons(Buttons::default().with(dir, true));
        sleep(Duration::from_millis(120));
        emu.set_buttons(Buttons::default());
        sleep(Duration::from_millis(120));
        let (new_id, f) = wait_frame(&emu, id);
        id = new_id;
        if f.rgba != board.rgba {
            dump("moved.ppm", &f);
            changed = true;
            break;
        }
    }
    assert!(changed, "aucune direction n'a déplacé les tuiles");
    println!("audio reçu et jeté : {} échantillons (ce core annonce {} Hz)", emu.stats().audio_frames, info.sample_rate);

    // Un seul core à la fois, arrêt propre, relance possible.
    assert!(matches!(Emulator::start(cfg.clone()), Err(Error::Busy)));
    emu.stop().expect("arrêt propre");
    let again = Emulator::start(cfg).expect("relance après arrêt");
    wait_frame(&again, 0);
    again.stop().unwrap();
}

#[test]
#[ignore = "demande CORE_2048 : voir l'en-tête"]
fn bad_core_path_is_reported_not_panicked() {
    let cfg = CoreConfig { core: PathBuf::from("Z:/nexiste/pas.dll"), content: None, system_dir: PathBuf::new(), save_dir: PathBuf::new() };
    assert!(matches!(Emulator::start(cfg), Err(Error::Load(_))));
}
