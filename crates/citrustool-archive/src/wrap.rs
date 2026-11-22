//! The packing around a file or member: LZ10 or LZ11 (Yaz0 follows). A wrapper is seen by a strict
//! check, never by a trial decode while listing: LZ11 by [`lz11::is_lz11`], LZ10 by
//! [`lz10::is_lz10`] and a stream that takes the whole file. A changed file is packed again with
//! the codec it had; an unchanged one keeps its bytes.

use crate::{ArchiveError, lz10, lz11};

/// How a file is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wrap {
    Lz10,
    Lz11,
    /// Recognised from Task 5 on; [`detect`] does not return it yet.
    Yaz0,
}

impl Wrap {
    /// The codec's name, as the CLI and the GUI show it.
    pub fn name(self) -> &'static str {
        match self {
            Wrap::Lz10 => "LZ10",
            Wrap::Lz11 => "LZ11",
            Wrap::Yaz0 => "Yaz0",
        }
    }
}

/// How the whole of `b` is packed, if it is.
pub fn detect(b: &[u8]) -> Option<Wrap> {
    match b.first() {
        Some(0x11) if lz11::is_lz11(b) => Some(Wrap::Lz11),
        Some(0x10) if lz10::is_whole(b) => Some(Wrap::Lz10),
        _ => None,
    }
}

/// The codec the type byte of `b` names (0x10 LZ10, 0x11 LZ11), for content already judged packed
/// (by [`head`] and the magic inside): no check of the stream.
pub fn by_type(b: &[u8]) -> Option<Wrap> {
    match b.first() {
        Some(0x10) => Some(Wrap::Lz10),
        Some(0x11) => Some(Wrap::Lz11),
        _ => None,
    }
}

/// How the file whose first bytes are `head` and whose length is `len` seems packed, and its
/// first `limit` unpacked bytes: for a classifier that has only the start of a file. While
/// listing this is a bounded prefix decode of `head` alone (at most `limit` bytes out), as the
/// LZ11 checks did before; a file that passes is packed or not by what the unpacked bytes are,
/// and the caller checks their magic.
///
/// LZ10 must first pass [`lz10::looks_lz10`]. LZ11 has no size bound worth checking: one
/// reference of 4 bytes makes up to 0x10110, so any size fits any length, and a claimed size of
/// 0 or a broken start unpacks to no magic. The inner magic is its plausibility check.
pub fn head(head: &[u8], len: usize, limit: usize) -> Option<(Wrap, Vec<u8>)> {
    match head.first() {
        Some(0x11) => lz11::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Lz11, p)),
        Some(0x10) if lz10::looks_lz10(head, len) => lz10::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Lz10, p)),
        _ => None,
    }
}

/// How the whole of `b` is packed when it carries its own zero padding up to `align` (a pack
/// member: the stream may be followed by fewer than `align` zero bytes), if it is.
pub fn detect_padded(b: &[u8], align: usize) -> Option<Wrap> {
    if let Some(w) = detect(b) {
        return Some(w);
    }
    let padding = |used: usize| {
        let rest = &b[used..];
        rest.len() < align && rest.iter().all(|&c| c == 0)
    };
    match b.first() {
        Some(0x11) => lz11::validate(b).is_ok_and(padding).then_some(Wrap::Lz11),
        Some(0x10) if lz10::is_lz10(b) => {
            lz10::validate(b).is_ok_and(padding).then_some(Wrap::Lz10)
        }
        _ => None,
    }
}

/// The plain bytes of `b` and how it was packed (None and `b` itself when it is not packed).
pub fn unwrap(b: &[u8]) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    unpack_as(detect(b), b)
}

/// [`unwrap`] as [`detect_padded`] sees `b`.
pub fn unwrap_padded(b: &[u8], align: usize) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    unpack_as(detect_padded(b, align), b)
}

fn unpack_as(wrap: Option<Wrap>, b: &[u8]) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    let refuse = |e: String| ArchiveError::format("packed file", e);
    Ok(match wrap {
        Some(Wrap::Lz11) => (
            Some(Wrap::Lz11),
            lz11::decompress(b).map_err(|e| refuse(e.to_string()))?,
        ),
        Some(Wrap::Lz10) => (
            Some(Wrap::Lz10),
            lz10::decompress(b).map_err(|e| refuse(e.to_string()))?,
        ),
        Some(Wrap::Yaz0) => return Err(ArchiveError::Unsupported("Yaz0".into())),
        None => (None, b.to_vec()),
    })
}

