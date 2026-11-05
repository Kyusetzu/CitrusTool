//! Reading little-endian fields whose every access is checked: broken files give `None`, never a
//! panic.

/// Bytes with checked access.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    pub bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { bytes }
    }

    pub fn slice(&self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.bytes.get(at..at.checked_add(len)?)
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn u8(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }

    pub fn u16(&self, at: usize) -> Option<u16> {
        Some(u16::from_le_bytes(self.slice(at, 2)?.try_into().ok()?))
    }

    pub fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.slice(at, 4)?.try_into().ok()?))
    }

    pub fn i32(&self, at: usize) -> Option<i32> {
        Some(i32::from_le_bytes(self.slice(at, 4)?.try_into().ok()?))
    }

    pub fn f32(&self, at: usize) -> Option<f32> {
        Some(f32::from_le_bytes(self.slice(at, 4)?.try_into().ok()?))
    }

    pub fn vec3(&self, at: usize) -> Option<[f32; 3]> {
        Some([self.f32(at)?, self.f32(at + 4)?, self.f32(at + 8)?])
    }

    pub fn vec4(&self, at: usize) -> Option<[f32; 4]> {
        Some([
            self.f32(at)?,
            self.f32(at + 4)?,
            self.f32(at + 8)?,
            self.f32(at + 12)?,
        ])
    }

    /// Three rows of four columns.
    pub fn mat3x4(&self, at: usize) -> Option<[[f32; 4]; 3]> {
        Some([self.vec4(at)?, self.vec4(at + 16)?, self.vec4(at + 32)?])
    }

    /// Where the self-relative pointer at `at` points; `None` when null or outside the bytes.
    pub fn pointer(&self, at: usize) -> Option<usize> {
        let offset = self.i32(at)?;
        if offset == 0 {
            return None;
        }
        usize::try_from(at as i64 + i64::from(offset))
            .ok()
            .filter(|&p| p < self.bytes.len())
    }

    pub fn c_string(&self, at: usize) -> Option<String> {
        let rest = self.bytes.get(at..)?;
        // no name is this long: many names sharing one long string must not fill the memory
        let end = rest.iter().take(4096).position(|&c| c == 0)?;
        Some(String::from_utf8_lossy(&rest[..end]).into_owned())
    }

    /// The string a self-relative pointer at `at` points to.
    pub fn name(&self, at: usize) -> Option<String> {
        self.c_string(self.pointer(at)?)
    }

    /// A list at `at`: (count, where it starts). Refuses a count the bytes cannot hold.
    pub fn list(&self, at: usize, element: usize) -> Option<(usize, usize)> {
        let count = self.u32(at)? as usize;
        if count == 0 {
            return Some((0, 0));
        }
        let start = self.pointer(at + 4)?;
        count
            .checked_mul(element)
            .and_then(|n| n.checked_add(start))
            .filter(|&end| end <= self.bytes.len())?;
        Some((count, start))
    }

    /// The elements of a list of pointers at `at`.
    pub fn pointers(&self, at: usize) -> Option<Vec<usize>> {
        let (count, start) = self.list(at, 4)?;
        (0..count).map(|i| self.pointer(start + 4 * i)).collect()
    }

    /// A dictionary at `at` (count, then a pointer to its DICT record): (name, content) per entry.
    pub fn dict(&self, at: usize) -> Option<Vec<(String, usize)>> {
        let count = self.u32(at)? as usize;
        if count == 0 {
            return Some(Vec::new());
        }
        let dict = self.pointer(at + 4)?;
        if self.slice(dict, 4)? != b"DICT" {
            return None;
        }
        let entries = self.u32(dict + 8)? as usize;
        if entries > self.bytes.len() / 16 {
            return None;
        }
        (0..entries)
            .map(|i| {
                let node = dict + 0x1C + 16 * i;
                Some((self.name(node + 8)?, self.pointer(node + 12)?))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_fields_give_none() {
        let r = Reader::new(&[1, 0, 0, 0, 0xF0, 0xFF, 0xFF, 0x7F]);
        assert_eq!(r.u32(0), Some(1));
        assert_eq!(r.u32(6), None);
        assert_eq!(r.u32(usize::MAX), None);
        // a pointer outside the bytes, and a null one
        assert_eq!(r.pointer(4), None);
        assert_eq!(Reader::new(&[0; 8]).pointer(0), None);
        // a list longer than the bytes
        assert_eq!(r.list(4, 4), None);
    }
}
