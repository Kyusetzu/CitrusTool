//! The project folder: its paths and its TOML manifest.
//!
//! The manifest records where every blob and file of a project lives and its SHA-256, so the
//! build (M3) can rebuild the source exactly. It never holds key bytes, the title key, a KeyY,
//! signatures or personal ticket fields: those stay inside the raw blobs under `.citrus/`.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::formats::FormatError;
use crate::formats::romfs::check_entry_name;

pub const MANIFEST: &str = "citrus.toml";
pub const SCHEMA: u32 = 1;

/// The folder of the content with TMD index `index`: 4 lowercase hex digits.
pub fn content_folder(index: u16) -> String {
    format!("{index:04x}")
}

/// ctrtool's ExeFS output name: one leading '.' stripped, '.bin' appended.
pub fn exefs_file_name(name: &str) -> Result<String, FormatError> {
    check_entry_name(name)?;
    let stem = name.strip_prefix('.').unwrap_or(name);
    let file = format!("{stem}.bin");
    check_entry_name(&file)?;
    Ok(file)
}

/// The ranges of `[0, total)` that no span covers, in ascending order. Spans may be given in any
/// order and may be empty; overlapping spans or spans past `total` are an error.
pub fn gaps(total: u64, spans: &[Range<u64>]) -> Result<Vec<Range<u64>>, FormatError> {
    let mut sorted: Vec<Range<u64>> = spans.iter().filter(|s| !s.is_empty()).cloned().collect();
    sorted.sort_by_key(|span| span.start);
    let mut gaps = Vec::new();
    let mut at = 0;
    for span in sorted {
        if span.start < at || span.end > total {
            return Err(FormatError::BadValue { what: "layout" });
        }
        if span.start > at {
            gaps.push(at..span.start);
        }
        at = span.end;
    }
    if at < total {
        gaps.push(at..total);
    }
    Ok(gaps)
}

/// A file of the project: its path relative to the root ('/'-separated) and its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub file: String,
    pub sha256: String,
}

