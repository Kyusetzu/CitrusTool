//! What the item readers (models, materials, skeleton, lookup tables) share: the words of main
//! read through the relocation table, the GPU command lists those items name (each read once),
//! and the data addresses that bound the buffers.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::header::{Span, u32_at};
use crate::reloc;
use crate::sections::Names;
use crate::{Bch, H3dError, Section, Slot, Support};

/// One register write of a command list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Write {
    pub register: u16,
    pub value: u32,
    /// The value's byte position in the command section.
    pub at: u32,
}

/// The longest command list an item may name, in words (real ones have at most 0x104).
pub(crate) const MAX_LIST: u32 = 0x400;

/// The register writes of the command list of `words` words at `start` in `commands`: per
/// command its first value, a header (bits 0–15 register, bits 20–27 extra values, bit 31
/// consecutive registers), its extra values and a padding word when their count is odd. A
/// header of 0 is a write to register 0 (a no-op the lists contain), not an end.
pub(crate) fn writes(commands: &[u8], start: u32, words: u32) -> Result<Vec<Write>, H3dError> {
    let bad = |why: &str| H3dError::format("command list", why.to_string());
    let end = u64::from(start) + u64::from(words) * 4;
    if start % 4 != 0 || end > commands.len() as u64 {
        return Err(bad("it lies outside the command section"));
    }
    if words > MAX_LIST {
        return Err(bad("it is longer than any item's"));
    }
    let word = |i: u32| u32_at(commands, (start + i * 4) as usize).unwrap_or(0);
    // at most one write per word
    let mut out = Vec::with_capacity(words as usize);
    let mut i = 0u32;
    while i + 2 <= words {
        let head = word(i + 1);
        let register = (head & 0xFFFF) as u16;
        let extra = (head >> 20) & 0xFF;
        let consecutive = head >> 31 == 1;
        if i + 2 + extra > words {
            return Err(bad("a command runs past the list"));
        }
        for k in 0..=extra {
            let at = if k == 0 { i } else { i + 1 + k };
            let register = if consecutive {
                register.wrapping_add(k as u16)
            } else {
                register
            };
            out.push(Write {
                register,
                value: word(at),
                at: start + at * 4,
            });
        }
        i += 2 + extra + (extra & 1);
    }
    Ok(out)
}

