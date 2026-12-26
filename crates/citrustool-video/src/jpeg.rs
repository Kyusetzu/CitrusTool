//! A JPEG encoder for the pictures of an AVI: baseline, colours in half size, the tables of the
//! standard's annex K.

use crate::picture::Picture;

#[rustfmt::skip]
const LIGHT: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
#[rustfmt::skip]
const COLOUR: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// A Huffman table: how many codes have 1 to 16 bits, and what they stand for.
struct Spec {
    counts: [u8; 16],
    values: &'static [u8],
}

const STEPS: Spec = Spec {
    counts: [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    values: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};
const COLOUR_STEPS: Spec = Spec {
    counts: [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
    values: STEPS.values,
};
#[rustfmt::skip]
const WAVES: Spec = Spec {
    counts: [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D],
    values: &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61,
        0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52,
        0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25,
        0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45,
        0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64,
        0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83,
        0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99,
        0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6,
        0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3,
        0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8,
        0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
    ],
};
#[rustfmt::skip]
const COLOUR_WAVES: Spec = Spec {
    counts: [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
    values: &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61,
        0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33,
        0x52, 0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18,
        0x19, 0x1A, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44,
        0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63,
        0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A,
        0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
        0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4,
        0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA,
        0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7,
        0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
    ],
};

impl Spec {
    /// The code and its bits for each value.
    fn codes(&self) -> [(u16, u8); 256] {
        let mut out = [(0, 0); 256];
        let (mut code, mut values) = (0u16, self.values.iter());
        for (n, &count) in self.counts.iter().enumerate() {
            for v in values.by_ref().take(count.into()) {
                out[usize::from(*v)] = (code, n as u8 + 1);
                code += 1;
            }
            code <<= 1;
        }
        out
    }
}

/// The order coefficients are stored in, as the place of each in its block.
fn zigzag() -> [usize; 64] {
    let mut order: [usize; 64] = std::array::from_fn(|i| i);
    order.sort_by_key(|i| {
        let (y, x) = (i / 8, i % 8);
        let slant = x + y;
        (slant, if slant % 2 == 1 { y } else { x })
    });
    order
}

/// Writes pictures of one quality.
pub struct Encoder {
    /// The steps of brightness and colours, by place in the block.
    steps: [[u8; 64]; 2],
    order: [usize; 64],
    /// For the first coefficient and the others, of brightness and colours.
    codes: [[[(u16, u8); 256]; 2]; 2],
    /// The cosine transform, rows of a wave each.
    waves: [[f32; 8]; 8],
}

struct Bits {
    out: Vec<u8>,
    kept: u32,
    count: u32,
}

impl Bits {
    fn put(&mut self, code: u32, bits: u32) {
        self.kept = self.kept << bits | code;
        self.count += bits;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.kept >> self.count) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
        }
        self.kept &= (1 << self.count) - 1;
    }

    /// A number: how many bits it has goes into the code before it.
    fn number(&mut self, codes: &[(u16, u8); 256], zeros: u8, v: i32) {
        let bits = 32 - v.unsigned_abs().leading_zeros();
        let (code, n) = codes[usize::from(zeros) << 4 | bits as usize];
        self.put(code.into(), n.into());
        if bits > 0 {
            let v = if v < 0 { v - 1 } else { v };
            self.put(v as u32 & ((1 << bits) - 1), bits);
        }
    }
}

