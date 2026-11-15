//! BCSTM: a music stream. A 0x40-byte header points at three blocks: INFO (the stream info, an
//! optional track table and one DSP-ADPCM info per channel), SEEK (each channel's decoder history
//! at every block start) and DATA (the channels interleaved in blocks of 0x2000 bytes, the last
//! one shorter and padded to 0x20). A new stream is written over the original's INFO, so its
//! version, tracks and every field CitrusTool does not change stay as they were.

use crate::AudioError;
use crate::bin::Reader;
use crate::dsp::{self, Coefs};

const WHAT: &str = "BCSTM";
const INFO: u16 = 0x4000;
const SEEK: u16 = 0x4001;
const DATA: u16 = 0x4002;
/// The DATA block's payload starts 0x20 bytes in (its reference says 0x18 after the size).
const DATA_PAYLOAD: usize = 0x20;

/// A track: which channels play together, at what volume and pan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub volume: u8,
    pub pan: u8,
    pub channels: Vec<u8>,
}

/// A stream's facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub version: u32,
    /// 0 PCM8, 1 PCM16, 2 DSP-ADPCM.
    pub codec: u8,
    pub rate: u32,
    pub looping: bool,
    pub loop_start: u32,
    /// The sample count (the loop end, when it loops).
    pub samples: u32,
    pub channels: usize,
    pub tracks: Vec<Track>,
}

/// Where the parts of a stream lie.
pub(crate) struct Layout {
    pub(crate) stream: Stream,
    pub(crate) info: (usize, usize),
    pub(crate) stream_info: usize,
    /// Each channel's DSP-ADPCM info (absent for PCM).
    pub(crate) dsp: Vec<Option<usize>>,
    pub(crate) data: usize,
    pub(crate) blocks: usize,
    pub(crate) block_size: usize,
    pub(crate) block_samples: usize,
    pub(crate) last_size: usize,
    pub(crate) last_padded: usize,
}

