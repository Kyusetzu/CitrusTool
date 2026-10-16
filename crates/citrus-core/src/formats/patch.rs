//! IPS and BPS patches for `code.bin`.

use super::FormatError;
use super::blz::MAX_CODE;

/// Applies the patch `name` (by extension, `.ips` or `.bps`, any case) to `source`.
pub fn apply_patch(name: &str, source: &[u8], patch: &[u8]) -> Result<Vec<u8>, FormatError> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("ips") => apply_ips(source, patch),
        Some("bps") => apply_bps(source, patch),
        _ => Err(FormatError::Unsupported {
            what: "patch format",
        }),
    }
}

const IPS_EOF: usize = 0x454F46;

fn ips_error() -> FormatError {
    FormatError::BadValue { what: "IPS patch" }
}

fn too_large() -> FormatError {
    FormatError::BadValue {
        what: "patched code size",
    }
}

/// Applies an IPS patch. Records may extend the file; an optional truncate length may follow `EOF`.
pub fn apply_ips(source: &[u8], patch: &[u8]) -> Result<Vec<u8>, FormatError> {
    if !patch.starts_with(b"PATCH") {
        return Err(ips_error());
    }
    let mut out = source.to_vec();
    let mut at = 5;
    let take = |at: &mut usize, n: usize| -> Result<&[u8], FormatError> {
        let bytes = patch.get(*at..*at + n).ok_or_else(ips_error)?;
        *at += n;
        Ok(bytes)
    };
    let be = |bytes: &[u8]| bytes.iter().fold(0usize, |v, &b| (v << 8) | usize::from(b));
    loop {
        let offset = be(take(&mut at, 3)?);
        if offset == IPS_EOF {
            break;
        }
        let size = be(take(&mut at, 2)?);
        let (len, data) = if size == 0 {
            let count = be(take(&mut at, 2)?);
            (count, None)
        } else {
            (size, Some(take(&mut at, size)?))
        };
        let end = offset + len;
        if end > MAX_CODE {
            return Err(too_large());
        }
        if out.len() < end {
            out.resize(end, 0);
        }
        match data {
            Some(data) => out[offset..end].copy_from_slice(data),
            None => {
                let value = *take(&mut at, 1)?.first().expect("one byte");
                out[offset..end].fill(value);
            }
        }
    }
    match patch.len() - at {
        0 => {}
        3 => out.truncate(be(&patch[at..])),
        _ => return Err(ips_error()),
    }
    Ok(out)
}

fn bps_error() -> FormatError {
    FormatError::BadValue { what: "BPS patch" }
}

/// Reads one BPS varint at `*at`.
fn varint(patch: &[u8], at: &mut usize) -> Result<u64, FormatError> {
    let mut data = 0u64;
    let mut shift = 1u64;
    loop {
        let x = *patch.get(*at).ok_or_else(bps_error)?;
        *at += 1;
        data = data
            .checked_add(
                u64::from(x & 0x7f)
                    .checked_mul(shift)
                    .ok_or_else(bps_error)?,
            )
            .ok_or_else(bps_error)?;
        if x & 0x80 != 0 {
            return Ok(data);
        }
        shift = shift
            .checked_shl(7)
            .filter(|&s| s != 0)
            .ok_or_else(bps_error)?;
        data = data.checked_add(shift).ok_or_else(bps_error)?;
    }
}

fn read_crc(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four bytes"))
}

/// Moves `cursor` by the signed BPS offset `delta` and checks `cursor..cursor + len` lies in `0..limit`.
fn relative(cursor: &mut u64, delta: u64, len: u64, limit: u64) -> Result<usize, FormatError> {
    let magnitude = delta >> 1;
    let moved = if delta & 1 != 0 {
        cursor.checked_sub(magnitude)
    } else {
        cursor.checked_add(magnitude)
    }
    .ok_or_else(bps_error)?;
    if moved.checked_add(len).is_none_or(|end| end > limit) {
        return Err(bps_error());
    }
    *cursor = moved;
    Ok(moved as usize)
}

