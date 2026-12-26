//! IMA-ADPCM as some streams store it: no frame headers and no block states, the channels in turn
//! every 0x200 bytes, the low nibble first, from silence. A loop starts at a turn.

/// The bytes of one channel before the next one's.
const TURN: usize = 0x200;
/// The samples of one turn: the games' loops all start on a multiple of these.
pub const TURN_SAMPLES: usize = 2 * TURN;

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const MOVES: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// The bytes `samples` samples of `channels` channels take; `None` past what a file can hold.
pub fn bytes_for(samples: usize, channels: usize) -> Option<usize> {
    samples.div_ceil(2).checked_mul(channels)
}

/// A decoder: the last sample and the place in the table of steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) sample: i32,
    pub(crate) step: usize,
}

impl State {
    /// As the files keep it: the sample, then twice the place in the table.
    pub(crate) fn word(self) -> u32 {
        u32::from(self.sample as i16 as u16) | (2 * self.step as u32) << 16
    }

    pub(crate) fn next(&mut self, nibble: u8) -> i16 {
        let step = (2 * i32::from(nibble & 7) + 1) * STEPS[self.step];
        // signed before the shift, so a step down rounds away from zero
        let step = if nibble & 8 != 0 { -step } else { step };
        self.moved(nibble, step >> 3)
    }

    /// [`State::next`] with the parts of the step rounded one by one, as videos have it.
    pub(crate) fn next_added(&mut self, nibble: u8) -> i16 {
        let step = STEPS[self.step];
        let part = |bit: u8, down: i32| if nibble & bit != 0 { step >> down } else { 0 };
        let by = (step >> 3) + part(4, 0) + part(2, 1) + part(1, 2);
        self.moved(nibble, if nibble & 8 != 0 { -by } else { by })
    }

    fn moved(&mut self, nibble: u8, by: i32) -> i16 {
        let size = nibble & 7;
        self.sample = (self.sample + by).clamp(-0x8000, 0x7FFF);
        let at = self.step as i32 + MOVES[size as usize];
        self.step = at.clamp(0, STEPS.len() as i32 - 1) as usize;
        self.sample as i16
    }
}

/// Decodes up to `samples` samples of each channel and tells `each` of them: the channel, the
/// sample and the state it left. What `data` lacks is left out.
fn run(data: &[u8], channels: usize, samples: usize, mut each: impl FnMut(usize, i16, State)) {
    let mut left = bytes_for(samples, channels)
        .unwrap_or(usize::MAX)
        .min(data.len());
    let mut states = vec![State::default(); channels];
    let (mut at, mut done) = (0, 0);
    while channels > 0 && left >= channels {
        // the last turn is shorter, the same for each channel
        let turn = TURN.min(left / channels);
        let count = (2 * turn).min(samples - done);
        for (c, state) in states.iter_mut().enumerate() {
            let bytes = &data[at..at + turn];
            for i in 0..count {
                let nibble = bytes[i / 2] >> (4 * (i % 2)) & 15;
                let sample = state.next(nibble);
                each(c, sample, *state);
            }
            at += turn;
        }
        done += count;
        left -= turn * channels;
    }
}

/// `samples` samples of each of `channels` channels from `data`; what `data` lacks is left out.
pub fn decode(data: &[u8], channels: usize, samples: usize) -> Vec<Vec<i16>> {
    let mut out: Vec<Vec<i16>> = vec![Vec::new(); channels];
    run(data, channels, samples, |c, sample, _| out[c].push(sample));
    out
}

/// Every channel's state in front of the samples `at` (in ascending order).
pub(crate) fn states(data: &[u8], channels: usize, at: &[usize]) -> Vec<Vec<State>> {
    let mut out = vec![vec![State::default(); channels]; at.len()];
    let mut done = vec![0; channels];
    run(
        data,
        channels,
        at.last().copied().unwrap_or(0),
        |c, _, state| {
            done[c] += 1;
            if let Ok(k) = at.binary_search(&done[c]) {
                out[k][c] = state;
            }
        },
    );
    out
}

/// `pcm` (channels of one length) coded: each nibble the one that comes closest, so audio that
/// was decoded from this codec gives its own bytes again.
pub fn encode(pcm: &[Vec<i16>]) -> Vec<u8> {
    let coded: Vec<Vec<u8>> = pcm
        .iter()
        .map(|channel| {
            let mut state = State::default();
            let mut nibble = |want: i16| {
                let (_, best, next) = (0..16)
                    .map(|n| {
                        let mut s = state;
                        let got = s.next(n);
                        ((i32::from(got) - i32::from(want)).abs(), n, s)
                    })
                    .min_by_key(|&(far, _, _)| far)
                    .expect("sixteen nibbles");
                state = next;
                best
            };
            channel
                .chunks(2)
                // half a byte is left behind an odd count
                .map(|p| nibble(p[0]) | p.get(1).map_or(0, |&v| nibble(v)) << 4)
                .collect()
        })
        .collect();
    let len = coded.first().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(len * coded.len());
    for at in (0..len).step_by(TURN) {
        for c in &coded {
            out.extend_from_slice(&c[at..len.min(at + TURN)]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tone;

    #[test]
    fn a_step_down_rounds_away_from_zero() {
        let mut s = State::default();
        // 1 x 7 / 8 up is 0, down is -1
        assert_eq!(s.next(0), 0);
        assert_eq!(s.next(8), -1);
        assert_eq!(s.next(7), 12, "15 x 7 / 8 = 13");
        assert_eq!(s.step, 8);
    }

    #[test]
    fn channels_take_turns_and_the_last_turn_is_shorter() {
        let l = tone(3001, 22_050, 440.0, 9_000.0);
        let r = tone(3001, 22_050, 700.0, 5_000.0);
        let data = encode(&[l.clone(), r.clone()]);
        assert_eq!(Some(data.len()), bytes_for(3001, 2));
        let back = decode(&data, 2, 3001);
        for (a, b) in [(&l, &back[0]), (&r, &back[1])] {
            assert_eq!(b.len(), 3001);
            // past the first samples, which climb from silence
            let far = (100..3001).map(|i| (i32::from(a[i]) - i32::from(b[i])).abs());
            assert!(far.max().unwrap() < 700);
        }
    }

    /// What was coded once codes to the same bytes again, from the first state to the last.
    #[test]
    fn decoded_audio_encodes_to_the_same_bytes() {
        let l = tone(5001, 22_050, 440.0, 30_000.0);
        let r = tone(5001, 22_050, 1700.0, 12_000.0);
        let data = encode(&[l, r]);
        let back = decode(&data, 2, 5001);
        assert_eq!(encode(&back), data);
        // the state at a sample: what the next nibble starts from
        let at = states(&data, 2, &[0, 1024, 5001]);
        assert_eq!(at[0], [State::default(); 2]);
        for (k, n) in [(1, 1024), (2, 5001)] {
            for (s, pcm) in at[k].iter().zip(&back) {
                assert_eq!(s.sample as i16, pcm[n - 1]);
            }
        }
        assert_eq!(
            State {
                sample: -2,
                step: 5
            }
            .word(),
            0x000A_FFFE
        );
    }

    #[test]
    fn short_data_gives_what_it_holds() {
        assert_eq!(decode(&[0; 10], 2, 1000)[1].len(), 10);
        assert_eq!(decode(&[0; 1], 2, 1000), [vec![], vec![]]);
        assert!(decode(&[0; 10], 0, 5).is_empty());
        assert_eq!(bytes_for(usize::MAX, 8), None);
    }
}