pub(crate) fn layout(b: &[u8]) -> Result<Layout, AudioError> {
    let r = Reader::new(WHAT, b);
    if r.get::<4>(0)? != *b"CSTM" || r.u16(4)? != 0xFEFF {
        return Err(r.bad("not a little-endian CSTM file"));
    }
    let version = r.u32(8)?;
    let sections = usize::from(r.u16(0x10)?);
    let mut found = [None; 3];
    for i in 0..sections.min(8) {
        let at = 0x14 + 12 * i;
        let kind = r.u16(at)?;
        if (INFO..=DATA).contains(&kind) {
            found[usize::from(kind - INFO)] = Some((r.usize(at + 4)?, r.usize(at + 8)?));
        }
    }
    let [Some(info), Some(_), Some(data)] = found else {
        return Err(r.bad("missing its INFO, SEEK or DATA block"));
    };
    if r.get::<4>(info.0)? != *b"INFO" || r.get::<4>(data.0)? != *b"DATA" {
        return Err(r.bad("a block without its magic"));
    }
    let base = info.0 + 8;
    // what INFO holds must lie inside it: the writer copies INFO and patches it in place
    let info_end = info
        .0
        .checked_add(info.1)
        .filter(|&e| e <= b.len())
        .ok_or_else(|| r.bad("an INFO block past the end"))?;
    let in_info =
        |at: usize, len: usize| at >= base && at.checked_add(len).is_some_and(|e| e <= info_end);
    let (_, stream_info) = r
        .reference(base, base)?
        .ok_or_else(|| r.bad("no stream info"))?;
    if !in_info(stream_info, 0x38) {
        return Err(r.bad("a stream info outside INFO"));
    }
    let si = stream_info;
    let (codec, looping, channels) = (r.u8(si)?, r.u8(si + 1)? != 0, usize::from(r.u8(si + 2)?));
    let f = |i: usize| r.usize(si + 4 + 4 * i);
    let (rate, loop_start, samples) = (f(0)? as u32, f(1)? as u32, f(2)? as u32);
    let (blocks, block_size, block_samples) = (f(3)?, f(4)?, f(5)?);
    let (last_size, last_samples, last_padded) = (f(6)?, f(7)?, f(8)?);
    if channels == 0 || channels > 16 || rate == 0 || blocks == 0 || block_samples == 0 {
        return Err(r.bad("an empty or impossible stream"));
    }
    if codec > 2 {
        return Err(AudioError::Unsupported(format!("codec {codec}")));
    }
    // bytes a block of n samples needs in this codec
    let bytes = |n: usize| match codec {
        0 => Some(n),
        1 => n.checked_mul(2),
        _ => Some(dsp::bytes_needed(n)),
    };
    let need = (blocks - 1)
        .checked_mul(block_size)
        .and_then(|v| v.checked_add(last_padded))
        .and_then(|v| v.checked_mul(channels))
        .and_then(|v| v.checked_add(data.0 + DATA_PAYLOAD));
    let total = (blocks - 1)
        .checked_mul(block_samples)
        .and_then(|v| v.checked_add(last_samples));
    if total != Some(samples as usize)
        || last_samples > block_samples
        || last_padded < last_size
        || bytes(block_samples).is_none_or(|n| blocks > 1 && block_size < n)
        || bytes(last_samples).is_none_or(|n| last_size < n)
        || need.is_none_or(|n| n > b.len())
    {
        return Err(r.bad("block sizes that do not add up"));
    }
    let mut tracks = Vec::new();
    if let Some((_, table)) = r.reference(base + 8, base)? {
        for t in r.table(table)? {
            let (_, indices) = r
                .reference(t + 4, t)?
                .ok_or_else(|| r.bad("a track without channels"))?;
            let count = r.usize(indices)?.min(16);
            let list =
                r.b.get(indices + 4..indices + 4 + count)
                    .unwrap_or_default();
            if list.iter().any(|&c| usize::from(c) >= channels) {
                return Err(r.bad("a track naming a channel the stream does not have"));
            }
            tracks.push(Track {
                volume: r.u8(t)?,
                pan: r.u8(t + 1)?,
                channels: r
                    .b
                    .get(indices + 4..indices + 4 + count)
                    .unwrap_or_default()
                    .to_vec(),
            });
        }
    }
    let (_, table) = r
        .reference(base + 16, base)?
        .ok_or_else(|| r.bad("no channel table"))?;
    let entries = r.table(table)?;
    if entries.len() != channels {
        return Err(r.bad("a channel table that does not match the channel count"));
    }
    let dsp = entries
        .iter()
        .map(|&c| Ok(r.reference(c, c)?.map(|(_, o)| o)))
        .collect::<Result<Vec<_>, AudioError>>()?;
    if codec == 2 {
        for d in dsp.iter() {
            match d {
                Some(d) if in_info(*d, 0x2E) => {}
                Some(_) => return Err(r.bad("DSP-ADPCM coefficients outside INFO")),
                None => return Err(r.bad("a DSP-ADPCM channel without its coefficients")),
            }
        }
    }
    Ok(Layout {
        stream: Stream {
            version,
            codec,
            rate,
            looping,
            loop_start,
            samples,
            channels,
            tracks,
        },
        info,
        stream_info,
        dsp,
        data: data.0 + DATA_PAYLOAD,
        blocks,
        block_size,
        block_samples,
        last_size,
        last_padded,
    })
}

/// A stream's facts.
pub fn read(b: &[u8]) -> Result<Stream, AudioError> {
    Ok(layout(b)?.stream)
}

fn coefs_at(b: &[u8], at: usize) -> Coefs {
    std::array::from_fn(|k| i16::from_le_bytes([b[at + 2 * k], b[at + 2 * k + 1]]))
}

/// Channel `c`'s bytes, block after block (the last block without its padding).
fn channel_bytes(b: &[u8], l: &Layout, c: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for blk in 0..l.blocks {
        let last = blk == l.blocks - 1;
        let stride = if last { l.last_padded } else { l.block_size };
        let start = l.data + blk * l.block_size * l.stream.channels + c * stride;
        let size = if last { l.last_size } else { l.block_size };
        bytes.extend_from_slice(&b[start..start + size]);
    }
    bytes
}

