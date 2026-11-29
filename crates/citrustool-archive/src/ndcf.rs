//! NDCF (Mario Party): one zlib stream behind a 16-byte header, a wrapper like LZ11 or Yaz0.
//!
//! The header is `NDCF`, a u32 0, the plain size and the packed size (u32, little-endian); the
//! zlib stream starts at 0x10 and the file is zero-filled to a multiple of 16 bytes after it (no
//! fill when it ends on one). Detection is by the header alone ([`is_ndcf`]): the magic, the zero
//! field, a zlib stream header at 0x10 and a length that is exactly the stream's, filled to 16
//! bytes with zeros. Nothing is decoded to detect it.

use crate::wrap::{Progress, no_progress};
use crate::{ArchiveError, zlib};

const WHAT: &str = "NDCF";

/// The header's length: the zlib stream starts here.
pub const HEADER: usize = 0x10;

/// The file length an NDCF of `packed` stream bytes has: header, stream, zeros to 16.
fn file_len(packed: u32) -> u64 {
    (HEADER as u64 + u64::from(packed)).next_multiple_of(16)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The plain and packed sizes of the NDCF whose first bytes are `head` and whose whole length is
/// `len`, when its header is sound: the magic, the zero field, a plain size of at most
/// [`zlib::MAX_MEMBER`], a zlib header at 0x10 (when `head` holds it), a length that is the
/// stream's filled to 16 bytes, and zeros in the fill that `head` holds.
pub fn sizes(head: &[u8], len: u64) -> Option<(u32, u32)> {
    if !head.starts_with(b"NDCF") || u32_at(head, 4)? != 0 {
        return None;
    }
    let (plain, packed) = (u32_at(head, 8)?, u32_at(head, 12)?);
    // the smallest zlib stream is 8 bytes (header, an empty block, the checksum)
    if packed < 8 || plain as usize > zlib::MAX_MEMBER || file_len(packed) != len {
        return None;
    }
    if let Some(&[cmf, flg]) = head.get(HEADER..HEADER + 2) {
        if cmf & 0x0F != 8 || cmf >> 4 > 7 || (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 {
            return None;
        }
    }
    let end = HEADER + packed as usize;
    if head
        .get(end..)
        .is_some_and(|fill| fill.iter().any(|&c| c != 0))
    {
        return None;
    }
    Some((plain, packed))
}

/// Whether `head`, the first bytes of a file of `len` bytes, is an NDCF by its header
/// ([`sizes`]); the whole file is one when `head` is all of it.
pub fn is_ndcf(head: &[u8], len: u64) -> bool {
    sizes(head, len).is_some()
}

/// The plain size the header at the start of `b` states (its magic and zero field), read before
/// anything is unpacked; `b` need not be the whole file.
pub fn plain_len(b: &[u8]) -> Option<u32> {
    (b.starts_with(b"NDCF") && u32_at(b, 4)? == 0).then_some(())?;
    u32_at(b, 8)
}

/// The plain bytes of the NDCF `b`: its stream must unpack to exactly the stated size and end at
/// the stated packed size.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let (plain, packed) =
        sizes(b, b.len() as u64).ok_or_else(|| ArchiveError::format(WHAT, "no NDCF header"))?;
    zlib::decompress(&b[HEADER..HEADER + packed as usize], plain as usize)
}

/// The first `limit` plain bytes (at most the stated size) of an NDCF whose first bytes are `b`;
/// `b` may be cut off after the data that makes them (the file's length follows from the header).
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, ArchiveError> {
    let len = file_len(u32_at(b, 12).unwrap_or_default());
    let (plain, packed) =
        sizes(b, len).ok_or_else(|| ArchiveError::format(WHAT, "no NDCF header"))?;
    let end = (HEADER + packed as usize).min(b.len());
    zlib::decompress_prefix(&b[HEADER..end], limit.min(plain as usize))
}

/// `plain` as an NDCF ([`zlib::compress`]'s parameters), refused when `plain` is more than [`zlib::MAX_MEMBER`] bytes: such an NDCF would not read back.
pub fn compress(plain: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    compress_with(plain, &no_progress)
}

/// [`compress`] reporting to `progress` ([`zlib::compress_with`]); refused when `plain` is more
/// than [`zlib::MAX_MEMBER`] bytes.
pub fn compress_with(plain: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    if plain.len() > zlib::MAX_MEMBER {
        return Err(ArchiveError::format(
            WHAT,
            "the plain bytes are larger than 64 MiB",
        ));
    }
    let stream = zlib::compress_with(plain, progress)?;
    let mut b = Vec::with_capacity(file_len(stream.len() as u32) as usize);
    b.extend(b"NDCF");
    b.extend(0u32.to_le_bytes());
    b.extend((plain.len() as u32).to_le_bytes());
    b.extend((stream.len() as u32).to_le_bytes());
    b.extend(&stream);
    b.resize(b.len().next_multiple_of(16), 0);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrap::{self, Wrap};

    fn plain(n: usize) -> Vec<u8> {
        (0..n as u32)
            .map(|i| (i * 7 % 13) as u8 ^ (i / 50) as u8)
            .collect()
    }

    #[test]
    fn ndcf_round_trip_and_fill() {
        let mut seen_fill = [false; 2];
        for n in [1, 5, 100, 4000, 70_000] {
            let p = plain(n);
            let b = compress(&p).unwrap();
            assert_eq!(&b[..8], b"NDCF\0\0\0\0");
            assert_eq!(u32_at(&b, 8), Some(n as u32));
            let packed = u32_at(&b, 12).unwrap() as usize;
            assert_eq!(b.len() % 16, 0);
            assert_eq!(b.len(), (HEADER + packed).next_multiple_of(16));
            assert!(b[HEADER + packed..].iter().all(|&c| c == 0));
            seen_fill[usize::from(b.len() == HEADER + packed)] = true;
            assert_eq!(
                &b[HEADER..HEADER + packed],
                &zlib::compress(&p).unwrap()[..]
            );
            // a wrapper: detected by its header, unpacked, kept when unchanged
            assert_eq!(wrap::detect(&b), Some(Wrap::Ndcf));
            assert_eq!(wrap::by_type(&b), Some(Wrap::Ndcf));
            assert_eq!(wrap::unpacked_len(Wrap::Ndcf, &b), Some(n as u64));
            assert_eq!(wrap::unwrap(&b).unwrap(), (Some(Wrap::Ndcf), p.clone()));
            assert_eq!(wrap::rewrap(Some(Wrap::Ndcf), &b, p.clone()).unwrap(), b);
            let (w, head) = wrap::head(&b[..b.len().min(64)], b.len(), 4).unwrap();
            assert_eq!((w, &head[..]), (Wrap::Ndcf, &p[..n.min(4)]));
            // a cut-off head alone gives its prefix too
            let cut = &b[..b.len().min(HEADER + 40)];
            assert!(p.starts_with(&decompress_prefix(cut, 16).unwrap()));
            let mut other = p.clone();
            other[0] ^= 1;
            let again = wrap::rewrap(Some(Wrap::Ndcf), &b, other.clone()).unwrap();
            assert_eq!(decompress(&again).unwrap(), other);
            assert_eq!(wrap::pack(Wrap::Ndcf, p.clone()).unwrap(), b);
        }
        assert!(seen_fill[0], "a stream that needs fill");
        // a stream ending on 16 needs none
        let exact = (1..5000)
            .map(|n| compress(&plain(n)).unwrap())
            .find(|b| (HEADER + u32_at(b, 12).unwrap() as usize) % 16 == 0)
            .unwrap();
        assert_eq!(exact.len(), HEADER + u32_at(&exact, 12).unwrap() as usize);
        assert_eq!(wrap::detect(&exact), Some(Wrap::Ndcf));
        // fill that is not zero, or a fill block too many, is no NDCF
        let b = compress(&plain(100)).unwrap();
        assert!(
            HEADER + (u32_at(&b, 12).unwrap() as usize) < b.len(),
            "the test needs fill"
        );
        let mut bad = b.clone();
        *bad.last_mut().unwrap() = 1;
        assert_eq!(wrap::detect(&bad), None);
        let mut long = b.clone();
        long.extend([0; 16]);
        assert_eq!(wrap::detect(&long), None);
        // the 0x78 0x9C stream alone is no wrapper
        assert_eq!(wrap::detect(&zlib::compress(&plain(100)).unwrap()), None);
        assert!(wrap::pack(Wrap::Ndcf, Vec::new()).unwrap().is_empty());
        assert_eq!(Wrap::Ndcf.name(), "NDCF");
    }

    #[test]
    fn ndcf_over_64_mib_refused() {
        let big = vec![0u8; zlib::MAX_MEMBER + 1];
        let small = compress(b"small small small").unwrap();
        assert!(compress(&big).is_err());
        assert!(wrap::pack(Wrap::Ndcf, big.clone()).is_err());
        let err = wrap::rewrap(Some(Wrap::Ndcf), &small, big).unwrap_err();
        assert!(err.to_string().contains("64 MiB"), "{err}");
        // at the cap it is made and reads back
        let at_cap = compress(&vec![0u8; zlib::MAX_MEMBER]).unwrap();
        assert_eq!(decompress(&at_cap).unwrap().len(), zlib::MAX_MEMBER);
    }

    #[test]
    fn ndcf_hostile_sizes() {
        let good = compress(&plain(300)).unwrap();
        let set = |at: usize, v: u32| {
            let mut b = good.clone();
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            b
        };
        // a plain size past 64 MiB, a packed size past the file, the zero field set, a broken
        // stream header: none is an NDCF, and nothing is allocated for the claim
        for b in [
            set(8, u32::MAX),
            set(8, (zlib::MAX_MEMBER + 1) as u32),
            set(12, u32::MAX),
            set(12, good.len() as u32),
            set(12, 0),
            set(4, 1),
        ] {
            assert_eq!(wrap::detect(&b), None);
            assert!(decompress(&b).is_err());
            assert_eq!(wrap::head(&b, b.len(), 16), None);
        }
        let mut bad_cmf = good.clone();
        bad_cmf[HEADER] = 0x79;
        assert_eq!(wrap::detect(&bad_cmf), None);
        // a plain size the stream does not make, either way
        for n in [299, 301, 1 << 20] {
            let b = set(8, n);
            assert_eq!(
                wrap::detect(&b),
                Some(Wrap::Ndcf),
                "the header alone is sound"
            );
            assert!(decompress(&b).is_err(), "{n}");
            assert!(wrap::unwrap(&b).is_err());
        }
        // a damaged stream
        let mut broken = good.clone();
        broken[HEADER + 5] ^= 0xFF;
        assert!(decompress(&broken).is_err());
    }

    #[test]
    fn ndcf_every_prefix() {
        let p = plain(3000);
        let b = compress(&p).unwrap();
        let len = b.len();
        for cut in 0..len {
            let part = &b[..cut];
            assert_eq!(wrap::detect(part), None, "{cut}");
            assert!(decompress(part).is_err(), "{cut}");
            // a head of the whole file gives what it holds, never more
            if let Some((w, got)) = wrap::head(part, len, 64) {
                assert_eq!(w, Wrap::Ndcf);
                assert!(p.starts_with(&got), "{cut}");
            }
            if let Ok(got) = decompress_prefix(part, 64) {
                assert!(p.starts_with(&got), "{cut}");
            }
        }
    }
}
