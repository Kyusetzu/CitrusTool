//! The streams of Mario Golf: World Tour: a CSTM with a checksum in front of its head and more
//! words among its samples. Two kinds, both without the SEEK block their head still names:
//!
//! - DSP-ADPCM: the head and the DATA block's first 8 bytes, then the rest of that block in
//!   pieces of 0x1E00 and then 0x2000 bytes, each followed by its checksum. The pieces count the
//!   block's own 0x18 bytes of lead as samples, so the last 24 bytes of the samples are missing.
//! - IMA-ADPCM (the songs, see [`crate::ima`]): the head, then the samples in pieces of 0x3C00 and
//!   then 0x4000 bytes, each followed by the decoder's state in every channel.
//!
//! [`plain`] makes an ordinary stream of one, [`wrapped`] the game's file of an ordinary stream.

use std::borrow::Cow;

use crate::AudioError;
use crate::bin::Reader;
use crate::{cstm, ima};

const WHAT: &str = "Mario Golf stream";
/// The bytes of the DATA block that belong to the head: its magic and size.
const DATA_HEAD: usize = 8;
/// Where a stream's head says how long the file is.
const FILE_LEN: usize = 0xC;

/// CRC-32 as most tools know it (polynomial 0x04C11DB7), but not mirrored and from 0.
const TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            c = if c >> 31 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn checksum(b: &[u8]) -> u32 {
    !b.iter().fold(0, |c, &v| {
        (c << 8) ^ TABLE[usize::from((c >> 24) as u8 ^ v)]
    })
}

/// Whether `head`, a file's first bytes (10 are enough), is one of these streams.
pub fn is(head: &[u8]) -> bool {
    head.get(4..10) == Some(b"CSTM\xFF\xFE") && !head.starts_with(b"CSTM")
}

/// The lengths of the pieces `len` bytes are stored in: `first`, then `then`, then what is left.
fn pieces(len: usize, first: usize, then: usize) -> impl Iterator<Item = usize> {
    let mut left = len;
    let mut size = first;
    std::iter::from_fn(move || {
        let now = size.min(left);
        left -= now;
        size = then;
        (now > 0).then_some(now)
    })
}

/// The stream info's numbers that say how long the samples are.
struct Sizes {
    channels: usize,
    samples: usize,
    blocks: usize,
    block_size: usize,
    song: bool,
    last_size: usize,
    last_padded: usize,
}

impl Sizes {
    fn of(r: &Reader, si: usize) -> Result<Sizes, AudioError> {
        let block_size = r.usize(si + 0x14)?;
        Ok(Sizes {
            channels: usize::from(r.u8(si + 2)?),
            samples: r.usize(si + 0xC)?,
            blocks: r.usize(si + 0x10)?,
            block_size,
            song: block_size > 0 && block_size.checked_mul(2) == Some(r.usize(si + 0x18)?),
            last_size: r.usize(si + 0x1C)?,
            last_padded: r.usize(si + 0x24)?,
        })
    }

    /// The bytes of a DSP-ADPCM stream's samples, without what pads the last block.
    fn stored(&self) -> Option<usize> {
        let whole = (self.blocks.checked_sub(1)?)
            .checked_mul(self.block_size)?
            .checked_mul(self.channels)?;
        let padded = self
            .last_padded
            .checked_mul(self.channels.checked_sub(1)?)?;
        whole.checked_add(padded)?.checked_add(self.last_size)
    }
}

