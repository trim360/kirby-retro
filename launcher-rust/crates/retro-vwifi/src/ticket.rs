//! Ticket de salon : ce que le client doit connaître pour rejoindre l'hôte en direct.
//! Format : `RVW1-<secret 64 hex>-<adresse:port>`. Le secret chiffre la session et n'est jamais
//! envoyé à un serveur de relais ; le serveur de salons (phase suivante) ne transportera que le code court.

use crate::error::{Error, Result};
use std::net::SocketAddr;

pub struct Ticket {
    pub secret: [u8; 32],
    pub addr: SocketAddr,
}

impl Ticket {
    pub fn new(addr: SocketAddr) -> Ticket {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("aléa du système");
        Ticket { secret, addr }
    }

    pub fn encode(&self) -> String {
        format!("RVW1-{}-{}", hex::encode(self.secret), self.addr)
    }

    pub fn parse(text: &str) -> Result<Ticket> {
        let bad = |m: &str| Error::Ticket(m.to_string());
        let rest = text.trim().strip_prefix("RVW1-").ok_or_else(|| bad("préfixe RVW1 attendu"))?;
        let (secret, addr) = rest.split_once('-').ok_or_else(|| bad("séparateur manquant"))?;
        let secret: [u8; 32] = hex::decode(secret).map_err(|_| bad("secret illisible"))?.try_into().map_err(|_| bad("secret de 32 octets attendu"))?;
        let addr = addr.parse().map_err(|_| bad("adresse invalide"))?;
        Ok(Ticket { secret, addr })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_rejections() {
        let t = Ticket::new("192.168.0.10:7000".parse().unwrap());
        let back = Ticket::parse(&t.encode()).unwrap();
        assert_eq!((back.secret, back.addr), (t.secret, t.addr));
        for bad in ["", "RVW2-aa-1.2.3.4:5", "RVW1-zz-1.2.3.4:5", "RVW1-00-1.2.3.4:5", &format!("RVW1-{}-pas-une-adresse", "00".repeat(32))] {
            assert!(Ticket::parse(bad).is_err(), "{bad}");
        }
    }
}
