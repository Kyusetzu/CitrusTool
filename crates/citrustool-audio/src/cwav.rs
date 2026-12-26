//! CWAV: one sound effect's wave, inside a wave archive. INFO holds the codec, rate, loop and a
//! channel table (each channel: where its samples start in DATA, and its DSP-ADPCM info); DATA
//! holds the channels one after the other, each aligned to 0x20.

use crate::AudioError;
use crate::bin::Reader;
use crate::dsp::{self, Coefs};

const WHAT: &str = "CWAV";
/// Every DSP-ADPCM wave of the games looked at starts its loop on a multiple of this many samples
/// (512 bytes).
pub const LOOP_ALIGN: usize = 896;
/// From this version on INFO also keeps the loop start as it was before it was moved.
const ORIGINAL_LOOP: u32 = 0x0201_0100;

/// A wave's facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wave {
    pub version: u32,
    /// 0 PCM8, 1 PCM16, 2 DSP-ADPCM.
    pub codec: u8,
    pub rate: u32,
    pub looping: bool,
    pub loop_start: u32,
    /// The sample count (the loop end, when it loops).
    pub samples: u32,
    pub channels: usize,
}

pub(crate) struct Channel {
    pub(crate) data: usize,
    pub(crate) dsp: Option<usize>,
}

pub(crate) fn layout(b: &[u8]) -> Result<(Wave, Vec<Channel>), AudioError> {
    let r = Reader::new(WHAT, b);
    if r.get::<4>(0)? != *b"CWAV" || r.u16(4)? != 0xFEFF {
        return Err(r.bad("not a little-endian CWAV file"));
    }
    let version = r.u32(8)?;
    let mut info = None;
    let mut data = None;
    for i in 0..usize::from(r.u16(0x10)?).min(4) {
        let at = 0x14 + 12 * i;
        match r.u16(at)? {
            0x7000 => info = Some(r.usize(at + 4)?),
            0x7001 => data = Some(r.usize(at + 4)?),
            _ => {}
        }
    }
    let (Some(info), Some(data)) = (info, data) else {
        return Err(r.bad("missing its INFO or DATA block"));
    };
    if r.get::<4>(info)? != *b"INFO" || r.get::<4>(data)? != *b"DATA" {
        return Err(r.bad("a block without its magic"));
    }
    let base = info + 8;
    let codec = r.u8(base)?;
    if codec > 2 {
        return Err(AudioError::Unsupported(format!("CWAV codec {codec}")));
    }
    let wave = Wave {
        version,
        codec,
        rate: r.u32(base + 4)?,
        looping: r.u8(base + 1)? != 0,
        loop_start: r.u32(base + 8)?,
        samples: r.u32(base + 12)?,
        channels: 0,
    };
    let entries = r.table(base + 0x14)?;
    if entries.is_empty() || wave.rate == 0 {
        return Err(r.bad("no channels or no sample rate"));
    }
    let payload = data + 8;
    let bytes = match codec {
        0 => wave.samples as usize,
        1 => wave.samples as usize * 2,
        _ => dsp::bytes_for(wave.samples as usize),
    };
    let mut channels = Vec::new();
    for c in entries {
        let (_, start) = r
            .reference(c, payload)?
            .ok_or_else(|| r.bad("a channel without samples"))?;
        let dsp = r.reference(c + 8, c)?.map(|(_, o)| o);
        r.get::<0>(
            start
                .checked_add(bytes)
                .ok_or_else(|| r.bad("a huge wave"))?,
        )?;
        if codec == 2 {
            r.get::<0x2E>(dsp.ok_or_else(|| r.bad("a DSP-ADPCM channel without its info"))?)?;
        }
        channels.push(Channel { data: start, dsp });
    }
    Ok((
        Wave {
            channels: channels.len(),
            ..wave
        },
        channels,
    ))
}

/// A wave's facts.
pub fn read(b: &[u8]) -> Result<Wave, AudioError> {
    Ok(layout(b)?.0)
}

/// The wave's facts and every channel's samples.
pub fn decode(b: &[u8]) -> Result<(Wave, Vec<Vec<i16>>), AudioError> {
    let (wave, channels) = layout(b)?;
    let n = wave.samples as usize;
    let pcm = channels
        .iter()
        .map(|c| match wave.codec {
            0 => b[c.data..c.data + n]
                .iter()
                .map(|&v| i16::from(v as i8) << 8)
                .collect(),
            1 => b[c.data..c.data + 2 * n]
                .chunks_exact(2)
                .map(|p| i16::from_le_bytes([p[0], p[1]]))
                .collect(),
            _ => {
                let d = c.dsp.expect("checked in layout");
                let coefs: Coefs =
                    std::array::from_fn(|k| i16::from_le_bytes([b[d + 2 * k], b[d + 2 * k + 1]]));
                let h = |o: usize| i16::from_le_bytes([b[d + o], b[d + o + 1]]);
                dsp::decode(&b[c.data..], &coefs, n, h(34), h(36))
            }
        })
        .collect();
    Ok((wave, pcm))
}

