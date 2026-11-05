//! CWAR: a wave archive, the CWAVs that banks and wave sounds play. INFO lists each wave's offset
//! (from the FILE block's payload) and size; FILE holds the waves, each aligned to 0x20.

use crate::AudioError;
use crate::bin::Reader;

const WHAT: &str = "CWAR";

/// Where each wave lies: (offset in the file, size).
pub fn waves(b: &[u8]) -> Result<Vec<(usize, usize)>, AudioError> {
    let r = Reader::new(WHAT, b);
    if r.get::<4>(0)? != *b"CWAR" || r.u16(4)? != 0xFEFF {
        return Err(r.bad("not a little-endian CWAR file"));
    }
    let (mut info, mut file) = (None, None);
    for i in 0..usize::from(r.u16(0x10)?).min(4) {
        let at = 0x14 + 12 * i;
        match r.u16(at)? {
            0x6800 => info = Some(r.usize(at + 4)?),
            0x6801 => file = Some(r.usize(at + 4)?),
            _ => {}
        }
    }
    let (Some(info), Some(file)) = (info, file) else {
        return Err(r.bad("missing its INFO or FILE block"));
    };
    let count = r.usize(info + 8)?;
    if count > 4096 {
        return Err(r.bad(format!("{count} waves")));
    }
    (0..count)
        .map(|i| {
            let e = info + 12 + 12 * i;
            let (offset, size) = (r.usize(e + 4)?, r.usize(e + 8)?);
            let at = file + 8 + offset;
            r.get::<0>(at.checked_add(size).ok_or_else(|| r.bad("a huge wave"))?)?;
            Ok((at, size))
        })
        .collect()
}

/// The archive with the waves at `changes`' indices replaced.
pub fn replace(b: &[u8], changes: &[(usize, Vec<u8>)]) -> Result<Vec<u8>, AudioError> {
    let waves = waves(b)?;
    for (i, _) in changes {
        if *i >= waves.len() {
            return Err(AudioError::format(WHAT, format!("no wave {i}")));
        }
    }
    let wave = |i: usize| -> &[u8] {
        changes
            .iter()
            .rev()
            .find(|(j, _)| *j == i)
            .map_or(&b[waves[i].0..waves[i].0 + waves[i].1], |(_, w)| {
                w.as_slice()
            })
    };
    let mut info = vec![0u8; 4 + 12 * waves.len()];
    info[..4].copy_from_slice(&(waves.len() as u32).to_le_bytes());
    let mut file = Vec::new();
    for i in 0..waves.len() {
        // offsets count from FILE + 8; the payload starts at FILE + 0x20, so waves sit at
        // multiples of 0x20 from there
        file.resize(file.len().div_ceil(0x20) * 0x20, 0);
        let e = 4 + 12 * i;
        info[e..e + 2].copy_from_slice(&0x1F00u16.to_le_bytes());
        info[e + 4..e + 8].copy_from_slice(&((0x18 + file.len()) as u32).to_le_bytes());
        info[e + 8..e + 12].copy_from_slice(&(wave(i).len() as u32).to_le_bytes());
        file.extend_from_slice(wave(i));
    }
    let info = crate::cstm::block(b"INFO", 8, &info);
    let file = crate::cstm::block(b"FILE", 0x20, &file);
    let mut out = b
        .get(..0x40)
        .ok_or_else(|| AudioError::format("CWAR", "the header ends early"))?
        .to_vec();
    out[0xC..0x10].copy_from_slice(&((0x40 + info.len() + file.len()) as u32).to_le_bytes());
    for i in 0..usize::from(u16::from_le_bytes([out[0x10], out[0x11]])).min(4) {
        let at = 0x14 + 12 * i;
        let (o, s) = match u16::from_le_bytes([out[at], out[at + 1]]) {
            0x6800 => (0x40, info.len()),
            0x6801 => (0x40 + info.len(), file.len()),
            _ => continue,
        };
        out[at + 4..at + 8].copy_from_slice(&(o as u32).to_le_bytes());
        out[at + 8..at + 12].copy_from_slice(&(s as u32).to_le_bytes());
    }
    out.extend(info);
    out.extend(file);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cwav;
    use crate::testing::{cwar_bytes, tone};

    #[test]
    fn replacing_one_wave_keeps_the_others() {
        let a = cwav::write(0x0201_0000, 8000, &[tone(500, 8000, 300.0, 9000.0)], None).unwrap();
        let b = cwav::write(0x0201_0000, 8000, &[tone(700, 8000, 500.0, 9000.0)], None).unwrap();
        let archive = cwar_bytes(&[a.clone(), b.clone()]);
        let list = waves(&archive).unwrap();
        assert_eq!(&archive[list[1].0..list[1].0 + list[1].1], &b[..]);
        let longer =
            cwav::write(0x0201_0000, 8000, &[tone(3000, 8000, 200.0, 9000.0)], None).unwrap();
        let out = replace(&archive, &[(0, longer.clone())]).unwrap();
        let list = waves(&out).unwrap();
        assert_eq!(&out[list[0].0..list[0].0 + list[0].1], &longer[..]);
        assert_eq!(&out[list[1].0..list[1].0 + list[1].1], &b[..]);
        assert_eq!(list[1].0 % 0x20, 0);
        assert!(replace(&archive, &[(5, longer)]).is_err());
        assert!(waves(&archive[..0x50]).is_err());
    }

    #[test]
    fn a_file_shorter_than_its_header_gives_an_error_not_a_panic() {
        assert!(replace(&[0; 8], &[]).is_err());
    }
}
