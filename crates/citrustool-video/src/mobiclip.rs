//! The Mobiclip video codec as MOFLEX files use it. A picture is made of macroblocks of 16 x 16,
//! brightness in full and colour in half size. Key pictures are predicted from their own upper
//! and left neighbours, the others from up to five pictures before them; what is left is stored
//! as the transforms of H.264.

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

use crate::VideoError;
use crate::tables::{
    COEFFICIENTS, PARTS, PATTERNS_INTER, PATTERNS_INTRA, QUARTERS_INTER, QUARTERS_INTRA,
};

/// The largest side of a picture that is read; the screens of the console have 400 at most.
pub const MAX_SIDE: usize = 2048;
/// How many pictures back a block can be taken from.
const BACK: usize = 5;
/// Bits looked at at once for a coefficient, and for the kind of a block.
const LONGEST: u32 = 12;
const PART_BITS: u32 = 6;
/// Coefficients beyond any picture's, so that damaged data cannot overflow the transforms.
const LARGEST: i32 = 1 << 22;

fn bad(why: impl Into<String>) -> VideoError {
    VideoError::Damaged(why.into())
}

/// A picture: brightness, then the two colours in half size, rows `stride` apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planes {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub planes: [Vec<u8>; 3],
}

impl Planes {
    fn new(width: usize, height: usize) -> Planes {
        let stride = width.next_power_of_two().max(256);
        let half = stride * height / 2;
        Planes {
            width,
            height,
            stride,
            planes: [vec![0; stride * height], vec![0; half], vec![0; half]],
        }
    }

    /// The rows of a plane, without what lies between them.
    pub fn rows(&self, plane: usize) -> impl Iterator<Item = &[u8]> {
        let width = if plane == 0 {
            self.width
        } else {
            self.width / 2
        };
        self.planes[plane]
            .chunks_exact(self.stride)
            .map(move |row| &row[..width])
    }
}

/// The bits of a picture: words of 16 bits, read from the top.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
    end: usize,
}

impl Bits {
    fn new(b: &[u8]) -> Bits {
        let mut bytes = vec![0; b.len().next_multiple_of(2) + 8];
        for (i, byte) in b.iter().enumerate() {
            bytes[i ^ 1] = *byte;
        }
        Bits {
            bytes,
            at: 0,
            end: b.len().next_multiple_of(2) * 8,
        }
    }

    /// The next `n` bits, at most 24; zeros after the end.
    fn peek(&self, n: u32) -> u32 {
        let i = self.at >> 3;
        let word = match self.bytes.get(i..i + 4) {
            Some(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            None => 0,
        };
        word << (self.at & 7) >> (32 - n)
    }

    fn get(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.at += n as usize;
        v
    }

    fn bit(&mut self) -> bool {
        self.get(1) == 1
    }

    /// A number from 0 on in the code of H.264 (Exp-Golomb).
    fn number(&mut self) -> Result<usize, VideoError> {
        let zeros = self.peek(21).leading_zeros() - 11;
        if zeros > 20 || self.at > self.end {
            return Err(bad("a number that does not end"));
        }
        self.at += zeros as usize + 1;
        let more = if zeros > 0 { self.get(zeros) } else { 0 };
        Ok(((1 << zeros) - 1 + more) as usize)
    }

    /// A number on both sides of 0: 0, 1, -1, 2, -2 and so on.
    fn signed(&mut self) -> Result<i32, VideoError> {
        let v = self.number()? as i32;
        Ok(if v & 1 == 1 { v / 2 + 1 } else { -(v / 2) })
    }
}

/// A coefficient's code: its bits, whether it ends the block, zeros before it, size.
#[derive(Debug, Clone, Copy, Default)]
struct Code {
    bits: u8,
    last: bool,
    run: u8,
    level: u8,
}

/// Coefficient codes by their first [`LONGEST`] bits, and the largest of each kind for those that
/// say how far they lie beyond it.
struct Codes {
    codes: Vec<Code>,
    /// The largest size by (last, run), and the longest run by (last, size).
    level: [[u8; 64]; 2],
    run: [[u8; 32]; 2],
}

struct Tables {
    /// For predicted pictures and for key pictures.
    codes: [Codes; 2],
    /// What a block of each size is, by [`size_index`] and its next [`PART_BITS`] bits.
    parts: [[(u8, u8); 1 << PART_BITS]; 16],
}

/// A block's size among the sixteen of 2 to 16 by 2 to 16.
fn size_index(w: usize, h: usize) -> usize {
    ((w.trailing_zeros() - 1) * 4 + h.trailing_zeros() - 1) as usize
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let codes = |key: bool| {
            let mut out = Codes {
                codes: vec![Code::default(); 1 << LONGEST],
                level: [[0; 64]; 2],
                run: [[0; 32]; 2],
            };
            for &(code, bits, predicted, own) in &COEFFICIENTS {
                let (last, run, level) = if key { own } else { predicted };
                let free = LONGEST - u32::from(bits);
                let from = usize::from(code) << free;
                out.codes[from..from + (1 << free)].fill(Code {
                    bits,
                    last: last == 1,
                    run,
                    level,
                });
                let most = &mut out.level[usize::from(last)][usize::from(run)];
                *most = level.max(*most);
                let longest = &mut out.run[usize::from(last)][usize::from(level)];
                *longest = run.max(*longest);
            }
            out
        };
        let mut parts = [[(0, 0); 1 << PART_BITS]; 16];
        for ((w, h), kinds) in PARTS {
            let table = &mut parts[size_index(w.into(), h.into())];
            let mut at = 0;
            for &(kind, bits) in kinds {
                let n = 1 << (PART_BITS - u32::from(bits));
                table[at..at + n].fill((kind, bits));
                at += n;
            }
        }
        Tables {
            codes: [codes(false), codes(true)],
            parts,
        }
    })
}

