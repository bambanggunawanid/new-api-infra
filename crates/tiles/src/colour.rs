//! The colours of tiles in both themes, and the arithmetic that proves they can be told apart.

use serde::{Deserialize, Serialize};

use crate::shape::Tone;

/// Light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Light,
    Dark,
}

impl Theme {
    pub const BOTH: [Self; 2] = [Self::Light, Self::Dark];
}

/// An sRGB colour, eight bits each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(value: u32) -> Self {
        let [_, r, g, b] = value.to_be_bytes();
        Self(r, g, b)
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

/// The three tones of one colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Swatch {
    pub body: Rgb,
    pub pale: Rgb,
    pub dark: Rgb,
}

/// The colours a tile can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    Red,
    Blue,
    Green,
    Orchid,
    Sky,
    Orange,
    /// "Other keys" only.
    Grey,
    /// The operator's black and white only.
    Stone,
}

impl Colour {
    /// The colours a key can have, in the order they are given out.
    pub const KEYS: [Self; 6] = [Self::Red, Self::Blue, Self::Green, Self::Orchid, Self::Sky, Self::Orange];
    pub const ALL: [Self; 8] =
        [Self::Red, Self::Blue, Self::Green, Self::Orchid, Self::Sky, Self::Orange, Self::Grey, Self::Stone];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Orchid => "orchid",
            Self::Sky => "sky",
            Self::Orange => "orange",
            Self::Grey => "grey",
            Self::Stone => "stone",
        }
    }

    /// Body, pale and dark tone in a theme.
    pub const fn swatch(self, theme: Theme) -> Swatch {
        let (body, pale, dark) = match (theme, self) {
            (Theme::Light, Self::Red) => (0xA2_1F11, 0xFC_D9C3, 0x4A_0F26),
            (Theme::Light, Self::Blue) => (0x24_47C8, 0xC6_E4F8, 0x0E_1B57),
            (Theme::Light, Self::Green) => (0x0B_8D62, 0xCD_F2D4, 0x06_3A38),
            (Theme::Light, Self::Orchid) => (0xA8_368E, 0xFC_DDEE, 0x4B_114D),
            (Theme::Light, Self::Sky) => (0x00_8CC4, 0xD6_F1F8, 0x08_3458),
            (Theme::Light, Self::Orange) => (0xC0_6312, 0xFF_E6C4, 0x55_230C),
            (Theme::Light, Self::Grey) => (0x5A_5856, 0xE3_E2DD, 0x2B_2A2E),
            (Theme::Light, Self::Stone) => (0x1D_191A, 0xF1_ECE4, 0x6E_6765),
            (Theme::Dark, Self::Red) => (0xC7_4027, 0xFF_D5B8, 0x4C_1026),
            (Theme::Dark, Self::Blue) => (0x3F_62F0, 0xC9_E6FA, 0x13_2164),
            (Theme::Dark, Self::Green) => (0x15_A474, 0xCF_F4D6, 0x0A_3F3E),
            (Theme::Dark, Self::Orchid) => (0xBE_4AA5, 0xFF_DFEF, 0x53_1555),
            (Theme::Dark, Self::Sky) => (0x02_A6DA, 0xDA_F4FA, 0x0B_3A60),
            (Theme::Dark, Self::Orange) => (0xF2_791D, 0xFF_E8C8, 0x5E_270D),
            (Theme::Dark, Self::Grey) => (0xAF_B2B6, 0x3C_414B, 0x6A_7079),
            (Theme::Dark, Self::Stone) => (0x3E_3637, 0xE0_D5C8, 0x8A_7F7A),
        };
        Swatch { body: Rgb::hex(body), pale: Rgb::hex(pale), dark: Rgb::hex(dark) }
    }
}