/// The stream's facts and every channel's samples.
pub fn decode(b: &[u8]) -> Result<(Stream, Vec<Vec<i16>>), AudioError> {
    let l = layout(b)?;
    let s = &l.stream;
    let mut out = Vec::with_capacity(s.channels);
    for c in 0..s.channels {
        // the channel's bytes, block after block
        let mut bytes = Vec::new();
        for blk in 0..l.blocks {
            let last = blk == l.blocks - 1;
            let stride = if last { l.last_padded } else { l.block_size };
            let start = l.data + blk * l.block_size * s.channels + c * stride;
            let size = if last { l.last_size } else { l.block_size };
            bytes.extend_from_slice(&b[start..start + size]);
        }
        let samples = s.samples as usize;
        out.push(match s.codec {
            0 => bytes
                .iter()
                .take(samples)
                .map(|&v| i16::from(v as i8) << 8)
                .collect(),
            1 => bytes
                .chunks_exact(2)
                .take(samples)
                .map(|p| i16::from_le_bytes([p[0], p[1]]))
                .collect(),
            _ => {
                let d = l.dsp[c].expect("checked in layout");
                let r = Reader::new(WHAT, b);
                dsp::decode(
                    &bytes,
                    &coefs_at(b, d),
                    samples,
                    r.i16(d + 34)?,
                    r.i16(d + 36)?,
                )
            }
        });
    }
    Ok((l.stream, out))
}

/// The original stream with new audio: the same channels (one `Vec` each, of equal length) at
/// the original's rate, looping from `loop_start` to the end or not looping. A loop start off a
/// block boundary is moved to the next one by playing the loop's first samples once more at the
/// end, so the stream sounds the same and the game finds its loop where it expects it.
pub fn write(
    original: &[u8],
    channels: &[Vec<i16>],
    loop_start: Option<u32>,
) -> Result<Vec<u8>, AudioError> {
    write_keeping(original, channels, loop_start, &[])
}

/// The stream's tracks: its track table, or without one the channels in pairs (a last single
/// channel alone), at full volume and centred.
pub fn tracks(stream: &Stream) -> Vec<Track> {
    if !stream.tracks.is_empty() {
        return stream.tracks.clone();
    }
    (0..stream.channels as u8)
        .collect::<Vec<_>>()
        .chunks(2)
        .map(|c| Track {
            volume: 127,
            pan: 64,
            channels: c.to_vec(),
        })
        .collect()
}