/// The order a block of `n` x `n` coefficients is stored in: from the corner, slant by slant and
/// to and fro. In a block of 4 x 4 the first step goes down, else to the right.
fn slants(n: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(n * n);
    for d in 0..2 * n - 1 {
        let from = d.saturating_sub(n - 1);
        for k in from..=d.min(n - 1) {
            let down = (d % 2 == 1) == (n != 4);
            let row = if down { k } else { d - k };
            out.push(row * n + d - row);
        }
    }
    out
}

/// How much a coefficient counts at a place in its block, by H.264, for a quantiser modulo 6.
fn weight(n: usize, q: usize, place: usize) -> i32 {
    const FOUR: [[i32; 3]; 6] = [
        [10, 16, 13],
        [11, 18, 14],
        [13, 20, 16],
        [14, 23, 18],
        [16, 25, 20],
        [18, 29, 23],
    ];
    const EIGHT: [[i32; 6]; 6] = [
        [20, 18, 32, 19, 25, 24],
        [22, 19, 35, 21, 28, 26],
        [26, 23, 42, 24, 33, 31],
        [28, 25, 45, 26, 35, 33],
        [32, 28, 51, 30, 40, 38],
        [36, 32, 58, 34, 46, 43],
    ];
    let (i, j) = (place / n, place % n);
    if n == 4 {
        return FOUR[q][match (i % 2, j % 2) {
            (0, 0) => 0,
            (1, 1) => 1,
            _ => 2,
        }];
    }
    EIGHT[q][match (i % 4, j % 4) {
        (0, 0) => 0,
        (1 | 3, 1 | 3) => 1,
        (2, 2) => 2,
        (0, 1 | 3) | (1 | 3, 0) => 3,
        (0, 2) | (2, 0) => 4,
        _ => 5,
    }]
}

/// The place and the weight of each coefficient of a block, in the order stored.
struct Scale {
    eight: [(u8, i32); 64],
    four: [(u8, i32); 16],
}

impl Scale {
    fn new(quantiser: i32) -> Scale {
        let q = quantiser.clamp(12, 52) as usize;
        let (eight, four) = (slants(8), slants(4));
        Scale {
            eight: std::array::from_fn(|i| {
                (eight[i] as u8, weight(8, q % 6, eight[i]) << (q / 6 - 2))
            }),
            four: std::array::from_fn(|i| (four[i] as u8, weight(4, q % 6, four[i]) << (q / 6))),
        }
    }
}

/// How a block is predicted from its neighbours. The numbers are those of the file.
const PLANE: u8 = 2;
const MEAN: u8 = 3;
/// It is drawn already, as part of a plane of the whole macroblock.
const DRAWN: u8 = 9;

pub struct Decoder {
    width: usize,
    height: usize,
    quantiser: i32,
    /// The pictures before, the last one first.
    before: VecDeque<Arc<Planes>>,
}

impl Decoder {
    pub fn new(width: usize, height: usize) -> Result<Decoder, VideoError> {
        let fits = |n: usize| n > 0 && n % 16 == 0 && n <= MAX_SIDE;
        if !fits(width) || !fits(height) {
            return Err(VideoError::Unsupported(format!(
                "pictures of {width} x {height}"
            )));
        }
        Ok(Decoder {
            width,
            height,
            quantiser: 0,
            before: VecDeque::new(),
        })
    }

