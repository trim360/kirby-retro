//! Chiffrement des datagrammes. Chaque sens a sa clé (dérivée du secret de session) et un compteur
//! croissant servant de nonce ; une fenêtre anti-rejeu écarte les paquets déjà vus.
//! Format : [type: 1][compteur: 8, grand-boutiste][texte chiffré + étiquette 16].
//! Le type est authentifié (donnée associée) : un paquet ne peut pas changer de rôle en route.

use crate::error::{Error, Result};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use sha2::{Digest, Sha256};

pub const HEADER_LEN: usize = 1 + 8;
pub const TAG_LEN: usize = 16;
pub const OVERHEAD: usize = HEADER_LEN + TAG_LEN;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Data = 1,
    Ping = 2,
    Pong = 3,
    Punch = 4,
    Close = 5,
}

impl Kind {
    fn from_u8(v: u8) -> Option<Kind> {
        Some(match v {
            1 => Kind::Data,
            2 => Kind::Ping,
            3 => Kind::Pong,
            4 => Kind::Punch,
            5 => Kind::Close,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Host,
    Client,
}

fn derive(secret: &[u8; 32], label: &str) -> ChaCha20Poly1305 {
    let mut h = Sha256::new();
    h.update(b"retro-vwifi/v1/");
    h.update(label.as_bytes());
    h.update(secret);
    ChaCha20Poly1305::new_from_slice(&h.finalize()).expect("clé de 32 octets")
}

/// Fenêtre de 64 compteurs : refuse un compteur déjà reçu ou trop ancien.
#[derive(Default)]
struct ReplayWindow {
    highest: u64,
    seen: u64,
}

impl ReplayWindow {
    fn check_and_mark(&mut self, ctr: u64) -> bool {
        if ctr == 0 {
            return false;
        }
        if ctr > self.highest {
            let shift = ctr - self.highest;
            self.seen = if shift >= 64 { 0 } else { self.seen << shift };
            self.seen |= 1;
            self.highest = ctr;
            return true;
        }
        let back = self.highest - ctr;
        if back >= 64 || self.seen & (1 << back) != 0 {
            return false;
        }
        self.seen |= 1 << back;
        true
    }
}

pub struct Crypter {
    send: ChaCha20Poly1305,
    recv: ChaCha20Poly1305,
    counter: u64,
    window: ReplayWindow,
}

fn nonce(counter: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_be_bytes());
    Nonce::from(n)
}

impl Crypter {
    pub fn new(secret: &[u8; 32], role: Role) -> Crypter {
        let (h2c, c2h) = (derive(secret, "host->client"), derive(secret, "client->host"));
        let (send, recv) = if role == Role::Host { (h2c, c2h) } else { (c2h, h2c) };
        Crypter { send, recv, counter: 0, window: ReplayWindow::default() }
    }

    pub fn seal(&mut self, kind: Kind, plain: &[u8]) -> Vec<u8> {
        self.counter += 1;
        let mut out = Vec::with_capacity(OVERHEAD + plain.len());
        out.push(kind as u8);
        out.extend_from_slice(&self.counter.to_be_bytes());
        let ct = self.send.encrypt(&nonce(self.counter), Payload { msg: plain, aad: &[kind as u8] }).expect("chiffrement");
        out.extend_from_slice(&ct);
        out
    }

    pub fn open(&mut self, datagram: &[u8]) -> Result<(Kind, Vec<u8>)> {
        if datagram.len() < OVERHEAD {
            return Err(Error::Crypto("trop court"));
        }
        let kind = Kind::from_u8(datagram[0]).ok_or(Error::Crypto("type inconnu"))?;
        let counter = u64::from_be_bytes(datagram[1..9].try_into().expect("8 octets"));
        let plain = self
            .recv
            .decrypt(&nonce(counter), Payload { msg: &datagram[HEADER_LEN..], aad: &[kind as u8] })
            .map_err(|_| Error::Crypto("authentification échouée"))?;
        // Le compteur n'est marqué qu'après l'authentification : un faux paquet ne grille pas la fenêtre.
        if !self.window.check_and_mark(counter) {
            return Err(Error::Crypto("paquet rejoué"));
        }
        Ok((kind, plain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Crypter, Crypter) {
        let secret = [7u8; 32];
        (Crypter::new(&secret, Role::Host), Crypter::new(&secret, Role::Client))
    }

    #[test]
    fn round_trip_both_directions() {
        let (mut h, mut c) = pair();
        let d = h.seal(Kind::Data, b"bonjour");
        assert_eq!(c.open(&d).unwrap(), (Kind::Data, b"bonjour".to_vec()));
        let d = c.seal(Kind::Pong, b"");
        assert_eq!(h.open(&d).unwrap(), (Kind::Pong, Vec::new()));
    }

    #[test]
    fn tampering_wrong_key_and_type_swap_are_rejected() {
        let (mut h, mut c) = pair();
        let mut d = h.seal(Kind::Data, b"x");
        let last = d.len() - 1;
        d[last] ^= 1;
        assert!(c.open(&d).is_err());
        let mut d = h.seal(Kind::Data, b"x");
        d[0] = Kind::Close as u8; // changer le type invalide l'étiquette
        assert!(c.open(&d).is_err());
        let mut stranger = Crypter::new(&[9u8; 32], Role::Client);
        assert!(stranger.open(&h.seal(Kind::Data, b"x")).is_err());
        // Un paquet de l'hôte ne peut pas être renvoyé à l'hôte (clés par sens).
        let d = h.seal(Kind::Ping, b"p");
        assert!(h.open(&d).is_err());
    }

    #[test]
    fn replays_and_old_packets_are_rejected_but_reordering_is_allowed() {
        let (mut h, mut c) = pair();
        let packets: Vec<Vec<u8>> = (0..5).map(|i| h.seal(Kind::Data, &[i])).collect();
        assert!(c.open(&packets[2]).is_ok());
        assert!(c.open(&packets[0]).is_ok(), "désordre toléré");
        assert!(c.open(&packets[2]).is_err(), "rejeu refusé");
        assert!(c.open(&packets[0]).is_err());
        for i in 0..100u8 {
            let d = h.seal(Kind::Data, &[i]);
            assert!(c.open(&d).is_ok());
        }
        assert!(c.open(&packets[4]).is_err(), "hors fenêtre");
    }

    #[test]
    fn forged_packet_does_not_burn_a_counter() {
        let (mut h, mut c) = pair();
        let good = h.seal(Kind::Data, b"ok");
        let mut forged = good.clone();
        forged[HEADER_LEN] ^= 0xFF;
        assert!(c.open(&forged).is_err());
        assert!(c.open(&good).is_ok());
    }
}
