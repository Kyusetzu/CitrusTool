//! FastAudio: the speech-like codec in the sound of some MOFLEX videos. 40 bytes hold 256 samples:
//! eight coefficients of a lattice filter, and four groups of 21 pulses that drive it, each with
//! a loudness and a place. The filter goes on from block to block.

/// Bytes of a block of one channel.
pub const BLOCK: usize = 40;
/// Samples it holds.
pub const SAMPLES: usize = 256;

/// The filter's coefficients in 1/32768, for the first two stages; the next two use a part of
/// them from [`THIRD`] and [`FOURTH`] on.
#[rustfmt::skip]
const FIRST: [i16; 64] = [
    -32665, -32460, -32256, -32051, -31846, -31641, -31436, -31232, -30719, -29901, -29081,
    -28261, -27443, -26623, -25805, -24985, -24165, -23347, -22527, -21300, -19660, -18024,
    -16384, -14744, -13108, -11468, -9832, -8192, -6552, -4916, -3276, -1640, 0, 1640, 3276, 4916,
    6552, 8192, 9832, 11468, 13108, 14744, 16384, 18024, 19660, 21300, 22527, 23347, 24167, 24985,
    25805, 26623, 27443, 28261, 29081, 29901, 30719, 31232, 31436, 31641, 31846, 32051, 32256,
    32460,
];
const THIRD: usize = 12;
const FOURTH: usize = 21;
#[rustfmt::skip]
const FIFTH: [i16; 16] = [
    -19664, -17260, -14860, -12456, -10052, -7648, -5248, -2844, -440, 1960, 4364, 6768, 9172,
    11572, 13976, 16380,
];
#[rustfmt::skip]
const SIXTH: [i16; 16] = [
    -9832, -7644, -5460, -3276, -1092, 1092, 3276, 5460, 7644, 9832, 12016, 14200, 16384, 18568,
    20752, 22527,
];
const SEVENTH: [i16; 8] = [-13108, -9176, -5244, -1312, 2620, 6552, 10484, 14412];
const EIGHTH: [i16; 8] = [-6556, -2844, 872, 4584, 8296, 12012, 15724, 19436];

/// How much of the last sample goes into the next, in 1/32768.
const DEEPEN: i32 = 28180;

/// The height of pulse `p` (0 to 7: far below 0 to far above) at loudness `gain` (0 to 63).
fn pulse(gain: usize, p: usize) -> i32 {
    let step = match gain {
        0..16 => (gain as i32 + 1) * 4,
        _ => ((gain as i32 & 7) + 9) << ((gain >> 3) + 1),
    };
    let height = (2 * p as i32 - 7) * step;
    // the loudest are a little less than their steps say
    let less = !(2..6).contains(&p) && (gain >= 56 || gain >= 48 && height < 0);
    height - if less { height.signum() } else { 0 }
}

/// A product of two numbers in 1/32768, rounded.
fn times(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b) + 0x4000) >> 15) as i32
}

/// The state of a channel between its blocks.
#[derive(Debug, Clone, Default)]
pub struct Decoder {
    filter: [i32; 9],
    last: i32,
}

impl Decoder {
    /// Decodes a block onto `out`.
    pub fn block(&mut self, b: &[u8; BLOCK], out: &mut Vec<i16>) {
        let word =
            |i: usize| u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]);
        let bits = |w: u32, at: u32, n: u32| (w >> at & ((1 << n) - 1)) as usize;
        let (a, x) = (word(0), word(1));
        let groups: [(u32, u32); 4] = std::array::from_fn(|g| (word(2 + 2 * g), word(3 + 2 * g)));
        // a bit left over in each group names the sixth coefficient
        let sixth = groups.iter().fold(0, |n, g| n << 1 | bits(g.1, 0, 1));
        let k = [
            FIRST[bits(a, 26, 6)],
            FIRST[bits(a, 20, 6)],
            FIRST[THIRD + bits(a, 15, 5)],
            FIRST[FOURTH + bits(a, 10, 5)],
            FIFTH[bits(a, 6, 4)],
            SIXTH[sixth],
            SEVENTH[bits(a, 3, 3)],
            EIGHTH[bits(a, 0, 3)],
        ];
        for (g, &(u, v)) in groups.iter().enumerate() {
            let g = g as u32;
            let (gain, place) = (bits(x, 8 + 6 * g, 6), bits(x, 2 * g, 2));
            let mut drive = [0i32; SAMPLES / 4];
            for i in 0..21usize {
                let p = match i {
                    0..10 => bits(u, 29 - 3 * i as u32, 3),
                    10..20 => bits(v, 59 - 3 * i as u32, 3),
                    _ => bits(u, 0, 2) << 1 | bits(v, 1, 1),
                };
                drive[place + 3 * i] = pulse(gain, p);
            }
            for mut s in drive {
                let f = &mut self.filter;
                for j in (0..8).rev() {
                    let c = i32::from(k[j]);
                    s = s.saturating_sub(times(c, f[j]));
                    f[j + 1] = f[j].saturating_add(times(c, s));
                }
                f[0] = s;
                self.last = s.saturating_add(times(self.last, DEEPEN));
                let twice = self.last.saturating_mul(2);
                out.push(twice.clamp(i16::MIN.into(), i16::MAX.into()) as i16);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pulses_have_the_heights_of_the_codec() {
        let row = |gain| std::array::from_fn::<i32, 8, _>(|p| pulse(gain, p));
        assert_eq!(row(0), [-28, -20, -12, -4, 4, 12, 20, 28]);
        assert_eq!(row(20), [-728, -520, -312, -104, 104, 312, 520, 728]);
        assert_eq!(
            row(48),
            [-8063, -5759, -3456, -1152, 1152, 3456, 5760, 8064]
        );
        assert_eq!(
            row(63),
            [-28671, -20479, -12288, -4096, 4096, 12288, 20479, 28671]
        );
    }

    #[test]
    fn a_block_without_a_filter_gives_its_pulses() {
        // the coefficients nearest to none, one loud pulse at the third sample of each group
        let a = 32u32 << 26 | 32 << 20 | 20 << 15 | 11 << 10 | 8 << 6 | 3 << 3 | 2;
        let mut b = [0u8; BLOCK];
        b[..4].copy_from_slice(&a.to_le_bytes());
        let mut d = Decoder::default();
        let mut out = Vec::new();
        d.block(&b, &mut out);
        assert_eq!(out.len(), SAMPLES);
        // pulses of -28 at 0, 3, 6 and so on; between them what is left of them fades
        assert!(
            out[0] <= -50 && out[1] < 0 && out[2] > out[1],
            "{:?}",
            &out[..6]
        );
        // damaged or not, any block is some sound
        for fill in [0xFF, 0x55, 0xAA] {
            for _ in 0..50 {
                d.block(&[fill; BLOCK], &mut out);
            }
        }
    }
}
