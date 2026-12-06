//! Erreurs du coeur : messages en français, affichables tels quels dans l'interface.

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Erreur de fichier : {0}")]
    Io(#[from] io::Error),
    #[error("Données illisibles : {0}")]
    Json(#[from] serde_json::Error),
    #[error("Réseau : {0}")]
    Http(String),
    #[error("Vérification d'intégrité échouée : {0}")]
    Integrity(String),
    #[error("Signature invalide : {0}")]
    Signature(String),
    #[error("Opération annulée.")]
    Cancelled,
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        Error::Http(e.to_string())
    }
}
