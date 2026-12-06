//! Session complète hôte ou invité : salon, adresse publique, perçage, mesure de latence, tunnel.
//! Partagée par la ligne de commande et le launcher. Les événements décrivent chaque étape ; l'appelant
//! lance RetroArch quand il les reçoit (hôte : `Code`, invité : `Ready`).

use crate::crypto::Role;
use crate::error::{Error, Result};
use crate::gate::{classify, Quality};
use crate::identity::UserId;
use crate::link::Link;
use crate::rooms::Rooms;
use crate::stun;
use crate::ticket::Ticket;
use crate::tunnel::{run, Ended, Side};
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum Event {
    /// Étape en cours (texte pour l'utilisateur).
    Info(String),
    /// Salon créé : code à donner à l'invité. L'hôte peut lancer RetroArch.
    Code(String),
    /// Un invité a rejoint le salon.
    Guest(String),
    /// Lien direct établi, avec le RTT p95 mesuré.
    Linked { rtt_ms: Option<f64>, quality: Option<Quality> },
    /// Invité : le tunnel écoute, RetroArch peut se connecter à 127.0.0.1:port.
    Ready,
    Ended(String),
}

#[derive(Debug, Clone)]
pub struct Params {
    pub server: String,
    pub user: UserId,
    pub ra_port: u16,
    /// Adresse imposée (LAN, tests) : « ip » ou « ip:port ». Sinon STUN.
    pub endpoint: Option<String>,
}

fn announce(sock: &UdpSocket, endpoint: &Option<String>, emit: &mut dyn FnMut(Event)) -> Result<String> {
    if let Some(e) = endpoint {
        return Ok(if e.contains(':') { e.clone() } else { format!("{e}:{}", sock.local_addr()?.port()) });
    }
    emit(Event::Info("Recherche de l'adresse publique (STUN)…".into()));
    let addr = stun::public_addr(sock, stun::DEFAULT_SERVERS).ok_or_else(|| Error::Ticket("aucun serveur STUN n'a répondu (UDP bloqué ?)".into()))?;
    Ok(addr.to_string())
}

/// Mesure le RTT pendant 3 s et classe le chemin.
fn measure(link: &mut Link, emit: &mut dyn FnMut(Event)) {
    emit(Event::Info("Mesure de la latence…".into()));
    link.reset_rtt();
    let mut sink = Vec::new();
    let end = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < end {
        let _ = link.poll(&mut sink);
        std::thread::sleep(Duration::from_millis(1));
    }
    let p95 = link.rtt_p95();
    emit(Event::Linked { rtt_ms: p95, quality: p95.map(classify) });
}

fn sleep_or_stop(stop: &AtomicBool, total: Duration) {
    let end = std::time::Instant::now() + total;
    while std::time::Instant::now() < end && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn tick_for(latency: &Arc<AtomicU64>) -> impl FnMut(&Link) {
    let latency = latency.clone();
    move |l: &Link| latency.store(l.rtt_p95().map(|v| (v * 10.0) as u64).unwrap_or(u64::MAX), Ordering::Relaxed)
}

fn describe(e: &Ended) -> &'static str {
    match e {
        Ended::Stopped => "Session arrêtée.",
        Ended::PeerSilent => "L'autre joueur ne répond plus : la partie est terminée.",
        Ended::LocalClosed => "RetroArch s'est fermé : la partie est terminée.",
    }
}