/// [`write`], keeping the channels marked in `keep` as the original encodes them (bit for bit)
/// when the length and the loop stay as they were; otherwise they are encoded from `channels`.
pub fn write_keeping(
    original: &[u8],
    channels: &[Vec<i16>],
    loop_start: Option<u32>,
    keep: &[bool],
) -> Result<Vec<u8>, AudioError> {
    let l = layout(original)?;
    if l.stream.codec != 2 {
        return Err(AudioError::Unsupported(format!(
            "writing a stream in codec {}",
            l.stream.codec
        )));
    }
    if channels.len() != l.stream.channels {
        return Err(AudioError::Audio(format!(
            "{} channels for a stream of {}",
            channels.len(),
            l.stream.channels
        )));
    }
    let len = channels[0].len();
    if len == 0 || channels.iter().any(|c| c.len() != len) {
        return Err(AudioError::Audio("channels of no or unequal length".into()));
    }
    let block_samples = l.block_samples;
    if block_samples % dsp::FRAME_SAMPLES != 0 || l.block_size != dsp::bytes_for(block_samples) {
        return Err(AudioError::Unsupported("this stream's block size".into()));
    }
    let mut pcm: Vec<Vec<i16>> = channels.to_vec();
    let loop_start = loop_start.map(|s| (s as usize).min(len - 1));
    let loop_start = loop_start.map(|start| {
        let aligned = start.div_ceil(block_samples) * block_samples;
        let shift = aligned - start;
        if shift > 0 {
            for c in pcm.iter_mut() {
                let looped: Vec<i16> = (0..shift).map(|i| c[start + (i % (len - start))]).collect();
                c.extend(looped);
            }
        }
        aligned
    });
    let samples = pcm[0].len();
    let blocks = samples.div_ceil(block_samples);
    let last_samples = samples - (blocks - 1) * block_samples;
    let last_size = dsp::bytes_for(last_samples);
    let last_padded = last_size.div_ceil(0x20) * 0x20;
    // a kept channel takes the original's bytes, only while the blocks stay the same
    let same = samples == l.stream.samples as usize
        && loop_start.map(|s| s as u32) == l.stream.looping.then_some(l.stream.loop_start);
    let encoded: Vec<(Coefs, Vec<u8>, Vec<i16>)> = pcm
        .iter()
        .enumerate()
        .map(|(c, ch)| {
            if same && keep.get(c).copied().unwrap_or(false) {
                let d = l.dsp[c].expect("checked in layout");
                let coefs = coefs_at(original, d);
                // only the bytes the samples need: some streams claim spare bytes in their
                // last block, which the new block layout has no room for
                let mut bytes = channel_bytes(original, &l, c);
                bytes.resize(dsp::bytes_for(samples), 0);
                let decoded = dsp::decode(&bytes, &coefs, samples, 0, 0);
                return (coefs, bytes, decoded);
            }
            let coefs = dsp::coefficients(ch);
            let bytes = dsp::encode(ch, &coefs);
            let decoded = dsp::decode(&bytes, &coefs, ch.len(), 0, 0);
            (coefs, bytes, decoded)
        })
        .collect();

    // INFO: the original's, with the stream info and each channel's coefficients and contexts
    let mut info = original[l.info.0..l.info.0 + l.info.1].to_vec();
    let at = |abs: usize| abs - l.info.0;
    let si = at(l.stream_info);
    info[si + 1] = u8::from(loop_start.is_some());
    let put = |info: &mut Vec<u8>, i: usize, v: usize| {
        info[si + 4 + 4 * i..si + 8 + 4 * i].copy_from_slice(&(v as u32).to_le_bytes())
    };
    put(&mut info, 1, loop_start.unwrap_or(0));
    put(&mut info, 2, samples);
    put(&mut info, 3, blocks);
    put(&mut info, 6, last_size);
    put(&mut info, 7, last_samples);
    put(&mut info, 8, last_padded);
    for (c, (coefs, bytes, decoded)) in encoded.iter().enumerate() {
        let d = at(l.dsp[c].expect("checked in layout"));
        for (k, v) in coefs.iter().enumerate() {
            info[d + 2 * k..d + 2 * k + 2].copy_from_slice(&v.to_le_bytes());
        }
        let start = dsp::context_at(bytes, decoded, 0);
        let lp = dsp::context_at(bytes, decoded, loop_start.unwrap_or(0));
        for (o, v) in [
            (32, i16::from(start.header)),
            (34, 0),
            (36, 0),
            (38, i16::from(lp.header)),
            (40, lp.hist1),
            (42, lp.hist2),
        ] {
            info[d + o..d + o + 2].copy_from_slice(&v.to_le_bytes());
        }
    }

    // SEEK: each channel's history at every block start
    let mut seek = Vec::new();
    for blk in 0..blocks {
        for (_, bytes, decoded) in &encoded {
            let ctx = dsp::context_at(bytes, decoded, blk * block_samples);
            seek.extend_from_slice(&ctx.hist1.to_le_bytes());
            seek.extend_from_slice(&ctx.hist2.to_le_bytes());
        }
    }
    let seek = block(b"SEEK", 8, &seek);

    // DATA: blocks of every channel in turn
    let mut data = Vec::new();
    for blk in 0..blocks {
        let last = blk == blocks - 1;
        for (_, bytes, _) in &encoded {
            let start = blk * l.block_size;
            let end = (start + l.block_size).min(bytes.len());
            data.extend_from_slice(&bytes[start..end]);
            let size = if last { last_padded } else { l.block_size };
            data.resize(data.len() + size - (end - start), 0);
        }
    }
    let data = block(b"DATA", DATA_PAYLOAD, &data);

    let mut out = original[..0x40.min(original.len())].to_vec();
    out.resize(0x40, 0);
    let info_at = 0x40;
    let seek_at = info_at + info.len();
    let data_at = seek_at + seek.len();
    let total = data_at + data.len();
    out[0xC..0x10].copy_from_slice(&(total as u32).to_le_bytes());
    let sections = usize::from(u16::from_le_bytes([out[0x10], out[0x11]]));
    for i in 0..sections.min(4) {
        let o = 0x14 + 12 * i;
        let (at, size) = match u16::from_le_bytes([out[o], out[o + 1]]) {
            INFO => (info_at, info.len()),
            SEEK => (seek_at, seek.len()),
            DATA => (data_at, data.len()),
            _ => continue,
        };
        out[o + 4..o + 8].copy_from_slice(&(at as u32).to_le_bytes());
        out[o + 8..o + 12].copy_from_slice(&(size as u32).to_le_bytes());
    }
    out.extend(info);
    out.extend(seek);
    out.extend(data);
    Ok(out)
}

