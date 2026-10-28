//! MSBP, the LibMessageStudio project file: the colour table (CLR1) and its names (CLB1), which
//! the colour tag's index points into.

use crate::TextError;

/// One colour of the project's table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedColor {
    pub index: u16,
    pub name: Option<String>,
    pub rgba: [u8; 4],
}

/// The colour tag's value that ends a coloured run.
pub const DEFAULT_COLOR: u16 = 0xFFFF;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The colours of an MSBP, named where CLB1 names them.
pub fn colors(bytes: &[u8]) -> Result<Vec<NamedColor>, TextError> {
    let what = "MSBP";
    if bytes.get(..8) != Some(b"MsgPrjBn".as_slice()) {
        return Err(TextError::format(what, "no MsgPrjBn header"));
    }
    let count = bytes
        .get(0x0E..0x10)
        .map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let mut clr = None;
    let mut clb = None;
    let mut at = 0x20;
    for _ in 0..count {
        let Some(head) = bytes.get(at..at + 16) else {
            break;
        };
        let size = u32_at(head, 4).unwrap_or(0) as usize;
        let Some(data) = at
            .checked_add(16 + size)
            .and_then(|end| bytes.get(at + 16..end))
        else {
            return Err(TextError::format(what, "a section ends early"));
        };
        match &head[..4] {
            b"CLR1" => clr = Some(data),
            b"CLB1" => clb = Some(data),
            _ => {}
        }
        at = (at + 16 + size).div_ceil(16) * 16;
    }
    let Some(clr) = clr else {
        return Ok(Vec::new());
    };
    let n = u32_at(clr, 0).unwrap_or(0) as usize;
    if n > clr.len() / 4 {
        return Err(TextError::format(what, "more colours than bytes"));
    }
    let names = match clb {
        Some(clb) => crate::lms::parse_labels(clb, n)?,
        None => vec![None; n],
    };
    (0..n)
        .map(|i| {
            let rgba = clr
                .get(4 + 4 * i..8 + 4 * i)
                .ok_or_else(|| TextError::format(what, "the colour table ends early"))?;
            Ok(NamedColor {
                index: i as u16,
                name: names[i].clone(),
                rgba: [rgba[0], rgba[1], rgba[2], rgba[3]],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::msbp_bytes;

    #[test]
    fn colours_come_with_their_names() {
        let bytes = msbp_bytes(
            &[("Red", [255, 0, 0, 255]), ("Blue", [0, 0, 255, 255])],
            true,
        );
        let colors = colors(&bytes).unwrap();
        assert_eq!(colors.len(), 2);
        assert_eq!(colors[1].name.as_deref(), Some("Blue"));
        assert_eq!(colors[1].rgba, [0, 0, 255, 255]);
        assert_eq!(colors[0].index, 0);
    }

    #[test]
    fn without_names_the_colours_stay() {
        let bytes = msbp_bytes(&[("Red", [255, 0, 0, 255])], false);
        let colors = colors(&bytes).unwrap();
        assert_eq!((colors.len(), colors[0].name.clone()), (1, None));
    }

    #[test]
    fn not_an_msbp_or_cut_short() {
        assert!(colors(b"MsgStdBn").is_err());
        let mut bytes = msbp_bytes(&[("Red", [255, 0, 0, 255])], true);
        bytes.truncate(0x30);
        assert!(colors(&bytes).is_err());
        // no CLR1: no colours
        let mut empty = b"MsgPrjBn\xff\xfe\0\0\0\x03\0\0".to_vec();
        empty.resize(0x20, 0);
        assert_eq!(colors(&empty).unwrap(), Vec::new());
    }
}