pub fn host(p: &Params, game: &str, crc32: Option<&str>, private: bool, stop: &Arc<AtomicBool>, emit: &mut dyn FnMut(Event)) -> Result<()> {
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    let endpoint = announce(&sock, &p.endpoint, emit)?;
    let ticket = Ticket::new(endpoint.parse::<SocketAddr>().map_err(|e| Error::Ticket(e.to_string()))?);
    let rooms = Rooms::new(&p.server);
    let created = rooms.create(&p.user.to_hex(), &p.user.network_nick(), game, crc32, &endpoint, &hex::encode(ticket.secret), private)?;
    emit(Event::Code(created.code.clone()));
    emit(Event::Info("En attente d'un invité…".into()));
    let mut link = Link::new(sock, "127.0.0.1:9".parse().expect("adresse fixe"), &ticket.secret, Role::Host, 1)?;
    let close = |rooms: &Rooms| {
        let _ = rooms.close(&created.code, &created.host_token);
    };
    let guest = loop {
        if stop.load(Ordering::Relaxed) {
            close(&rooms);
            emit(Event::Ended("Salon fermé.".into()));
            return Ok(());
        }
        match rooms.heartbeat(&created.code, &created.host_token, "waiting", None) {
            Ok(hb) => {
                if let Some(g) = hb.players.into_iter().next() {
                    break g;
                }
            }
            Err(e) => emit(Event::Info(format!("Serveur de salons injoignable ({e}), nouvel essai…"))),
        }
        sleep_or_stop(stop, Duration::from_secs(2));
    };
    emit(Event::Guest(guest.nick.clone()));
    link.set_peer(guest.endpoint.parse().map_err(|_| Error::Ticket("adresse de l'invité invalide".into()))?);
    emit(Event::Info("Connexion directe avec l'invité…".into()));
    if !link.punch(Duration::from_secs(15))? {
        close(&rooms);
        return Err(Error::Ticket("l'invité ne répond pas (NAT strict ? essayez sur le même réseau)".into()));
    }
    measure(&mut link, emit);
    let latency = Arc::new(AtomicU64::new(u64::MAX));
    let heartbeat = {
        let (rooms, code, token, stop, latency) = (Rooms::new(&p.server), created.code.clone(), created.host_token.clone(), stop.clone(), latency.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let l = latency.load(Ordering::Relaxed);
                let _ = rooms.heartbeat(&code, &token, "playing", (l != u64::MAX).then_some(l as f64 / 10.0));
                sleep_or_stop(&stop, Duration::from_secs(5));
            }
        })
    };
    let result = run(&mut link, Side::Host(format!("127.0.0.1:{}", p.ra_port).parse().expect("adresse fixe")), stop, &mut tick_for(&latency));
    stop.store(true, Ordering::Relaxed);
    let _ = heartbeat.join();
    close(&rooms);
    emit(Event::Ended(match &result {
        Ok(e) => describe(e).to_string(),
        Err(e) => format!("Session interrompue : {e}"),
    }));
    result.map(drop)
}

pub fn join(p: &Params, code: &str, stop: &Arc<AtomicBool>, emit: &mut dyn FnMut(Event)) -> Result<()> {
    let code = code.trim().to_uppercase();
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    let endpoint = announce(&sock, &p.endpoint, emit)?;
    let rooms = Rooms::new(&p.server);
    emit(Event::Info("Connexion au salon…".into()));
    let joined = rooms.join(&code, &p.user.to_hex(), &p.user.network_nick(), &endpoint)?;
    let secret: [u8; 32] = hex::decode(&joined.secret).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| Error::Ticket("secret du salon invalide".into()))?;
    let host_addr: SocketAddr = joined.host_endpoint.parse().map_err(|_| Error::Ticket("adresse de l'hôte invalide".into()))?;
    let mut link = Link::new(sock, host_addr, &secret, Role::Client, 1)?;
    emit(Event::Info(format!("Salon « {} » : connexion directe avec l'hôte…", joined.game)));
    if !link.punch(Duration::from_secs(20))? {
        let _ = rooms.leave(&code, &p.user.to_hex());
        return Err(Error::Ticket("l'hôte ne répond pas".into()));
    }
    measure(&mut link, emit);
    let listener = TcpListener::bind(("127.0.0.1", p.ra_port))?;
    let watcher = {
        let (rooms, code, uid, stop) = (Rooms::new(&p.server), code.clone(), p.user.to_hex(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Ok(s) = rooms.status(&code, &uid) {
                    if !s.open {
                        stop.store(true, Ordering::Relaxed);
                    }
                }
                sleep_or_stop(&stop, Duration::from_secs(3));
            }
        })
    };
    emit(Event::Ready);
    let latency = Arc::new(AtomicU64::new(u64::MAX));
    let result = run(&mut link, Side::Client(listener), stop, &mut tick_for(&latency));
    stop.store(true, Ordering::Relaxed);
    let _ = watcher.join();
    let _ = rooms.leave(&code, &p.user.to_hex());
    emit(Event::Ended(match &result {
        Ok(e) => describe(e).to_string(),
        Err(e) => format!("Session interrompue : {e}"),
    }));
    result.map(drop)
}
