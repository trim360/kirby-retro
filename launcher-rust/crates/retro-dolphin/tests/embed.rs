//! Test réel : lance Dolphin caché, l'intègre à une fenêtre hôte, vérifie l'absence de clignotement,
//! la barre des tâches, l'arrêt propre et la survie de l'hôte. Ignoré par défaut (il faut Dolphin et un jeu).
//!
//! DOLPHIN_EXE=T:\...\Dolphin.exe DOLPHIN_GAME=T:\...\jeu.wbfs [DOLPHIN_USER=<dossier isolé>]
//! cargo test -p retro-dolphin --test embed -- --ignored --nocapture --test-threads=1
#![cfg(windows)]

use retro_dolphin::{embed_settings, taskbar_candidates, EmbedMode, LaunchConfig, Rect, Session};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, sleep};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Fenêtre hôte avec sa boucle de messages dans un thread dédié (Dolphin lui envoie des messages).
fn spawn_host() -> (isize, u32, thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || unsafe {
        let hwnd = CreateWindowExW(0, wide("STATIC").as_ptr(), wide("Hote Retro (test)").as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 100, 60, 1100, 700, null_mut(), null_mut(), null_mut(), null());
        tx.send((hwnd as isize, GetCurrentThreadId())).unwrap();
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let (hwnd, tid) = rx.recv().unwrap();
    (hwnd, tid, handle)
}

fn run(mode: EmbedMode) {
    let (Some(exe), Some(game)) = (std::env::var_os("DOLPHIN_EXE"), std::env::var_os("DOLPHIN_GAME")) else {
        eprintln!("DOLPHIN_EXE / DOLPHIN_GAME absents : test ignoré");
        return;
    };
    let user_dir = std::env::var_os("DOLPHIN_USER").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("retro-dolphin-test-{mode:?}")));
    let ini = user_dir.join("Config").join("Dolphin.ini");
    std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
    let current = std::fs::read_to_string(&ini).unwrap_or_default();
    std::fs::write(&ini, embed_settings(&current, mode)).unwrap();

    let (host, tid, host_thread) = spawn_host();
    let mut session = Session::spawn(&LaunchConfig { exe: exe.into(), user_dir, game: game.into() }).unwrap();
    let pid = session.pid();

    // Observateur de clignotement : tout ce qui pourrait apparaître comme une fenêtre normale avant la fin de l'intégration.
    let done = Arc::new(AtomicBool::new(false));
    let flashes = Arc::new(Mutex::new(Vec::<String>::new()));
    let watcher = {
        let (done, flashes) = (done.clone(), flashes.clone());
        thread::spawn(move || {
            let mut polls = 0u32;
            while !done.load(Ordering::Relaxed) {
                polls += 1;
                flashes.lock().unwrap().extend(taskbar_candidates(pid));
                sleep(Duration::from_millis(3));
            }
            polls
        })
    };

    let mut host_rect: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(host as HWND, &mut host_rect) };
    let (w, h) = (host_rect.right - host_rect.left - 20, host_rect.bottom - host_rect.top - 50);
    let rect = match mode {
        EmbedMode::Owned => Rect { x: host_rect.left + 10, y: host_rect.top + 40, w, h },
        EmbedMode::Child => Rect { x: 0, y: 0, w, h },
    };
    session.embed(host, mode, rect, Duration::from_secs(60)).expect("intégration");
    done.store(true, Ordering::Relaxed);
    let polls = watcher.join().unwrap();
    let render = session.render_hwnd() as HWND;
    println!("{mode:?} : {polls} sondages, clignotements vus : {:?}", flashes.lock().unwrap());
    assert!(flashes.lock().unwrap().is_empty(), "une fenêtre Dolphin est apparue avant l'intégration");

    unsafe {
        match mode {
            EmbedMode::Owned => {
                let mut r: RECT = std::mem::zeroed();
                GetWindowRect(render, &mut r);
                assert_eq!((r.left, r.top, r.right - r.left, r.bottom - r.top), (rect.x, rect.y, rect.w, rect.h), "rectangle posé");
                assert_eq!(GetWindow(render, GW_OWNER) as isize, host, "propriétaire = hôte");
                assert_ne!(GetWindowLongPtrW(render, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW, 0, "fenêtre outil (hors barre des tâches)");
            }
            EmbedMode::Child => {
                assert_eq!(GetParent(render) as isize, host, "parent = hôte");
                let mut r: RECT = std::mem::zeroed();
                GetClientRect(render, &mut r);
                assert_eq!((r.right, r.bottom), (rect.w, rect.h), "taille client");
            }
        }
    }
    assert!(taskbar_candidates(pid).is_empty(), "fenêtre candidate à la barre des tâches : {:?}", taskbar_candidates(pid));

    sleep(Duration::from_secs(8));
    assert!(session.is_running(), "Dolphin doit tourner après 8 s de jeu");
    assert!(session.stop(Duration::from_secs(20)), "arrêt propre attendu (WM_CLOSE)");
    assert!(unsafe { IsWindow(host as HWND) } != 0, "l'hôte doit survivre à Dolphin");

    unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    host_thread.join().unwrap();
}

#[test]
#[ignore = "lance Dolphin : voir l'en-tête du fichier"]
fn owned_window_is_flash_free_off_taskbar_and_stops_cleanly() {
    run(EmbedMode::Owned);
}

#[test]
#[ignore = "lance Dolphin : voir l'en-tête du fichier"]
fn child_window_is_flash_free_off_taskbar_and_stops_cleanly() {
    run(EmbedMode::Child);
}
