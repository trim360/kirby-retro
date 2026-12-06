//! Client du serveur de salons (`retro-wifi-server`). Aucune donnée de jeu ne passe par lui.

use crate::error::{Error, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub const DEFAULT_SERVER: &str = "https://wifi.kirbytrim.buzz";
/// Cloudflare refuse les User-Agent exotiques (même choix que `retro-core::http`).
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0 RetroVirtualWifi/0.1";

#[derive(Debug, Deserialize)]
pub struct Created {
    pub code: String,
    #[serde(rename = "hostToken")]
    pub host_token: String,
}

#[derive(Debug, Deserialize)]
pub struct Joined {
    #[serde(rename = "hostEndpoint")]
    pub host_endpoint: String,
    pub secret: String,
    pub mode: String,
    pub game: String,
}

#[derive(Debug, Deserialize)]
pub struct Guest {
    #[serde(rename = "userId")]
    pub user_id: String,
    pub nick: String,
    pub endpoint: String,
}

#[derive(Debug, Deserialize)]
pub struct Heartbeat {
    pub players: Vec<Guest>,
}

#[derive(Debug, Deserialize)]
pub struct Status {
    pub open: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoomInfo {
    pub code: String,
    pub host: String,
    pub game: String,
    pub mode: String,
    pub status: String,
    #[serde(rename = "latencyMs")]
    pub latency_ms: Option<f64>,
    pub players: u32,
    #[serde(rename = "maxPlayers")]
    pub max_players: u32,
    pub compat: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompatEntry {
    pub title: String,
    pub system: String,
    pub state: String,
    pub mode: String,
    pub notes: String,
}

pub struct Rooms {
    base: String,
    agent: ureq::Agent,
}

impl Rooms {
    pub fn new(base: &str) -> Rooms {
        let config = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_global(Some(Duration::from_secs(10)))
            .tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .http_status_as_error(false) // le serveur explique ses refus dans le corps JSON
            .build();
        Rooms { base: base.trim_end_matches('/').to_string(), agent: ureq::Agent::new_with_config(config) }
    }

    fn call<T: for<'de> Deserialize<'de>>(&self, path: &str, body: Option<Value>) -> Result<T> {
        let url = format!("{}{}", self.base, path);
        let io = |e: ureq::Error| Error::Io(std::io::Error::other(e.to_string()));
        let mut response = match body {
            Some(b) => self.agent.post(&url).header("content-type", "application/json").send(b.to_string()).map_err(io)?,
            None => self.agent.get(&url).call().map_err(io)?,
        };
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().map_err(io)?;
        if status >= 400 {
            let reason = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or(text);
            return Err(Error::Server(status, reason));
        }
        serde_json::from_str(&text).map_err(|e| Error::Server(status, format!("réponse illisible : {e}")))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create(&self, user_id: &str, nick: &str, game: &str, crc32: Option<&str>, endpoint: &str, secret_hex: &str, private: bool) -> Result<Created> {
        let body = json!({ "userId": user_id, "nick": nick, "game": game, "crc32": crc32, "mode": "local",
                           "endpoint": endpoint, "secret": secret_hex, "private": private });
        self.call("/api/v1/rooms", Some(body))
    }

    pub fn list(&self) -> Result<Vec<RoomInfo>> {
        self.call("/api/v1/rooms", None)
    }

    pub fn compat(&self) -> Result<Vec<CompatEntry>> {
        self.call("/api/v1/compat", None)
    }

    pub fn join(&self, code: &str, user_id: &str, nick: &str, endpoint: &str) -> Result<Joined> {
        self.call(&format!("/api/v1/rooms/{code}/join"), Some(json!({ "userId": user_id, "nick": nick, "endpoint": endpoint })))
    }

    pub fn heartbeat(&self, code: &str, host_token: &str, status: &str, latency_ms: Option<f64>) -> Result<Heartbeat> {
        self.call(&format!("/api/v1/rooms/{code}/heartbeat"), Some(json!({ "hostToken": host_token, "status": status, "latencyMs": latency_ms })))
    }

    pub fn kick(&self, code: &str, host_token: &str, user_id: &str) -> Result<()> {
        self.call::<Value>(&format!("/api/v1/rooms/{code}/kick"), Some(json!({ "hostToken": host_token, "userId": user_id }))).map(drop)
    }

    pub fn leave(&self, code: &str, user_id: &str) -> Result<()> {
        self.call::<Value>(&format!("/api/v1/rooms/{code}/leave"), Some(json!({ "userId": user_id }))).map(drop)
    }

    pub fn close(&self, code: &str, host_token: &str) -> Result<()> {
        self.call::<Value>(&format!("/api/v1/rooms/{code}/close"), Some(json!({ "hostToken": host_token }))).map(drop)
    }

    pub fn status(&self, code: &str, user_id: &str) -> Result<Status> {
        self.call(&format!("/api/v1/rooms/{code}/status"), Some(json!({ "userId": user_id })))
    }
}
