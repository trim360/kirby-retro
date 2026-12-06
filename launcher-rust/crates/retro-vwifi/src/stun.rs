//! Découverte de l'adresse publique (UDP) avec `stunclient`. L'adresse n'est valable que pour la prise
//! (socket) interrogée : il faut ensuite réutiliser CETTE prise pour le lien, sinon le NAT attribue un
//! autre port. Les serveurs STUN publics ne reçoivent rien d'autre qu'une requête de liaison.

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;
use stunclient::StunClient;

pub const DEFAULT_SERVERS: &[&str] = &["stun.l.google.com:19302", "stun1.l.google.com:19302", "stun.cloudflare.com:3478"];

/// Interroge les serveurs dans l'ordre et renvoie la première adresse publique obtenue.
pub fn public_addr(sock: &UdpSocket, servers: &[&str]) -> Option<SocketAddr> {
    for name in servers {
        let Some(server) = name.to_socket_addrs().ok().and_then(|mut a| a.find(SocketAddr::is_ipv4)) else { continue };
        let mut client = StunClient::new(server);
        client.set_timeout(Duration::from_secs(3)).set_retry_interval(Duration::from_millis(500));
        if let Ok(addr) = client.query_external_address(sock) {
            return Some(addr);
        }
    }
    None
}
