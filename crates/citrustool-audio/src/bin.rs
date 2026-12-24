//! Bounds-checked little-endian reading for the Nintendo audio formats: plain values, references
//! (a type and an offset from a base) and reference tables.

use crate::AudioError;

/// Little-endian reads that fail with a format error instead of panicking.
pub(crate) struct Reader<'a> {
    pub what: &'static str,
    pub b: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(what: &'static str, b: &'a [u8]) -> Reader<'a> {
        Reader { what, b }
    }
    pub fn bad(&self, why: impl Into<String>) -> AudioError {
        AudioError::format(self.what, why)
    }
    pub fn get<const N: usize>(&self, at: usize) -> Result<[u8; N], AudioError> {
        at.checked_add(N)
            .and_then(|end| self.b.get(at..end))
            .map(|s| s.try_into().expect("length checked"))
            .ok_or_else(|| self.bad(format!("ends before offset {at:#x}")))
    }
    pub fn u8(&self, at: usize) -> Result<u8, AudioError> {
        Ok(self.get::<1>(at)?[0])
    }
    pub fn u16(&self, at: usize) -> Result<u16, AudioError> {
        Ok(u16::from_le_bytes(self.get(at)?))
    }
    pub fn u32(&self, at: usize) -> Result<u32, AudioError> {
        Ok(u32::from_le_bytes(self.get(at)?))
    }
    pub fn i16(&self, at: usize) -> Result<i16, AudioError> {
        Ok(i16::from_le_bytes(self.get(at)?))
    }
    pub fn usize(&self, at: usize) -> Result<usize, AudioError> {
        Ok(self.u32(at)? as usize)
    }
    /// The payload of the first block of `kind` a Nintendo sound file's header lists: where it
    /// starts, after the block's own name and size, and its length.
    pub fn block(&self, kind: u16) -> Result<Option<(usize, usize)>, AudioError> {
        for i in 0..usize::from(self.u16(0x10)?).min(4) {
            let e = 0x14 + 12 * i;
            if self.u16(e)? == kind {
                let (at, size) = (self.usize(e + 4)?, self.usize(e + 8)?);
                return match size.checked_sub(8) {
                    Some(len) if at.checked_add(size).is_some_and(|end| end <= self.b.len()) => {
                        Ok(Some((at + 8, len)))
                    }
                    _ => Err(self.bad(format!("block {kind:#x} runs past the file"))),
                };
            }
        }
        Ok(None)
    }
    /// A reference (type, offset) at `at`, its offset taken from `base`; `None` when it is null.
    pub fn reference(&self, at: usize, base: usize) -> Result<Option<(u16, usize)>, AudioError> {
        let (kind, offset) = (self.u16(at)?, self.u32(at + 4)?);
        if kind == 0 || offset == u32::MAX {
            return Ok(None);
        }
        Ok(Some((kind, base + offset as usize)))
    }
    /// The entries of the reference table at `at` (at most 64).
    pub fn table(&self, at: usize) -> Result<Vec<usize>, AudioError> {
        self.table_up_to(at, 64)
    }

    /// The entries of the reference table at `at`, at most `max`.
    pub fn table_up_to(&self, at: usize, max: usize) -> Result<Vec<usize>, AudioError> {
        let count = self.usize(at)?;
        if count > max {
            return Err(self.bad(format!("a table of {count} entries")));
        }
        (0..count)
            .map(|i| {
                self.reference(at + 4 + 8 * i, at)?
                    .map(|(_, o)| o)
                    .ok_or_else(|| self.bad("a null table entry"))
            })
            .collect()
    }
}
