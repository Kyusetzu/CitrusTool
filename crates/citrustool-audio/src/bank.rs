//! BCBNK: a bank, the instruments sequences play. Each program number has an instrument, split
//! by key and by velocity into regions; a region names a wave of a wave archive and how it
//! sounds. This reads and lists them; it writes nothing.

use crate::AudioError;
use crate::bin::Reader;
use crate::csar::wave_table;
use crate::seq::key_name;

const WHAT: &str = "BCBNK";

/// The most instruments and regions read (the largest bank seen has 1,012 instruments).
const MAX_INSTRUMENTS: usize = 65_536;
const MAX_REGIONS: usize = 262_144;

/// Which keys and velocities play which wave, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// The lowest and the highest key and velocity.
    pub keys: (u8, u8),
    pub velocities: (u8, u8),
    /// The wave's place in the bank's wave table.
    pub wave: u32,
    /// The key that plays the wave as recorded.
    pub original_key: Option<u8>,
    /// Of 127.
    pub volume: Option<u8>,
    /// 64 is the middle.
    pub pan: Option<u8>,
    /// How much faster the wave plays.
    pub pitch: Option<f32>,
    /// The wave plays to its end whatever the note's length.
    pub whole: bool,
    /// Notes of one group (not 0) cut each other off.
    pub group: u8,
    /// How it is read between samples: 0 smoothly, 1 in a line, 2 not at all.
    pub interpolation: u8,
    /// Attack, decay, sustain, hold, release.
    pub envelope: Option<[u8; 5]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bank {
    /// The waves the regions name: wave archive ID, index.
    pub waves: Vec<(u32, u32)>,
    /// By program number; `None` for an empty one.
    pub instruments: Vec<Option<Vec<Region>>>,
}

pub fn is_bank(head: &[u8]) -> bool {
    head.starts_with(b"CBNK")
}

/// The bank in `b`.
pub fn read(b: &[u8]) -> Result<Bank, AudioError> {
    let r = Reader::new(WHAT, b);
    if !is_bank(b) {
        return Err(r.bad("not a bank"));
    }
    let waves = wave_table(b, b"CBNK", 0x5800)?;
    let (info, size) = r.block(0x5800)?.ok_or_else(|| r.bad("no INFO block"))?;
    let r = Reader::new(WHAT, &b[..info + size]);
    let mut left = MAX_REGIONS;
    let instruments = match r.reference(info + 8, info)? {
        None => Vec::new(),
        Some((_, table)) => {
            let n = r.usize(table)?;
            if n > MAX_INSTRUMENTS {
                return Err(r.bad(format!("a table of {n} instruments")));
            }
            (0..n)
                .map(|i| match r.reference(table + 4 + 8 * i, table)? {
                    Some((0x5900, at)) => regions(&r, at, waves.len(), &mut left).map(Some),
                    Some((kind, _)) if kind != 0x5903 => {
                        Err(r.bad(format!("program {i} of kind {kind:#x}")))
                    }
                    _ => Ok(None),
                })
                .collect::<Result<_, _>>()?
        }
    };
    Ok(Bank { waves, instruments })
}

/// The regions of the instrument at `at`.
fn regions(
    r: &Reader,
    at: usize,
    waves: usize,
    left: &mut usize,
) -> Result<Vec<Region>, AudioError> {
    let mut out = Vec::new();
    for (keys, key_region) in ranges(r, at)? {
        for (velocities, at) in ranges(r, key_region)? {
            *left = left
                .checked_sub(1)
                .ok_or_else(|| r.bad(format!("more than {MAX_REGIONS} regions")))?;
            out.push(region(r, at, keys, velocities, waves)?);
        }
    }
    Ok(out)
}

/// The lowest and the highest value of a range, and where what it leads to lies.
type Range = ((u8, u8), usize);