    /// Forgets the pictures before, to go on at another key picture.
    pub fn restart(&mut self) {
        self.before.clear();
    }

    /// Decodes the next picture.
    pub fn picture(&mut self, b: &[u8]) -> Result<Arc<Planes>, VideoError> {
        let mut bits = Bits::new(b);
        let key = bits.bit();
        let codes = if key {
            if !bits.bit() {
                return Err(VideoError::Unsupported("pictures of the DS variant".into()));
            }
            let codes = usize::from(bits.bit());
            self.quantiser = bits.get(6) as i32;
            codes
        } else {
            if self.before.is_empty() {
                return Err(bad("the first picture is no key picture"));
            }
            self.quantiser = self.quantiser.saturating_add(bits.signed()?);
            0
        };
        let new = Planes::new(self.width, self.height);
        let mut drawing = Drawing {
            stride: new.stride,
            new,
            bits,
            codes: &tables().codes[codes],
            scale: Scale::new(self.quantiser),
            before: &self.before,
            expected: (0, 0),
            moved: (0, 0),
        };
        if key {
            for y in (0..self.height).step_by(16) {
                for x in (0..self.width).step_by(16) {
                    let many = drawing.bits.bit();
                    drawing.own(y * drawing.stride + x, many)?;
                }
            }
        } else {
            // how the macroblocks above moved, with one more on either side
            let mut row = vec![(0, 0); self.width / 16 + 2];
            for y in (0..self.height).step_by(16) {
                for i in 0..self.width / 16 {
                    let (a, b, c) = (row[i], row[i + 1], row[i + 2]);
                    drawing.expected = (middle(a.0, b.0, c.0), middle(a.1, b.1, c.1));
                    drawing.moved = (0, 0);
                    drawing.macroblock(y * drawing.stride + 16 * i)?;
                    row[i + 1] = drawing.moved;
                }
            }
        }
        if drawing.bits.at > drawing.bits.end {
            return Err(bad("a picture ends early"));
        }
        let new = Arc::new(drawing.new);
        self.before.truncate(BACK - 1);
        self.before.push_front(new.clone());
        Ok(new)
    }
}

fn middle(a: i32, b: i32, c: i32) -> i32 {
    a.max(b).min(a.min(b).max(c))
}

/// A picture on the way.
struct Drawing<'a> {
    new: Planes,
    stride: usize,
    bits: Bits,
    codes: &'a Codes,
    scale: Scale,
    before: &'a VecDeque<Arc<Planes>>,
    /// Where the neighbours say a macroblock moved to, in half pixels.
    expected: (i32, i32),
    /// Where its last block moved to.
    moved: (i32, i32),
}

/// The modes of the 4 x 4 blocks of a macroblock, with a row above and a column before them that
/// say nothing.
struct Modes([u8; 6 * 5]);

impl Modes {
    const ROW: usize = 6;
    fn at(block: usize, quarter: usize) -> usize {
        let row = block / 2 * 2 + quarter / 2;
        let column = block % 2 * 2 + quarter % 2;
        (row + 1) * Modes::ROW + column + 1
    }
}