/// The colour of a tone. Key tones need the key's colour; without one they are grey.
pub const fn tone(tone: Tone, colour: Option<Colour>, theme: Theme) -> Rgb {
    let swatch = match colour {
        Some(colour) => colour.swatch(theme),
        None => Colour::Grey.swatch(theme),
    };
    let dark = matches!(theme, Theme::Dark);
    match tone {
        Tone::Body => swatch.body,
        Tone::Pale => swatch.pale,
        Tone::Dark => swatch.dark,
        Tone::Gold => GOLD,
        Tone::GoldEdge => Rgb::hex(0x8A_5C00),
        Tone::Ink => Rgb::hex(if dark { 0x0A_1322 } else { 0x11_1C3D }),
        Tone::Frame => Rgb::hex(if dark { 0xEA_F8F2 } else { 0x11_1C3D }),
        Tone::Bed => Rgb::hex(if dark { 0x11_1D31 } else { 0xE6_F4EE }),
        Tone::BedLine => Rgb::hex(if dark { 0x35_4863 } else { 0xAE_D2C6 }),
        Tone::Stop => Rgb::hex(if dark { 0xD8_402F } else { 0xA1_1B17 }),
        Tone::StopPale => Rgb::hex(0xFF_F0E9),
    }
}

/// Money that is left. The same in both themes.
pub const GOLD: Rgb = Rgb::hex(0xFF_B81C);
/// The fine joint between gold tiles.
pub const GOLD_JOINT: Rgb = Rgb::hex(0xEB_A40F);
/// Text on gold.
pub const ON_GOLD: Rgb = Rgb::hex(0x11_1C3D);

/// The surfaces around the floor that pictures need and that tile colours are checked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Room {
    pub wall: Rgb,
    pub slab: Rgb,
    pub ink: Rgb,
    pub second_ink: Rgb,
    /// The day strip on top of the floor.
    pub band: Rgb,
    pub on_band: Rgb,
}

/// The room in a theme.
pub const fn room(theme: Theme) -> Room {
    match theme {
        Theme::Light => Room {
            wall: Rgb::hex(0xD9_EDE6),
            slab: Rgb::hex(0xF5_FCF9),
            ink: Rgb::hex(0x11_1C3D),
            second_ink: Rgb::hex(0x3D_5365),
            band: Rgb::hex(0x11_1C3D),
            on_band: Rgb::hex(0xEA_F8F2),
        },
        Theme::Dark => Room {
            wall: Rgb::hex(0x0A_1322),
            slab: Rgb::hex(0x13_2038),
            ink: Rgb::hex(0xEA_F8F2),
            second_ink: Rgb::hex(0xA4_BAC5),
            band: Rgb::hex(0x1B_2A4A),
            on_band: Rgb::hex(0xEA_F8F2),
        },
    }
}

/// How an eye sees colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    Normal,
    /// No red cones.
    Protan,
    /// No green cones.
    Deutan,
}