/// The table a key or a velocity is looked up in, at the reference `at`: the lowest and the
/// highest value and what they lead to. Neighbours that lead to the same are one.
fn ranges(r: &Reader, at: usize) -> Result<Vec<Range>, AudioError> {
    let Some((kind, table)) = r.reference(at, at)? else {
        return Ok(Vec::new());
    };
    let mut out: Vec<Range> = Vec::new();
    let mut push = |range: (u8, u8), entry: usize| -> Result<(), AudioError> {
        let Some((_, to)) = r.reference(entry, table)? else {
            return Ok(());
        };
        match out.last_mut() {
            Some((last, same)) if *same == to && last.1.checked_add(1) == Some(range.0) => {
                last.1 = range.1;
            }
            _ => out.push((range, to)),
        }
        Ok(())
    };
    match kind {
        0x6000 => push((0, 127), table)?,
        0x6001 => {
            let n = r.usize(table)?;
            if n > 128 {
                return Err(r.bad(format!("a table of {n} ranges")));
            }
            let refs = table + 4 + n.div_ceil(4) * 4;
            let mut low = 0;
            for i in 0..n {
                let high = r.u8(table + 4 + i)?;
                if high < low || high > 127 {
                    return Err(r.bad("key ranges out of order"));
                }
                push((low, high), refs + 8 * i)?;
                low = high + 1;
            }
        }
        0x6002 => {
            let (low, high) = (r.u8(table)?, r.u8(table + 1)?);
            if high > 127 || low > high {
                return Err(r.bad("a key range out of order"));
            }
            for (i, v) in (low..=high).enumerate() {
                push((v, v), table + 4 + 8 * i)?;
            }
        }
        kind => return Err(r.bad(format!("a table of kind {kind:#x}"))),
    }
    Ok(out)
}

fn region(
    r: &Reader,
    at: usize,
    keys: (u8, u8),
    velocities: (u8, u8),
    waves: usize,
) -> Result<Region, AudioError> {
    let wave = r.u32(at)?;
    if wave as usize >= waves {
        return Err(r.bad(format!("a region plays wave {wave} of {waves}")));
    }
    let mask = r.u32(at + 4)?;
    // the values follow in the order of their bits, one word each
    let value = |bit: u32| {
        (mask & (1 << bit) != 0)
            .then(|| at + 8 + 4 * (mask & ((1 << bit) - 1)).count_ones() as usize)
    };
    let byte = |bit: u32| value(bit).map(|at| r.u8(at)).transpose();
    let play = value(4).map(|at| r.get::<4>(at)).transpose()?;
    let envelope = match value(9) {
        None => None,
        Some(word) => {
            let holder = at + r.usize(word)?;
            // this reference has no kind, only its offset
            match r.u32(holder + 4)? {
                u32::MAX => None,
                offset => Some(r.get::<5>(holder + offset as usize)?),
            }
        }
    };
    Ok(Region {
        keys,
        velocities,
        wave,
        original_key: byte(0)?,
        volume: byte(1)?,
        pan: byte(2)?,
        pitch: value(3)
            .map(|at| r.u32(at).map(f32::from_bits))
            .transpose()?,
        whole: play.is_some_and(|p| p[0] != 0),
        group: play.map_or(0, |p| p[1]),
        interpolation: play.map_or(0, |p| p[2]),
        envelope,
    })
}

impl Bank {
    /// "4 programs, 12 regions, 9 waves".
    pub fn facts(&self) -> String {
        let count = |n: usize, one: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {one}s"),
        };
        let used = self.instruments.iter().flatten();
        format!(
            "{}, {}, {}",
            count(used.clone().count(), "program"),
            count(used.map(Vec::len).sum(), "region"),
            count(self.waves.len(), "wave")
        )
    }

    /// The bank's listing: each program and its regions. `name` names a wave of a wave archive
    /// (its ID, the wave's index).
    pub fn lines(&self, name: &dyn Fn(u32, u32) -> String) -> Vec<String> {
        let mut out = Vec::new();
        for (program, regions) in self.instruments.iter().enumerate() {
            let Some(regions) = regions else {
                continue;
            };
            out.push(format!("Program {program}:"));
            for region in regions {
                let wave = self
                    .waves
                    .get(region.wave as usize)
                    .map_or_else(String::new, |w| name(w.0, w.1));
                out.push(format!("  {}", region.words(&wave)));
            }
        }
        out
    }
}