/// `citrus.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub generator: String,
    pub source: Source,
    pub cia: CiaPart,
    pub content: Vec<ContentPart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// File name only, never a directory.
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiaPart {
    pub header: Blob,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certs: Option<Blob>,
    pub ticket: Blob,
    pub tmd: Blob,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Blob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentPart {
    pub index: u16,
    /// Content ID, 8 lowercase hex digits.
    pub id: String,
    pub type_flags: u16,
    /// Whether the content is stored AES-CBC-encrypted; can differ from the TMD's bit when a tool
    /// decrypted the content but left the bit set.
    pub stored_encrypted: bool,
    pub size: u64,
    /// The TMD hash: SHA-256 of the content without the CIA's AES-CBC layer.
    pub sha256: String,
    pub folder: String,
    pub ncch: NcchPart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NcchPart {
    pub header: Blob,
    /// "CXI" or "CFA".
    pub kind: String,
    /// The crypto mode as `NcchCrypto` displays it.
    pub crypto: String,
    pub stripped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exheader: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exefs: Option<ExeFsPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romfs: Option<RomFsPart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExeFsPart {
    pub header: Blob,
    pub files: Vec<ExeFsFilePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExeFsFilePart {
    /// The name in the ExeFS header.
    pub name: String,
    pub size: u32,
    /// The extracted file (`code.bin` decompressed).
    pub file: Blob,
    /// The original compressed `.code`, when it was compressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed: Option<Blob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFsPart {
    pub ivfc: Blob,
    pub meta: Blob,
    /// `.citrus/<idx>/romfs.toml`, a [`RomFsIndex`].
    pub index: Blob,
}

/// `romfs.toml`: every directory and file of a RomFS, in table order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFsIndex {
    /// '/'-joined paths; `""` is the root.
    pub dirs: Vec<String>,
    pub files: Vec<RomFsFilePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFsFilePart {
    pub path: String,
    /// Offset relative to the RomFS data offset.
    pub data_offset: u64,
    pub size: u64,
    pub sha256: String,
}

impl Manifest {
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("the manifest has only TOML-compatible fields")
    }

    pub fn from_toml(text: &str) -> Result<Manifest, toml::de::Error> {
        toml::from_str(text)
    }
}

impl RomFsIndex {
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("the RomFS index has only TOML-compatible fields")
    }

    pub fn from_toml(text: &str) -> Result<RomFsIndex, toml::de::Error> {
        toml::from_str(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;

    fn blob(file: &str) -> Blob {
        Blob {
            file: file.into(),
            sha256: "ab".repeat(32),
        }
    }

    fn sample_manifest() -> Manifest {
        let ncch = |romfs: bool| NcchPart {
            header: blob(".citrus/0000/ncch-header.bin"),
            kind: "CXI".into(),
            crypto: "secure, method 0x01 (7.x)".into(),
            stripped: false,
            exheader: Some(blob("0000/exheader.bin")),
            logo: None,
            plain: Some(blob("0000/plain.bin")),
            exefs: Some(ExeFsPart {
                header: blob(".citrus/0000/exefs-header.bin"),
                files: vec![ExeFsFilePart {
                    name: ".code".into(),
                    size: 0x10,
                    file: blob("0000/exefs/code.bin"),
                    compressed: Some(blob(".citrus/0000/code.lz")),
                }],
            }),
            romfs: romfs.then(|| RomFsPart {
                ivfc: blob(".citrus/0000/ivfc.bin"),
                meta: blob(".citrus/0000/romfs-meta.bin"),
                index: blob(".citrus/0000/romfs.toml"),
            }),
        };
        Manifest {
            schema: SCHEMA,
            generator: "citrustool test".into(),
            source: Source {
                name: "x.cia".into(),
                size: 0x4000,
                sha256: "cd".repeat(32),
            },
            cia: CiaPart {
                header: blob(".citrus/cia/header.bin"),
                certs: Some(blob(".citrus/cia/certs.bin")),
                ticket: blob(".citrus/cia/ticket.bin"),
                tmd: blob(".citrus/cia/tmd.bin"),
                meta: None,
            },
            content: vec![
                ContentPart {
                    index: 0,
                    id: "00000002".into(),
                    type_flags: 1,
                    stored_encrypted: true,
                    size: 0x7400,
                    sha256: "ef".repeat(32),
                    folder: "0000".into(),
                    ncch: ncch(true),
                },
                ContentPart {
                    index: 1,
                    id: "00000001".into(),
                    type_flags: 1,
                    stored_encrypted: true,
                    size: 0x1600,
                    sha256: "01".repeat(32),
                    folder: "0001".into(),
                    ncch: ncch(false),
                },
            ],
        }
    }

    #[test]
    fn content_folders_and_exefs_names_follow_ctrtool() {
        assert_eq!(content_folder(1), "0001");
        assert_eq!(content_folder(0xABCD), "abcd");
        assert_eq!(exefs_file_name(".code").unwrap(), "code.bin");
        assert_eq!(exefs_file_name("icon").unwrap(), "icon.bin");
        assert!(matches!(
            exefs_file_name(".."),
            Err(FormatError::UnsafeName { .. })
        ));
    }

    #[test]
    fn gaps_are_the_uncovered_ranges() {
        assert_eq!(
            gaps(0x100, &[0x40..0x100, 0x10..0x20]).unwrap(),
            [0..0x10, 0x20..0x40]
        );
        assert_eq!(
            gaps(0x10, &[]).unwrap(),
            [Range {
                start: 0,
                end: 0x10
            }]
        );
        assert_eq!(
            gaps(0x10, &[0..0x8, 0x8..0x8, 0x8..0x10]).unwrap(),
            Vec::<std::ops::Range<u64>>::new()
        );
        assert_eq!(
            gaps(0x100, &[0x10..0x30, 0x20..0x40]).unwrap_err(),
            FormatError::BadValue { what: "layout" }
        );
        assert_eq!(
            gaps(
                0x100,
                &[Range {
                    start: 0xF0,
                    end: 0x110
                }]
            )
            .unwrap_err(),
            FormatError::BadValue { what: "layout" }
        );
    }

    #[test]
    fn manifest_round_trips_through_toml() {
        let manifest = sample_manifest();
        let text = manifest.to_toml();
        assert_eq!(text, sample_manifest().to_toml());
        assert_eq!(Manifest::from_toml(&text).unwrap(), manifest);
        let index = RomFsIndex {
            dirs: vec!["".into(), "Dir".into()],
            files: vec![RomFsFilePart {
                path: "Dir/b.bin".into(),
                data_offset: 0x10,
                size: 3,
                sha256: "aa".repeat(32),
            }],
        };
        assert_eq!(RomFsIndex::from_toml(&index.to_toml()).unwrap(), index);
    }

    #[test]
    fn manifest_has_no_key_or_personal_fields() {
        let text = sample_manifest().to_toml();
        for field in [
            "title_key",
            "key_y",
            "ticket_id",
            "device_id",
            "account_id",
            "signature",
        ] {
            assert!(!text.contains(field), "manifest has a {field} field");
        }
    }
}
