//! Dolphin officiel dans la fenêtre Retro.
//!
//! Méthode (mesurée sur Dolphin 2609b, voir docs/dolphin-embedding.md) :
//! 1. Dolphin démarre caché (`SW_HIDE`), donc sa fenêtre de rendu ne clignote jamais.
//! 2. On la repère, on la retire de la barre des tâches et on la colle sur la zone de jeu :
//!    - `Owned` (défaut) : popup sans cadre dont le propriétaire est Retro. Elle reste au premier plan
//!      de Windows, ce que Dolphin exige pour accepter les entrées (`Host::GetRenderFocus`).
//!    - `Child` (secours) : vrai enfant de Retro. Dolphin ne la verrait jamais au premier plan,
//!      donc `Input/BackgroundInput` passe à `True` (il lit alors les entrées même hors focus).
//! 3. L'arrêt passe par `WM_CLOSE` sur la fenêtre principale cachée de Dolphin.

pub mod ini;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{taskbar_candidates, Session};

use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Os(String),
    #[error("Dolphin n'a pas créé sa fenêtre de rendu en {0:?}")]
    NoRenderWindow(Duration),
    #[error("Dolphin s'est arrêté avant d'afficher le jeu (code {0})")]
    ExitedEarly(u32),
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedMode {
    Owned,
    Child,
}

/// Rectangle de la zone de jeu : coordonnées écran pour `Owned`, coordonnées client de l'hôte pour `Child`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone)]
pub struct LaunchConfig {
    pub exe: PathBuf,
    /// Dossier utilisateur de Dolphin (`-u`). Retro garde le sien : il ne touche pas à `%APPDATA%\Dolphin Emulator`.
    pub user_dir: PathBuf,
    pub game: PathBuf,
}

/// Réglages que Retro impose à `Config/Dolphin.ini`, le reste du fichier est conservé.
/// Clés vérifiées dans `Core/Config/MainSettings.cpp` de Dolphin.
pub fn embed_settings(ini_text: &str, mode: EmbedMode) -> String {
    let background = if mode == EmbedMode::Child { "True" } else { "False" };
    let text = ini::set(ini_text, "Input", "BackgroundInput", background);
    let text = ini::set(&text, "Display", "RenderToMain", "False");
    ini::set(&text, "Interface", "ConfirmStop", "False")
}

/// Fenêtre de rendu : "Dolphin" au départ, puis "Dolphin <version> | JIT64 SC | ... | <jeu>".
pub fn is_render_title(title: &str) -> bool {
    title == "Dolphin" || (title.starts_with("Dolphin ") && title.contains(" | "))
}

/// Fenêtre principale (cachée en mode batch) : "Dolphin <version>", sans " | ".
pub fn is_main_title(title: &str) -> bool {
    title.starts_with("Dolphin ") && !title.contains(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_titles_seen_on_dolphin_2609b() {
        assert!(is_render_title("Dolphin"));
        assert!(is_render_title("Dolphin 2609b | JIT64 SC | Direct3D 11 | HLE | Wii Play: Motion (SC8P01)"));
        assert!(!is_render_title("Dolphin 2609b"));
        assert!(is_main_title("Dolphin 2609b"));
        assert!(!is_main_title("Dolphin"));
        assert!(!is_main_title("Dolphin 2609b | JIT64 SC | Direct3D 11 | HLE | Wii Play: Motion (SC8P01)"));
    }

    #[test]
    fn owned_mode_keeps_input_gate_child_mode_opens_it() {
        assert!(embed_settings("", EmbedMode::Owned).contains("BackgroundInput = False"));
        assert!(embed_settings("", EmbedMode::Child).contains("BackgroundInput = True"));
        let out = embed_settings("[Core]\nA = 1\n", EmbedMode::Owned);
        assert!(out.contains("A = 1") && out.contains("ConfirmStop = False") && out.contains("RenderToMain = False"));
    }
}
