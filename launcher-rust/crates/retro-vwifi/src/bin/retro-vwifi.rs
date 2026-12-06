//! Outil en ligne de commande du moteur. Usage :
//!   retro-vwifi host-room <port RetroArch> <jeu> [--private] [--endpoint ip:port] [--server URL]
//!   retro-vwifi join-room <code> [port local, 55435 par défaut] [--endpoint ip:port] [--server URL]
//!   retro-vwifi host <port RetroArch> [adresse udp]  |  retro-vwifi join <ticket> [port]   (sans serveur)
//! Par défaut l'adresse publique vient de STUN ; `--endpoint` impose une adresse (LAN, tests).

use retro_vwifi::crypto::Role;
use retro_vwifi::gate::{classify, Quality};
use retro_vwifi::identity::{format_mac, UserId};
use retro_vwifi::link::Link;
use retro_vwifi::rooms::DEFAULT_SERVER;
use retro_vwifi::session;
use retro_vwifi::ticket::Ticket;
use retro_vwifi::tunnel::{run, Side};
use std::net::{TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = real_main(&args) {
        eprintln!("erreur : {e}");
        std::process::exit(1);
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn positional(args: &[String]) -> Vec<&String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args.iter().skip(1) {
        if skip {
            skip = false;
        } else if a == "--endpoint" || a == "--server" {
            skip = true;
        } else if !a.starts_with("--") {
            out.push(a);
        }
    }
    out
}

fn params(args: &[String], pos: &[&String], id: &UserId, default_port: u16) -> Res<session::Params> {
    let ra_port = pos.first().and_then(|p| p.parse().ok()).unwrap_or(default_port);
    Ok(session::Params { server: flag(args, "--server").unwrap_or_else(|| DEFAULT_SERVER.to_string()), user: id.clone(), ra_port, endpoint: flag(args, "--endpoint") })
}

fn print_event(e: session::Event) {
    use session::Event::*;
    match e {
        Info(t) | Ended(t) => println!("{t}"),
        Code(c) => println!("Salon créé : code {c}"),
        Guest(n) => println!("Invité : {n}"),
        Linked { rtt_ms: Some(ms), quality: Some(q) } => println!("RTT p95 {ms:.1} ms ({})", match q {
            Quality::Good => "bon : marge confortable sous les 25 ms du core",
            Quality::Experimental => "limite : à marquer Expérimental",
            Quality::Blocked => "trop lent : la partie ne tiendra pas dans les 25 ms du core",
        }),
        Linked { .. } => println!("RTT non mesuré"),
        Ready => println!("Lance RetroArch en client : -C 127.0.0.1 --port=<port>"),
    }
}

fn real_main(args: &[String]) -> Res<()> {
    let id = UserId::generate();
    println!("Pseudo réseau : {} (MAC virtuelle {})", id.network_nick(), format_mac(id.virtual_mac()));
    let stop = Arc::new(AtomicBool::new(false));
    let latency = Arc::new(AtomicU64::new(u64::MAX)); // p95 en dixièmes de ms, MAX = inconnu
    let pos = positional(args);
    let mut tick = {
        let latency = latency.clone();
        move |l: &Link| latency.store(l.rtt_p95().map(|v| (v * 10.0) as u64).unwrap_or(u64::MAX), Ordering::Relaxed)
    };
    match args.first().map(String::as_str) {
        Some("host-room") => {
            let game = pos.get(1).map(|s| s.as_str()).unwrap_or("Jeu DS");
            let params = params(args, &pos, &id, 55440)?;
            session::host(&params, game, None, args.iter().any(|a| a == "--private"), &stop, &mut print_event)?;
        }
        Some("join-room") => {
            let code = pos.first().ok_or("code du salon manquant")?;
            let mut params = params(args, &pos, &id, 55441)?;
            params.ra_port = pos.get(1).map(|p| p.parse()).transpose()?.unwrap_or(55435);
            session::join(&params, code, &stop, &mut print_event)?;
        }
        Some("host") => {
            let ra_port: u16 = pos.first().ok_or("port RetroArch manquant")?.parse()?;
            let sock = UdpSocket::bind(pos.get(1).map(|s| s.as_str()).unwrap_or("0.0.0.0:0"))?;
            let ticket = Ticket::new(sock.local_addr()?);
            println!("Ticket (remplace 0.0.0.0 par ton adresse LAN) : {}", ticket.encode());
            let mut link = Link::new(sock, "127.0.0.1:9".parse()?, &ticket.secret, Role::Host, 1)?;
            println!("En attente du client...");
            let mut sink = Vec::new();
            while link.rtt_samples() == 0 {
                link.poll(&mut sink)?;
                std::thread::sleep(Duration::from_millis(1));
            }
            report(&mut link);
            let ended = run(&mut link, Side::Host(format!("127.0.0.1:{ra_port}").parse()?), &stop, &mut tick)?;
            println!("Fin : {ended:?}");
        }
        Some("join") => {
            let ticket = Ticket::parse(pos.first().ok_or("ticket manquant")?)?;
            let ra_port: u16 = pos.get(1).map(|p| p.parse()).transpose()?.unwrap_or(55435);
            let mut link = Link::new(UdpSocket::bind("0.0.0.0:0")?, ticket.addr, &ticket.secret, Role::Client, 1)?;
            if !link.punch(Duration::from_secs(15))? {
                return Err("l'hôte ne répond pas".into());
            }
            report(&mut link);
            let listener = TcpListener::bind(("127.0.0.1", ra_port))?;
            println!("Lance RetroArch en client : -C 127.0.0.1 --port={ra_port}");
            let ended = run(&mut link, Side::Client(listener), &stop, &mut tick)?;
            println!("Fin : {ended:?}");
        }
        _ => return Err("usage : retro-vwifi host-room|join-room|host|join (voir l'en-tête du fichier)".into()),
    }
    Ok(())
}

/// Mesure le RTT pendant 3 s et affiche le verdict du portillon.
fn report(link: &mut Link) {
    link.reset_rtt();
    let mut sink = Vec::new();
    let end = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < end {
        let _ = link.poll(&mut sink);
        std::thread::sleep(Duration::from_millis(1));
    }
    match link.rtt_p95() {
        Some(p95) => {
            let verdict = match classify(p95) {
                Quality::Good => "bon : marge confortable sous les 25 ms du core",
                Quality::Experimental => "limite : à marquer Expérimental",
                Quality::Blocked => "trop lent : la partie ne tiendra pas dans les 25 ms du core",
            };
            println!("RTT p95 {p95:.1} ms avec {} ({verdict})", link.peer());
        }
        None => println!("RTT non mesuré"),
    }
}
