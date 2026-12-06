use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("erreur d'entrée/sortie : {0}")]
    Io(#[from] io::Error),
    #[error("ticket invalide : {0}")]
    Ticket(String),
    #[error("le serveur de salons a répondu {0} : {1}")]
    Server(u16, String),
    #[error("paquet refusé : {0}")]
    Crypto(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;
