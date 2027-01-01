//! CBMD (`exefs/banner.bin`): what plays when the title is chosen on the HOME Menu. After a 0x88-byte
//! head: packed CGFX files, one for all languages and some per language, and at the end a CWAV.
//! Offsets +8 (31 of them, up to the sound's; 0 for none; retail banners use the first 17) and
//! +0x84 (the sound). A part that changes may change size:
//! the parts after it move, and the offsets with them.

use crate::TextureError;

const WHAT: &str = "CBMD";
const HEAD: usize = 0x88;
const OFFSETS: usize = 8;
const SOUND: usize = 0x84;
/// How many parts the head has offsets for.
const PARTS: usize = (SOUND - OFFSETS) / 4;
/// The sound starts on this.
const SOUND_ALIGN: usize = 0x20;
/// What the system takes; a banner larger than this does not show.
pub const MAX_SIZE: usize = 3 << 20;

fn bad(why: &str) -> TextureError {
    TextureError::format(WHAT, why)
}

fn u32_at(b: &[u8], at: usize) -> Result<usize, TextureError> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
        .ok_or_else(|| bad("the head ends early"))
}

/// A packed CGFX of the banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Its place among the offsets.
    pub index: usize,
    /// The packed bytes.
    pub bytes: Vec<u8>,
}

impl Part {
    /// How the export names it: "common" for the first, "part_1" and so on for those of a language.
    pub fn label(&self) -> String {
        if self.index == 0 {
            "common".to_string()
        } else {
            format!("part_{}", self.index)
        }
    }
}

/// A banner as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    head: Vec<u8>,
    pub parts: Vec<Part>,
    /// The CWAV, and whatever is behind it.
    pub sound: Vec<u8>,
}

/// Reads a CBMD.
pub fn read(b: &[u8]) -> Result<Banner, TextureError> {
    if b.get(..4) != Some(b"CBMD".as_slice()) || b.len() < HEAD {
        return Err(bad("no CBMD head"));
    }
    let sound = u32_at(b, SOUND)?;
    if sound < HEAD || sound > b.len() {
        return Err(bad("the sound is outside the file"));
    }
    let mut at = Vec::new();
    for index in 0..PARTS {
        let offset = u32_at(b, OFFSETS + 4 * index)?;
        if offset != 0 {
            at.push((index, offset));
        }
    }
    if at.windows(2).any(|w| w[0].1 >= w[1].1)
        || at.first().is_some_and(|f| f.1 != HEAD)
        || at.last().is_some_and(|l| l.1 >= sound)
    {
        return Err(bad("parts that are not in order"));
    }
    let mut parts = Vec::with_capacity(at.len());
    for (i, &(index, from)) in at.iter().enumerate() {
        let to = at.get(i + 1).map_or(sound, |n| n.1);
        let all = &b[from..to];
        // the zeros that bring the sound to its alignment are not the part's: writing makes them.
        // Those a packed stream ends in are.
        let padding = if i + 1 == at.len() {
            let room = (sound - 1) % SOUND_ALIGN;
            let stream = citrustool_archive::lz11::validate(all).unwrap_or(0);
            let behind = all[stream..].iter().rev();
            behind.take_while(|&&v| v == 0).count().min(room)
        } else {
            0
        };
        parts.push(Part {
            index,
            bytes: all[..all.len() - padding].to_vec(),
        });
    }
    Ok(Banner {
        head: b[..HEAD].to_vec(),
        parts,
        sound: b[sound..].to_vec(),
    })
}

