//! Synthetic videos: pictures of flat blocks whose colours are chosen, packed as games do.

use citrustool_audio::testing::moflex_of;

use crate::tables::{PARTS, PATTERNS_INTRA};

/// Brightness, blue and red of a macroblock.
pub type Colour = [u8; 3];

/// Writes bits into words of 16 bits.
#[derive(Default)]
pub struct Bits {
    bits: Vec<bool>,
}

impl Bits {
    pub fn put(&mut self, v: u32, n: u32) {
        self.bits.extend((0..n).rev().map(|i| v >> i & 1 == 1));
    }

    /// A number from 0 on (Exp-Golomb).
    pub fn number(&mut self, v: u32) {
        let n = 32 - (v + 1).leading_zeros();
        self.put(0, n - 1);
        self.put(v + 1, n);
    }

    pub fn signed(&mut self, v: i32) {
        self.number(if v > 0 {
            2 * v as u32 - 1
        } else {
            (-2 * v) as u32
        });
    }

    /// The kind of a block of a predicted picture.
    pub fn kind(&mut self, size: (u8, u8), kind: u8) {
        let kinds = PARTS.iter().find(|(s, _)| *s == size).unwrap().1;
        let longest = kinds.iter().map(|k| k.1).max().unwrap();
        let mut code = 0;
        for &(k, bits) in kinds {
            if k == kind {
                return self.put(code >> (longest - bits), bits.into());
            }
            code += 1 << (longest - bits);
        }
        panic!("no block of {size:?} is of kind {kind}");
    }

    /// A residual of 8 x 8 that adds `v` to every pixel, at the quantiser 12.
    fn flat(&mut self, v: i32) {
        self.put(0b0000011, 7);
        self.put(0b11, 2);
        self.put(1, 1);
        self.put(0, 6);
        let level = (f64::from(v) * 3.2).round() as i32;
        self.put(level as u32 & 0xFFF, 12);
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out: Vec<u8> = (self.bits.chunks(8))
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0, |b, (i, v)| b | u8::from(*v) << (7 - i))
            })
            .collect();
        out.resize(out.len().next_multiple_of(2), 0);
        out.chunks_exact_mut(2).for_each(|w| w.swap(0, 1));
        out
    }
}

/// A key picture, `columns` macroblocks wide, of `colours` from the upper left.
pub fn key_picture(columns: usize, colours: &[Colour]) -> Vec<u8> {
    let mut bits = Bits::default();
    // a key picture of this variant, the table for its own pictures, the quantiser 12
    bits.put(0b111, 3);
    bits.put(12, 6);
    let all = PATTERNS_INTRA.iter().position(|p| *p == 63).unwrap();
    let mean = |colours: &[u8]| {
        let sum: i32 = colours.iter().map(|v| i32::from(*v)).sum();
        match colours.len() as i32 {
            0 => 128,
            n => (sum * 8 + 4 * n) / (8 * n),
        }
    };
    for (i, colour) in colours.iter().enumerate() {
        let near = |plane: usize| {
            let above = i.checked_sub(columns).map(|i| colours[i][plane]);
            let left = (i % columns > 0).then(|| colours[i - 1][plane]);
            (above, left)
        };
        bits.put(0, 1);
        bits.number(all as u32);
        // each block is the mean of its neighbours and a difference
        bits.put(3, 3);
        for (up, across) in [(true, true), (true, false), (false, true), (false, false)] {
            let (above, left) = near(0);
            let above = if up { above } else { Some(colour[0]) };
            let left = if across { left } else { Some(colour[0]) };
            let list: Vec<u8> = above.into_iter().chain(left).collect();
            bits.number(0);
            bits.flat(i32::from(colour[0]) - mean(&list));
        }
        bits.put(3, 3);
        for plane in [1, 2] {
            let (above, left) = near(plane);
            let list: Vec<u8> = above.into_iter().chain(left).collect();
            bits.number(0);
            bits.flat(i32::from(colour[plane]) - mean(&list));
        }
    }
    bits.bytes()
}

/// A picture of `blocks` macroblocks that is the one before.
pub fn same_picture(blocks: usize) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(0, 1);
    bits.signed(0);
    for _ in 0..blocks {
        bits.kind((16, 16), 0);
        bits.number(0);
    }
    bits.bytes()
}

/// The colour of macroblock `i` in moment `n` of [`film_bytes`], for the left or the right eye.
pub fn colour(n: usize, i: usize, right: bool) -> Colour {
    [
        (40 + 9 * n + i) as u8,
        if right { 90 } else { 128 },
        (128 + n) as u8,
    ]
}

/// A video of ten moments of 64 x 48, each a key picture in the colours of [`colour`]: for two
/// `eyes` or one, with a tone or without.
pub fn film_bytes(eyes: bool, sound: bool) -> Vec<u8> {
    let sides: &[bool] = if eyes { &[false, true] } else { &[false] };
    let pictures: Vec<Vec<u8>> = (0..10)
        .flat_map(|n| sides.iter().map(move |right| (n, *right)))
        .map(|(n, right)| {
            let colours: Vec<Colour> = (0..12).map(|i| colour(n, i, right)).collect();
            key_picture(4, &colours)
        })
        .collect();
    moflex_of((64, 48), eyes, &pictures, sound.then_some(1))
}
