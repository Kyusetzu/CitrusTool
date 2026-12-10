//! Where a GPU command list writes a register: the file positions of its parameter words, so a
//! writer can patch them.

use crate::H3dError;
use crate::header::{self, u32_at};

/// The longest command list [`command_words`] reads, in words (Stage 2's texture-list cap).
pub const MAX_WORDS: usize = 0x100;

/// The file positions of every parameter word of the command list of `words` words at file
/// position `list` in the BCH `bytes` that writes `register`, in list order.
///
/// The list must lie inside the BCH's command section, 4-aligned, and hold at most
/// [`MAX_WORDS`] words. It is read as the PICA reads it: per command a first parameter, a
/// header (bits 0–15 register, bits 16–19 byte mask, bits 20–27 extra parameters, bit 31
/// consecutive registers), the extra parameters, and a padding word when their count is odd.
/// Without bit 31 every parameter writes the header's register (a single write or a burst);
/// with it, parameter k writes register + k. A parameter whose mask is 0 writes no byte of its
/// register and is not returned; one with a partial mask writes some of its bytes and is.
pub fn command_words(
    bytes: &[u8],
    list: usize,
    words: usize,
    register: u16,
) -> Result<Vec<usize>, H3dError> {
    let bad = |why: &str| H3dError::format("command list", why.to_string());
    if words > MAX_WORDS {
        return Err(bad("it is longer than any list this reader takes"));
    }
    let h = header::header(bytes)?;
    let start = u64::from(h.commands.offset);
    let end = start + u64::from(h.commands.len);
    let last = (list as u64).checked_add(words as u64 * 4);
    if list % 4 != 0 || (list as u64) < start || last.is_none_or(|l| l > end) {
        return Err(bad("it lies outside the command section"));
    }
    let word = |i: usize| u32_at(bytes, list + i * 4).unwrap_or(0);
    // at most one position per word of the list
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 2 <= words {
        let head = word(i + 1);
        let first = (head & 0xFFFF) as u16;
        let mask = (head >> 16) & 0xF;
        let extra = ((head >> 20) & 0xFF) as usize;
        let consecutive = head >> 31 == 1;
        if i + 2 + extra > words {
            return Err(bad("a command runs past the list"));
        }
        for k in 0..=extra {
            let target = if consecutive {
                first.wrapping_add(k as u16)
            } else {
                first
            };
            if mask != 0 && target == register {
                let at = if k == 0 { i } else { i + 1 + k };
                out.push(list + at * 4);
            }
        }
        // commands are 8-byte aligned
        i += 2 + extra + (extra & 1);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Scene, scene};

    /// A command header: register, byte mask, extra parameters, consecutive registers.
    fn head(register: u16, mask: u32, extra: u32, consecutive: bool) -> u32 {
        u32::from(register) | mask << 16 | extra << 20 | u32::from(consecutive) << 31
    }

    /// A 0x22 BCH whose command section is exactly `words`; where they start.
    fn with_list(words: &[u32]) -> (Vec<u8>, usize) {
        let b = scene(
            0x22,
            15,
            &[],
            &Scene {
                raw_commands: words.to_vec(),
                ..Scene::default()
            },
        );
        let at = crate::header(&b).unwrap().commands.offset as usize;
        (b, at)
    }

    #[test]
    fn command_words_finds_every_write_of_a_register() {
        let words = [
            // 0: single write
            0x11,
            head(0x085, 0xF, 0, false),
            // 2: consecutive 0x083..0x086, then a padding word
            0x21,
            head(0x083, 0xF, 3, true),
            0x22,
            0x23,
            0x24,
            0,
            // 8: burst of three writes to 0x085
            0x31,
            head(0x085, 0xF, 2, false),
            0x32,
            0x33,
            // 12: a mask of 0 writes no byte
            0x41,
            head(0x085, 0, 0, false),
            // 14: a partial mask still writes the register
            0x51,
            head(0x085, 0x3, 0, false),
            // 16: another register
            0x61,
            head(0x082, 0xF, 0, false),
            // 18: consecutive from 0x085, masked off entirely
            0x71,
            head(0x085, 0, 1, true),
            0x72,
            0,
        ];
        let (b, at) = with_list(&words);
        let found = command_words(&b, at, words.len(), 0x085).unwrap();
        let expect: Vec<usize> = [0, 5, 8, 10, 11, 14].iter().map(|w| at + w * 4).collect();
        assert_eq!(found, expect);
        for &p in &found {
            assert_ne!(b[p], 0x41);
        }
        // the consecutive command's other registers
        assert_eq!(command_words(&b, at, words.len(), 0x083).unwrap(), [at + 8]);
        assert_eq!(
            command_words(&b, at, words.len(), 0x086).unwrap(),
            [at + 24]
        );
        assert_eq!(
            command_words(&b, at, words.len(), 0x082).unwrap(),
            [at + 16 * 4]
        );
        assert!(
            command_words(&b, at, words.len(), 0x086 + 1)
                .unwrap()
                .is_empty()
        );
        // a prefix of the list reads only that prefix
        assert_eq!(command_words(&b, at, 2, 0x085).unwrap(), [at]);
    }

    #[test]
    fn command_words_refuses_a_list_outside_the_commands() {
        let words = [
            0x11,
            head(0x085, 0xF, 0, false),
            0x12,
            head(0x085, 0xF, 2, false),
        ];
        let (b, at) = with_list(&words);
        // past the section, unaligned, before it
        assert!(command_words(&b, at, words.len() + 2, 0x085).is_err());
        assert!(command_words(&b, at + 2, 2, 0x085).is_err());
        assert!(command_words(&b, at - 8, 2, 0x085).is_err());
        assert!(command_words(&b, usize::MAX - 3, 2, 0x085).is_err());
        // a command whose parameters run past the list
        assert!(command_words(&b, at, words.len(), 0x085).is_err());
        // longer than any list the reader takes
        assert!(command_words(&b, at, MAX_WORDS + 1, 0x085).is_err());
        assert!(command_words(b"not a bch", 0, 2, 0x085).is_err());
    }
}
