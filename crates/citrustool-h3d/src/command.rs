//! Where a GPU command list writes a register: the file positions of its parameter words, so a
//! writer can patch them.

use crate::H3dError;
use crate::header::{self, u32_at};

/// The longest command list [`command_words`] reads, in words: the bound the item reader puts
/// on any list an item names.
pub const MAX_WORDS: usize = crate::items::MAX_LIST as usize;

/// A parameter word that writes a register: its file position and its command's byte mask
/// (bits 0–3, one per byte of the register, never 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandWord {
    pub at: usize,
    pub mask: u8,
}

impl CommandWord {
    /// Whether the word writes all four bytes of its register. A caller that replaces the whole
    /// register refuses a word that does not ([`crate::BchPatch::put_masked`] writes the rest).
    pub fn whole(&self) -> bool {
        self.mask == 0xF
    }
}

/// Every parameter word of the command list of `words` words at file position `list` in the
/// BCH `bytes` that writes `register`, in list order, with its byte mask.
///
/// The list must lie inside the BCH's command section, 4-aligned, and hold at most
/// [`MAX_WORDS`] words. It is read as the PICA reads it: per command a first parameter, a
/// header (bits 0–15 register, bits 16–19 byte mask, bits 20–27 extra parameters, bit 31
/// consecutive registers), the extra parameters, and a padding word when their count is odd.
/// Without bit 31 every parameter writes the header's register (a single write or a burst);
/// with it, parameter k writes register + k. A parameter whose mask is 0 writes no byte of its
/// register and is not returned; one with a partial mask writes some of its bytes and is, with
/// its mask. A list that ends inside a command (its parameters, or a single word left over) is
/// an error.
pub fn command_words(
    bytes: &[u8],
    list: usize,
    words: usize,
    register: u16,
) -> Result<Vec<CommandWord>, H3dError> {
    // at most one position per word of the list
    let mut out = Vec::new();
    walk(bytes, list, words, |target, word| {
        if word.mask != 0 && target == register {
            out.push(word);
        }
    })?;
    Ok(out)
}

/// The file positions of the four words (w, z, y, x) of every write of the vertex program's
/// number `index` in the command list of `words` words at file position `list`: a list sets the
/// place (register 0x2C0, bit 31: numbers of 32 bits) and then the words (0x2C1 to 0x2C8), and
/// the place goes on by one after each four. Numbers of 24 bits and words written in part are
/// passed over.
pub fn uniform_words(
    bytes: &[u8],
    list: usize,
    words: usize,
    index: u8,
) -> Result<Vec<[usize; 4]>, H3dError> {
    let mut out = Vec::new();
    let (mut place, mut row) = (None, Vec::with_capacity(4));
    walk(bytes, list, words, |target, word| match target {
        0x2C0 => {
            let value = u32_at(bytes, word.at).unwrap_or(0);
            place = (word.whole() && value >> 31 == 1).then_some(value & 0xFF);
            row.clear();
        }
        0x2C1..=0x2C8 => {
            let Some(at) = place.filter(|_| word.whole()) else {
                place = None;
                return;
            };
            row.push(word.at);
            if let [w, z, y, x] = row[..] {
                if at == u32::from(index) {
                    out.push([w, z, y, x]);
                }
                row.clear();
                place = Some(at + 1);
            }
        }
        _ => {}
    })?;
    Ok(out)
}

/// Gives `each` every parameter word of a command list with the register it writes, in order.
fn walk(
    bytes: &[u8],
    list: usize,
    words: usize,
    mut each: impl FnMut(u16, CommandWord),
) -> Result<(), H3dError> {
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
            let at = if k == 0 { i } else { i + 1 + k };
            each(
                target,
                CommandWord {
                    at: list + at * 4,
                    mask: mask as u8,
                },
            );
        }
        // commands are 8-byte aligned
        i += 2 + extra + (extra & 1);
    }
    // a single word left over is half a command
    if i < words {
        return Err(bad("a command runs past the list"));
    }
    Ok(())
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

    fn positions(b: &[u8], at: usize, words: usize, register: u16) -> Vec<usize> {
        let found = command_words(b, at, words, register).unwrap();
        found.iter().map(|w| w.at).collect()
    }

    #[test]
    fn command_words_takes_lists_as_long_as_the_reader_does() {
        assert_eq!(MAX_WORDS, crate::items::MAX_LIST as usize);
        // 0x200 single writes of 0x085: the longest list an item may name
        let single = head(0x085, 0xF, 0, false);
        let words: Vec<u32> = (0..MAX_WORDS as u32)
            .map(|i| if i % 2 == 1 { single } else { i })
            .collect();
        let (b, at) = with_list(&words);
        assert_eq!(positions(&b, at, MAX_WORDS, 0x085).len(), MAX_WORDS / 2);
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
        let expect: Vec<CommandWord> = [
            (0, 0xF),
            (5, 0xF),
            (8, 0xF),
            (10, 0xF),
            (11, 0xF),
            (14, 0x3),
        ]
        .iter()
        .map(|&(w, mask)| CommandWord {
            at: at + w * 4,
            mask,
        })
        .collect();
        assert_eq!(found, expect);
        assert!(found[..5].iter().all(CommandWord::whole));
        assert!(!found[5].whole());
        // the consecutive command's other registers
        assert_eq!(positions(&b, at, words.len(), 0x083), [at + 8]);
        assert_eq!(positions(&b, at, words.len(), 0x086), [at + 24]);
        assert_eq!(positions(&b, at, words.len(), 0x082), [at + 16 * 4]);
        assert!(
            command_words(&b, at, words.len(), 0x086 + 1)
                .unwrap()
                .is_empty()
        );
        // a prefix of the list reads only that prefix
        assert_eq!(positions(&b, at, 2, 0x085), [at]);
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

    #[test]
    fn a_trailing_single_word_is_an_error() {
        let words = [0x11, head(0x085, 0xF, 0, false), 0x12, 0];
        let (b, at) = with_list(&words);
        assert_eq!(positions(&b, at, 2, 0x085), [at]);
        assert_eq!(positions(&b, at, 4, 0x085), [at]);
        let e = command_words(&b, at, 3, 0x085).unwrap_err();
        assert!(e.to_string().contains("runs past the list"), "{e}");
    }

    #[test]
    fn an_odd_burst_pads_and_consecutive_registers_wrap() {
        let words = [
            // 0: burst of two writes to 0x085, then a padding word
            0x11,
            head(0x085, 0xF, 1, false),
            0x12,
            0,
            // 4: the next command
            0x21,
            head(0x085, 0xF, 0, false),
            // 6: consecutive from 0xFFFF: the second parameter writes 0x0000
            0x31,
            head(0xFFFF, 0xF, 1, true),
            0x32,
            0,
        ];
        let (b, at) = with_list(&words);
        assert_eq!(positions(&b, at, words.len(), 0x085), [at, at + 8, at + 16]);
        assert_eq!(positions(&b, at, words.len(), 0xFFFF), [at + 24]);
        assert_eq!(positions(&b, at, words.len(), 0x0000), [at + 32]);
    }
}
