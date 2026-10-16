//! Reading a CIA: its metadata, the title key and each content.

use crate::crypto::aes_cbc_decrypt;
use crate::decrypt::{CbcReader, Decrypted, RegionReader};
use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::cia::{
    CIA_HEADER_LEN, CiaContent, CiaHeader, CiaLayout, CiaMeta, place_contents,
};
use crate::formats::es::{Certificate, parse_cert_chain};
use crate::formats::ticket::Ticket;
use crate::formats::tmd::Tmd;
use crate::io::{ReadAt, Window, read_bounded, sha256_range};
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};
use crate::reader::NcchReader;

pub const CERT_CHAIN_CAP: u64 = 0x1_0000;
pub const TICKET_CAP: u64 = 0x1_0000;
pub const TMD_CAP: u64 = 0xB04 + 0x30 * 0x1_0000;
pub const META_CAP: u64 = 0x10_0000;
const TWL_TITLE_BIT: u64 = 1 << 47;
const NCCH_HEADER_LEN: u64 = 0x200;

/// Whether `source` holds the NCCH magic at 0x100.
fn has_ncch_magic<S: ReadAt>(source: &S) -> bool {
    let mut magic = [0u8; 4];
    source.read_exact_at(0x100, &mut magic).is_ok() && &magic == b"NCCH"
}

/// The title key of `ticket`, decrypted with the common key it names (IV = title ID, big-endian,
/// then zeros). Missing keys are named.
pub fn decrypt_title_key(ticket: &Ticket, keys: &KeySet) -> Result<AesKey, ReadError> {
    let x_name = KeyName::Slot {
        slot: 0x3D,
        kind: KeyKind::X,
    };
    let y_name = KeyName::CommonY {
        index: ticket.common_key_index,
    };
    let (Some(x), Some(y)) = (keys.get(x_name), keys.get(y_name)) else {
        let missing = [x_name, y_name]
            .into_iter()
            .filter(|&name| !keys.contains(name))
            .collect();
        return Err(ReadError::MissingKeys { keys: missing });
    };
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&ticket.title_id.to_be_bytes());
    let mut title_key = *ticket.encrypted_title_key.as_bytes();
    aes_cbc_decrypt(&scramble(x, y), &iv, &mut title_key)?;
    let key = AesKey::from_bytes(title_key);
    zeroize::Zeroize::zeroize(&mut title_key);
    Ok(key)
}

/// A CIA whose metadata is parsed and whose contents can be read decrypted.
#[derive(Debug)]
pub struct CiaReader<S> {
    source: S,
    header: CiaHeader,
    layout: CiaLayout,
    certificates: Vec<Certificate>,
    ticket: Ticket,
    tmd: Tmd,
    meta: Option<Result<CiaMeta, FormatError>>,
    contents: Vec<CiaContent>,
}

impl<S: ReadAt> CiaReader<S> {
    /// Parses the header, layout, certificate chain, ticket, TMD and meta. Needs no keys.
    pub fn open(source: S) -> Result<CiaReader<S>, ReadError> {
        let head_len = source.len().min(CIA_HEADER_LEN as u64);
        let header =
            CiaHeader::parse(&read_bounded(&source, 0, head_len, head_len, "CIA header")?)?;
        let layout = CiaLayout::compute(&header)?;
        if layout.end > source.len() {
            return Err(FormatError::OutOfBounds {
                what: "CIA sections",
            }
            .into());
        }
        let certificates = if header.cert_size > 0 {
            let bytes = read_bounded(
                &source,
                layout.cert_offset,
                header.cert_size.into(),
                CERT_CHAIN_CAP,
                "certificate chain",
            )?;
            parse_cert_chain(&bytes)?
        } else {
            Vec::new()
        };
        let ticket = Ticket::parse(&read_bounded(
            &source,
            layout.ticket_offset,
            header.ticket_size.into(),
            TICKET_CAP,
            "ticket",
        )?)?;
        let tmd = Tmd::parse(&read_bounded(
            &source,
            layout.tmd_offset,
            header.tmd_size.into(),
            TMD_CAP,
            "TMD",
        )?)?;
        // The meta section is optional: a damaged one is reported, not fatal.
        let meta = match layout.meta_offset {
            Some(offset) => Some(CiaMeta::parse(&read_bounded(
                &source,
                offset,
                header.meta_size.into(),
                META_CAP,
                "CIA meta",
            )?)),
            None => None,
        };
        if ticket.title_id != tmd.title_id {
            return Err(FormatError::Mismatch {
                what: "ticket and TMD title IDs",
            }
            .into());
        }
        if tmd.title_id & TWL_TITLE_BIT != 0 {
            return Err(FormatError::Unsupported { what: "TWL titles" }.into());
        }
        let contents = place_contents(&header, &layout, &tmd)?;
        Ok(CiaReader {
            source,
            header,
            layout,
            certificates,
            ticket,
            tmd,
            meta,
            contents,
        })
    }