/// A block: magic, size, `payload` after `head` header bytes, padded to 0x20.
pub(crate) fn block(magic: &[u8; 4], head: usize, payload: &[u8]) -> Vec<u8> {
    let size = (head + payload.len()).div_ceil(0x20) * 0x20;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(magic);
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.resize(head, 0);
    out.extend_from_slice(payload);
    out.resize(size, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{cstm_bytes, tone};

    fn snr(a: &[i16], b: &[i16]) -> f64 {
        let s: f64 = a.iter().map(|&v| f64::from(v).powi(2)).sum();
        let n: f64 = a
            .iter()
            .zip(b)
            .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
            .sum();
        10.0 * (s / n.max(1.0)).log10()
    }

    #[test]
    fn a_written_stream_reads_back() {
        let left = tone(40_000, 32_728, 440.0, 12_000.0);
        let right = tone(40_000, 32_728, 660.0, 9_000.0);
        let b = cstm_bytes(&[left.clone(), right.clone()], 32_728, None, None);
        let (s, pcm) = decode(&b).unwrap();
        assert_eq!(
            (s.channels, s.rate, s.samples, s.looping),
            (2, 32_728, 40_000, false)
        );
        assert_eq!(s.version, 0x0202_0000);
        assert!(snr(&left, &pcm[0]) > 40.0 && snr(&right, &pcm[1]) > 40.0);
        assert_eq!(b.len() % 0x20, 0);
        assert_eq!(
            u32::from_le_bytes(b[0xC..0x10].try_into().unwrap()) as usize,
            b.len()
        );
    }

    #[test]
    fn blocks_are_0x2000_per_channel_and_the_last_is_padded() {
        let ch = tone(14_336 * 2 + 100, 32_728, 300.0, 8_000.0);
        let b = cstm_bytes(&[ch.clone(), ch.clone(), ch], 32_728, None, None);
        let l = layout(&b).unwrap();
        assert_eq!(
            (l.blocks, l.block_size, l.block_samples),
            (3, 0x2000, 14_336)
        );
        assert_eq!(
            (l.stream.samples, l.last_size, l.last_padded),
            (14_336 * 2 + 100, 64, 64)
        );
    }

    #[test]
    fn tracks_are_kept_and_read() {
        let ch = tone(1000, 32_728, 300.0, 8_000.0);
        let b = cstm_bytes(&vec![ch; 4], 32_728, Some(&[&[0, 1], &[2, 3]]), None);
        let s = read(&b).unwrap();
        assert_eq!(s.version, 0x0201_0000);
        assert_eq!(s.tracks.len(), 2);
        assert_eq!(s.tracks[1].channels, vec![2, 3]);
        // written again over itself, the track table stays
        let (_, pcm) = decode(&b).unwrap();
        let again = write(&b, &pcm, None).unwrap();
        assert_eq!(read(&again).unwrap().tracks, s.tracks);
    }

    #[test]
    fn a_loop_start_moves_to_a_block_boundary_and_plays_the_same() {
        let ch = tone(50_000, 32_728, 440.0, 10_000.0);
        let b = cstm_bytes(std::slice::from_ref(&ch), 32_728, None, Some(10_000));
        let (s, pcm) = decode(&b).unwrap();
        assert!(s.looping);
        assert_eq!(s.loop_start, 14_336);
        assert_eq!(s.samples, 50_000 + 4_336);
        // the extra samples are the loop's first ones, so looping sounds the same
        assert!(snr(&ch[10_000..14_336], &pcm[0][50_000..]) > 30.0);
    }

    #[test]
    fn the_loop_context_and_seek_table_match_the_decoded_audio() {
        let ch = tone(14_336 * 3, 32_728, 523.0, 15_000.0);
        let b = cstm_bytes(&[ch], 32_728, None, Some(14_336));
        let l = layout(&b).unwrap();
        let (_, pcm) = decode(&b).unwrap();
        let d = l.dsp[0].unwrap();
        let r = |o: usize| i16::from_le_bytes([b[d + o], b[d + o + 1]]);
        assert_eq!((r(40), r(42)), (pcm[0][14_335], pcm[0][14_334]));
        assert_eq!(r(38) as u8, b[l.data + 0x2000]);
        let seek = l.info.0 + l.info.1 + 8;
        let s = |i: usize| i16::from_le_bytes([b[seek + 2 * i], b[seek + 2 * i + 1]]);
        assert_eq!((s(2), s(3)), (pcm[0][14_335], pcm[0][14_334]));
    }

    #[test]
    fn wrong_channel_counts_and_broken_files_are_errors() {
        let ch = tone(1000, 32_728, 300.0, 8_000.0);
        let b = cstm_bytes(&[ch.clone(), ch.clone()], 32_728, None, None);
        assert!(write(&b, std::slice::from_ref(&ch), None).is_err());
        assert!(read(b"CSTM").is_err());
        for cut in [0x30, 0x60, 0x100, b.len() - 1] {
            assert!(decode(&b[..cut]).is_err(), "cut at {cut:#x}");
        }
        let mut bad = b.clone();
        bad[0x40 + 8 + 0x18 + 2] = 0;
        assert!(read(&bad).is_err());
    }

    #[test]
    fn crafted_fields_are_errors_not_panics() {
        let ch = tone(20_000, 32_728, 300.0, 8_000.0);
        let b = cstm_bytes(&[ch.clone(), ch], 32_728, Some(&[&[0, 1]]), Some(14_336));
        let info = u32::from_le_bytes(b[0x1C..0x20].try_into().unwrap()) as usize;
        let bad = crate::testing::panics_on_mutations(&b, 0..0x40 + info, |m| {
            if let Ok((_, pcm)) = decode(m) {
                let _ = write(m, &pcm, Some(0));
            }
        });
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn a_sample_count_the_blocks_cannot_hold_is_an_error() {
        let ch = tone(1000, 32_728, 300.0, 8_000.0);
        let mut b = cstm_bytes(&[ch], 32_728, None, None);
        let si = 0x40 + 8 + 0x18;
        // 50 million samples in one block of 64 bytes
        for field in [2usize, 7] {
            b[si + 4 + 4 * field..si + 8 + 4 * field].copy_from_slice(&50_000_000u32.to_le_bytes());
        }
        assert!(read(&b).is_err());
    }

    #[test]
    fn a_track_naming_a_missing_channel_is_an_error() {
        let ch = tone(1000, 32_728, 300.0, 8_000.0);
        let b = cstm_bytes(&[ch.clone(), ch], 32_728, Some(&[&[0, 1]]), None);
        let s = read(&b).unwrap();
        assert_eq!(s.tracks[0].channels, [0, 1]);
        // the track's index table: count 2, then the bytes 0 and 1
        let at = b.windows(6).position(|w| w == [2, 0, 0, 0, 0, 1]).unwrap() + 5;
        let mut bad = b.clone();
        bad[at] = 5;
        assert!(read(&bad).is_err());
    }

    #[test]
    fn kept_channels_keep_their_bytes() {
        let a = tone(30_000, 32_728, 300.0, 8_000.0);
        let b = tone(30_000, 32_728, 500.0, 8_000.0);
        let orig = cstm_bytes(
            &[a.clone(), a.clone(), b.clone(), b.clone()],
            32_728,
            Some(&[&[0, 1], &[2, 3]]),
            Some(14_336),
        );
        let (_, pcm) = decode(&orig).unwrap();
        let new = tone(30_000, 32_728, 900.0, 8_000.0);
        let out = write_keeping(
            &orig,
            &[new.clone(), new, pcm[2].clone(), pcm[3].clone()],
            Some(14_336),
            &[false, false, true, true],
        )
        .unwrap();
        let (lo, ln) = (layout(&orig).unwrap(), layout(&out).unwrap());
        let chan = |b: &[u8], l: &Layout, c: usize| {
            b[l.data + c * 0x2000..l.data + (c + 1) * 0x2000].to_vec()
        };
        assert_eq!(chan(&out, &ln, 2), chan(&orig, &lo, 2));
        assert_eq!(chan(&out, &ln, 3), chan(&orig, &lo, 3));
        assert_ne!(chan(&out, &ln, 0), chan(&orig, &lo, 0));
        // the kept channels' coefficients and loop context are the original's
        let d = |b: &[u8], l: &Layout, c: usize| {
            b[l.dsp[c].unwrap()..l.dsp[c].unwrap() + 0x2E].to_vec()
        };
        assert_eq!(d(&out, &ln, 3), d(&orig, &lo, 3));
    }

    #[test]
    fn streams_without_a_track_table_have_tracks_of_pairs() {
        let c = tone(1000, 32_728, 300.0, 8_000.0);
        let b = cstm_bytes(&vec![c.clone(); 4], 32_728, None, None);
        let t = tracks(&read(&b).unwrap());
        assert_eq!(
            t.iter().map(|t| t.channels.clone()).collect::<Vec<_>>(),
            [vec![0, 1], vec![2, 3]]
        );
        assert_eq!((t[0].volume, t[0].pan), (127, 64));
        let b = cstm_bytes(&[c], 32_728, None, None);
        assert_eq!(tracks(&read(&b).unwrap()).len(), 1);
    }

    #[test]
    fn a_kept_channel_whose_last_block_claims_spare_bytes() {
        // 14,336 + 60 samples: the last block needs 40 bytes and is padded to 64
        let a = tone(14_396, 32_728, 300.0, 8_000.0);
        let small = cstm_bytes(&[a.clone(), a.clone()], 32_728, None, None);
        // as some game streams do, the last block claims 70 bytes, padded to 96 per channel
        let l = layout(&small).unwrap();
        let last = l.data + 0x2000 * 2;
        let mut orig = small[..last].to_vec();
        for c in 0..2 {
            orig.extend_from_slice(&small[last + 64 * c..last + 64 * (c + 1)]);
            orig.extend_from_slice(&[0u8; 32]);
        }
        let si = 0x40 + 8 + 0x18;
        orig[si + 4 + 24..si + 8 + 24].copy_from_slice(&70u32.to_le_bytes());
        orig[si + 4 + 32..si + 8 + 32].copy_from_slice(&96u32.to_le_bytes());
        let data_at = l.data - 0x20;
        let data_size = (orig.len() - data_at) as u32;
        orig[data_at + 4..data_at + 8].copy_from_slice(&data_size.to_le_bytes());
        let total = orig.len() as u32;
        orig[0xC..0x10].copy_from_slice(&total.to_le_bytes());
        for i in 0..3 {
            if u16::from_le_bytes([orig[0x14 + 12 * i], orig[0x15 + 12 * i]]) == DATA {
                orig[0x1C + 12 * i..0x20 + 12 * i].copy_from_slice(&data_size.to_le_bytes());
            }
        }
        let (_, pcm) = decode(&orig).unwrap();
        let new = tone(14_396, 32_728, 900.0, 8_000.0);
        let out = write_keeping(&orig, &[pcm[0].clone(), new], None, &[true, false]).unwrap();
        let (s, back) = decode(&out).unwrap();
        assert_eq!(s.samples, 14_396);
        assert_eq!(back[0], pcm[0]);
        assert_eq!(
            out.len(),
            u32::from_le_bytes(out[0xC..0x10].try_into().unwrap()) as usize
        );
    }
}
