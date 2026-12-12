//! CRI audio as items: the waves of an AWB wave bank, or of the memory of an ACB cue sheet (a bank
//! or an ID-mode CPK of waves). Each wave is HCA, ADX or a 3DS CWAV.

use std::collections::BTreeMap;
use std::io::Cursor;

use citrustool_archive::container::{self, Kind, Stated};
use citrustool_archive::wrap;

use crate::{AudioError, acb, adx, awb, cwav, hca};

/// The largest wave unpacked from a CPK of waves.
const MAX: u64 = 256 << 20;

/// A wave's codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Codec {
    Hca,
    Adx,
    Cwav,
}

impl Codec {
    /// The codec of the wave `b`, by its start.
    pub fn of(b: &[u8]) -> Option<Codec> {
        if hca::is_hca(b) {
            Some(Codec::Hca)
        } else if adx::is_adx(b) {
            Some(Codec::Adx)
        } else if b.starts_with(b"CWAV") {
            Some(Codec::Cwav)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::Hca => "HCA",
            Codec::Adx => "ADX",
            Codec::Cwav => "CWAV",
        }
    }
}

/// A wave's facts: rate, channels, samples and loop (end exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub codec: Codec,
    pub rate: u32,
    pub channels: usize,
    pub samples: u32,
    pub looping: Option<(u32, u32)>,
}

/// The facts of the wave `b`.
pub fn facts(b: &[u8]) -> Result<Facts, AudioError> {
    let codec =
        Codec::of(b).ok_or_else(|| AudioError::Unsupported("this CRI wave's codec".into()))?;
    Ok(match codec {
        Codec::Hca => {
            let i = hca::info(b)?;
            Facts {
                codec,
                rate: i.rate,
                channels: i.channels,
                samples: i.samples(),
                looping: i.looping(),
            }
        }
        Codec::Adx => {
            let i = adx::info(b)?;
            Facts {
                codec,
                rate: i.rate,
                channels: i.channels,
                samples: i.samples,
                looping: i.looping,
            }
        }
        Codec::Cwav => {
            let w = cwav::read(b)?;
            Facts {
                codec,
                rate: w.rate,
                channels: w.channels,
                samples: w.samples,
                looping: w.looping.then_some((w.loop_start, w.samples)),
            }
        }
    })
}

/// The samples of the wave `b`, per channel.
pub fn decode(b: &[u8]) -> Result<Vec<Vec<i16>>, AudioError> {
    match Codec::of(b) {
        Some(Codec::Hca) => Ok(hca::decode(b)?.1),
        Some(Codec::Adx) => Ok(adx::decode(b)?.1),
        Some(Codec::Cwav) => Ok(cwav::decode(b)?.1),
        None => Err(AudioError::Unsupported("this CRI wave's codec".into())),
    }
}

/// `pcm` (at the wave's rate and channel count) encoded like the wave `like`: its codec and settings.
pub fn encode(
    like: &[u8],
    rate: u32,
    pcm: &[Vec<i16>],
    looping: Option<(u32, u32)>,
) -> Result<Vec<u8>, AudioError> {
    match Codec::of(like) {
        Some(Codec::Hca) => hca::encode(&hca::info(like)?, pcm, looping),
        Some(Codec::Adx) => adx::encode(like, pcm, looping),
        Some(Codec::Cwav) => cwav::write(
            cwav::read(like)?.version,
            rate,
            pcm,
            looping.map(|(s, e)| (s as usize, e as usize)),
        ),
        None => Err(AudioError::Unsupported("this CRI wave's codec".into())),
    }
}

