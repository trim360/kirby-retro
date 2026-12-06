//! Partie Win32 : processus caché, repérage des fenêtres Dolphin, intégration, arrêt.

use crate::{is_main_title, is_render_title, EmbedMode, Error, LaunchConfig, Rect, Result};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn os_err(what: &str) -> Error {
    Error::Os(format!("{what} (code Windows {})", unsafe { GetLastError() }))
}

struct Found {
    hwnd: HWND,
    title: String,
    class: String,
    visible: bool,
    style: u32,
    ex_style: u32,
}

struct Scan {
    pid: u32,
    out: Vec<Found>,
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = &mut *(lparam as *mut Scan);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == scan.pid {
        let mut title = [0u16; 256];
        let mut class = [0u16; 128];
        let tl = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        let cl = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        scan.out.push(Found {
            hwnd,
            title: String::from_utf16_lossy(&title[..tl]),
            class: String::from_utf16_lossy(&class[..cl]),
            visible: IsWindowVisible(hwnd) != 0,
            style: GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
            ex_style: GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
        });
    }
    1
}

/// Fenêtres de premier niveau du processus (EnumWindows ne liste pas les enfants).
fn top_level(pid: u32) -> Vec<Found> {
    let mut scan = Scan { pid, out: Vec::new() };
    unsafe { EnumWindows(Some(collect), &mut scan as *mut Scan as LPARAM) };
    scan.out
}

fn is_dolphin_qt(w: &Found) -> bool {
    w.class.starts_with("Qt") && w.class.ends_with("QWindowIcon")
}

/// Fenêtres qui apparaîtraient dans la barre des tâches ou clignoteraient à l'écran :
/// visibles, de premier niveau, ni fenêtre outil ni enfant. Doit rester vide pendant tout le lancement.
pub fn taskbar_candidates(pid: u32) -> Vec<String> {
    top_level(pid)
        .into_iter()
        .filter(|w| w.visible && w.ex_style & WS_EX_TOOLWINDOW == 0 && w.style & WS_CHILD == 0)
        .map(|w| w.title)
        .collect()
}

pub struct Session {
    process: HANDLE,
    pid: u32,
    render: HWND,
    mode: EmbedMode,
}

// Un HANDLE de processus et un HWND ne sont liés à aucun thread : on peut intégrer depuis un thread de travail.
unsafe impl Send for Session {}

impl Session {
    /// Démarre Dolphin caché (`-b` : sans fenêtre principale, `-u` : dossier utilisateur isolé).
    pub fn spawn(cfg: &LaunchConfig) -> Result<Session> {
        let paths = [&cfg.exe, &cfg.user_dir, &cfg.game];
        if paths.iter().any(|p| p.to_string_lossy().contains('"')) {
            return Err(Error::Os("chemin invalide : guillemet interdit".into()));
        }
        let cmd = format!("\"{}\" -u \"{}\" -b -e \"{}\"", cfg.exe.display(), cfg.user_dir.display(), cfg.game.display());
        let mut cmd: Vec<u16> = std::ffi::OsStr::new(&cmd).encode_wide().chain(Some(0)).collect();
        let mut si: STARTUPINFOW = unsafe { zeroed() };
        si.cb = size_of::<STARTUPINFOW>() as u32;
        si.dwFlags = STARTF_USESHOWWINDOW;
        si.wShowWindow = SW_HIDE as u16;
        let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
        let ok = unsafe { CreateProcessW(null(), cmd.as_mut_ptr(), null(), null(), 0, 0, null(), null(), &si, &mut pi) };
        if ok == 0 {
            return Err(os_err("CreateProcessW"));
        }
        unsafe { CloseHandle(pi.hThread) };
        Ok(Session { process: pi.hProcess, pid: pi.dwProcessId, render: null_mut(), mode: EmbedMode::Owned })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn render_hwnd(&self) -> isize {
        self.render as isize
    }

    pub fn is_running(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT }
    }

    fn exit_code(&self) -> u32 {
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) };
        code
    }

    /// Attend la fenêtre de rendu (créée cachée), l'intègre à `host` et la montre. Bloque environ 0,6 s
    /// pendant `SetWindowLongPtr` : à appeler depuis un thread de travail, pas depuis le thread de l'interface.
    pub fn embed(&mut self, host: isize, mode: EmbedMode, rect: Rect, timeout: Duration) -> Result<()> {
        let start = Instant::now();
        let render = loop {
            if let Some(w) = top_level(self.pid).into_iter().find(|w| is_dolphin_qt(w) && is_render_title(&w.title)) {
                break w.hwnd;
            }
            if !self.is_running() {
                return Err(Error::ExitedEarly(self.exit_code()));
            }
            if start.elapsed() > timeout {
                return Err(Error::NoRenderWindow(timeout));
            }
            sleep(Duration::from_millis(5));
        };
        let host = host as HWND;
        unsafe {
            let style = GetWindowLongPtrW(render, GWL_STYLE) as u32 & !(WS_CAPTION | WS_THICKFRAME);
            match mode {
                EmbedMode::Owned => {
                    SetWindowLongPtrW(render, GWL_STYLE, (style | WS_POPUP) as isize);
                    let ex = (GetWindowLongPtrW(render, GWL_EXSTYLE) as u32 & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW;
                    SetWindowLongPtrW(render, GWL_EXSTYLE, ex as isize);
                    SetWindowLongPtrW(render, GWLP_HWNDPARENT, host as isize);
                }
                EmbedMode::Child => {
                    SetWindowLongPtrW(render, GWL_STYLE, ((style & !WS_POPUP) | WS_CHILD) as isize);
                    if SetParent(render, host).is_null() {
                        return Err(os_err("SetParent"));
                    }
                }
            }
        }
        self.render = render;
        self.mode = mode;
        self.place(rect)?;
        if mode == EmbedMode::Owned {
            // Dolphin ne lit les entrées que si sa fenêtre est au premier plan. Windows peut refuser : Retro doit alors l'avoir déjà.
            unsafe { SetForegroundWindow(render) };
        }
        Ok(())
    }

    /// Recolle la fenêtre sur la zone de jeu (à appeler quand Retro bouge ou se redimensionne).
    pub fn place(&self, rect: Rect) -> Result<()> {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW;
        if unsafe { SetWindowPos(self.render, null_mut(), rect.x, rect.y, rect.w, rect.h, flags) } == 0 {
            return Err(os_err("SetWindowPos"));
        }
        Ok(())
    }

    /// Arrêt propre : `WM_CLOSE` sur la fenêtre principale cachée (le message envoyé à la fenêtre de rendu ne ferme rien).
    /// Renvoie `true` si Dolphin s'est fermé seul dans le délai, `false` s'il a fallu le terminer.
    pub fn stop(&mut self, timeout: Duration) -> bool {
        if let Some(main) = top_level(self.pid).into_iter().find(|w| is_dolphin_qt(w) && is_main_title(&w.title)) {
            unsafe { PostMessageW(main.hwnd, WM_CLOSE, 0, 0) };
        }
        let done = unsafe { WaitForSingleObject(self.process, timeout.as_millis() as u32) } == WAIT_OBJECT_0;
        if !done {
            unsafe { TerminateProcess(self.process, 1) };
        }
        done
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.is_running() {
            unsafe { TerminateProcess(self.process, 1) };
        }
        unsafe { CloseHandle(self.process) };
    }
}
