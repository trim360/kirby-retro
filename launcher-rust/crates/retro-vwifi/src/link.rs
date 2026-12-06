//! Lien chiffré entre deux moteurs : UDP + KCP en mode flux (fiable, ordonné, retransmission rapide).
//! KCP remplace le TCP de RetroArch sur la partie Internet, sans le blocage en tête de file à 200 ms
//! mesuré en Phase 1 ; RetroArch garde son protocole TCP de bout en bout (voir `tunnel`).

use crate::crypto::{Crypter, Kind, Role, OVERHEAD};
use crate::error::{Error, Result};
use crate::gate::percentile;
use kcp::Kcp;
use std::io::{self, Write};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Taille maximale d'un datagramme KCP : 1200 octets, sous le MTU Internet courant (IPv6 min. 1280).
const KCP_MTU: usize = 1200 - OVERHEAD;
const PING_EVERY: Duration = Duration::from_millis(500);
const RTT_WINDOW: usize = 64;

#[derive(Clone, Default)]
struct Out(Arc<Mutex<Vec<Vec<u8>>>>);

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("verrou").push(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Link {
    sock: UdpSocket,
    peer: SocketAddr,
    crypt: Crypter,
    kcp: Kcp<Out>,
    out: Out,
    start: Instant,
    last_ping: Instant,
    last_rx: Instant,
    rtts: Vec<f64>,
}

impl Link {
    /// `secret` : secret de session partagé par les deux moteurs (jamais envoyé en clair).
    pub fn new(sock: UdpSocket, peer: SocketAddr, secret: &[u8; 32], role: Role, conv: u32) -> Result<Link> {
        sock.set_nonblocking(true)?;
        let out = Out::default();
        let mut kcp = Kcp::new_stream(conv, out.clone());
        kcp.set_mtu(KCP_MTU).map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        kcp.set_nodelay(true, 10, 2, true);
        kcp.set_wndsize(256, 256);
        let now = Instant::now();
        Ok(Link { sock, peer, crypt: Crypter::new(secret, role), kcp, out, start: now, last_ping: now, last_rx: now, rtts: Vec::new() })
    }

    /// Change l'adresse du pair (l'hôte l'apprend par le serveur de salons avant le perçage).
    pub fn set_peer(&mut self, peer: SocketAddr) {
        self.peer = peer;
    }

    pub fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// Délai écoulé depuis le dernier datagramme authentifié reçu.
    pub fn silence(&self) -> Duration {
        self.last_rx.elapsed()
    }

    pub fn queue(&mut self, bytes: &[u8]) -> Result<()> {
        self.kcp.send(bytes).map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        Ok(())
    }

    fn raw_send(&mut self, kind: Kind, payload: &[u8]) -> Result<()> {
        let d = self.crypt.seal(kind, payload);
        match self.sock.send_to(&d, self.peer) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()), // un datagramme perdu : KCP le renverra
            Err(e) => Err(e.into()),
        }
    }

    fn ms(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    /// Pompe le réseau une fois. Les octets reçus du pair sont ajoutés à `received`.
    /// Renvoie vrai s'il y a eu de l'activité (pour adapter l'attente).
    pub fn poll(&mut self, received: &mut Vec<u8>) -> Result<bool> {
        let mut active = false;
        let mut buf = [0u8; 2048];
        loop {
            let (n, from) = match self.sock.recv_from(&mut buf) {
                Ok(v) => v,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                // Windows renvoie ConnectionReset quand un ICMP « port fermé » revient : sans gravité en UDP.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(e) => return Err(e.into()),
            };
            let Ok((kind, plain)) = self.crypt.open(&buf[..n]) else { continue };
            active = true;
            self.last_rx = Instant::now();
            self.peer = from; // suit le pair si son NAT change de port (changement de réseau)
            match kind {
                Kind::Data => {
                    let _ = self.kcp.input(&plain);
                }
                Kind::Ping => self.raw_send(Kind::Pong, &plain)?,
                Kind::Pong => {
                    if let Ok(t) = <[u8; 8]>::try_from(plain.as_slice()) {
                        let sent = u64::from_be_bytes(t);
                        let now = self.start.elapsed().as_micros() as u64;
                        if now >= sent {
                            self.rtts.push((now - sent) as f64 / 1000.0);
                            if self.rtts.len() > RTT_WINDOW {
                                self.rtts.remove(0);
                            }
                        }
                    }
                }
                Kind::Punch | Kind::Close => {}
            }
        }
        let now = self.ms();
        self.kcp.update(now).map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        let mut chunk = [0u8; 4096];
        while let Ok(n) = self.kcp.recv(&mut chunk) {
            received.extend_from_slice(&chunk[..n]);
            active = true;
        }
        let datagrams: Vec<Vec<u8>> = std::mem::take(&mut *self.out.0.lock().expect("verrou"));
        for d in datagrams {
            self.raw_send(Kind::Data, &d)?;
            active = true;
        }
        if self.last_ping.elapsed() >= PING_EVERY {
            self.last_ping = Instant::now();
            let t = (self.start.elapsed().as_micros() as u64).to_be_bytes();
            self.raw_send(Kind::Ping, &t)?;
        }
        Ok(active)
    }

    /// Envoie tout de suite ce que KCP a en file (au lieu d'attendre le prochain intervalle de 10 ms).
    pub fn flush(&mut self) -> Result<()> {
        self.kcp.flush().map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        let datagrams: Vec<Vec<u8>> = std::mem::take(&mut *self.out.0.lock().expect("verrou"));
        for d in datagrams {
            self.raw_send(Kind::Data, &d)?;
        }
        Ok(())
    }

    /// Perçage de NAT : envoie des paquets Punch jusqu'à recevoir un paquet authentifié du pair.
    /// Les deux côtés l'appellent en même temps avec l'adresse publique de l'autre.
    pub fn punch(&mut self, timeout: Duration) -> Result<bool> {
        let begin = Instant::now();
        let mut sink = Vec::new();
        let mut last_punch: Option<Instant> = None;
        let before = self.last_rx;
        while begin.elapsed() < timeout {
            if last_punch.map(|t| t.elapsed() >= Duration::from_millis(50)).unwrap_or(true) {
                self.raw_send(Kind::Punch, b"")?;
                last_punch = Some(Instant::now());
            }
            self.poll(&mut sink)?;
            if self.last_rx != before {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(1)); // réponse rapide aux Ping de l'hôte pendant le perçage
        }
        Ok(false)
    }

    pub fn close(&mut self) {
        for _ in 0..3 {
            let _ = self.raw_send(Kind::Close, b"");
        }
    }

    /// RTT mesuré (ms) au 95e centile sur la fenêtre récente.
    pub fn rtt_p95(&self) -> Option<f64> {
        percentile(&self.rtts, 0.95)
    }

    pub fn rtt_median(&self) -> Option<f64> {
        percentile(&self.rtts, 0.5)
    }

    /// Oublie les mesures (après le perçage ou un changement de réseau).
    pub fn reset_rtt(&mut self) {
        self.rtts.clear();
    }

    pub fn rtt_samples(&self) -> usize {
        self.rtts.len()
    }
}