#[cfg(test)]
thread_local! {
    static CONTEXTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many reading contexts this thread has built: the tests' counting hook.
#[cfg(test)]
pub(crate) fn contexts_built() -> u64 {
    CONTEXTS.with(std::cell::Cell::get)
}

/// Refuses a slot the gate table does not read in the file's compat value.
pub(crate) fn gate(bch: &Bch, slot: Slot) -> Result<(), H3dError> {
    let compat = bch.header().compat;
    if crate::support(compat, slot) != Support::Read {
        return Err(H3dError::NotReadYet { compat, slot });
    }
    Ok(())
}

/// One read of a file's items.
pub(crate) struct Ctx<'a> {
    pub body: &'a [u8],
    main: &'a [u8],
    strings: &'a [u8],
    commands: &'a [u8],
    /// The flag of each relocated word of main, by its position.
    main_flags: HashMap<u32, u8>,
    /// The same for the command section.
    gpu_flags: HashMap<u32, u8>,
    /// The words of main whose relocation failed its check, with the entry: reading one fails.
    broken: HashMap<u32, (u32, reloc::Reloc)>,
    /// The data addresses the GPU commands hold (texture, vertex and index buffers), sorted: in
    /// the data, in the extended data.
    starts: [Vec<u32>; 2],
    spans: [Span; 2],
    names: Names,
    lists: HashMap<(u32, u32), Rc<Vec<Write>>>,
    /// The items read so far, by offset: an item is read for one parent only.
    taken: HashSet<u32>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(bch: &Bch<'a>) -> Ctx<'a> {
        #[cfg(test)]
        CONTEXTS.with(|c| c.set(c.get() + 1));
        let compat = bch.header().compat;
        let commands = bch.section(Section::Commands);
        let main = bch.section(Section::Main);
        let mut main_flags = HashMap::new();
        let mut gpu_flags = HashMap::new();
        let mut starts = [Vec::new(), Vec::new()];
        for r in bch.relocs() {
            let at = r.position();
            match r.source() {
                0 => {
                    // offsets into the data held in main do not bound buffers: they may point
                    // inside one
                    main_flags.insert(at, r.flag);
                }
                2 => {
                    gpu_flags.insert(at, r.flag);
                    let section = match reloc::target(compat, r.flag) {
                        Some((_, Section::Data)) => 0,
                        Some((_, Section::Extended)) => 1,
                        _ => continue,
                    };
                    if let Some(v) = u32_at(commands, at as usize) {
                        starts[section].push(v);
                    }
                }
                _ => {}
            }
        }
        for s in &mut starts {
            s.sort_unstable();
            s.dedup();
        }
        // one per word, however many entries name it
        let mut broken = HashMap::new();
        for &(index, r) in bch.broken().iter().filter(|(_, r)| r.source() == 0) {
            broken.entry(r.position()).or_insert((index, r));
        }
        Ctx {
            body: bch.body(),
            main,
            strings: bch.section(Section::Strings),
            commands,
            main_flags,
            gpu_flags,
            broken,
            starts,
            spans: [bch.span(Section::Data), bch.span(Section::Extended)],
            names: Names::new(bch.body()),
            lists: HashMap::new(),
            taken: HashSet::new(),
        }
    }

    /// Marks the item at `at` read; an item that two parents name is refused, so that a file
    /// cannot make one array of main read (and allocated) over and over.
    pub(crate) fn take(&mut self, at: u32, what: &'static str) -> Result<(), H3dError> {
        if !self.taken.insert(at) {
            return Err(H3dError::format(
                what,
                format!("the item at {at:#x} is shared by two parents"),
            ));
        }
        Ok(())
    }

    /// Checks that `size` bytes at `at` lie in main.
    pub(crate) fn item(&self, at: u32, size: u32, what: &'static str) -> Result<(), H3dError> {
        if u64::from(at) + u64::from(size) > self.main.len() as u64 {
            return Err(H3dError::format(
                what,
                format!("it runs past main at {at:#x}"),
            ));
        }
        Ok(())
    }

    /// Checks that `count` items of `size` bytes from `at` lie in main.
    pub(crate) fn array(
        &self,
        at: u32,
        count: u32,
        size: u32,
        what: &'static str,
    ) -> Result<(), H3dError> {
        let end = u64::from(count) * u64::from(size) + u64::from(at);
        if end > self.main.len() as u64 {
            return Err(H3dError::format(
                what,
                format!("{count} of {size} bytes at {at:#x} run past main"),
            ));
        }
        Ok(())
    }

    pub(crate) fn word(&self, at: u32) -> Result<u32, H3dError> {
        u32_at(self.main, at as usize)
            .ok_or_else(|| H3dError::format("item", format!("{at:#x} lies past main")))
    }

    pub(crate) fn half(&self, at: u32) -> Result<u16, H3dError> {
        crate::header::u16_at(self.main, at as usize)
            .ok_or_else(|| H3dError::format("item", format!("{at:#x} lies past main")))
    }

    pub(crate) fn byte(&self, at: u32) -> Result<u8, H3dError> {
        self.main
            .get(at as usize)
            .copied()
            .ok_or_else(|| H3dError::format("item", format!("{at:#x} lies past main")))
    }

    pub(crate) fn float(&self, at: u32) -> Result<f32, H3dError> {
        self.word(at).map(f32::from_bits)
    }

    pub(crate) fn floats<const N: usize>(&self, at: u32) -> Result<[f32; N], H3dError> {
        let mut out = [0.0; N];
        for (i, v) in out.iter_mut().enumerate() {
            *v = self.float(at + 4 * i as u32)?;
        }
        Ok(out)
    }

    /// The word at `at` of main, which must not be one whose relocation is broken.
    fn relocatable(&self, at: u32) -> Result<u32, H3dError> {
        if let Some(&(index, r)) = self.broken.get(&at) {
            return Err(crate::sections::broken_word(index, r));
        }
        self.word(at)
    }

    /// The kind-0 offset into main at `at`; None when the word is not relocated so. A word
    /// whose relocation is broken is an error.
    pub(crate) fn offset(&self, at: u32) -> Result<Option<u32>, H3dError> {
        let value = self.relocatable(at)?;
        Ok((self.main_flags.get(&at) == Some(&0)).then_some(value))
    }

    /// The kind-1 name at `at`; None when the word is not relocated so.
    pub(crate) fn name(&mut self, at: u32) -> Result<Option<String>, H3dError> {
        let value = self.relocatable(at)?;
        if self.main_flags.get(&at) != Some(&1) {
            return Ok(None);
        }
        self.names.take(self.strings, value).map(Some)
    }

    /// The kind-2 command list at `at` (its word count follows it), read once per file; None
    /// when the word is not relocated so.
    pub(crate) fn list(&mut self, at: u32) -> Result<Option<Rc<Vec<Write>>>, H3dError> {
        let start = self.relocatable(at)?;
        if self.main_flags.get(&at) != Some(&2) {
            return Ok(None);
        }
        let words = self.word(at + 4)?;
        if let Some(list) = self.lists.get(&(start, words)) {
            return Ok(Some(list.clone()));
        }
        let list = Rc::new(writes(self.commands, start, words)?);
        self.lists.insert((start, words), list.clone());
        Ok(Some(list))
    }

    /// The flag that relocates the command-section word at `at`.
    pub(crate) fn gpu_flag(&self, at: u32) -> Option<u8> {
        self.gpu_flags.get(&at).copied()
    }

    /// Where a buffer at `offset` in `section` (data or extended data) must end: at the next
    /// data address a relocation holds, or at the section's end.
    pub(crate) fn limit(&self, section: Section, offset: u32) -> u32 {
        let k = usize::from(section == Section::Extended);
        let starts = &self.starts[k];
        let next = starts.partition_point(|&s| s <= offset);
        starts
            .get(next)
            .copied()
            .unwrap_or(u32::MAX)
            .min(self.spans[k].len)
    }

    /// Where `section` (data or extended data) starts in the body.
    pub(crate) fn base(&self, section: Section) -> u32 {
        self.spans[usize::from(section == Section::Extended)].offset
    }
}

/// The raw words of `ranges` (start, end) of an item at `at`: (offset in the item, word).
pub(crate) fn raw(ctx: &Ctx, at: u32, ranges: &[(u32, u32)]) -> Result<Vec<(u32, u32)>, H3dError> {
    let mut out = Vec::new();
    for &(start, end) in ranges {
        for k in (start..end).step_by(4) {
            out.push((k, ctx.word(at + k)?));
        }
    }
    Ok(out)
}
