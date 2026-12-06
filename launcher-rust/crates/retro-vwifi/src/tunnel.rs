//! Tunnel local : RetroArch garde son netplay TCP de bout en bout, le moteur transporte les octets.
//! Hôte : le moteur se connecte au RetroArch hôte (`-H --port=N`). Client : le moteur écoute sur
//! 127.0.0.1 et le RetroArch client se connecte dessus (`-C 127.0.0.1 --port=N`).

use crate::error::Result;
use crate::link::Link;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Sans paquet du pair pendant ce délai, la session est considérée coupée. Au-delà de la fenêtre de
/// 25 ms du core, une reconnexion en cours de partie n'est pas réaliste (voir rapport Phase 1).
pub const DEAD_AFTER: Duration = Duration::from_secs(6);

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    Stopped,
    PeerSilent,
    LocalClosed,
}

pub enum Side {
    /// Se connecter au RetroArch hôte.
    Host(SocketAddr),
    /// Attendre le RetroArch client sur cette adresse locale.
    Client(TcpListener),
}

fn write_all_nonblocking(tcp: &mut TcpStream, mut data: &[u8], stop: &AtomicBool) -> io::Result<()> {
    while !data.is_empty() {
        match tcp.write(data) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                std::thread::yield_now();
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Boucle principale : octets TCP local <-> KCP. Attente adaptative : on tourne sans dormir pendant
/// 2 ms après toute activité, puis on dort 1 ms (la fenêtre du core est de 25 ms).
pub fn run(link: &mut Link, side: Side, stop: &AtomicBool, tick: &mut dyn FnMut(&Link)) -> Result<Ended> {
    let mut tcp = match side {
        // RetroArch hôte peut mettre plusieurs secondes à écouter : on réessaie jusqu'à 30 s.
        Side::Host(addr) => {
            let begin = Instant::now();
            loop {
                match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
                    Ok(s) => break s,
                    Err(e) if begin.elapsed() < Duration::from_secs(30) && !stop.load(Ordering::Relaxed) => {
                        let _ = e;
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Side::Client(listener) => {
            listener.set_nonblocking(true)?;
            let mut sink = Vec::new();
            loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(Ended::Stopped);
                }
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        link.poll(&mut sink)?; // garde le lien vivant en attendant RetroArch
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
    };
    tcp.set_nodelay(true)?;
    tcp.set_nonblocking(true)?;
    let mut from_peer = Vec::new();
    let mut local = [0u8; 8192];
    let mut last_active = Instant::now();
    let mut last_tick = Instant::now();
    loop {
        if last_tick.elapsed() >= Duration::from_secs(1) {
            last_tick = Instant::now();
            tick(link);
        }
        if stop.load(Ordering::Relaxed) {
            link.close();
            return Ok(Ended::Stopped);
        }
        let mut active = false;
        match tcp.read(&mut local) {
            Ok(0) => {
                link.close();
                return Ok(Ended::LocalClosed);
            }
            Ok(n) => {
                link.queue(&local[..n])?;
                link.flush()?;
                active = true;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return Ok(Ended::LocalClosed),
        }
        active |= link.poll(&mut from_peer)?;
        if !from_peer.is_empty() {
            if write_all_nonblocking(&mut tcp, &from_peer, stop).is_err() {
                return Ok(Ended::LocalClosed);
            }
            from_peer.clear();
        }
        if link.silence() > DEAD_AFTER {
            return Ok(Ended::PeerSilent);
        }
        if active {
            last_active = Instant::now();
        } else if last_active.elapsed() > Duration::from_millis(2) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
