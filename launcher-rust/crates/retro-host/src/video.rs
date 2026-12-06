//! Images du core converties en RGBA 8 bits, prêtes à devenir une texture egui.

/// Formats de pixels que libretro autorise (`RETRO_PIXEL_FORMAT_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// 0RGB1555, 2 octets par pixel (format par défaut de libretro).
    Rgb1555,
    /// XRGB8888, 4 octets par pixel.
    Xrgb8888,
    /// RGB565, 2 octets par pixel.
    Rgb565,
}

impl PixelFormat {
    pub fn from_libretro(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Rgb1555),
            1 => Some(Self::Xrgb8888),
            2 => Some(Self::Rgb565),
            _ => None,
        }
    }

    pub fn bytes_per_pixel(self) -> usize {
        if self == Self::Xrgb8888 { 4 } else { 2 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// RGBA, `width * height * 4` octets, alpha à 255.
    pub rgba: Vec<u8>,
}

fn expand5(v: u16) -> u8 {
    ((v << 3) | (v >> 2)) as u8
}

fn expand6(v: u16) -> u8 {
    ((v << 2) | (v >> 4)) as u8
}

/// Convertit `data` (lignes de `pitch` octets) ; `None` si le tampon est trop court pour `width` × `height`.
pub fn to_rgba(format: PixelFormat, data: &[u8], width: usize, height: usize, pitch: usize) -> Option<Frame> {
    let row_bytes = width * format.bytes_per_pixel();
    if width == 0 || height == 0 || pitch < row_bytes || data.len() < pitch * (height - 1) + row_bytes {
        return None;
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = &data[y * pitch..y * pitch + row_bytes];
        match format {
            PixelFormat::Xrgb8888 => {
                for p in row.as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
                }
            }
            PixelFormat::Rgb565 => {
                for p in row.as_chunks::<2>().0 {
                    let v = u16::from_le_bytes(*p);
                    rgba.extend_from_slice(&[expand5(v >> 11), expand6((v >> 5) & 63), expand5(v & 31), 255]);
                }
            }
            PixelFormat::Rgb1555 => {
                for p in row.as_chunks::<2>().0 {
                    let v = u16::from_le_bytes(*p);
                    rgba.extend_from_slice(&[expand5((v >> 10) & 31), expand5((v >> 5) & 31), expand5(v & 31), 255]);
                }
            }
        }
    }
    Some(Frame { width, height, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xrgb8888_swaps_bgr_bytes_and_ignores_padding() {
        // 1 pixel utile (B=1,G=2,R=3,X=9) puis 4 octets de bourrage dans le pitch.
        let f = to_rgba(PixelFormat::Xrgb8888, &[1, 2, 3, 9, 0xAA, 0xAA, 0xAA, 0xAA], 1, 1, 8).unwrap();
        assert_eq!(f.rgba, vec![3, 2, 1, 255]);
    }

    #[test]
    fn rgb565_expands_to_full_range() {
        let white = to_rgba(PixelFormat::Rgb565, &0xFFFFu16.to_le_bytes(), 1, 1, 2).unwrap();
        assert_eq!(white.rgba, vec![255, 255, 255, 255]);
        let red = to_rgba(PixelFormat::Rgb565, &0xF800u16.to_le_bytes(), 1, 1, 2).unwrap();
        assert_eq!(red.rgba, vec![255, 0, 0, 255]);
    }

    #[test]
    fn rgb1555_has_no_alpha_bit_in_the_way() {
        let green = to_rgba(PixelFormat::Rgb1555, &0x03E0u16.to_le_bytes(), 1, 1, 2).unwrap();
        assert_eq!(green.rgba, vec![0, 255, 0, 255]);
    }

    #[test]
    fn short_buffer_is_refused_instead_of_read_out_of_bounds() {
        assert!(to_rgba(PixelFormat::Xrgb8888, &[0; 7], 2, 1, 8).is_none());
        assert!(to_rgba(PixelFormat::Rgb565, &[0; 4], 2, 1, 2).is_none(), "pitch < largeur");
    }
}
