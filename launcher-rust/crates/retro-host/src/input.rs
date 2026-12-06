//! Touches de la manette libretro (`RETRO_DEVICE_JOYPAD`). Un bit par touche, numéroté comme `RETRO_DEVICE_ID_JOYPAD_*`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Button {
    B = 0,
    Y = 1,
    Select = 2,
    Start = 3,
    Up = 4,
    Down = 5,
    Left = 6,
    Right = 7,
    A = 8,
    X = 9,
    L = 10,
    R = 11,
    L2 = 12,
    R2 = 13,
    L3 = 14,
    R3 = 15,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buttons(pub u16);

impl Buttons {
    pub fn with(self, button: Button, pressed: bool) -> Self {
        let bit = 1u16 << button as u8;
        Buttons(if pressed { self.0 | bit } else { self.0 & !bit })
    }

    pub fn is_pressed(self, id: u32) -> bool {
        id < 16 && self.0 >> id & 1 == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_match_libretro_ids() {
        // Valeurs de RETRO_DEVICE_ID_JOYPAD_{START,UP,A} dans libretro.h.
        let b = Buttons::default().with(Button::Start, true).with(Button::Up, true).with(Button::A, true);
        assert!(b.is_pressed(3) && b.is_pressed(4) && b.is_pressed(8));
        assert!(!b.with(Button::Up, false).is_pressed(4));
        assert!(!b.is_pressed(16), "id hors manette");
    }
}