/// Applies a BPS patch, checking the sizes and the source, target and patch CRC32s.
pub fn apply_bps(source: &[u8], patch: &[u8]) -> Result<Vec<u8>, FormatError> {
    if patch.len() < 4 + 12 || !patch.starts_with(b"BPS1") {
        return Err(bps_error());
    }
    let footer = patch.len() - 12;
    if crc32(&patch[..patch.len() - 4]) != read_crc(&patch[patch.len() - 4..]) {
        return Err(bps_error());
    }
    if crc32(source) != read_crc(&patch[footer..footer + 4]) {
        return Err(FormatError::BadValue {
            what: "BPS source (the patch is for another code.bin)",
        });
    }
    let mut at = 4;
    let source_size = varint(patch, &mut at)?;
    let target_size = varint(patch, &mut at)?;
    let metadata = varint(patch, &mut at)?;
    if source_size != source.len() as u64 {
        return Err(bps_error());
    }
    if target_size > MAX_CODE as u64 {
        return Err(too_large());
    }
    at = usize::try_from(metadata)
        .ok()
        .and_then(|m| at.checked_add(m))
        .filter(|&end| end <= footer)
        .ok_or_else(bps_error)?;
    let mut out: Vec<u8> = Vec::with_capacity(target_size as usize);
    let (mut source_cursor, mut target_cursor) = (0u64, 0u64);
    while at < footer {
        let data = varint(patch, &mut at)?;
        let len = (data >> 2).checked_add(1).ok_or_else(bps_error)?;
        if (out.len() as u64)
            .checked_add(len)
            .is_none_or(|end| end > target_size)
        {
            return Err(bps_error());
        }
        let n = len as usize;
        match data & 3 {
            0 => {
                let start = out.len();
                let bytes = source.get(start..start + n).ok_or_else(bps_error)?;
                out.extend_from_slice(bytes);
            }
            1 => {
                let bytes = patch.get(at..at + n).filter(|_| at + n <= footer);
                out.extend_from_slice(bytes.ok_or_else(bps_error)?);
                at += n;
            }
            2 => {
                let delta = varint(patch, &mut at)?;
                let start = relative(&mut source_cursor, delta, len, source.len() as u64)?;
                out.extend_from_slice(&source[start..start + n]);
                source_cursor += len;
            }
            _ => {
                let delta = varint(patch, &mut at)?;
                // The copy may overlap what it writes, so it goes byte by byte.
                let start = relative(&mut target_cursor, delta, 0, out.len() as u64)?;
                if start >= out.len() {
                    return Err(bps_error());
                }
                for i in 0..n {
                    let byte = out[start + i];
                    out.push(byte);
                }
                target_cursor += len;
            }
        }
    }
    if at != footer || out.len() as u64 != target_size {
        return Err(bps_error());
    }
    if crc32(&out) != read_crc(&patch[footer + 4..footer + 8]) {
        return Err(bps_error());
    }
    Ok(out)
}