/// The waves of a bank or a CPK of waves `b`: each with its ID.
pub fn waves(b: &[u8]) -> Result<Vec<(u32, Vec<u8>)>, AudioError> {
    if awb::is_awb(b) {
        let a = awb::read(b)?;
        return Ok(a
            .ids
            .iter()
            .zip(&a.entries)
            .map(|(&id, r)| (id, b[r.clone()].to_vec()))
            .collect());
    }
    let members = container::list(Kind::Cpk, &mut Cursor::new(b), b.len() as u64)?;
    let pad = container::padding(Kind::Cpk, &members);
    members
        .iter()
        .map(|m| {
            let id = m.segment.parse::<u32>().map_err(|_| {
                AudioError::format("CPK", format!("member {} has no ID", m.segment))
            })?;
            let stored = b[m.range.start as usize..m.range.end as usize].to_vec();
            let (_, plain) = container::plain_member(pad, m.stated, stored, MAX)?;
            Ok((id, plain))
        })
        .collect()
}

/// Wave `i` of a bank or CPK of waves `b`, read alone.
pub fn wave_at(b: &[u8], i: usize) -> Result<Vec<u8>, AudioError> {
    let none = || AudioError::Audio(format!("no wave {i}"));
    if awb::is_awb(b) {
        let a = awb::read(b)?;
        return Ok(b[a.entries.get(i).ok_or_else(none)?.clone()].to_vec());
    }
    let members = container::list(Kind::Cpk, &mut Cursor::new(b), b.len() as u64)?;
    let pad = container::padding(Kind::Cpk, &members);
    let m = members.get(i).ok_or_else(none)?;
    let stored = b[m.range.start as usize..m.range.end as usize].to_vec();
    Ok(container::plain_member(pad, m.stated, stored, MAX)?.1)
}

/// The bank or CPK of waves `b` with the waves `new` (by index in [`waves`]) in place.
pub fn replace(b: &[u8], new: &BTreeMap<usize, Vec<u8>>) -> Result<Vec<u8>, AudioError> {
    if awb::is_awb(b) {
        return awb::replace(b, new);
    }
    let members = container::list(Kind::Cpk, &mut Cursor::new(b), b.len() as u64)?;
    let pad = container::padding(Kind::Cpk, &members);
    let mut by_segment = BTreeMap::new();
    for (&i, bytes) in new {
        let m = members
            .get(i)
            .ok_or_else(|| AudioError::format("CPK", format!("no wave {i}")))?;
        let stored = b[m.range.start as usize..m.range.end as usize].to_vec();
        // packed again when it was packed and packing helps
        let wrap = container::member_wrap(pad, m.stated, &stored);
        let bytes = match wrap {
            Some(w) => {
                let packed = wrap::pack(w, bytes.clone())?;
                match container::stored_as(w, bytes.len(), &packed) {
                    Stated::Plain => bytes.clone(),
                    _ => packed,
                }
            }
            None => bytes.clone(),
        };
        by_segment.insert(m.segment.clone(), bytes);
    }
    let mut out = Vec::new();
    container::rebuild(Kind::Cpk, &mut Cursor::new(b), &by_segment, &mut out)?;
    Ok(out)
}

/// The cue sheet `b` with its memory waves `new` (by index) in place and their rows following.
pub fn replace_in_sheet(
    b: &[u8],
    new: &BTreeMap<usize, (Vec<u8>, Facts)>,
) -> Result<Vec<u8>, AudioError> {
    let sheet = acb::read(b)?;
    let range = match sheet.memory {
        Some(acb::Memory::Awb(r) | acb::Memory::Cpk(r)) => r,
        None => {
            return Err(AudioError::Audio(
                "this cue sheet keeps no waves of its own".into(),
            ));
        }
    };
    let memory = &b[range];
    let ids: Vec<u32> = waves(memory)?.into_iter().map(|(id, _)| id).collect();
    let mut out = b.to_vec();
    for (&i, (_, f)) in new {
        let id = *ids
            .get(i)
            .ok_or_else(|| AudioError::Audio(format!("no wave {i}")))?;
        out = acb::with_wave_facts(&out, id, false, f.samples, f.looping)?;
    }
    let bytes = new.iter().map(|(&i, (w, _))| (i, w.clone())).collect();
    acb::with_memory(&out, &replace(memory, &bytes)?)
}
