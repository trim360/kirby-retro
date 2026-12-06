//! Identité d'une installation : un identifiant stable, un pseudo réseau unique et une adresse MAC virtuelle.
//!
//! Le core melonDS DS fabrique l'adresse MAC de la console émulée à partir du pseudo de RetroArch
//! (option « Derive from libretro username », préfixe 00-08-BF) : deux joueurs de même pseudo auraient la même
//! adresse. Le pseudo réseau dérivé de l'identifiant évite ce cas.

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserId(pub [u8; 16]);

impl UserId {
    pub fn generate() -> UserId {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).expect("aléa du système");
        UserId(b)
    }

    /// Identifiant propre à cette installation : lu dans `path`, créé au premier lancement.
    pub fn load_or_create(path: &std::path::Path) -> UserId {
        if let Some(id) = std::fs::read_to_string(path).ok().and_then(|t| UserId::from_hex(&t)) {
            return id;
        }
        let id = UserId::generate();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, id.to_hex());
        id
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(text: &str) -> Option<UserId> {
        hex::decode(text.trim()).ok()?.try_into().ok().map(UserId)
    }

    /// Pseudo à donner à RetroArch (`netplay_nickname`) : lisible et unique par installation.
    pub fn network_nick(&self) -> String {
        format!("retro-{}", hex::encode(&self.0[..4]))
    }

    /// Adresse MAC virtuelle informative, dans la plage locale 00-08-BF utilisée par le core.
    pub fn virtual_mac(&self) -> [u8; 6] {
        let h = Sha256::digest(self.network_nick().as_bytes());
        [0x00, 0x08, 0xBF, h[0], h[1], h[2]]
    }
}

pub fn format_mac(mac: [u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_round_trip() {
        let (a, b) = (UserId::generate(), UserId::generate());
        assert_ne!(a, b);
        assert_eq!(UserId::from_hex(&a.to_hex()), Some(a.clone()));
        assert_eq!(UserId::from_hex("zz"), None);
        assert_ne!(a.network_nick(), b.network_nick());
    }

    #[test]
    fn identity_file_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("id.txt");
        let first = UserId::load_or_create(&path);
        assert_eq!(UserId::load_or_create(&path), first);
        std::fs::write(&path, "abîmé").unwrap();
        assert_ne!(UserId::load_or_create(&path), first, "un fichier illisible est régénéré");
    }

    #[test]
    fn mac_is_stable_and_in_the_core_range() {
        let id = UserId([1; 16]);
        assert_eq!(id.virtual_mac(), id.virtual_mac());
        assert_eq!(&id.virtual_mac()[..3], &[0x00, 0x08, 0xBF]);
        assert_eq!(format_mac([0, 8, 0xBF, 0xAB, 1, 2]), "00-08-BF-AB-01-02");
    }
}