    pub fn header(&self) -> &CiaHeader {
        &self.header
    }

    /// The whole file.
    pub fn source(&self) -> &S {
        &self.source
    }

    pub fn layout(&self) -> &CiaLayout {
        &self.layout
    }

    pub fn certificates(&self) -> &[Certificate] {
        &self.certificates
    }

    pub fn ticket(&self) -> &Ticket {
        &self.ticket
    }

    pub fn tmd(&self) -> &Tmd {
        &self.tmd
    }

    /// The meta section, or why it could not be parsed; `None` when the CIA has none.
    pub fn meta(&self) -> Option<&Result<CiaMeta, FormatError>> {
        self.meta.as_ref()
    }

    /// The contents present in the file, in TMD order.
    pub fn contents(&self) -> &[CiaContent] {
        &self.contents
    }

    /// The keys the title key needs: slot0x3DKeyX and the ticket's common KeyY.
    pub fn title_key_names(&self) -> [KeyName; 2] {
        [
            KeyName::Slot {
                slot: 0x3D,
                kind: KeyKind::X,
            },
            KeyName::CommonY {
                index: self.ticket.common_key_index,
            },
        ]
    }

    /// The decrypted title key.
    pub fn title_key(&self, keys: &KeySet) -> Result<AesKey, ReadError> {
        decrypt_title_key(&self.ticket, keys)
    }

