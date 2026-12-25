use serde::{Deserialize, Serialize};

use crate::colour::Colour;
use crate::motif::{Detail, Motif, four, other};
use crate::shape::{Shape, Tone};

/// The number stored with a key (`api_keys.tile`). It decides motif, colour and letter, the same everywhere.
///
/// Give a customer's keys the numbers 0, 1, 2 … in the order they are made. The first ten differ in motif, neighbours
/// always differ in both motif and colour, and 60 numbers pass before a pair of motif and colour comes back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Slot(pub u32);

impl Slot {
    /// Pairs of motif and colour before they repeat.
    pub const PAIRS: u32 = 60;

    pub fn motif(self) -> Motif {
        pick(&Motif::ALL, self.0).unwrap_or(Motif::Ring)
    }

    pub fn colour(self) -> Colour {
        // Ten motifs and six colours meet again after 30 numbers; three steps aside give the other 30 pairs.
        let number = self.0 % Self::PAIRS;
        pick(&Colour::KEYS, number + number / 30 * 3).unwrap_or(Colour::Red)
    }

    /// The first tile number.
    pub fn letter(self) -> char {
        char::from_digit(self.0 % 26 + 10, 36).unwrap_or('a').to_ascii_uppercase()
    }

    /// The lowest number a customer's keys do not use yet, so patterns stay apart as long as possible.
    pub fn free(used: &[Self]) -> Self {
        let taken: std::collections::BTreeSet<u32> = used.iter().map(|slot| slot.0 % Self::PAIRS).collect();
        let next = used.iter().map(|slot| slot.0.saturating_add(1)).max().unwrap_or(0);
        Self((0..Self::PAIRS).find(|n| !taken.contains(n)).unwrap_or(next))
    }
}

fn pick<T: Copy>(all: &[T], number: u32) -> Option<T> {
    let index = usize::try_from(number).ok()?;
    all.get(index % all.len()).copied()
}

/// What a tile shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "is", content = "slot")]
pub enum Fill {
    /// Money a key spent.
    Key(Slot),
    /// Money spent by all keys that have no pattern of their own here.
    Other,
    /// Money that is left.
    Gold,
    /// Money set aside for running requests: gold with an ink ring laid into every tile. A strip draws it as plain gold in
    /// one frame, because a row of small rings is louder than the money it stands for.
    Held,
    /// A key that stopped at its cap.
    Stopped,
    /// Nothing is laid here yet.
    Empty,
    /// Credit that is not paid yet: gold tiles set down with open joints.
    Loose,
    /// Operator: what the providers cost.
    Cost,
    /// Operator: payment fees.
    Fee,
    /// Operator: refunds.
    Refund,
}

impl Fill {
    /// Short id for patterns in a page: `t0`, `t1` … for keys, words for the rest.
    pub fn id(self) -> String {
        match self {
            Self::Key(slot) => format!("t{}", slot.0 % Slot::PAIRS),
            Self::Other => "other".to_owned(),
            Self::Gold => "gold".to_owned(),
            Self::Held => "held".to_owned(),
            Self::Stopped => "stopped".to_owned(),
            Self::Empty => "empty".to_owned(),
            Self::Loose => "loose".to_owned(),
            Self::Cost => "cost".to_owned(),
            Self::Fee => "fee".to_owned(),
            Self::Refund => "refund".to_owned(),
        }
    }

    /// The colour family of the three tones, if the fill has one.
    pub fn colour(self) -> Option<Colour> {
        match self {
            Self::Key(slot) => Some(slot.colour()),
            Self::Other => Some(Colour::Grey),
            Self::Cost | Self::Fee | Self::Refund => Some(Colour::Stone),
            _ => None,
        }
    }

