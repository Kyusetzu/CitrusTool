//! The section table of an LMS file (MSBT, MSBP, …): each section is a 16-byte header (magic,
//! data size, 8 padding bytes) and its data, padded to 16 bytes.

/// Where one section of an LMS file lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionInfo {
    pub magic: [u8; 4],
    /// The offset of the section's header in the file.
    pub offset: u32,
    /// The size of the section's data (without header and padding).
    pub size: u32,
}

impl SectionInfo {
    /// The magic as text (`?` for bytes that are not printable ASCII).
    pub fn name(&self) -> String {
        self.magic
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() {
                    char::from(b)
                } else {
                    '?'
                }
            })
            .collect()
    }
}

/// The sections of an LMS file whose table starts at `0x20` and holds `count` sections, with their
/// data. A header past the end ends the table; data past the end is `Err`.
pub(crate) fn sections(
    bytes: &[u8],
    count: usize,
) -> Result<Vec<(SectionInfo, &[u8])>, &'static str> {
    let mut out = Vec::new();
    let mut at = 0x20usize;
    for _ in 0..count {
        let Some(head) = bytes.get(at..at + 16) else {
            break;
        };
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let Some(data) = at
            .checked_add(16 + size as usize)
            .and_then(|end| bytes.get(at + 16..end))
        else {
            return Err("a section ends early");
        };
        out.push((
            SectionInfo {
                magic: [head[0], head[1], head[2], head[3]],
                offset: at as u32,
                size,
            },
            data,
        ));
        at = (at + 16 + size as usize).div_ceil(16) * 16;
    }
    Ok(out)
}