/// `b` as an ordinary stream: one of these without its checksums or states, with an empty SEEK
/// block (its entries are not in the file) and silence for the bytes the file lacks; any other
/// file as it is.
pub fn plain(b: &[u8]) -> Result<Cow<'_, [u8]>, AudioError> {
    if !is(b) {
        return Ok(Cow::Borrowed(b));
    }
    let b = &b[4..];
    let r = Reader::new(WHAT, b);
    let head = cstm::head(b)?;
    let sizes = Sizes::of(&r, head.stream_info)?;
    let cut = || r.bad("not as long as its head says");
    let info_end = head.info.0 + head.info.1;
    let mut rest;
    let mut out;
    let (len, first, then, word) = if sizes.song {
        rest = &b[info_end..];
        out = b[..info_end].to_vec();
        let len = ima::bytes_for(sizes.samples, sizes.channels).ok_or_else(cut)?;
        (len, 0x3C00, 0x4000, 4 * sizes.channels)
    } else {
        let at = info_end + DATA_HEAD;
        if r.get::<4>(info_end)? != *b"DATA" {
            return Err(r.bad("no samples behind its INFO block"));
        }
        let size = r.usize(info_end + 4)?;
        let len = sizes.stored().ok_or_else(cut)?;
        // what the file lacks: the block's lead, and the padding behind its samples
        if len == 0
            || len > b.len()
            || head.seek.1 > b.len()
            || !(DATA_HEAD + len..=DATA_HEAD + len + 0x40).contains(&size)
        {
            return Err(cut());
        }
        rest = b.get(at..).ok_or_else(cut)?;
        out = b[..info_end].to_vec();
        out.extend(cstm::block(b"SEEK", 8, &[]));
        out.resize(info_end + head.seek.1.max(0x20), 0);
        let seek = (out.len() - info_end) as u32;
        out[info_end + 4..info_end + 8].copy_from_slice(&seek.to_le_bytes());
        // the file's length: the game's files count what they hold, without the SEEK block
        let whole = r.u32(FILE_LEN)?.wrapping_add(seek);
        out[FILE_LEN..FILE_LEN + 4].copy_from_slice(&whole.to_le_bytes());
        out.extend_from_slice(&b[info_end..at]);
        out.reserve(size);
        (len, 0x1E00, 0x2000, 4)
    };
    let end = out.len();
    for piece in pieces(len, first, then) {
        out.extend_from_slice(rest.get(..piece).ok_or_else(cut)?);
        rest = rest.get(piece + word..).ok_or_else(cut)?;
    }
    if !rest.is_empty() {
        return Err(cut());
    }
    if !sizes.song {
        out.resize(end - DATA_HEAD + r.usize(info_end + 4)?, 0);
    }
    Ok(Cow::Owned(out))
}

/// The samples the bytes hold that a short sound lacks at its end: 24 bytes, up to three frames.
const LACKING: usize = 42;

/// Makes new audio for a short sound lose nothing with its last bytes: silence follows a sound
/// that plays once, and a loop from `loop_start` whose last block has no room for its own first
/// samples behind it plays that little faster (at most 42 samples of at least 14,294).
pub(crate) fn make_room(pcm: &mut [Vec<i16>], loop_start: Option<usize>, block_samples: usize) {
    let len = pcm[0].len();
    let Some(start) = loop_start else {
        let end = len.saturating_sub(LACKING);
        if pcm.iter().any(|c| c[end..].iter().any(|&s| s != 0)) {
            for c in pcm {
                c.resize(len + LACKING, 0);
            }
        }
        return;
    };
    let last = (len - 1) % block_samples + 1;
    let over = LACKING.saturating_sub(block_samples - last);
    let was = len - start;
    if over == 0 || was <= over {
        return;
    }
    let now = was - over;
    for c in pcm {
        let looped = &c[start..];
        let faster: Vec<i16> = (0..now)
            .map(|i| {
                let at = i as f64 * was as f64 / now as f64;
                let (k, part) = (at as usize, at.fract());
                let [a, b] = [looped[k], looped[(k + 1) % was]].map(f64::from);
                (a + (b - a) * part).round() as i16
            })
            .collect();
        c.truncate(start);
        c.extend(faster);
    }
}

