//! Which kind of file this is, by ctrtool's rules (`determine_filetype` in ctrtool's
//! `Settings.cpp`), checked in ctrtool's order. Like ctrtool, a rule only matches a file at least as
//! long as the structure it describes. One deviation: ctrtool compares the 5-character prefix of a
//! CA-signed certificate's issuer with the 7-character `"Root-CA"`, so that rule never matches;
//! here it matches as intended.

use std::fmt;

use crate::error::ReadError;
use crate::io::ReadAt;

/// A file kind ctrtool tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Ncsd,
    Cia,
    Crr,
    Cro,
    ExeFs,
    Firm,
    Ivfc,
    Ncch,
    RomFs,
    Smdh,
    Certificate,
    Ticket,
    Tmd,
}

impl fmt::Display for FileKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FileKind::Ncsd => "NCSD (CCI/CSU)",
            FileKind::Cia => "CIA",
            FileKind::Crr => "CRR",
            FileKind::Cro => "CRO",
            FileKind::ExeFs => "ExeFS",
            FileKind::Firm => "FIRM",
            FileKind::Ivfc => "IVFC",
            FileKind::Ncch => "NCCH",
            FileKind::RomFs => "RomFS",
            FileKind::Smdh => "SMDH",
            FileKind::Certificate => "certificate",
            FileKind::Ticket => "ticket",
            FileKind::Tmd => "TMD",
        })
    }
}