fn linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn times(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// Position in OKLab after the eye has seen the colour. Colour blindness uses the matrices of Machado, Oliveira and
/// Fernandes (2009) at full strength, on linear light.
pub fn oklab(colour: Rgb, sight: Sight) -> [f64; 3] {
    const PROTAN: [[f64; 3]; 3] =
        [[0.152_286, 1.052_583, -0.204_868], [0.114_503, 0.786_281, 0.099_216], [-0.003_882, -0.048_116, 1.051_998]];
    const DEUTAN: [[f64; 3]; 3] =
        [[0.367_322, 0.860_646, -0.227_968], [0.280_085, 0.672_501, 0.047_413], [-0.011_820, 0.042_940, 0.968_881]];
    const CONES: [[f64; 3]; 3] = [
        [0.412_221_470_8, 0.536_332_536_3, 0.051_445_992_9],
        [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
        [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
    ];
    const LAB: [[f64; 3]; 3] = [
        [0.210_454_255_3, 0.793_617_785_0, -0.004_072_046_8],
        [1.977_998_495_1, -2.428_592_205_0, 0.450_593_709_9],
        [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766_0],
    ];
    let light = [linear(colour.0), linear(colour.1), linear(colour.2)];
    let seen = match sight {
        Sight::Normal => light,
        Sight::Protan => times(&PROTAN, light),
        Sight::Deutan => times(&DEUTAN, light),
    };
    times(&LAB, times(&CONES, seen.map(|c| c.clamp(0.0, 1.0))).map(f64::cbrt))
}

/// How far apart two colours look: distance in OKLab times 100. About 2 is just visible side by side.
pub fn distance(a: Rgb, b: Rgb, sight: Sight) -> f64 {
    let (a, b) = (oklab(a, sight), oklab(b, sight));
    100.0 * a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
}

/// WCAG contrast, 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let luminance = |c: Rgb| 0.2126 * linear(c.0) + 0.7152 * linear(c.1) + 0.0722 * linear(c.2);
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The nearest of the 240 fixed colours of a 256-colour terminal (16 to 255; the first 16 differ between terminals).
pub fn nearest_256(colour: Rgb) -> u8 {
    let level = |i: u8| if i == 0 { 0 } else { 55 + 40 * i };
    let mut best = (f64::MAX, 16);
    for index in 16..=255u8 {
        let candidate = if index < 232 {
            let i = index - 16;
            Rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        } else {
            let grey = 8 + 10 * (index - 232);
            Rgb(grey, grey, grey)
        };
        let d = distance(colour, candidate, Sight::Normal);
        if d < best.0 {
            best = (d, index);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any two fills that can lie side by side: normal sight at least 15, red-green deficient sight at least 8.
    /// (100 × OKLab distance.) Gold and the grey of "Other keys" count too.
    #[test]
    fn all_pairs_can_be_told_apart() {
        for theme in Theme::BOTH {
            let mut all: Vec<(&str, Rgb)> =
                Colour::KEYS.iter().chain([&Colour::Grey]).map(|c| (c.name(), c.swatch(theme).body)).collect();
            all.push(("gold", GOLD));
            let mut worst = [f64::MAX; 3];
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    for (k, (sight, least)) in
                        [(Sight::Normal, 15.0), (Sight::Protan, 8.0), (Sight::Deutan, 8.0)].into_iter().enumerate()
                    {
                        let d = distance(a.1, b.1, sight);
                        assert!(d >= least, "{theme:?} {} and {}: {d:.1} for {sight:?}", a.0, b.0);
                        worst[k] = worst[k].min(d);
                    }
                }
            }
            println!("{theme:?}: worst pair normal {:.1}, protan {:.1}, deutan {:.1}", worst[0], worst[1], worst[2]);
        }
    }

    #[test]
    fn colours_carry_their_figures() {
        for theme in Theme::BOTH {
            let room = room(theme);
            for colour in Colour::KEYS.into_iter().chain([Colour::Grey]) {
                let s = colour.swatch(theme);
                assert!(contrast(s.body, room.wall) >= 3.0, "{theme:?} {} on the wall", colour.name());
                assert!(contrast(s.body, room.slab) >= 3.0, "{theme:?} {} on the slab", colour.name());
                let figure = if colour == Colour::Grey { 3.0 } else { 2.2 };
                assert!(contrast(s.pale, s.body) >= figure, "{theme:?} {} figure", colour.name());
                assert!(contrast(s.pale, s.dark) >= if colour == Colour::Grey { 2.0 } else { 9.0 });
            }
            assert!(contrast(room.ink, room.wall) >= 7.0 && contrast(room.second_ink, room.wall) >= 4.5);
            assert!(contrast(room.second_ink, room.slab) >= 4.5 && contrast(room.on_band, room.band) >= 7.0);
            assert!(contrast(GOLD, room.band) >= 4.5, "gold text for future days");
            assert!(contrast(tone(Tone::Stop, None, theme), tone(Tone::StopPale, None, theme)) >= 3.0);
            assert!(contrast(tone(Tone::Ink, None, theme), GOLD) >= 7.0, "held frame");
        }
        assert!(contrast(ON_GOLD, GOLD) >= 7.0);
        // Loose gold on a light wall is held by its edge.
        assert!(contrast(tone(Tone::GoldEdge, None, Theme::Light), room(Theme::Light).wall) >= 3.0);
    }

    #[test]
    fn known_values() {
        assert_eq!(GOLD.to_string(), "#FFB81C");
        assert!((contrast(Rgb(0, 0, 0), Rgb(255, 255, 255)) - 21.0).abs() < 0.001);
        assert!((oklab(Rgb(255, 255, 255), Sight::Normal)[0] - 1.0).abs() < 0.001);
        assert_eq!(nearest_256(Rgb(255, 0, 0)), 196);
        assert_eq!(nearest_256(Rgb(8, 8, 8)), 232);
    }
}
