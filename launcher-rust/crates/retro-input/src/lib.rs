//! Sondage des manettes en **lecture seule** : on interroge Windows (XInput et HID), on ne modifie ni pilote ni configuration.
//!
//! Ce que le sondage établit : « Windows voit ce périphérique, avec ces identifiants et ces capacités déclarées ».
//! Il n'établit pas qu'une manette fonctionne avec un émulateur : cela se vérifie par un essai réel
//! (champ [`Device::verified`], toujours `false` tant qu'aucun test n'a validé le modèle).
//!
//! Changements à chaud : [`Monitor`] compare deux instantanés.
//! shortcut: interrogation périodique (1 s conseillée), pas `RegisterDeviceNotification` ; à améliorer si la latence gêne.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{snapshot, snapshot_hid_unfiltered};

/// Famille déduite des identifiants USB/Bluetooth (fabricant, produit). Une déduction, pas un test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Xbox,
    PlayStation,
    WiiRemote,
    WiiRemotePlus,
    GameCubeAdapter,
    NintendoOther,
    Generic,
}

pub const VID_NINTENDO: u16 = 0x057E;
pub const VID_SONY: u16 = 0x054C;
pub const VID_MICROSOFT: u16 = 0x045E;

/// Identifiants relevés dans la documentation publique (Wiibrew, Dolphin). Le 057E:0330 a été observé sur ce PC.
pub fn classify(vendor: u16, product: u16) -> Kind {
    match (vendor, product) {
        (VID_NINTENDO, 0x0306) => Kind::WiiRemote,
        (VID_NINTENDO, 0x0330) => Kind::WiiRemotePlus,
        (VID_NINTENDO, 0x0337) => Kind::GameCubeAdapter,
        (VID_NINTENDO, _) => Kind::NintendoOther,
        (VID_SONY, _) => Kind::PlayStation,
        (VID_MICROSOFT, _) => Kind::Xbox,
        _ => Kind::Generic,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Emplacement XInput 0 à 3.
    XInput(u32),
    /// Périphérique HID (chemin d'interface Windows).
    Hid(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XInputInfo {
    pub device_type: u8,
    pub sub_type: u8,
    pub wireless: bool,
    pub rumble: bool,
    pub battery: Option<Battery>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Battery {
    Wired,
    Empty,
    Low,
    Medium,
    Full,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub source: Source,
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    pub kind: Kind,
    /// (page d'usage, usage) HID : (1, 5) = manette de jeu, (1, 4) = joystick.
    pub hid_usage: Option<(u16, u16)>,
    pub input_report_len: Option<u16>,
    pub xinput: Option<XInputInfo>,
    /// Vrai seulement après un essai réel de ce modèle avec un émulateur. Le sondage ne le met jamais à vrai.
    pub verified: bool,
}

impl Device {
    /// Clé stable pour détecter l'arrivée et le départ d'un périphérique.
    pub fn key(&self) -> String {
        match &self.source {
            Source::XInput(slot) => format!("xinput:{slot}"),
            Source::Hid(path) => format!("hid:{}", path.to_lowercase()),
        }
    }

    /// Les manettes Xbox apparaissent aussi en HID (chemin contenant « ig_ ») : même appareil que l'entrée XInput.
    pub fn is_xinput_twin(&self) -> bool {
        matches!(&self.source, Source::Hid(p) if p.to_lowercase().contains("&ig_"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Added(Device),
    Removed(Device),
}

/// Différences entre deux instantanés (par clé de périphérique).
pub fn diff(old: &[Device], new: &[Device]) -> Vec<Change> {
    let has = |list: &[Device], key: &str| list.iter().any(|d| d.key() == key);
    let removed = old.iter().filter(|d| !has(new, &d.key())).cloned().map(Change::Removed);
    let added = new.iter().filter(|d| !has(old, &d.key())).cloned().map(Change::Added);
    removed.chain(added).collect()
}

#[cfg(windows)]
pub struct Monitor {
    last: Vec<Device>,
}

#[cfg(windows)]
impl Monitor {
    /// Le premier `poll` signale tout ce qui est déjà branché comme « ajouté ».
    pub fn new() -> Monitor {
        Monitor { last: Vec::new() }
    }

    pub fn poll(&mut self) -> Vec<Change> {
        let now = snapshot();
        let changes = diff(&self.last, &now);
        self.last = now;
        changes
    }
}

#[cfg(windows)]
impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(source: Source, vendor: u16, product: u16) -> Device {
        Device { source, name: String::new(), vendor, product, kind: classify(vendor, product), hid_usage: None, input_report_len: None, xinput: None, verified: false }
    }

    #[test]
    fn known_nintendo_ids() {
        assert_eq!(classify(0x057E, 0x0330), Kind::WiiRemotePlus, "RVL-CNT-01-TR, observée sur ce PC");
        assert_eq!(classify(0x057E, 0x0306), Kind::WiiRemote);
        assert_eq!(classify(0x057E, 0x0337), Kind::GameCubeAdapter);
        assert_eq!(classify(0x057E, 0x2009), Kind::NintendoOther);
        assert_eq!(classify(0x054C, 0x0CE6), Kind::PlayStation);
        assert_eq!(classify(0x1234, 0x0001), Kind::Generic);
    }

    #[test]
    fn hot_plug_diff_reports_arrivals_and_departures() {
        let pad = dev(Source::XInput(0), 0x045E, 0x028E);
        let wiimote = dev(Source::Hid(r"\\?\HID#VID_057E&PID_0330#7&abc".into()), 0x057E, 0x0330);
        assert!(diff(&[], &[]).is_empty());
        assert_eq!(diff(&[], std::slice::from_ref(&pad)), vec![Change::Added(pad.clone())]);
        assert_eq!(diff(std::slice::from_ref(&pad), &[pad.clone(), wiimote.clone()]), vec![Change::Added(wiimote.clone())]);
        assert_eq!(diff(&[pad.clone(), wiimote.clone()], std::slice::from_ref(&wiimote)), vec![Change::Removed(pad.clone())]);
        assert!(diff(std::slice::from_ref(&pad), std::slice::from_ref(&pad)).is_empty(), "rien ne change : aucun événement");
    }

    #[test]
    fn hid_path_case_does_not_create_phantom_events() {
        let a = dev(Source::Hid(r"\\?\HID#VID_057E&PID_0330#ABC".into()), 0x057E, 0x0330);
        let b = dev(Source::Hid(r"\\?\hid#vid_057e&pid_0330#abc".into()), 0x057E, 0x0330);
        assert!(diff(std::slice::from_ref(&a), std::slice::from_ref(&b)).is_empty());
    }

    #[test]
    fn xinput_twin_is_recognised_from_the_hid_path() {
        assert!(dev(Source::Hid(r"\\?\HID#VID_045E&PID_028E&IG_00#x".into()), 0x045E, 0x028E).is_xinput_twin());
        assert!(!dev(Source::Hid(r"\\?\HID#VID_057E&PID_0330#x".into()), 0x057E, 0x0330).is_xinput_twin());
    }
}