    /// The drawing of two by two tiles, 80 by 80 units.
    pub fn figure(self, detail: Detail) -> Vec<Shape> {
        let full = |tone| Shape::rect(tone, 0.0, 0.0, 40.0, 40.0);
        let square = |tone, inset: f32| Shape::rect(tone, inset, inset, 40.0 - 2.0 * inset, 40.0 - 2.0 * inset);
        match self {
            Self::Key(slot) => slot.motif().figure(detail),
            Self::Other => four(Tone::Body, &other(detail), [0, 1, 3, 2]),
            Self::Gold => vec![Shape::rect(Tone::Gold, 0.0, 0.0, 80.0, 80.0)],
            // At small sizes one ring instead of four, so it survives.
            Self::Held if detail == Detail::Small => vec![
                Shape::rect(Tone::Gold, 0.0, 0.0, 80.0, 80.0),
                Shape::rect(Tone::Ink, 9.0, 9.0, 62.0, 62.0),
                Shape::rect(Tone::Gold, 21.0, 21.0, 38.0, 38.0),
            ],
            Self::Held => four(Tone::Gold, &[square(Tone::Ink, 4.5), square(Tone::Gold, 9.5)], [0; 4]),
            Self::Stopped => {
                vec![Shape::rect(Tone::Stop, 0.0, 0.0, 80.0, 80.0), Shape::rect(Tone::StopPale, 14.0, 29.0, 52.0, 22.0)]
            }
            Self::Empty => four(Tone::Bed, &[square(Tone::BedLine, 3.5), square(Tone::Bed, 6.0)], [0; 4]),
            Self::Loose => four(Tone::Bed, &[square(Tone::GoldEdge, 2.5), square(Tone::Gold, 5.5)], [0; 4]),
            Self::Cost => {
                // Stripes from edge to edge, cut at the frame, because not every client clips a drawing.
                vec![
                    Shape::rect(Tone::Body, 0.0, 0.0, 80.0, 80.0),
                    Shape::poly(Tone::Dark, &[(0.0, 0.0), (14.0, 0.0), (0.0, 14.0)]),
                    Shape::poly(Tone::Dark, &[(40.0, 0.0), (54.0, 0.0), (0.0, 54.0), (0.0, 40.0)]),
                    Shape::poly(Tone::Dark, &[(80.0, 0.0), (80.0, 14.0), (14.0, 80.0), (0.0, 80.0)]),
                    Shape::poly(Tone::Dark, &[(80.0, 40.0), (80.0, 54.0), (54.0, 80.0), (40.0, 80.0)]),
                ]
            }
            Self::Fee => {
                let checker =
                    [Shape::rect(Tone::Body, 0.0, 0.0, 20.0, 20.0), Shape::rect(Tone::Body, 20.0, 20.0, 20.0, 20.0)];
                four(Tone::Pale, &checker, [0; 4])
            }
            Self::Refund => four(Tone::Pale, &[full(Tone::Pale), square(Tone::Body, 13.0)], [0; 4]),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn first_keys_look_different() {
        let slots: Vec<Slot> = (0..Slot::PAIRS).map(Slot).collect();
        assert_eq!(slots[..8].iter().map(|s| s.motif()).collect::<BTreeSet<_>>().len(), 8);
        assert_eq!(slots[..6].iter().map(|s| s.colour()).collect::<BTreeSet<_>>().len(), 6);
        assert_eq!(slots.iter().map(|s| (s.motif(), s.colour())).collect::<BTreeSet<_>>().len(), 60);
        for n in 0..200 {
            assert_ne!(Slot(n).colour(), Slot(n + 1).colour(), "{n}");
            assert_ne!(Slot(n).motif(), Slot(n + 1).motif(), "{n}");
        }
        assert_eq!((Slot(0).letter(), Slot(25).letter(), Slot(26).letter()), ('A', 'Z', 'A'));
        assert_eq!(Slot(u32::MAX).colour(), Slot(u32::MAX % 60).colour());
    }

    #[test]
    fn a_deleted_key_frees_its_pattern() {
        assert_eq!(Slot::free(&[]), Slot(0));
        assert_eq!(Slot::free(&[Slot(0), Slot(2)]), Slot(1));
        assert_eq!(Slot::free(&(0..60).map(Slot).collect::<Vec<_>>()), Slot(60));
    }

    #[test]
    fn ids_are_unique() {
        let mut fills = vec![
            Fill::Other,
            Fill::Gold,
            Fill::Held,
            Fill::Stopped,
            Fill::Empty,
            Fill::Loose,
            Fill::Cost,
            Fill::Fee,
            Fill::Refund,
        ];
        fills.extend((0..60).map(|n| Fill::Key(Slot(n))));
        assert_eq!(fills.iter().map(|f| f.id()).collect::<BTreeSet<_>>().len(), fills.len());
    }
}