/// A DSP-ADPCM CWAV of `pcm` (one `Vec` per channel, equal lengths) at `rate`, of `version`,
/// looping over `looping` (start, end); the samples after a loop end are left out. A loop start
/// off [`LOOP_ALIGN`] is moved to the next one by playing the loop's first samples once more at the
/// end, so the wave sounds the same.
pub fn write(
    version: u32,
    rate: u32,
    pcm: &[Vec<i16>],
    looping: Option<(usize, usize)>,
) -> Result<Vec<u8>, AudioError> {
    let len = pcm.first().map_or(0, Vec::len);
    if len == 0 || pcm.iter().any(|c| c.len() != len) {
        return Err(AudioError::Audio("channels of no or unequal length".into()));
    }
    let asked = looping.map(|(s, e)| (s, e.min(len))).filter(|(s, e)| s < e);
    let looping = asked.map(|(s, e)| {
        let aligned = s.div_ceil(LOOP_ALIGN) * LOOP_ALIGN;
        (aligned, e + aligned - s)
    });
    let samples = looping.map_or(len, |(_, e)| e);
    let n = pcm.len();
    // INFO payload: fields, channel table, channel infos (0x14 bytes and the DSP info, 0x44)
    let table = 0x14;
    let infos = table + 4 + 8 * n;
    let mut p = vec![0u8; infos + 0x44 * n];
    p[0] = 2;
    p[1] = u8::from(looping.is_some());
    p[4..8].copy_from_slice(&rate.to_le_bytes());
    p[8..12].copy_from_slice(&(looping.map_or(0, |(s, _)| s) as u32).to_le_bytes());
    p[12..16].copy_from_slice(&(samples as u32).to_le_bytes());
    if version >= ORIGINAL_LOOP {
        p[16..20].copy_from_slice(&(asked.map_or(0, |(s, _)| s) as u32).to_le_bytes());
    }
    p[table..table + 4].copy_from_slice(&(n as u32).to_le_bytes());
    let mut data = Vec::new();
    for (c, channel) in pcm.iter().enumerate() {
        let channel: Vec<i16> = match asked {
            Some((s, e)) => (0..samples)
                .map(|i| channel[if i < e { i } else { s + (i - s) % (e - s) }])
                .collect(),
            None => channel[..samples].to_vec(),
        };
        let channel = &channel[..];
        let coefs = dsp::coefficients(channel);
        let bytes = dsp::encode(channel, &coefs);
        let decoded = dsp::decode(&bytes, &coefs, samples, 0, 0);
        let at = infos + 0x44 * c;
        let entry = table + 4 + 8 * c;
        p[entry..entry + 2].copy_from_slice(&0x7100u16.to_le_bytes());
        p[entry + 4..entry + 8].copy_from_slice(&((at - table) as u32).to_le_bytes());
        // samples from DATA + 8 (the payload starts at + 0x20)
        p[at..at + 2].copy_from_slice(&0x1F00u16.to_le_bytes());
        p[at + 4..at + 8].copy_from_slice(&((0x18 + data.len()) as u32).to_le_bytes());
        p[at + 8..at + 10].copy_from_slice(&0x0300u16.to_le_bytes());
        p[at + 12..at + 16].copy_from_slice(&0x14u32.to_le_bytes());
        let d = at + 0x14;
        for (k, v) in coefs.iter().enumerate() {
            p[d + 2 * k..d + 2 * k + 2].copy_from_slice(&v.to_le_bytes());
        }
        let start = dsp::context_at(&bytes, &decoded, 0);
        let lp = dsp::context_at(&bytes, &decoded, looping.map_or(0, |(s, _)| s));
        for (o, v) in [
            (32, i16::from(start.header)),
            (38, i16::from(lp.header)),
            (40, lp.hist1),
            (42, lp.hist2),
        ] {
            p[d + o..d + o + 2].copy_from_slice(&v.to_le_bytes());
        }
        data.extend(bytes);
        data.resize(data.len().div_ceil(0x20) * 0x20, 0);
    }
    let info = crate::cstm::block(b"INFO", 8, &p);
    let data = crate::cstm::block(b"DATA", 0x20, &data);
    let mut out = Vec::with_capacity(0x40 + info.len() + data.len());
    out.extend_from_slice(b"CWAV");
    out.extend_from_slice(&0xFEFFu16.to_le_bytes());
    out.extend_from_slice(&0x40u16.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&((0x40 + info.len() + data.len()) as u32).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    for (kind, at, size) in [
        (0x7000u16, 0x40, info.len()),
        (0x7001, 0x40 + info.len(), data.len()),
    ] {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(at as u32).to_le_bytes());
        out.extend_from_slice(&(size as u32).to_le_bytes());
    }
    out.resize(0x40, 0);
    out.extend(info);
    out.extend(data);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tone;

    #[test]
    fn a_written_wave_reads_back() {
        let l = tone(5000, 22_050, 440.0, 10_000.0);
        let r = tone(5000, 22_050, 880.0, 7_000.0);
        let b = write(0x0201_0000, 22_050, &[l.clone(), r], Some((1000, 4000))).unwrap();
        let (w, pcm) = decode(&b).unwrap();
        assert_eq!(
            (
                w.version,
                w.codec,
                w.rate,
                w.channels,
                w.looping,
                w.loop_start,
                w.samples
            ),
            (0x0201_0000, 2, 22_050, 2, true, 1792, 4792)
        );
        assert_eq!(pcm[0].len(), 4792);
        let err: f64 = l[..4000]
            .iter()
            .zip(&pcm[0])
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs())
            .sum::<f64>()
            / 4000.0;
        assert!(err < 50.0, "{err}");
        assert_eq!(b.len() % 0x20, 0);
    }

    /// The games' own waves start every loop on a multiple of 896 samples.
    #[test]
    fn a_loop_start_moves_to_896_samples_and_plays_the_same() {
        let l = tone(5000, 22_050, 440.0, 10_000.0);
        let wave = |at| write(0x0201_0000, 22_050, std::slice::from_ref(&l), Some(at)).unwrap();
        let (w, pcm) = decode(&wave((1000, 4000))).unwrap();
        assert_eq!((w.loop_start, w.samples), (1792, 4792));
        // the samples added are the loop's first ones
        let far = |a: &[i16], b: &[i16]| {
            let d: f64 = (a.iter().zip(b))
                .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs())
                .sum();
            d / a.len() as f64
        };
        assert!(far(&l[1000..1792], &pcm[0][4000..]) < 80.0);
        // a newer wave also says where the loop was before; an older one has no field for it
        let was = |b: &[u8]| u32::from_le_bytes(b[0x58..0x5C].try_into().unwrap());
        let newer = write(
            0x0201_0100,
            22_050,
            std::slice::from_ref(&l),
            Some((1000, 4000)),
        )
        .unwrap();
        assert_eq!((was(&newer), was(&wave((1000, 4000)))), (1000, 0));
        // one there already stays, as does one at the start
        for at in [(896, 4000), (0, 4000)] {
            let (w, _) = decode(&wave(at)).unwrap();
            assert_eq!((w.loop_start as usize, w.samples as usize), at);
        }
        // a loop shorter than the way there is played as often as needed
        let (w, pcm) = decode(&wave((900, 1000))).unwrap();
        assert_eq!((w.loop_start, w.samples), (1792, 1892));
        assert!(far(&pcm[0][1792..], &pcm[0][992..1092]) < 400.0);
    }

    #[test]
    fn the_loop_context_matches_the_decoded_audio() {
        let l = tone(3000, 22_050, 300.0, 12_000.0);
        let b = write(0x0201_0000, 22_050, &[l], Some((1792, 3000))).unwrap();
        let (_, chans) = layout(&b).unwrap();
        let (_, pcm) = decode(&b).unwrap();
        let d = chans[0].dsp.unwrap();
        let h = |o: usize| i16::from_le_bytes([b[d + o], b[d + o + 1]]);
        assert_eq!((h(40), h(42)), (pcm[0][1791], pcm[0][1790]));
        assert_eq!(h(38) as u8, b[chans[0].data + 1792 / 14 * 8]);
    }

    #[test]
    fn broken_waves_are_errors() {
        let b = write(0x0201_0000, 8000, &[vec![100; 50]], None).unwrap();
        for cut in [4, 0x30, 0x60, b.len() - 0x21] {
            assert!(decode(&b[..cut]).is_err(), "cut {cut:#x}");
        }
        assert!(write(0x0201_0000, 8000, &[vec![1; 5], vec![1; 6]], None).is_err());
    }
}