impl Drawing<'_> {
    /// The place of brightness `at` in the colours' planes.
    fn half(&self, at: usize) -> usize {
        at / self.stride / 2 * self.stride + at % self.stride / 2
    }

    /// The four parts of a block of 2 x `n`.
    fn parts(&self, at: usize, n: usize) -> [usize; 4] {
        let below = at + n * self.stride;
        [at, at + n, below, below + n]
    }

    /// The coefficients of a block of 64 or 16, in the places `scale` gives them.
    fn coefficients<const N: usize>(
        bits: &mut Bits,
        codes: &Codes,
        scale: &[(u8, i32); N],
    ) -> Result<[i32; N], VideoError> {
        let mut out = [0; N];
        let mut i = 0;
        loop {
            let look = |bits: &mut Bits| {
                let code = codes.codes[bits.peek(LONGEST) as usize];
                if code.bits == 0 || bits.at > bits.end {
                    return Err(bad("an unknown code in a block"));
                }
                bits.at += usize::from(code.bits);
                Ok((code.last, usize::from(code.run), i32::from(code.level)))
            };
            let (last, run, level) = if bits.peek(7) != 0b0000011 {
                let (last, run, level) = look(bits)?;
                (last, run, if bits.bit() { -level } else { level })
            } else {
                bits.at += 7;
                if !bits.bit() {
                    // larger than the codes go
                    let (last, run, level) = look(bits)?;
                    let level = level + i32::from(codes.level[usize::from(last)][run]);
                    (last, run, if bits.bit() { -level } else { level })
                } else if !bits.bit() {
                    // after more zeros than the codes go
                    let (last, run, level) = look(bits)?;
                    let longest = codes.run[usize::from(last)][level as usize];
                    let run = run + usize::from(longest) + 1;
                    (last, run, if bits.bit() { -level } else { level })
                } else {
                    let last = bits.bit();
                    let run = bits.get(6) as usize;
                    (last, run, (bits.get(12) as i32) << 20 >> 20)
                }
            };
            i += run;
            let Some(&(place, weight)) = scale.get(i) else {
                return Err(bad("too many coefficients in a block"));
            };
            out[usize::from(place)] = (level * weight).clamp(-LARGEST, LARGEST);
            i += 1;
            if last {
                return Ok(out);
            }
        }
    }

    /// Reads a residual of 8 x 8 and adds it.
    fn residual8(&mut self, plane: usize, at: usize) -> Result<(), VideoError> {
        let mut c = Self::coefficients(&mut self.bits, self.codes, &self.scale.eight)?;
        c[0] += 32;
        let mut turned = [0; 64];
        for k in 0..8 {
            let row: &[i32; 8] = c[8 * k..][..8].try_into().expect("8 of 64");
            for (j, v) in eight(row).into_iter().enumerate() {
                turned[8 * j + k] = v;
            }
        }
        for k in 0..8 {
            let row: &[i32; 8] = turned[8 * k..][..8].try_into().expect("8 of 64");
            let to = &mut self.new.planes[plane][at + k * self.stride..][..8];
            for (p, v) in to.iter_mut().zip(eight(row)) {
                *p = (i32::from(*p) + (v >> 6)).clamp(0, 255) as u8;
            }
        }
        Ok(())
    }

    /// Reads a residual of 4 x 4 and adds it.
    fn residual4(&mut self, plane: usize, at: usize) -> Result<(), VideoError> {
        let mut c = Self::coefficients(&mut self.bits, self.codes, &self.scale.four)?;
        c[0] += 32;
        let mut turned = [0; 16];
        for k in 0..4 {
            let row: &[i32; 4] = c[4 * k..][..4].try_into().expect("4 of 16");
            for (j, v) in four(row).into_iter().enumerate() {
                turned[4 * j + k] = v;
            }
        }
        for k in 0..4 {
            let row: &[i32; 4] = turned[4 * k..][..4].try_into().expect("4 of 16");
            let to = &mut self.new.planes[plane][at + k * self.stride..][..4];
            for (p, v) in to.iter_mut().zip(four(row)) {
                *p = (i32::from(*p) + (v >> 6)).clamp(0, 255) as u8;
            }
        }
        Ok(())
    }

    /// The pixel at `at` less `back`: 0 outside the plane.
    fn pixel(&self, plane: usize, at: usize, back: usize) -> i32 {
        let place = at.checked_sub(back);
        i32::from(place.map_or(0, |i| self.new.planes[plane].get(i).copied().unwrap_or(0)))
    }

    /// Predicts a block of `n` x `n` (4, 8, and 16 as a plane) from its neighbours.
    fn predict(&mut self, plane: usize, at: usize, mode: u8, n: usize) -> Result<(), VideoError> {
        let stride = self.stride;
        let above = |s: &Self, x: usize| s.pixel(plane, at + x, stride);
        let left = |s: &Self, y: usize| s.pixel(plane, at + y * stride, 1);
        let mut out = [[0i32; 8]; 8];
        match mode {
            DRAWN => return Ok(()),
            PLANE => return self.plane(plane, at, n),
            // down from above
            0 => {
                let row = std::array::from_fn(|x| above(self, x));
                out = [row; 8];
            }
            // across from the left
            1 => {
                for (y, row) in out[..n].iter_mut().enumerate() {
                    *row = [left(self, y); 8];
                }
            }
            MEAN => {
                let (has_left, has_above) = (at % stride != 0, at >= stride);
                let mut sum = 0;
                if has_above {
                    sum += (0..n).map(|x| above(self, x)).sum::<i32>();
                }
                if has_left {
                    sum += (0..n).map(|y| left(self, y)).sum::<i32>();
                }
                let count = n as i32 * (i32::from(has_left) + i32::from(has_above));
                let mean = if count == 0 {
                    128
                } else {
                    (sum + count / 2) / count
                };
                out = [[mean; 8]; 8];
            }
            // across and up
            4 => {
                let l: [i32; 10] = std::array::from_fn(|y| left(self, y.min(n - 1)));
                for y in 0..n {
                    for x in 0..n {
                        let (i, between) = ((2 * y + x) / 2, x % 2 == 1);
                        out[y][x] = if i >= n - 1 {
                            l[n - 1]
                        } else if between {
                            (l[i] + 2 * l[i + 1] + l[i + 2] + 2) >> 2
                        } else {
                            (l[i] + l[i + 1] + 1) >> 1
                        };
                    }
                }
            }
            // down and to the left
            8 => {
                let t: [i32; 16] = std::array::from_fn(|x| above(self, x));
                for y in 0..n {
                    for x in 0..n {
                        let t = &t[y / 2 + x..];
                        out[y][x] = if y % 2 == 1 {
                            (t[0] + 2 * t[1] + t[2] + 2) >> 2
                        } else {
                            (t[0] + t[1] + 1) >> 1
                        };
                    }
                }
            }
            5..=7 => {
                // the edge from the lower left over the corner to the upper right
                let edge: [i32; 17] = std::array::from_fn(|i| match i {
                    i if i < n => left(self, n - 1 - i),
                    i if i == n => self.pixel(plane, at, stride + 1),
                    i if i <= 2 * n => above(self, i - n - 1),
                    _ => 0,
                });
                let three = |i: usize| (edge[i - 1] + 2 * edge[i] + edge[i + 1] + 2) >> 2;
                let two = |i: usize| (edge[i] + edge[i - 1] + 1) >> 1;
                for y in 0..n {
                    for x in 0..n {
                        out[y][x] = match mode {
                            7 => three(n + x - y),
                            5 if x >= 2 && y > 0 => out[y - 1][x - 2],
                            5 if x >= 2 => three(n + x - 1),
                            5 if x == 1 => three(n - y),
                            5 => two(n - y),
                            _ if y == 0 => two(n + 1 + x),
                            _ if y == 1 => three(n + x),
                            _ if x == 0 => three(n + 1 - y),
                            _ => out[y - 2][x - 1],
                        };
                    }
                }
            }
            _ => return Err(bad(format!("prediction mode {mode}"))),
        }
        for (y, row) in out[..n].iter().enumerate() {
            let to = &mut self.new.planes[plane][at + y * stride..][..n];
            for (p, v) in to.iter_mut().zip(row) {
                *p = *v as u8;
            }
        }
        Ok(())
    }

    /// Predicts a block as a plane between its neighbours and a lower right corner that is told.
    fn plane(&mut self, plane: usize, at: usize, n: usize) -> Result<(), VideoError> {
        let told = self.bits.signed()?.clamp(-(1 << 15), 1 << 15);
        let stride = self.stride;
        let above: [i32; 16] = std::array::from_fn(|x| self.pixel(plane, at + x, stride));
        let left = self.pixel(plane, at + (n - 1) * stride, 1);
        let right = above[n - 1];
        let corner = ((left + right + 1) >> 1) + 2 * told;
        // the large one steps by halves
        let (steps, half) = if n == 16 { (8, 1) } else { (n as i32, 0) };
        let shift = if n == 4 { 5 } else { 7 };
        let unit = 1 << (shift - 1);
        let per = |v: i32| (v + half) >> half;
        let (down_left, down_right) = (per(corner - left), per(corner - right));
        let mut low = left * steps;
        let mut columns = [0; 16];
        let mut slopes = [0; 16];
        for x in 0..n {
            low += down_left;
            columns[x] = above[x] * unit;
            slopes[x] = per(low - above[x] * steps);
        }
        let mut edge = right * steps;
        for y in 0..n {
            edge += down_right;
            let from = self.pixel(plane, at + y * stride, 1);
            let slope = per(edge - from * steps);
            let mut row = from * unit;
            let to = &mut self.new.planes[plane][at + y * stride..][..n];
            for (x, p) in to.iter_mut().enumerate() {
                columns[x] += slopes[x];
                row += slope;
                *p = ((columns[x] + row + unit) >> shift) as u8;
            }
        }
        Ok(())
    }

    /// A block of 8 x 8 with a residual, whole or in quarters, predicted in one mode.
    fn coded(&mut self, plane: usize, at: usize, mode: u8) -> Result<(), VideoError> {
        let v = self.bits.number()?;
        if v == 0 {
            self.predict(plane, at, mode, 8)?;
            return self.residual8(plane, at);
        }
        let quarters = pattern(&QUARTERS_INTRA, v)?;
        for (i, at) in self.parts(at, 4).into_iter().enumerate() {
            self.predict(plane, at, mode, 4)?;
            if quarters >> i & 1 == 1 {
                self.residual4(plane, at)?;
            }
        }
        Ok(())
    }

    /// The mode of a block at `at` in `modes`: the smaller one of its neighbours, or another.
    fn mode(&mut self, modes: &Modes, at: usize) -> u8 {
        let near = modes.0[at - Modes::ROW].min(modes.0[at - 1]);
        let expected = if near == DRAWN { MEAN } else { near };
        if self.bits.bit() {
            return expected;
        }
        let v = self.bits.get(3) as u8;
        v + u8::from(v >= expected)
    }

    /// A macroblock made from its own picture, in one mode or in many.
    fn own(&mut self, at: usize, many: bool) -> Result<(), VideoError> {
        let has = pattern(&PATTERNS_INTRA, self.bits.number()?)?;
        let blocks = self.parts(at, 8);
        if many {
            let mut modes = Modes([DRAWN; 30]);
            for (i, at) in blocks.into_iter().enumerate() {
                let coded = has >> i & 1 == 1;
                let v = if coded { self.bits.number()? } else { 0 };
                if v == 0 {
                    let mode = self.mode(&modes, Modes::at(i, 0));
                    (0..4).for_each(|q| modes.0[Modes::at(i, q)] = mode);
                    self.predict(0, at, mode, 8)?;
                    if coded {
                        self.residual8(0, at)?;
                    }
                    continue;
                }
                let quarters = pattern(&QUARTERS_INTRA, v)?;
                for (q, at) in self.parts(at, 4).into_iter().enumerate() {
                    let mode = self.mode(&modes, Modes::at(i, q));
                    modes.0[Modes::at(i, q)] = mode;
                    self.predict(0, at, mode, 4)?;
                    if quarters >> q & 1 == 1 {
                        self.residual4(0, at)?;
                    }
                }
            }
        } else {
            let mut mode = self.bits.get(3) as u8;
            if mode == PLANE {
                self.plane(0, at, 16)?;
                mode = DRAWN;
            }
            for (i, at) in blocks.into_iter().enumerate() {
                match has >> i & 1 {
                    1 => self.coded(0, at, mode)?,
                    _ => self.predict(0, at, mode, 8)?,
                }
            }
        }
        let mut mode = self.bits.get(3) as u8;
        let at = self.half(at);
        if mode == PLANE {
            self.plane(1, at, 8)?;
            self.plane(2, at, 8)?;
            mode = DRAWN;
        }
        for plane in [1, 2] {
            match has >> (3 + plane) & 1 {
                1 => self.coded(plane, at, mode)?,
                _ => self.predict(plane, at, mode, 8)?,
            }
        }
        Ok(())
    }

    /// A macroblock of a predicted picture.
    fn macroblock(&mut self, at: usize) -> Result<(), VideoError> {
        if self.block(at, 16, 16)? {
            return Ok(());
        }
        let has = pattern(&PATTERNS_INTER, self.bits.number()?)?;
        let [a, b, c, d] = self.parts(at, 8);
        let half = self.half(at);
        for (i, (plane, at)) in [(0, a), (0, b), (0, c), (0, d), (1, half), (2, half)]
            .into_iter()
            .enumerate()
        {
            if has >> i & 1 == 0 {
                continue;
            }
            let v = self.bits.number()?;
            if v == 0 {
                self.residual8(plane, at)?;
                continue;
            }
            let quarters = pattern(&QUARTERS_INTER, v)?;
            for (q, at) in self.parts(at, 4).into_iter().enumerate() {
                if quarters >> q & 1 == 1 {
                    self.residual4(plane, at)?;
                }
            }
        }
        Ok(())
    }

    /// A block of a predicted picture: taken from another, or cut in two. True for a macroblock
    /// that was made from its own picture instead.
    fn block(&mut self, at: usize, w: usize, h: usize) -> Result<bool, VideoError> {
        let look = self.bits.peek(PART_BITS) as usize;
        let (kind, bits) = tables().parts[size_index(w, h)][look];
        self.bits.at += usize::from(bits);
        match kind {
            0..=5 => {
                let (mut dx, mut dy) = self.expected;
                if kind > 0 {
                    dx = dx.saturating_add(self.bits.signed()?);
                    dy = dy.saturating_add(self.bits.signed()?);
                }
                self.moved = (dx, dy);
                let before = self.before;
                let from = before
                    .get(usize::from(kind.max(1)) - 1)
                    .ok_or_else(|| bad("a block of a picture before the first"))?;
                self.copy(from, 0, at, (dx, dy), (w, h))?;
                let half = self.half(at);
                for plane in [1, 2] {
                    self.copy(from, plane, half, (dx >> 1, dy >> 1), (w / 2, h / 2))?;
                }
            }
            8 => {
                self.block(at, w, h / 2)?;
                self.block(at + h / 2 * self.stride, w, h / 2)?;
            }
            9 => {
                self.block(at, w / 2, h)?;
                self.block(at + w / 2, w / 2, h)?;
            }
            _ => {
                self.own(at, kind == 7)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Copies a block of `from`, moved by half pixels.
    fn copy(
        &mut self,
        from: &Planes,
        plane: usize,
        at: usize,
        (dx, dy): (i32, i32),
        (w, h): (usize, usize),
    ) -> Result<(), VideoError> {
        let stride = self.stride;
        let place = at as i64 + i64::from(dy >> 1) * stride as i64 + i64::from(dx >> 1);
        let (across, down) = (dx as usize & 1, dy as usize & 1);
        let source = usize::try_from(place)
            .ok()
            .and_then(|i| {
                from.planes[plane].get(i..i.checked_add((h - 1 + down) * stride + w + across)?)
            })
            .ok_or_else(|| bad("a block from outside the picture"))?;
        let to = &mut self.new.planes[plane][at..];
        for y in 0..h {
            let a = &source[y * stride..];
            let to = &mut to[y * stride..][..w];
            match (across, down) {
                (0, 0) => to.copy_from_slice(&a[..w]),
                (1, 0) => (0..w).for_each(|x| to[x] = (a[x] >> 1) + (a[x + 1] >> 1)),
                (0, _) => {
                    let b = &a[stride..];
                    (0..w).for_each(|x| to[x] = (a[x] >> 1) + (b[x] >> 1));
                }
                _ => {
                    let b = &a[stride..];
                    (0..w).for_each(|x| {
                        let upper = (a[x] >> 1) + (a[x + 1] >> 1);
                        let lower = (b[x] >> 1) + (b[x + 1] >> 1);
                        to[x] = (upper >> 1) + (lower >> 1);
                    });
                }
            }
        }
        Ok(())
    }
}

/// The pattern that a number stands for.
fn pattern(list: &[u8], v: usize) -> Result<u8, VideoError> {
    list.get(v)
        .copied()
        .ok_or_else(|| bad("an unknown pattern of blocks"))
}

/// A row of the inverse transform of 8 (H.264, 8.5.13).
fn eight(s: &[i32; 8]) -> [i32; 8] {
    let (a0, a4) = (s[0] + s[4], s[0] - s[4]);
    let (a2, a6) = ((s[2] >> 1) - s[6], s[2] + (s[6] >> 1));
    let (b0, b2, b4, b6) = (a0 + a6, a4 + a2, a4 - a2, a0 - a6);
    let a1 = s[5] - s[3] - s[7] - (s[7] >> 1);
    let a3 = s[1] + s[7] - s[3] - (s[3] >> 1);
    let a5 = s[7] - s[1] + s[5] + (s[5] >> 1);
    let a7 = s[3] + s[5] + s[1] + (s[1] >> 1);
    let (b1, b7) = (a1 + (a7 >> 2), a7 - (a1 >> 2));
    let (b3, b5) = (a3 + (a5 >> 2), (a3 >> 2) - a5);
    [
        b0 + b7,
        b2 + b5,
        b4 + b3,
        b6 + b1,
        b6 - b1,
        b4 - b3,
        b2 - b5,
        b0 - b7,
    ]
}

/// A row of the inverse transform of 4 (H.264, 8.5.12).
fn four(s: &[i32; 4]) -> [i32; 4] {
    let (x, y) = (s[0] + s[2], s[0] - s[2]);
    let (z, w) = ((s[1] >> 1) - s[3], s[1] + (s[3] >> 1));
    [x + w, y + z, y - z, x - w]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bits as Out, Colour, key_picture};

    /// 3 x 2 macroblocks, each of another colour.
    const COLOURS: [Colour; 6] = [
        [16, 128, 128],
        [235, 90, 240],
        [81, 240, 16],
        [145, 54, 34],
        [40, 200, 100],
        [200, 16, 235],
    ];

    fn colour(p: &Planes, x: usize, y: usize) -> Colour {
        let half = y / 2 * p.stride + x / 2;
        [
            p.planes[0][y * p.stride + x],
            p.planes[1][half],
            p.planes[2][half],
        ]
    }

    fn first() -> (Decoder, Arc<Planes>) {
        let mut d = Decoder::new(48, 32).unwrap();
        let p = d.picture(&key_picture(3, &COLOURS)).unwrap();
        (d, p)
    }

    #[test]
    fn a_key_picture_has_its_colours() {
        let (_, p) = first();
        for y in 0..32 {
            for x in 0..48 {
                assert_eq!(colour(&p, x, y), COLOURS[y / 16 * 3 + x / 16], "{x} {y}");
            }
        }
        assert_eq!(p.rows(0).count(), 32);
        assert!(p.rows(1).all(|r| r.len() == 24));
    }

    /// A predicted picture whose first macroblock is written by `block`; the others are copies.
    fn predicted(block: impl Fn(&mut Out)) -> Vec<u8> {
        let mut bits = Out::default();
        bits.put(0, 1);
        bits.signed(0);
        block(&mut bits);
        for _ in 1..6 {
            // back to where it was, whatever the neighbours say: 0 is the middle of three
            bits.kind((16, 16), 0);
            bits.number(0);
        }
        bits.bytes()
    }

    #[test]
    fn a_block_moves_by_half_pixels() {
        let (mut d, _) = first();
        let p = d
            .picture(&predicted(|b| {
                // eight and a half pixels from the right
                b.kind((16, 16), 1);
                b.signed(17);
                b.signed(0);
                b.number(0);
            }))
            .unwrap();
        assert_eq!(p.planes[0][0], 16);
        // halves are added after they are halved: 16 / 2 + 235 / 2
        assert_eq!(p.planes[0][7], 8 + 117);
        assert_eq!(p.planes[0][8], 234);
        // the next block takes what the middle of its neighbours says: none moved
        assert_eq!(colour(&p, 16, 0), COLOURS[1]);
        // and a picture from further back
        let p = d
            .picture(&predicted(|b| {
                b.kind((16, 16), 9);
                for from in [2, 1] {
                    b.kind((8, 16), from);
                    b.signed(0);
                    b.signed(0);
                }
                b.number(0);
            }))
            .unwrap();
        assert_eq!((p.planes[0][0], p.planes[0][15]), (16, 234));
    }

    #[test]
    fn what_makes_no_sense_is_an_error() {
        assert!(Decoder::new(40, 32).is_err());
        assert!(Decoder::new(0, 32).is_err());
        assert!(Decoder::new(4096, 32).is_err());
        let outside = |x: i32, y: i32| {
            predicted(move |b| {
                b.kind((16, 16), 1);
                b.signed(x);
                b.signed(y);
                b.number(0);
            })
        };
        let mut d = Decoder::new(48, 32).unwrap();
        let err = d.picture(&outside(0, 0)).unwrap_err().to_string();
        assert!(err.contains("no key picture"), "{err}");
        for (x, y) in [(0, -2), (-2, 0), (0, 40), (i32::MAX / 4, i32::MIN / 4)] {
            let (mut d, _) = first();
            assert!(d.picture(&outside(x, y)).is_err(), "{x} {y}");
        }
        // from a picture before the first
        let (mut d, _) = first();
        let far = predicted(|b| {
            b.kind((16, 16), 2);
            b.signed(0);
            b.signed(0);
            b.number(0);
        });
        assert!(d.picture(&far).is_err());
        // the variant of the DS
        let mut other = key_picture(3, &COLOURS);
        other[1] &= !0x40;
        let err = first().0.picture(&other).unwrap_err().to_string();
        assert!(err.contains("DS variant are not supported"), "{err}");
        // cut short
        let whole = key_picture(3, &COLOURS);
        for n in 0..whole.len() - 2 {
            assert!(first().0.picture(&whole[..n]).is_err(), "{n}");
        }
    }

    #[test]
    fn any_bytes_are_a_picture_or_an_error() {
        let mut seed = 0x02F6_E2B1u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let good = key_picture(3, &COLOURS);
        let (mut fine, mut wrong) = (0, 0);
        for round in 0..20_000 {
            let mut b: Vec<u8> = match round % 3 {
                0 => good.clone(),
                _ => (0..40 + next() % 300).map(|_| next() as u8).collect(),
            };
            for _ in 0..next() % 4 {
                let at = next() as usize % b.len();
                b[at] = next() as u8;
            }
            if round % 3 == 1 {
                // a key picture of this variant
                b[1] |= 0xC0;
            }
            let (mut d, _) = first();
            for _ in 0..3 {
                match d.picture(&b) {
                    Ok(_) => fine += 1,
                    Err(_) => wrong += 1,
                }
            }
        }
        assert!(fine > 100 && wrong > 100, "{fine} {wrong}");
    }
}