impl Region {
    /// "C-1 to B3: SE_A/003, original key C4, volume 127, pan 64, envelope 127 127 127 0 127".
    pub fn words(&self, wave: &str) -> String {
        let mut out = match self.keys {
            (0, 127) => "all keys".to_string(),
            (a, b) if a == b => key_name(a),
            (a, b) => format!("{} to {}", key_name(a), key_name(b)),
        };
        if self.velocities != (0, 127) {
            out.push_str(&format!(
                ", velocity {} to {}",
                self.velocities.0, self.velocities.1
            ));
        }
        out.push_str(&format!(": {wave}"));
        if let Some(key) = self.original_key {
            out.push_str(&format!(", original key {}", key_name(key)));
        }
        if let Some(v) = self.volume {
            out.push_str(&format!(", volume {v}"));
        }
        if let Some(p) = self.pan {
            out.push_str(&format!(", pan {p}"));
        }
        // a ratio, always whole cents
        if let Some(p) = self.pitch
            && p > 0.0
            && p != 1.0
        {
            out.push_str(&format!(", tuned {:+.0} cents", 1200.0 * p.log2()));
        }
        if self.whole {
            out.push_str(", plays to its end");
        }
        if self.group != 0 {
            out.push_str(&format!(", key group {}", self.group));
        }
        if let Some([a, d, s, h, r]) = self.envelope {
            out.push_str(&format!(
                ", attack {a}, decay {d}, sustain {s}, hold {h}, release {r}"
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{BankRegion, bank_bytes};

    fn sample() -> Vec<u8> {
        let region = |upto, wave| BankRegion {
            upto,
            wave,
            volume: 127,
            pitch: 1.0,
            group: 0,
        };
        bank_bytes(
            &[(0x0500_0000, 0), (0x0500_0000, 1)],
            &[
                Some(vec![region(127, 1)]),
                None,
                Some(vec![
                    region(59, 0),
                    BankRegion {
                        volume: 90,
                        pitch: 2.0,
                        group: 3,
                        ..region(127, 1)
                    },
                ]),
            ],
        )
    }

    #[test]
    fn a_bank_lists_its_programs() {
        let bank = read(&sample()).unwrap();
        assert_eq!(bank.facts(), "2 programs, 3 regions, 2 waves");
        assert_eq!(
            bank.lines(&|warc, i| format!("W{}/{i:03}", warc & 0xFF_FFFF)),
            [
                "Program 0:",
                "  all keys: W0/001, original key C4, volume 127, pan 64, attack 127, decay 126, sustain 125, hold 0, release 124",
                "Program 2:",
                "  C-1 to B3: W0/000, original key C4, volume 127, pan 64, attack 127, decay 126, sustain 125, hold 0, release 124",
                "  C4 to G9: W0/001, original key C4, volume 90, pan 64, tuned +1200 cents, key group 3, attack 127, decay 126, sustain 125, hold 0, release 124",
            ]
        );
    }

    #[test]
    fn damaged_banks_are_refused_or_read_without_harm() {
        let good = sample();
        for cut in 0..good.len() {
            let _ = read(&good[..cut]);
        }
        for at in 0..good.len() {
            for v in [0, 1, 0x7F, 0x80, 0xFF] {
                let mut b = good.clone();
                b[at] = v;
                let _ = read(&b);
            }
        }
        // a region that plays a wave the bank does not have
        let one = bank_bytes(
            &[(0x0500_0000, 0)],
            &[Some(vec![BankRegion {
                upto: 127,
                wave: 1,
                volume: 1,
                pitch: 1.0,
                group: 0,
            }])],
        );
        assert!(read(&one).is_err());
    }
}
