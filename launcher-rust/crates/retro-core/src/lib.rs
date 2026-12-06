//! Coeur du launcher Retro, indépendant de l'interface.

pub mod catalog;
pub mod config;
pub mod covers;
pub mod detect;
pub mod diagnostic;
pub mod download;
pub mod error;
pub mod http;
pub mod launch;
pub mod paths;
pub mod protocol;

pub use error::{Error, Result};
pub mod extract;
pub mod manifest;
pub mod pe;
pub mod sign;
pub mod state;
pub mod components;
pub mod update;
pub mod setup;