impl Encoder {
    /// An encoder for `quality` from 1 to 100, by the scale every program uses.
    pub fn new(quality: u32) -> Encoder {
        let quality = quality.clamp(1, 100);
        let scale = if quality < 50 {
            5000 / quality
        } else {
            200 - 2 * quality
        };
        let scaled =
            |t: [u8; 64]| t.map(|v| ((u32::from(v) * scale + 50) / 100).clamp(1, 255) as u8);
        Encoder {
            steps: [scaled(LIGHT), scaled(COLOUR)],
            order: zigzag(),
            codes: [
                [STEPS.codes(), COLOUR_STEPS.codes()],
                [WAVES.codes(), COLOUR_WAVES.codes()],
            ],
            waves: std::array::from_fn(|u| {
                std::array::from_fn(|x| {
                    let first = if u == 0 { 0.5f32.sqrt() } else { 1.0 };
                    let angle = (2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0;
                    first * angle.cos() / 2.0
                })
            }),
        }
    }

    pub fn encode(&self, picture: &Picture) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        let mut part = |kind: u8, body: &[u8]| {
            out.extend([0xFF, kind]);
            out.extend((body.len() as u16 + 2).to_be_bytes());
            out.extend(body);
        };
        part(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        for (i, steps) in self.steps.iter().enumerate() {
            let mut body = vec![i as u8];
            body.extend(self.order.map(|at| steps[at]));
            part(0xDB, &body);
        }
        let ([ha, hb], [wa, wb]) = (
            (picture.height as u16).to_be_bytes(),
            (picture.width as u16).to_be_bytes(),
        );
        #[rustfmt::skip]
        part(0xC0, &[8, ha, hb, wa, wb, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        for (id, spec) in [
            (0x00, STEPS),
            (0x10, WAVES),
            (0x01, COLOUR_STEPS),
            (0x11, COLOUR_WAVES),
        ] {
            let mut body = vec![id];
            body.extend(spec.counts);
            body.extend(spec.values);
            part(0xC4, &body);
        }
        part(0xDA, &[3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
        let planes = picture.full_range();
        let mut bits = Bits {
            out,
            kept: 0,
            count: 0,
        };
        let mut last = [0; 3];
        for y in (0..picture.height).step_by(16) {
            for x in (0..picture.width).step_by(16) {
                let half = picture.width / 2;
                for (dy, dx) in [(0, 0), (0, 8), (8, 0), (8, 8)] {
                    let block = block(&planes[0], picture.width, x + dx, y + dy);
                    self.block(&mut bits, &block, 0, &mut last[0]);
                }
                for c in [1, 2] {
                    let block = block(&planes[c], half, x / 2, y / 2);
                    self.block(&mut bits, &block, 1, &mut last[c]);
                }
            }
        }
        // the last byte is filled with ones
        bits.put(0x7F, 7);
        bits.out.extend([0xFF, 0xD9]);
        bits.out
    }

    fn block(&self, bits: &mut Bits, pixels: &[[f32; 8]; 8], kind: usize, last: &mut i32) {
        let mut half = [[0f32; 8]; 8];
        for (to, row) in half.iter_mut().zip(pixels) {
            for (to, wave) in to.iter_mut().zip(&self.waves) {
                *to = row.iter().zip(wave).map(|(p, w)| p * w).sum();
            }
        }
        let value = |at: usize| {
            let (v, u) = (at / 8, at % 8);
            let sum: f32 = (0..8).map(|y| half[y][u] * self.waves[v][y]).sum();
            let v = (sum / f32::from(self.steps[kind][at])).round() as i32;
            v.clamp(-1023, 1023)
        };
        let first = value(0);
        bits.number(&self.codes[0][kind], 0, first - *last);
        *last = first;
        let codes = &self.codes[1][kind];
        let mut zeros = 0;
        for &at in &self.order[1..] {
            let v = value(at);
            if v == 0 {
                zeros += 1;
                continue;
            }
            while zeros > 15 {
                bits.put(codes[0xF0].0.into(), codes[0xF0].1.into());
                zeros -= 16;
            }
            bits.number(codes, zeros, v);
            zeros = 0;
        }
        if zeros > 0 {
            bits.put(codes[0].0.into(), codes[0].1.into());
        }
    }
}

/// The pixels of a block around 0; beyond the picture its last row and column go on.
fn block(plane: &[u8], width: usize, x: usize, y: usize) -> [[f32; 8]; 8] {
    let height = plane.len() / width;
    std::array::from_fn(|dy| {
        let row = (y + dy).min(height - 1) * width;
        std::array::from_fn(|dx| f32::from(plane[row + (x + dx).min(width - 1)]) - 128.0)
    })
}