/// CRC-32 (IEEE 802.3, reflected, initial value and final XOR 0xFFFFFFFF).
pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut n: u64, out: &mut Vec<u8>) {
        loop {
            let x = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(0x80 | x);
                return;
            }
            out.push(x);
            n -= 1;
        }
    }

    /// A BPS patch from its parts, with correct CRCs unless overridden.
    fn bps(source: &[u8], target: &[u8], actions: &[u8]) -> Vec<u8> {
        let mut patch = b"BPS1".to_vec();
        varint(source.len() as u64, &mut patch);
        varint(target.len() as u64, &mut patch);
        varint(0, &mut patch);
        patch.extend_from_slice(actions);
        patch.extend_from_slice(&crc32(source).to_le_bytes());
        patch.extend_from_slice(&crc32(target).to_le_bytes());
        let crc = crc32(&patch);
        patch.extend_from_slice(&crc.to_le_bytes());
        patch
    }

    fn action(kind: u64, len: u64, out: &mut Vec<u8>) {
        varint(((len - 1) << 2) | kind, out);
    }

    #[test]
    fn crc32_matches_the_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn ips_record_and_rle() {
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(&[0, 0, 2, 0, 3, 0xAA, 0xBB, 0xCC]);
        patch.extend_from_slice(&[0, 0, 8, 0, 0, 0, 4, 0x11]);
        patch.extend_from_slice(b"EOF");
        let out = apply_ips(&[0u8; 16], &patch).unwrap();
        let mut expected = vec![0u8; 16];
        expected[2..5].copy_from_slice(&[0xAA, 0xBB, 0xCC]);
        expected[8..12].fill(0x11);
        assert_eq!(out, expected);
    }

    #[test]
    fn ips_can_extend_and_truncate() {
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(&[0, 0, 16, 0, 2, 1, 2]);
        patch.extend_from_slice(b"EOF");
        assert_eq!(apply_ips(&[0u8; 16], &patch).unwrap().len(), 18);
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(b"EOF");
        patch.extend_from_slice(&[0, 0, 10]);
        assert_eq!(apply_ips(&[0u8; 16], &patch).unwrap().len(), 10);
    }

    #[test]
    fn ips_without_eof_is_refused() {
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(&[0, 0, 2, 0, 1, 0xAA]);
        assert!(apply_ips(&[0u8; 16], &patch).is_err());
        assert!(apply_ips(&[0u8; 16], b"PATCH\0\0").is_err());
    }

    #[test]
    fn ips_bad_magic_is_refused() {
        assert!(apply_ips(&[0u8; 16], b"PATCHXEOF").is_err());
        assert!(apply_ips(&[0u8; 16], b"PATC").is_err());
    }

    #[test]
    fn bps_round_trip() {
        let (source, target) = (b"hello world".as_slice(), b"hello there world".as_slice());
        let mut actions = Vec::new();
        action(0, 6, &mut actions);
        action(1, 6, &mut actions);
        actions.extend_from_slice(b"there ");
        action(2, 5, &mut actions);
        varint(6 << 1, &mut actions);
        let patch = bps(source, target, &actions);
        assert_eq!(apply_bps(source, &patch).unwrap(), target);
        assert_eq!(apply_patch("Code.BPS", source, &patch).unwrap(), target);
    }

    #[test]
    fn bps_wrong_source_crc_is_refused() {
        let (source, target) = (b"abc".as_slice(), b"abc".as_slice());
        let mut actions = Vec::new();
        action(0, 3, &mut actions);
        let patch = bps(source, target, &actions);
        assert!(apply_bps(b"abd", &patch).is_err());
    }

    #[test]
    fn bps_wrong_patch_crc_is_refused() {
        let (source, target) = (b"abc".as_slice(), b"abc".as_slice());
        let mut actions = Vec::new();
        action(0, 3, &mut actions);
        let mut patch = bps(source, target, &actions);
        let last = patch.len() - 1;
        patch[last] ^= 1;
        assert!(apply_bps(source, &patch).is_err());
    }

    #[test]
    fn bps_target_copy_overlap() {
        let target = b"ababab".as_slice();
        let mut actions = Vec::new();
        action(1, 2, &mut actions);
        actions.extend_from_slice(b"ab");
        action(3, 4, &mut actions);
        varint(0, &mut actions);
        let patch = bps(b"", target, &actions);
        assert_eq!(apply_bps(b"", &patch).unwrap(), target);
    }

    #[test]
    fn bps_offsets_out_of_range_are_refused() {
        let (source, target) = (b"abc".as_slice(), b"abc".as_slice());
        for delta in [(1 << 1) | 1, 5 << 1] {
            let mut actions = Vec::new();
            action(2, 3, &mut actions);
            varint(delta, &mut actions);
            let patch = bps(source, target, &actions);
            assert!(apply_bps(source, &patch).is_err(), "delta {delta}");
        }
        // Actions that write past the declared target size.
        let mut actions = Vec::new();
        action(0, 3, &mut actions);
        action(0, 1, &mut actions);
        assert!(apply_bps(source, &bps(source, target, &actions)).is_err());
    }

    #[test]
    fn unknown_patch_extension_is_refused() {
        assert!(matches!(
            apply_patch("code.xdelta", b"", b""),
            Err(FormatError::Unsupported {
                what: "patch format"
            })
        ));
    }
}