/// The kind of the file in `source`, or `None` when no rule matches.
pub fn detect<S: ReadAt + ?Sized>(source: &S) -> Result<Option<FileKind>, ReadError> {
    let len = source.len();
    let mut head = vec![0u8; len.min(0x1000) as usize];
    source
        .read_exact_at(0, &mut head)
        .map_err(|source| ReadError::Io {
            what: "file head",
            source,
        })?;
    let at_least = |size: u64| len >= size;
    let bytes = |at: usize, n: usize| head.get(at..at + n);
    let is = |at: usize, magic: &[u8]| bytes(at, magic.len()) == Some(magic);
    let u32_le = |at: usize| bytes(at, 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u32_be = |at: usize| bytes(at, 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    // A NUL-terminated ASCII field of `n` bytes.
    let text = |at: usize, n: usize| {
        bytes(at, n).map(|b| {
            let end = b.iter().position(|&c| c == 0).unwrap_or(n);
            String::from_utf8_lossy(&b[..end]).into_owned()
        })
    };
    const RSA4096: u32 = 0x10003;
    const RSA2048: u32 = 0x10004;
    const KEY_RSA2048: u32 = 1;

    let kind = if at_least(0x4000) && is(0x100, b"NCSD") {
        FileKind::Ncsd
    } else if at_least(0x2020) && u32_le(0) == Some(0x2020) {
        FileKind::Cia
    } else if at_least(0x240) && is(0, b"CRR0") {
        FileKind::Crr
    } else if at_least(0x138) && is(0x80, b"CRO0") {
        FileKind::Cro
    } else if at_least(0x200) && u32_le(0x8) == Some(0) && u32_le(0xC) != Some(0) && is(0, b".") {
        FileKind::ExeFs
    } else if at_least(0x200) && is(0, b"FIRM") {
        FileKind::Firm
    } else if at_least(0x8) && is(0, b"IVFC") {
        FileKind::Ivfc
    } else if at_least(0x200) && is(0x100, b"NCCH") {
        FileKind::Ncch
    } else if at_least(0x28) && u32_le(0) == Some(0x28) {
        FileKind::RomFs
    } else if at_least(0x36C0) && is(0, b"SMDH") {
        FileKind::Smdh
    } else if (at_least(0x400)
        && u32_be(0) == Some(RSA4096)
        && text(0x240, 0x40).as_deref() == Some("Root")
        && u32_be(0x280) == Some(KEY_RSA2048)
        && text(0x284, 0x40).is_some_and(|name| name.starts_with("CA")))
        || (at_least(0x300)
            && u32_be(0) == Some(RSA2048)
            && text(0x140, 0x40).is_some_and(|issuer| issuer.starts_with("Root-CA"))
            && u32_be(0x180) == Some(KEY_RSA2048))
    {
        FileKind::Certificate
    } else {
        let issuer = text(0x140, 0x40).unwrap_or_default();
        let signed_by = |server: &str| {
            u32_be(0) == Some(RSA2048)
                && issuer.starts_with("Root-")
                && issuer.get(16..18) == Some(server)
        };
        if at_least(696) && signed_by("XS") {
            FileKind::Ticket
        } else if at_least(2820) && signed_by("CP") {
            FileKind::Tmd
        } else {
            return Ok(None);
        }
    };
    Ok(Some(kind))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};

    fn with(len: usize, parts: &[(usize, &[u8])]) -> Vec<u8> {
        let mut buf = vec![0u8; len];
        for (at, bytes) in parts {
            buf[*at..*at + <[u8]>::len(bytes)].copy_from_slice(bytes);
        }
        buf
    }

    fn kind(buf: &[u8]) -> Option<FileKind> {
        detect(&buf).unwrap()
    }

    /// A signed ES object: signature type, issuer at its offset, then `rest` after the issuer.
    fn signed(sig_type: u32, issuer: &str, rest: &[(usize, &[u8])]) -> Vec<u8> {
        let issuer_at = if sig_type == 0x10003 { 0x240 } else { 0x140 };
        let mut parts: Vec<(usize, &[u8])> = vec![(issuer_at, issuer.as_bytes())];
        parts.extend_from_slice(rest);
        let mut buf = with(0xB04, &parts);
        buf[..4].copy_from_slice(&sig_type.to_be_bytes());
        buf
    }

    #[test]
    fn each_kind_is_detected() {
        let keys = dummy_keys();
        let cia = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi(), &keys);
        let exefs = with(0x200, &[(0, b".code"), (0xC, &[0x10])]);
        let cases: Vec<(Vec<u8>, FileKind)> = vec![
            (with(0x4000, &[(0x100, b"NCSD")]), FileKind::Ncsd),
            (cia, FileKind::Cia),
            (with(0x240, &[(0, b"CRR0")]), FileKind::Crr),
            (with(0x138, &[(0x80, b"CRO0")]), FileKind::Cro),
            (exefs, FileKind::ExeFs),
            (with(0x200, &[(0, b"FIRM")]), FileKind::Firm),
            (with(0x60, &[(0, b"IVFC")]), FileKind::Ivfc),
            (ncch, FileKind::Ncch),
            (with(0x28, &[(0, &[0x28])]), FileKind::RomFs),
            (with(0x36C0, &[(0, b"SMDH")]), FileKind::Smdh),
            (
                signed(0x10003, "Root", &[(0x283, &[1]), (0x284, b"CA00000003")]),
                FileKind::Certificate,
            ),
            (
                signed(
                    0x10004,
                    "Root-CA00000003",
                    &[(0x183, &[1]), (0x184, b"XS0000000c")],
                ),
                FileKind::Certificate,
            ),
            (
                signed(0x10004, "Root-CA00000003-XS0000000c", &[]),
                FileKind::Ticket,
            ),
            (
                signed(0x10004, "Root-CA00000003-CP0000000b", &[]),
                FileKind::Tmd,
            ),
        ];
        for (buf, expected) in cases {
            assert_eq!(kind(&buf), Some(expected), "{expected}");
        }
    }

    #[test]
    fn order_follows_ctrtool() {
        let both = with(0x4000, &[(0, &0x2020u32.to_le_bytes()), (0x100, b"NCSD")]);
        assert_eq!(kind(&both), Some(FileKind::Ncsd));
        let cia = with(0x2020, &[(0, &0x2020u32.to_le_bytes()), (0x100, b"NCCH")]);
        assert_eq!(kind(&cia), Some(FileKind::Cia));
        let ncch = with(0x200, &[(0, &[0x28]), (0x100, b"NCCH")]);
        assert_eq!(kind(&ncch), Some(FileKind::Ncch));
    }

    #[test]
    fn short_or_unknown_file_is_none() {
        assert_eq!(kind(&[]), None);
        assert_eq!(kind(&[0u8; 0x10]), None);
        assert_eq!(kind(&[0xFFu8; 0x1000]), None);
        // a rule needs the whole structure it describes
        assert_eq!(kind(&with(0x100, &[(0, &0x2020u32.to_le_bytes())])), None);
        assert_eq!(kind(&with(0x200, &[(0x100, b"NCSD")])), None);
    }
}