impl Banner {
    /// The file. Unchanged, it is the file it was read from.
    pub fn write(&self) -> Result<Vec<u8>, TextureError> {
        let mut out = self.head.clone();
        for part in &self.parts {
            let at = u32::try_from(out.len()).map_err(|_| bad("a banner too large"))?;
            out[OFFSETS + 4 * part.index..OFFSETS + 4 * part.index + 4]
                .copy_from_slice(&at.to_le_bytes());
            out.extend_from_slice(&part.bytes);
        }
        out.resize(out.len().next_multiple_of(SOUND_ALIGN), 0);
        let at = u32::try_from(out.len()).map_err(|_| bad("a banner too large"))?;
        out[SOUND..SOUND + 4].copy_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&self.sound);
        if out.len() > MAX_SIZE {
            return Err(TextureError::format(
                WHAT,
                format!(
                    "the banner would be {} bytes; the system takes {MAX_SIZE}",
                    out.len()
                ),
            ));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::cbmd_bytes;

    #[test]
    fn a_banner_reads_and_writes_back_the_same() {
        let b = cbmd_bytes(
            &[(0, vec![1; 40]), (1, vec![2; 7]), (3, vec![3; 9])],
            &[9; 32],
        );
        let banner = read(&b).unwrap();
        let labels: Vec<String> = banner.parts.iter().map(Part::label).collect();
        assert_eq!(labels, ["common", "part_1", "part_3"]);
        assert_eq!(banner.parts[1].bytes, [2; 7]);
        assert_eq!(banner.sound, [9; 32]);
        assert_eq!(banner.write().unwrap(), b);
    }

    #[test]
    fn a_part_that_grows_moves_the_rest() {
        let b = cbmd_bytes(&[(0, vec![1; 40]), (1, vec![2; 7])], &[9; 32]);
        let mut banner = read(&b).unwrap();
        banner.parts[0].bytes = vec![5; 1000];
        let new = read(&banner.write().unwrap()).unwrap();
        assert_eq!(new.parts[0].bytes, [5; 1000]);
        assert_eq!(new.parts[1].bytes, [2; 7]);
        assert_eq!(new.sound, [9; 32]);
    }

    #[test]
    fn a_packed_part_that_ends_in_zeros_keeps_them() {
        // nine plain bytes, the last of them 0 behind a flag byte of 0
        let packed = [0x11, 9, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0];
        let plain = crate::lz11::decompress(&packed).unwrap();
        assert_eq!(plain, [1, 2, 3, 4, 5, 6, 7, 8, 0]);
        for parts in [
            vec![(0, packed.to_vec())],
            vec![(0, vec![1; 40]), (1, packed.to_vec())],
        ] {
            let b = cbmd_bytes(&parts, &[9; 32]);
            let banner = read(&b).unwrap();
            assert_eq!(banner.parts.last().unwrap().bytes, packed);
            assert_eq!(banner.write().unwrap(), b);
        }
    }

    /// Retail banners use the slots up to 16 (Taiwan): none may count as the tail of another.
    #[test]
    fn the_parts_of_every_language_slot_are_kept() {
        let slots = [0, 1, 13, 14, 15, 16, 30];
        let parts: Vec<_> = slots.iter().map(|&i| (i, vec![i as u8 + 1; 12])).collect();
        let b = cbmd_bytes(&parts, &[9; 32]);
        let mut banner = read(&b).unwrap();
        assert_eq!(banner.parts.len(), slots.len());
        assert_eq!(banner.write().unwrap(), b);
        banner.parts[2].bytes = vec![77; 500];
        let new = read(&banner.write().unwrap()).unwrap();
        for (part, slot) in new.parts.iter().zip(slots) {
            assert_eq!(part.index, slot);
            if slot != 13 {
                assert_eq!(part.bytes, vec![slot as u8 + 1; 12], "slot {slot}");
            }
        }
    }

    #[test]
    fn a_banner_over_the_limit_is_refused() {
        let b = cbmd_bytes(&[(0, vec![1; 40])], &[9; 32]);
        let mut banner = read(&b).unwrap();
        banner.parts[0].bytes = vec![5; MAX_SIZE];
        assert!(
            banner
                .write()
                .unwrap_err()
                .to_string()
                .contains("system takes")
        );
    }

    #[test]
    fn damaged_banners_are_errors_not_panics() {
        let b = cbmd_bytes(&[(0, vec![1; 40]), (1, vec![2; 7])], &[9; 32]);
        for cut in 0..b.len() {
            let _ = read(&b[..cut]);
        }
        for at in 0..b.len() {
            let mut d = b.clone();
            d[at] ^= 0xFF;
            if let Ok(banner) = read(&d) {
                let _ = banner.write();
            }
        }
        assert!(read(&b[..8]).is_err());
    }
}