/// The game's form of an ordinary stream: what [`plain`] reads.
pub fn wrapped(b: &[u8]) -> Result<Vec<u8>, AudioError> {
    let l = cstm::layout(b)?;
    let r = Reader::new(WHAT, b);
    let sizes = Sizes::of(&r, l.stream_info)?;
    let info_end = l.info.0 + l.info.1;
    let mut out = vec![0; 4];
    out.extend_from_slice(&b[..info_end]);
    if sizes.song {
        let samples = l.stream.samples as usize;
        let channels = l.stream.channels;
        let len = ima::bytes_for(samples, channels).expect("checked in layout");
        let mut rest = &b[l.data..l.data + len];
        let mut at = 0;
        let ends: Vec<usize> = pieces(len, 0x3C00, 0x4000)
            .map(|p| {
                at += p;
                (2 * at / channels).min(samples)
            })
            .collect();
        let states = ima::states(rest, channels, &ends);
        out[..4].copy_from_slice(&checksum(&b[..info_end]).to_le_bytes());
        for (piece, states) in pieces(len, 0x3C00, 0x4000).zip(states) {
            let (now, later) = rest.split_at(piece);
            out.extend_from_slice(now);
            for s in states {
                out.extend_from_slice(&s.word().to_le_bytes());
            }
            rest = later;
        }
        return Ok(out);
    }
    let block = l.data - cstm::DATA_PAYLOAD;
    out.extend_from_slice(&b[block..block + DATA_HEAD]);
    let len = r.u32(FILE_LEN)?.wrapping_sub((block - info_end) as u32);
    out[4 + FILE_LEN..8 + FILE_LEN].copy_from_slice(&len.to_le_bytes());
    let sum = checksum(&out[4..]);
    out[..4].copy_from_slice(&sum.to_le_bytes());
    let len = sizes.stored().expect("checked in layout");
    let mut rest = &b[block + DATA_HEAD..block + DATA_HEAD + len];
    for piece in pieces(len, 0x1E00, 0x2000) {
        let (now, later) = rest.split_at(piece);
        out.extend_from_slice(now);
        out.extend_from_slice(&checksum(now).to_le_bytes());
        rest = later;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{cstm_bytes, cstm_ima_bytes, tone};

    /// The game's form of `b`, built here from the rules alone.
    fn golf_dsp(b: &[u8]) -> Vec<u8> {
        let info = 0x40 + u32::from_le_bytes(b[0x1C..0x20].try_into().unwrap()) as usize;
        let seek = u32::from_le_bytes(b[0x28..0x2C].try_into().unwrap()) as usize;
        let data = info + seek;
        // the length of the file is that without its SEEK block
        let mut b = b.to_vec();
        let len = b.len() - seek;
        b[0xC..0x10].copy_from_slice(&(len as u32).to_le_bytes());
        let mut out = checksum(&[&b[..info], &b[data..data + 8]].concat())
            .to_le_bytes()
            .to_vec();
        out.extend_from_slice(&b[..info]);
        out.extend_from_slice(&b[data..data + 8]);
        // as many bytes as samples take, counted from behind the block's size
        let si = 0x60;
        let at = |i: usize| u32::from_le_bytes(b[si + i..si + i + 4].try_into().unwrap()) as usize;
        let samples = (at(0x10) - 1) * at(0x14) + at(0x1C);
        let mut rest = &b[data + 8..data + 8 + samples];
        let mut piece = 0x1E00;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(piece.min(rest.len()));
            out.extend_from_slice(now);
            out.extend_from_slice(&checksum(now).to_le_bytes());
            rest = later;
            piece = 0x2000;
        }
        out
    }

    /// The published check value of this CRC-32 (without a length behind the data).
    #[test]
    fn the_checksum_is_the_plain_crc_32_not_mirrored() {
        assert_eq!(checksum(b"123456789"), 0x765E_7680);
        assert_eq!(checksum(b""), !0);
    }

    #[test]
    fn a_short_stream_reads_and_goes_back_byte_for_byte() {
        // one piece, a piece that ends right at a border, several pieces
        for len in [900, 13_398, 13_440, 18_001] {
            let pcm = tone(len, 22_050, 440.0, 9_000.0);
            let ordinary = cstm_bytes(std::slice::from_ref(&pcm), 22_050, None, None);
            let golf = golf_dsp(&ordinary);
            assert!(is(&golf) && !is(&ordinary) && !is(&golf[..9]));
            let back = plain(&golf).unwrap();
            assert_eq!(wrapped(&back).unwrap(), golf, "{len}");
            // all but the last 24 bytes, which the game's file lacks
            let (s, want) = cstm::decode(&ordinary).unwrap();
            let (t, got) = cstm::decode(&golf).unwrap();
            assert_eq!((t.samples, t.codec, t.rate), (s.samples, 2, 22_050));
            let sure = (crate::dsp::bytes_needed(len) - 24) / 8 * 14;
            assert_eq!(want[0][..sure], got[0][..sure]);
            assert_eq!(cstm::read(&golf).unwrap(), t);
        }
    }

    #[test]
    fn a_short_stream_takes_new_audio_of_another_length() {
        let old = tone(9_000, 22_050, 440.0, 9_000.0);
        let new = tone(17_000, 22_050, 700.0, 9_000.0);
        let golf = golf_dsp(&cstm_bytes(&[old], 22_050, None, None));
        let out = cstm::write(&golf, std::slice::from_ref(&new), Some(14_336)).unwrap();
        assert!(is(&out));
        // what an ordinary stream would hold, in the game's form
        let ordinary = cstm::write(&plain(&golf).unwrap(), &[new], Some(14_336)).unwrap();
        assert_eq!(golf_dsp(&ordinary), out);
        let (s, pcm) = cstm::decode(&out).unwrap();
        assert_eq!((s.samples, s.loop_start, s.looping), (17_000, 14_336, true));
        assert_eq!(pcm[0].len(), 17_000);
    }

    /// The file lacks its last 24 bytes: nothing of the new audio may lie there.
    #[test]
    fn new_audio_of_a_short_stream_is_heard_to_its_end() {
        let golf = golf_dsp(&cstm_bytes(
            &[tone(9_000, 22_050, 440.0, 9_000.0)],
            22_050,
            None,
            None,
        ));
        let near = |a: &[i16], b: &[i16]| {
            a.iter()
                .zip(b)
                .all(|(x, y)| (i32::from(*x) - i32::from(*y)).abs() < 1_500)
        };
        for len in [2, 40, 900, 14_330, 14_336, 14_340] {
            let new = tone(len, 22_050, 700.0, 9_000.0);
            let out = cstm::write(&golf, std::slice::from_ref(&new), None).unwrap();
            let (s, pcm) = cstm::decode(&out).unwrap();
            assert_eq!(s.samples as usize, len + LACKING);
            assert!(near(&pcm[0], &new), "{len}");
            // silence at the end already: as long as it is
            let mut quiet = new.clone();
            quiet.resize(len + LACKING, 0);
            let again = cstm::write(&golf, &[quiet], None).unwrap();
            assert_eq!(again, out);
        }
        // a loop that ends on a block or just before: a little shorter, and whole to its end
        for (len, short) in [(28_672, 42), (28_660, 30), (28_631, 1), (28_630, 0)] {
            let new = tone(len, 22_050, 700.0, 9_000.0);
            let out = cstm::write(&golf, std::slice::from_ref(&new), Some(14_336)).unwrap();
            let (s, pcm) = cstm::decode(&out).unwrap();
            assert_eq!(
                (s.loop_start, s.samples as usize),
                (14_336, len - short),
                "{len}"
            );
            assert!(near(&pcm[0][..14_336], &new));
            let end = pcm[0].len();
            assert!(near(&pcm[0][end - 8..], &new[len - 8..]), "{len}");
        }
    }

    /// The states behind each piece, and the song in the words of [`crate::ima`].
    #[test]
    fn a_song_reads_and_goes_back_byte_for_byte() {
        let l = tone(50_001, 22_050, 440.0, 9_000.0);
        let r = tone(50_001, 22_050, 660.0, 7_000.0);
        let song = cstm_ima_bytes(&[l, r], 22_050, Some(2048));
        let golf = wrapped(&song).unwrap();
        assert_eq!(plain(&golf).unwrap(), song);
        let head = 0x40 + u32::from_le_bytes(song[0x1C..0x20].try_into().unwrap()) as usize;
        assert_eq!(golf[..4], checksum(&song[..head]).to_le_bytes());
        // 50,002 bytes of samples: behind 0x3C00, 0x7C00, 0xBC00 and at the end
        assert_eq!(golf.len(), 4 + song.len() + 4 * 8);
        let (s, pcm) = cstm::decode(&golf).unwrap();
        assert_eq!((s.codec, s.samples, s.loop_start), (3, 50_001, 2048));
        assert_eq!(pcm, cstm::decode(&song).unwrap().1);
        // the first state: each channel's sample there, and twice its place in the steps
        let at = 4 + head + 0x3C00;
        let word = |at: usize| i16::from_le_bytes([golf[at], golf[at + 1]]);
        assert_eq!(
            [word(at), word(at + 4)],
            [pcm[0][0x3C00 - 1], pcm[1][0x3C00 - 1]]
        );
        assert!(word(at + 2) % 2 == 0 && word(at + 2) > 0);
    }

    #[test]
    fn cut_or_odd_files_are_an_error() {
        let golf = golf_dsp(&cstm_bytes(
            &[tone(20_000, 22_050, 440.0, 9_000.0)],
            22_050,
            None,
            None,
        ));
        for len in [
            10,
            0x60,
            0x100,
            0x108,
            0x10C,
            golf.len() / 2,
            golf.len() - 1,
        ] {
            assert!(plain(&golf[..len]).is_err(), "{len:#x}");
        }
        let ordinary = cstm_bytes(&[vec![0; 100]], 22_050, None, None);
        assert!(matches!(plain(&ordinary), Ok(Cow::Borrowed(_))));
    }
}