    /// `content` without the CIA's AES-CBC layer (IV = content index, big-endian, then zeros).
    pub fn content_reader(
        &self,
        content: &CiaContent,
        keys: &KeySet,
    ) -> Result<RegionReader<'_, S>, ReadError> {
        let window = Window::new(
            &self.source,
            content.offset,
            content.chunk.size,
            "CIA content",
        )?;
        if !self.is_stored_encrypted(content) {
            return Ok(Decrypted::Plain(window));
        }
        let mut iv = [0u8; 16];
        iv[..2].copy_from_slice(&content.chunk.index.to_be_bytes());
        Ok(Decrypted::Cbc(CbcReader::new(
            window,
            &self.title_key(keys)?,
            iv,
        )?))
    }

    /// Whether `content` is stored AES-CBC-encrypted. Some tools decrypt a content but leave its
    /// TMD bit set; the plaintext NCCH magic shows it (a ciphertext matches it with a chance of
    /// 2^-32).
    pub fn is_stored_encrypted(&self, content: &CiaContent) -> bool {
        if !content.chunk.is_encrypted() {
            return false;
        }
        match Window::new(
            &self.source,
            content.offset,
            content.chunk.size,
            "CIA content",
        ) {
            Ok(window) => !has_ncch_magic(&window),
            Err(_) => true,
        }
    }

    /// `content` opened as an NCCH. A wrong title key shows as a missing NCCH magic.
    pub fn ncch(
        &self,
        content: &CiaContent,
        keys: &KeySet,
    ) -> Result<NcchReader<RegionReader<'_, S>>, ReadError> {
        let reader = self.content_reader(content, keys)?;
        if reader.len() < NCCH_HEADER_LEN {
            return Err(FormatError::TooShort {
                what: "NCCH header",
                needed: NCCH_HEADER_LEN as usize,
                actual: reader.len() as usize,
            }
            .into());
        }
        if !has_ncch_magic(&reader) {
            return Err(if content.chunk.is_encrypted() {
                ReadError::WrongKey {
                    what: "CIA content",
                    keys: self.title_key_names().to_vec(),
                }
            } else {
                FormatError::BadMagic {
                    what: "NCCH header",
                }
                .into()
            });
        }
        NcchReader::open(reader, keys)
    }

    /// SHA-256 of the content without its AES-CBC layer: what the TMD hash covers.
    pub fn content_hash(&self, content: &CiaContent, keys: &KeySet) -> Result<[u8; 32], ReadError> {
        let reader = self.content_reader(content, keys)?;
        sha256_range(&reader, 0, reader.len(), "CIA content")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ReadError;
    use crate::formats::FormatError;
    use crate::io::ReadAt;
    use crate::keys::{AesKey, KeyKind, KeyName, KeySet};
    use crate::reader::{CheckOutcome, check_ncch};
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::{dummy_keys, dummy_keys_without};
    use std::io;

    fn x(slot: u8) -> KeyName {
        KeyName::Slot {
            slot,
            kind: KeyKind::X,
        }
    }

    fn sample() -> (CiaSpec, Vec<u8>) {
        let keys = dummy_keys();
        let spec = CiaSpec::sample(&keys);
        let cia = build_cia(&spec, &keys);
        (spec, cia)
    }

    /// `prefix`, then zeros up to `len`.
    struct Sparse {
        prefix: Vec<u8>,
        len: u64,
    }

    impl ReadAt for Sparse {
        fn len(&self) -> u64 {
            self.len
        }

        fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            for (i, byte) in buf.iter_mut().enumerate() {
                *byte = self.prefix.get(offset as usize + i).copied().unwrap_or(0);
            }
            Ok(())
        }
    }

    #[test]
    fn opens_the_sample_cia() {
        let (_, cia) = sample();
        let reader = CiaReader::open(&cia[..]).unwrap();
        assert_eq!(
            (reader.certificates().len(), reader.ticket().title_id),
            (3, 0x0004_0000_00AB_C000)
        );
        let contents: Vec<_> = reader
            .contents()
            .iter()
            .map(|c| (c.chunk.index, c.chunk.id))
            .collect();
        assert_eq!(
            (
                contents.as_slice(),
                reader.meta().unwrap().as_ref().unwrap().core_version
            ),
            (&[(0, 2), (1, 1)][..], 2)
        );
    }

    #[test]
    fn every_content_decrypts_with_its_own_iv() {
        let (spec, cia) = sample();
        let reader = CiaReader::open(&cia[..]).unwrap();
        for (content, expected) in reader.contents().iter().zip(&spec.contents) {
            assert!(
                reader.content_hash(content, &dummy_keys()).unwrap() == content.chunk.hash,
                "TMD hash of content {}",
                content.chunk.index
            );
            let mut plain = vec![0u8; expected.data.len()];
            reader
                .content_reader(content, &dummy_keys())
                .unwrap()
                .read_exact_at(0, &mut plain)
                .unwrap();
            assert!(
                plain == expected.data,
                "content {} differs",
                content.chunk.index
            );
        }
    }

    #[test]
    fn contents_open_as_ncch_with_all_hashes_good() {
        let (_, cia) = sample();
        let reader = CiaReader::open(&cia[..]).unwrap();
        for content in reader.contents() {
            let checks = check_ncch(&reader.ncch(content, &dummy_keys()).unwrap()).unwrap();
            assert!(
                checks.iter().all(|c| c.outcome == CheckOutcome::Good),
                "content {}",
                content.chunk.index
            );
        }
    }

    #[test]
    fn missing_title_keys_are_named() {
        let (_, cia) = sample();
        let reader = CiaReader::open(&cia[..]).unwrap();
        let keys = dummy_keys_without(&[KeyName::CommonY { index: 0 }]);
        assert!(matches!(
            reader.ncch(&reader.contents()[0], &keys),
            Err(ReadError::MissingKeys { keys }) if keys == [KeyName::CommonY { index: 0 }]
        ));
    }

    #[test]
    fn wrong_common_key_is_reported_as_wrong_key() {
        let (_, cia) = sample();
        let reader = CiaReader::open(&cia[..]).unwrap();
        let mut keys = dummy_keys();
        keys.insert(
            KeyName::CommonY { index: 0 },
            AesKey::from_bytes([0x01; 16]),
        )
        .unwrap();
        assert!(matches!(
            reader.ncch(&reader.contents()[0], &keys),
            Err(ReadError::WrongKey { what: "CIA content", keys }) if keys == [x(0x3D), KeyName::CommonY { index: 0 }]
        ));
    }

    #[test]
    fn unencrypted_content_needs_no_keys() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.contents
            .iter_mut()
            .for_each(|content| content.encrypted = false);
        let cia = build_cia(&spec, &keys);
        let reader = CiaReader::open(&cia[..]).unwrap();
        let ncch = reader.ncch(&reader.contents()[1], &KeySet::new()).unwrap();
        assert_eq!(ncch.missing_keys(), [x(0x2C)]); // the NCCH layer is still encrypted
    }

    #[test]
    fn decrypted_content_with_the_encrypt_bit_still_set_reads_without_keys() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.contents[1].encrypted = false;
        spec.contents[1].tmd_encrypted_flag = Some(true);
        let cia = build_cia(&spec, &keys);
        let reader = CiaReader::open(&cia[..]).unwrap();
        let content = &reader.contents()[1];
        assert!(content.chunk.is_encrypted());
        assert!(
            reader.content_hash(content, &KeySet::new()).unwrap() == content.chunk.hash,
            "TMD hash"
        );
        assert!(reader.ncch(content, &KeySet::new()).is_ok());
    }

    #[test]
    fn content_too_small_for_an_ncch_is_a_format_error() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.contents[1].data = vec![];
        let cia = build_cia(&spec, &keys);
        let reader = CiaReader::open(&cia[..]).unwrap();
        assert!(matches!(
            reader.ncch(&reader.contents()[1], &keys),
            Err(ReadError::Format(FormatError::TooShort {
                what: "NCCH header",
                needed: 0x200,
                actual: 0
            }))
        ));
    }

    #[test]
    fn damaged_meta_is_reported_without_failing_the_cia() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.meta = Some(vec![0; 0x100]);
        let cia = build_cia(&spec, &keys);
        let reader = CiaReader::open(&cia[..]).unwrap();
        assert!(matches!(
            reader.meta(),
            Some(Err(FormatError::TooShort {
                what: "CIA meta",
                needed: 0x400,
                actual: 0x100
            }))
        ));
    }

    #[test]
    fn truncated_cia_is_an_error_not_a_panic() {
        let (_, cia) = sample();
        for cut in [0x10, 0x2030, 0x2A50, 0x2DD0, 0x3950, cia.len() - 1] {
            let result = CiaReader::open(&cia[..cut]).and_then(|reader| {
                reader
                    .contents()
                    .iter()
                    .try_for_each(|c| reader.content_hash(c, &dummy_keys()).map(drop))
            });
            assert!(result.is_err(), "cut at {cut:#x} was accepted");
        }
    }

    #[test]
    fn oversized_metadata_is_rejected_before_reading() {
        let (_, cia) = sample();
        let mut header = cia[..0x2020].to_vec();
        header[0x08..0x0C].copy_from_slice(&0x10_0000u32.to_le_bytes());
        let source = Sparse {
            prefix: header,
            len: 1 << 33,
        };
        assert!(matches!(
            CiaReader::open(source),
            Err(ReadError::TooLarge {
                what: "certificate chain",
                size: 0x10_0000,
                cap: 0x1_0000
            })
        ));
    }

    #[test]
    fn title_id_mismatch_and_twl_titles_are_rejected() {
        let (_, mut cia) = sample();
        cia[0x2A40 + 0x1DC + 7] ^= 1; // ticket title ID
        assert!(matches!(
            CiaReader::open(&cia[..]),
            Err(ReadError::Format(FormatError::Mismatch {
                what: "ticket and TMD title IDs"
            }))
        ));
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.ticket.title_id = 0x0004_8004_0000_1000;
        let twl = build_cia(&spec, &keys);
        assert!(matches!(
            CiaReader::open(&twl[..]),
            Err(ReadError::Format(FormatError::Unsupported {
                what: "TWL titles"
            }))
        ));
    }
}