/// `plain` packed the way `original` was (`wrap` is what [`detect`] said of it): `original`
/// itself when `plain` is what it unpacks to, so untouched packed data keeps its bytes.
pub fn rewrap(wrap: Option<Wrap>, original: &[u8], plain: Vec<u8>) -> Vec<u8> {
    let unchanged = |unpacked: Option<Vec<u8>>| unpacked.is_some_and(|u| u == plain);
    match wrap {
        None => plain,
        Some(Wrap::Lz11) if unchanged(lz11::decompress(original).ok()) => original.to_vec(),
        Some(Wrap::Lz10) if unchanged(lz10::decompress(original).ok()) => original.to_vec(),
        Some(w) => pack(w, plain),
    }
}

/// `plain` packed with `wrap`. Nothing stays nothing: a packed empty stream would read back as
/// raw bytes (a size of 0 is no stream), so an empty file or entry is stored as zero bytes.
pub fn pack(wrap: Wrap, plain: Vec<u8>) -> Vec<u8> {
    if plain.is_empty() {
        return plain;
    }
    match wrap {
        Wrap::Lz11 => lz11::compress(&plain),
        Wrap::Lz10 => lz10::compress(&plain),
        // nothing returns Yaz0 before Task 5
        Wrap::Yaz0 => plain,
    }
}

/// [`rewrap`] with the codec [`detect`] sees in `original`.
pub fn again(original: &[u8], plain: Vec<u8>) -> Vec<u8> {
    rewrap(detect(original), original, plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_codecs_are_seen_and_kept() {
        let plain = b"CGFX and more, and more, and more".to_vec();
        for (wrap, packed) in [
            (Wrap::Lz10, lz10::compress(&plain)),
            (Wrap::Lz11, lz11::compress(&plain)),
        ] {
            assert_eq!(detect(&packed), Some(wrap));
            assert_eq!(unwrap(&packed).unwrap(), (Some(wrap), plain.clone()));
            let (w, p) = head(&packed[..16], packed.len(), 4).unwrap();
            assert_eq!((w, p.as_slice()), (wrap, b"CGFX".as_slice()));
            // unchanged: the very bytes; changed: the same codec
            assert_eq!(rewrap(Some(wrap), &packed, plain.clone()), packed);
            let new = again(&packed, b"new new new new".to_vec());
            assert_eq!(detect(&new), Some(wrap));
            assert_eq!(unwrap(&new).unwrap().1, b"new new new new");
        }
        assert_eq!(unwrap(b"CGFX").unwrap(), (None, b"CGFX".to_vec()));
        assert_eq!(again(b"raw", b"new".to_vec()), b"new");
        assert_eq!(Wrap::Lz10.name(), "LZ10");
    }

    #[test]
    fn nothing_is_stored_as_nothing() {
        for wrap in [Wrap::Lz10, Wrap::Lz11] {
            assert!(pack(wrap, Vec::new()).is_empty());
            let packed = pack(wrap, b"some some some".to_vec());
            assert!(rewrap(Some(wrap), &packed, Vec::new()).is_empty());
        }
        assert_eq!(unwrap(&[]).unwrap(), (None, Vec::new()));
    }

    #[test]
    fn a_raw_file_starting_like_lz10_stays_raw() {
        let mut raw = vec![0x10, 4, 0, 0, 0, b'a', b'b', b'c', b'd'];
        raw.extend(b"and the raw file goes on with its own data");
        assert_eq!(detect(&raw), None);
        assert_eq!(unwrap(&raw).unwrap(), (None, raw.clone()));
    }

    #[test]
    fn a_padded_member_is_seen_up_to_its_alignment() {
        let plain = b"padded padded padded".to_vec();
        for (wrap, mut packed) in [
            (Wrap::Lz10, lz10::compress(&plain)),
            (Wrap::Lz11, lz11::compress(&plain)),
        ] {
            packed.resize(packed.len() + 0x7F, 0);
            assert_eq!(detect(&packed), None);
            assert_eq!(detect_padded(&packed, 0x80), Some(wrap));
            assert_eq!(detect_padded(&packed, 0x7F), None);
            assert_eq!(
                unwrap_padded(&packed, 0x80).unwrap(),
                (Some(wrap), plain.clone())
            );
            packed.push(1);
            assert_eq!(detect_padded(&packed, 0x1000), None, "padding is zeros");
        }
        assert_eq!(
            unwrap_padded(b"raw", 0x80).unwrap(),
            (None, b"raw".to_vec())
        );
    }
}
