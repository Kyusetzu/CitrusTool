//! ETC1 blocks: one 4×4 block of colours in a 64-bit word (the standard ETC1 layout, stored
//! little-endian by the 3DS), and the 4-bit alpha block ETC1A4 puts in front of it. Pixel `i` of
//! a block is column `i / 4`, row `i % 4`.

// pixel math reads as x and y over the block or tile, as the formats describe it
#![allow(clippy::needless_range_loop)]

/// The modifier tables (the second and fourth value are the first's and second's negation).
const TABLES: [[i32; 2]; 8] = [
    [2, 8],
    [5, 17],
    [9, 29],
    [13, 42],
    [18, 60],
    [24, 80],
    [33, 106],
    [47, 183],
];

fn clamp(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn modifier(table: usize, index: u32) -> i32 {
    let [a, b] = TABLES[table];
    [a, b, -a, -b][index as usize]
}

fn expand5(v: u32) -> i32 {
    ((v << 3) | (v >> 2)) as i32
}

fn expand4(v: u32) -> i32 {
    (v * 17) as i32
}

/// The block's 16 colours, `[row][column]`.
pub fn decode_block(word: u64) -> [[[u8; 3]; 4]; 4] {
    let hi = (word >> 32) as u32;
    let lo = word as u32;
    let differential = (hi >> 1) & 1 == 1;
    let flip = hi & 1 == 1;
    let tables = [((hi >> 5) & 7) as usize, ((hi >> 2) & 7) as usize];
    let bases: [[i32; 3]; 2] = if differential {
        let signed = |v: u32| if v & 4 != 0 { v as i32 - 8 } else { v as i32 };
        let first = [(hi >> 27) & 31, (hi >> 19) & 31, (hi >> 11) & 31];
        let delta = [(hi >> 24) & 7, (hi >> 16) & 7, (hi >> 8) & 7];
        let second = [0, 1, 2].map(|c| ((first[c] as i32 + signed(delta[c])) & 31) as u32);
        [first.map(expand5), second.map(expand5)]
    } else {
        [
            [(hi >> 28) & 15, (hi >> 20) & 15, (hi >> 12) & 15].map(expand4),
            [(hi >> 24) & 15, (hi >> 16) & 15, (hi >> 8) & 15].map(expand4),
        ]
    };
    let mut out = [[[0u8; 3]; 4]; 4];
    for x in 0..4 {
        for y in 0..4 {
            let i = x * 4 + y;
            let index = (((lo >> (16 + i)) & 1) << 1) | ((lo >> i) & 1);
            let half = usize::from(if flip { y >= 2 } else { x >= 2 });
            let m = modifier(tables[half], index);
            out[y as usize][x as usize] = bases[half].map(|c| clamp(c + m));
        }
    }
    out
}

/// The 16 alphas of an ETC1A4 alpha block, `[row][column]`.
pub fn decode_alpha(word: u64) -> [[u8; 4]; 4] {
    let mut out = [[0u8; 4]; 4];
    for x in 0..4 {
        for y in 0..4 {
            out[y][x] = ((word >> (4 * (x * 4 + y))) & 15) as u8 * 17;
        }
    }
    out
}

/// The alpha block of 16 alphas, `[row][column]`.
pub fn encode_alpha(alpha: &[[u8; 4]; 4]) -> u64 {
    let mut word = 0u64;
    for x in 0..4 {
        for y in 0..4 {
            let a = (u32::from(alpha[y][x]) * 15 + 127) / 255;
            word |= u64::from(a) << (4 * (x * 4 + y));
        }
    }
    word
}

/// The pixels of one half (flip: rows 0–1 or 2–3; else columns 0–1 or 2–3) as (index, colour).
fn half(block: &[[[u8; 3]; 4]; 4], flip: bool, second: bool) -> Vec<(u32, [i32; 3])> {
    let mut out = Vec::with_capacity(8);
    for x in 0..4u32 {
        for y in 0..4u32 {
            if (if flip { y >= 2 } else { x >= 2 }) == second {
                let c = block[y as usize][x as usize];
                out.push((x * 4 + y, c.map(i32::from)));
            }
        }
    }
    out
}

fn average(pixels: &[(u32, [i32; 3])]) -> [f32; 3] {
    let mut sum = [0f32; 3];
    for (_, c) in pixels {
        for k in 0..3 {
            sum[k] += c[k] as f32;
        }
    }
    sum.map(|s| s / pixels.len() as f32)
}

/// The best table for `pixels` around `base`: (error, table, indices as (pixel, index)).
fn best_table(pixels: &[(u32, [i32; 3])], base: [i32; 3]) -> (i64, usize, Vec<(u32, u32)>) {
    let mut best = (i64::MAX, 0, Vec::new());
    for table in 0..8 {
        let mut error = 0i64;
        let mut indices = Vec::with_capacity(pixels.len());
        for &(i, c) in pixels {
            let (e, index) = (0..4)
                .map(|index| {
                    let m = modifier(table, index);
                    let e: i64 = (0..3)
                        .map(|k| {
                            let d = i64::from(clamp(base[k] + m)) - i64::from(c[k]);
                            d * d
                        })
                        .sum();
                    (e, index)
                })
                .min()
                .unwrap_or((0, 0));
            error += e;
            indices.push((i, index));
        }
        if error < best.0 {
            best = (error, table, indices);
        }
    }
    best
}

/// One half of a block as encoded: (error, table, (pixel, index) pairs, quantised base).
type Half = (i64, usize, Vec<(u32, u32)>, [i32; 3]);

/// The quantised base (`bits` per channel) near `average` that suits `pixels` best: the average
/// itself and up to two steps brighter or darker. (error, table, indices, base)
fn best_base(
    pixels: &[(u32, [i32; 3])],
    average: [f32; 3],
    bits: u32,
    allowed: impl Fn([i32; 3]) -> bool,
) -> Option<Half> {
    let max = (1i32 << bits) - 1;
    let centre = average.map(|v| ((v * max as f32 / 255.0).round() as i32).clamp(0, max));
    let expand = |q: [i32; 3]| {
        q.map(|v| {
            if bits == 5 {
                expand5(v as u32)
            } else {
                expand4(v as u32)
            }
        })
    };
    let mut best: Option<Half> = None;
    for step in -2..=2 {
        let q = centre.map(|v| (v + step).clamp(0, max));
        if !allowed(q) {
            continue;
        }
        let (error, table, indices) = best_table(pixels, expand(q));
        if best.as_ref().is_none_or(|b| error < b.0) {
            best = Some((error, table, indices, q));
        }
    }
    best
}

/// The ETC1 word that comes closest to the block's colours (`[row][column]`): both flips, both
/// colour modes, every table, bases around each half's average.
pub fn encode_block(block: &[[[u8; 3]; 4]; 4]) -> u64 {
    let mut best: (i64, u64) = (i64::MAX, 0);
    for flip in [false, true] {
        let halves = [half(block, flip, false), half(block, flip, true)];
        let averages = [average(&halves[0]), average(&halves[1])];
        for differential in [false, true] {
            let bits = if differential { 5 } else { 4 };
            let Some(a) = best_base(&halves[0], averages[0], bits, |_| true) else {
                continue;
            };
            // the second half of a differential block is a step of -4..3 from the first
            let first = a.3;
            let fits = |q: [i32; 3]| {
                !differential || (0..3).all(|k| (-4..=3).contains(&(q[k] - first[k])))
            };
            let b = match best_base(&halves[1], averages[1], bits, fits) {
                Some(b) => b,
                None if differential => {
                    // the nearest allowed step towards the second half's average
                    let target =
                        averages[1].map(|v| ((v * 31.0 / 255.0).round() as i32).clamp(0, 31));
                    let q = [0, 1, 2].map(|k| first[k] + (target[k] - first[k]).clamp(-4, 3));
                    let (e, t, i) = best_table(&halves[1], q.map(|v| expand5(v as u32)));
                    (e, t, i, q)
                }
                None => continue,
            };
            let error = a.0 + b.0;
            if error >= best.0 {
                continue;
            }
            let mut hi: u32 = ((a.1 as u32) << 5) | ((b.1 as u32) << 2) | u32::from(flip);
            for (k, shift) in [(0, 24), (1, 16), (2, 8)] {
                if differential {
                    let delta = (b.3[k] - a.3[k]) as u32 & 7;
                    hi |= ((a.3[k] as u32) << (shift + 3)) | (delta << shift);
                } else {
                    hi |= ((a.3[k] as u32) << (shift + 4)) | ((b.3[k] as u32) << shift);
                }
            }
            if differential {
                hi |= 2;
            }
            let mut lo = 0u32;
            for (i, index) in a.2.iter().chain(&b.2) {
                lo |= ((index >> 1) << (16 + i)) | ((index & 1) << i);
            }
            best = (error, (u64::from(hi) << 32) | u64::from(lo));
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(f: impl Fn(usize, usize) -> [u8; 3]) -> [[[u8; 3]; 4]; 4] {
        let mut b = [[[0u8; 3]; 4]; 4];
        for (y, row) in b.iter_mut().enumerate() {
            for (x, c) in row.iter_mut().enumerate() {
                *c = f(x, y);
            }
        }
        b
    }

    fn error(a: &[[[u8; 3]; 4]; 4], b: &[[[u8; 3]; 4]; 4]) -> f32 {
        let mut sum = 0f32;
        for y in 0..4 {
            for x in 0..4 {
                for k in 0..3 {
                    sum += (f32::from(a[y][x][k]) - f32::from(b[y][x][k])).abs();
                }
            }
        }
        sum / 48.0
    }

    #[test]
    fn a_flat_block_comes_back_close() {
        for colour in [[0, 0, 0], [255, 255, 255], [200, 40, 90], [17, 128, 230]] {
            let b = block(|_, _| colour);
            let back = decode_block(encode_block(&b));
            assert!(error(&b, &back) <= 4.0, "{colour:?} -> {:?}", back[0][0]);
        }
    }

    #[test]
    fn two_halves_are_kept_apart() {
        // left half red, right half blue: the encoder finds the split
        let b = block(|x, _| if x < 2 { [220, 30, 30] } else { [30, 30, 220] });
        let back = decode_block(encode_block(&b));
        assert!(error(&b, &back) <= 8.0, "{back:?}");
        // the same split in rows needs the flip
        let b = block(|_, y| if y < 2 { [220, 30, 30] } else { [30, 220, 30] });
        assert!(error(&b, &decode_block(encode_block(&b))) <= 8.0);
    }

    #[test]
    fn a_gradient_stays_within_a_small_error() {
        // ETC1 moves all channels of a pixel together: a brightness ramp suits it, a block whose
        // channels run in different directions does not (that limit is the format's)
        let b = block(|x, y| {
            let v = (40 + x * 30 + y * 8) as u8;
            [v, v / 2 + 20, 60]
        });
        let e = error(&b, &decode_block(encode_block(&b)));
        assert!(e < 8.0, "{e}");
        // a grey ramp is what the modifiers are made for
        let grey = block(|x, y| {
            let v = (60 + x * 20 + y * 6) as u8;
            [v, v, v]
        });
        let e = error(&grey, &decode_block(encode_block(&grey)));
        assert!(e < 4.0, "{e}");
    }

    #[test]
    fn alpha_round_trips_in_sixteen_steps() {
        let mut a = [[0u8; 4]; 4];
        for y in 0..4 {
            for x in 0..4 {
                a[y][x] = ((x * 4 + y) * 17) as u8;
            }
        }
        assert_eq!(decode_alpha(encode_alpha(&a)), a);
        // pixel index x*4+y: column 1, row 0 is nibble 4
        assert_eq!(encode_alpha(&a) >> 16 & 15, 4);
    }
}
