//! The motifs as points, for terminals: a figure of four tiles is 4 by 4 points.

use crate::colour::{GOLD_JOINT, Rgb, Theme, tone};
use crate::motif::Motif;
use crate::shape::Tone;
use crate::slot::Fill;

/// `b` the key's colour, `p` its light partner, `d` its deep partner. Every motif reads differently at this size, and
/// neighbouring figures close it to a pattern.
const fn drawing(motif: Motif) -> [&'static [u8; 4]; 4] {
    match motif {
        Motif::Ring => [b"bppb", b"pddp", b"pddp", b"bppb"],
        Motif::Star => [b"bpbb", b"pdpb", b"bpbb", b"bbbb"],
        Motif::Weave => [b"pppb", b"bbpb", b"pbpp", b"pbbb"],
        Motif::Petal => [b"pbbd", b"bpdb", b"bdpb", b"dbbp"],
        Motif::Wave => [b"bbpp", b"ppbb", b"bbpp", b"ppbb"],
        Motif::Mill => [b"bbpb", b"pppb", b"bppp", b"bpbb"],
        Motif::Cross => [b"bppb", b"pppp", b"pppp", b"bppb"],
        Motif::Lattice => [b"pppp", b"pbbb", b"pbbb", b"pbbb"],
        Motif::Kite => [b"bbbb", b"bpdb", b"bdpb", b"bbbb"],
        Motif::Arch => [b"bppb", b"pddp", b"pbbp", b"bbbb"],
    }
}

/// The colour of a point. Points are counted over the whole floor, so figures fit together.
pub(crate) fn pixel(fill: Fill, x: usize, y: usize, theme: Theme) -> Rgb {
    let (x, y) = (x % 4, y % 4);
    let of = |rows: [&[u8; 4]; 4]| match rows[y][x] {
        b'p' => Tone::Pale,
        b'd' => Tone::Dark,
        _ => Tone::Body,
    };
    let at = match fill {
        Fill::Key(slot) => of(drawing(slot.motif())),
        Fill::Other => of([b"bbbb", b"bppb", b"bppb", b"bbbb"]),
        // One darker point for each figure: the joint, and nothing that could be read as a key.
        Fill::Gold if (x, y) == (3, 3) => return GOLD_JOINT,
        Fill::Gold | Fill::Loose => Tone::Gold,
        // Gold inside a frame that can be seen on both grounds.
        Fill::Held if (1..3).contains(&x) && (1..3).contains(&y) => Tone::Gold,
        Fill::Held => Tone::Frame,
        Fill::Stopped if x == y => Tone::StopPale,
        Fill::Stopped => Tone::Stop,
        Fill::Empty => Tone::Bed,
        Fill::Cost | Fill::Fee | Fill::Refund if (x + y) % 2 == 0 => Tone::Pale,
        Fill::Cost | Fill::Fee | Fill::Refund => Tone::Body,
    };
    tone(at, fill.colour(), theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_motifs_look_the_same() {
        for (at, one) in Motif::ALL.iter().enumerate() {
            for other in &Motif::ALL[at + 1..] {
                // Also not when the pattern is moved by some points.
                for (dx, dy) in (0..4).flat_map(|x| (0..4).map(move |y| (x, y))) {
                    let moved = (0..16).all(|i| {
                        let (x, y) = (i % 4, i / 4);
                        drawing(*one)[y][x] == drawing(*other)[(y + dy) % 4][(x + dx) % 4]
                    });
                    assert!(!moved, "{one:?} and {other:?}");
                }
            }
        }
    }
}
