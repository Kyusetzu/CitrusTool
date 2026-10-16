//! Seekable decryption views over [`ReadAt`] sources.
//!
//! [`CbcReader`] undoes AES-128-CBC (CIA contents) and [`CtrReader`] AES-128-CTR (NCCH regions),
//! both with random access, so callers read any range without decrypting what lies before it.

use std::io;
use std::ops::Range;

use aes::cipher::{BlockDecrypt, KeyInit};
use aes::{Aes128, Block};

use crate::crypto::{CryptoError, aes_ctr_apply_at};
use crate::formats::FormatError;
use crate::io::{ReadAt, Window, check_range};
use crate::keys::AesKey;

const BLOCK: u64 = 16;

/// Random-access AES-128-CBC decryption of `inner`.
#[derive(Debug)]
pub struct CbcReader<S> {
    inner: S,
    /// The expanded key, built once; zeroized on drop (aes `zeroize` feature).
    cipher: Box<Aes128>,
    iv: [u8; 16],
}

impl<S: ReadAt> CbcReader<S> {
    /// Fails with `NotBlockAligned` when `inner` is not a whole number of AES blocks.
    pub fn new(inner: S, key: &AesKey, iv: [u8; 16]) -> Result<CbcReader<S>, CryptoError> {
        let len = inner.len();
        if len % BLOCK != 0 {
            return Err(CryptoError::NotBlockAligned {
                len: usize::try_from(len).unwrap_or(usize::MAX),
            });
        }
        Ok(CbcReader {
            inner,
            cipher: Box::new(Aes128::new(key.as_bytes().into())),
            iv,
        })
    }
}

impl<S: ReadAt> ReadAt for CbcReader<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        check_range(offset, buf.len(), self.len())?;
        if buf.is_empty() {
            return Ok(());
        }
        let first = offset / BLOCK;
        let end = (offset + buf.len() as u64).div_ceil(BLOCK);
        // One extra block in front: the ciphertext of block n - 1 is the IV of block n.
        let read_from = first.saturating_sub(1) * BLOCK;
        let mut data = vec![0u8; ((end * BLOCK) - read_from) as usize];
        self.inner.read_exact_at(read_from, &mut data)?;
        let (previous, blocks) = if first == 0 {
            (self.iv, &data[..])
        } else {
            let mut iv = [0u8; 16];
            iv.copy_from_slice(&data[..16]);
            (iv, &data[16..])
        };
        let mut plain: Vec<Block> = blocks
            .chunks_exact(16)
            .map(Block::clone_from_slice)
            .collect();
        self.cipher.decrypt_blocks(&mut plain);
        let mut chain = previous;
        let mut out = Vec::with_capacity(blocks.len());
        for (block, cipher) in plain.iter().zip(blocks.chunks_exact(16)) {
            out.extend(block.iter().zip(chain).map(|(p, c)| p ^ c));
            chain.copy_from_slice(cipher);
        }
        let skip = (offset - first * BLOCK) as usize;
        buf.copy_from_slice(&out[skip..skip + buf.len()]);
        Ok(())
    }
}

/// Which key decrypts which byte range of a CTR region: `default` everywhere except the inserted
/// ranges.
#[derive(Debug, Clone)]
pub struct KeyMap {
    default: AesKey,
    ranges: Vec<(Range<u64>, AesKey)>,
}

impl KeyMap {
    pub fn new(default: AesKey) -> KeyMap {
        KeyMap {
            default,
            ranges: Vec::new(),
        }
    }

    /// Uses `key` for `range`. Empty ranges are ignored; overlapping ones are rejected.
    pub fn insert(&mut self, range: Range<u64>, key: AesKey) -> Result<(), FormatError> {
        if range.is_empty() {
            return Ok(());
        }
        if self
            .ranges
            .iter()
            .any(|(other, _)| range.start < other.end && other.start < range.end)
        {
            return Err(FormatError::BadValue {
                what: "key map range",
            });
        }
        let at = self
            .ranges
            .partition_point(|(other, _)| other.start < range.start);
        self.ranges.insert(at, (range, key));
        Ok(())
    }

    /// The key at `position` and the end of the run of bytes that share it (at most `limit`).
    fn key_at(&self, position: u64, limit: u64) -> (&AesKey, u64) {
        for (range, key) in &self.ranges {
            if range.contains(&position) {
                return (key, range.end.min(limit));
            }
            if range.start > position {
                return (&self.default, range.start.min(limit));
            }
        }
        (&self.default, limit)
    }
}

/// Random-access AES-128-CTR decryption of `inner`, with the key chosen per byte by a [`KeyMap`].
#[derive(Debug)]
pub struct CtrReader<S> {
    inner: S,
    keys: KeyMap,
    counter: [u8; 16],
}

impl<S: ReadAt> CtrReader<S> {
    /// `counter` is the counter of byte 0 of `inner`.
    pub fn new(inner: S, keys: KeyMap, counter: [u8; 16]) -> CtrReader<S> {
        CtrReader {
            inner,
            keys,
            counter,
        }
    }
}

impl<S: ReadAt> ReadAt for CtrReader<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact_at(offset, buf)?;
        let end = offset + buf.len() as u64;
        let mut position = offset;
        while position < end {
            let (key, run_end) = self.keys.key_at(position, end);
            let part = &mut buf[(position - offset) as usize..(run_end - offset) as usize];
            aes_ctr_apply_at(key, &self.counter, position, part);
            position = run_end;
        }
        Ok(())
    }
}

/// A source that is plaintext, CBC- or CTR-encrypted.
#[derive(Debug)]
pub enum Decrypted<S> {
    Plain(S),
    Cbc(CbcReader<S>),
    Ctr(CtrReader<S>),
}

impl<S: ReadAt> ReadAt for Decrypted<S> {
    fn len(&self) -> u64 {
        match self {
            Decrypted::Plain(source) => source.len(),
            Decrypted::Cbc(source) => source.len(),
            Decrypted::Ctr(source) => source.len(),
        }
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        match self {
            Decrypted::Plain(source) => source.read_exact_at(offset, buf),
            Decrypted::Cbc(source) => source.read_exact_at(offset, buf),
            Decrypted::Ctr(source) => source.read_exact_at(offset, buf),
        }
    }
}

/// A decrypted view of one region of a borrowed source.
pub type RegionReader<'a, S> = Decrypted<Window<&'a S>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{
        CryptoError, aes_cbc_encrypt, aes_ctr_apply, aes_ctr_apply_at, aes_ecb_encrypt_block,
    };
    use crate::formats::FormatError;
    use crate::io::ReadAt;
    use crate::keys::AesKey;

    fn key(b: u8) -> AesKey {
        AesKey::from_bytes([b; 16])
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + 3) as u8).collect()
    }

    #[test]
    fn ctr_at_offset_matches_the_whole_stream() {
        let counter = [0x11; 16];
        let mut whole = pattern(200);
        aes_ctr_apply(&key(1), &counter, &mut whole);
        for (start, end) in [(0, 200), (5, 37), (16, 32), (31, 200), (199, 200)] {
            let mut part = pattern(200)[start..end].to_vec();
            aes_ctr_apply_at(&key(1), &counter, start as u64, &mut part);
            assert!(part == whole[start..end], "offset {start}..{end} differs");
        }
    }

    #[test]
    fn ctr_counter_carries_across_the_64_bit_halves() {
        let mut counter = [0u8; 16];
        counter[8..].fill(0xFF);
        let mut next = [0u8; 16];
        next[7] = 1;
        let mut data = [0u8; 16];
        aes_ctr_apply_at(&key(2), &counter, 16, &mut data);
        assert!(
            data == aes_ecb_encrypt_block(&key(2), &next),
            "no carry into the upper half"
        );
    }

    #[test]
    fn cbc_reader_random_access_matches_whole_decryption() {
        let plain = pattern(0x100);
        let mut encrypted = plain.clone();
        aes_cbc_encrypt(&key(3), &[9; 16], &mut encrypted).unwrap();
        let reader = CbcReader::new(&encrypted[..], &key(3), [9; 16]).unwrap();
        for (start, len) in [(0, 0x100), (0, 1), (15, 2), (16, 16), (33, 100), (0xFF, 1)] {
            let mut buf = vec![0u8; len];
            reader.read_exact_at(start as u64, &mut buf).unwrap();
            assert_eq!(buf, plain[start..start + len]);
        }
    }

    #[test]
    fn cbc_reader_debug_shows_no_key_material() {
        let data = [0u8; 32];
        let debug = format!(
            "{:?}",
            CbcReader::new(&data[..], &key(0xA7), [0; 16]).unwrap()
        );
        assert!(
            !debug.contains("167") && !debug.to_lowercase().contains("a7a7"),
            "Debug shows key bytes"
        );
        assert!(
            debug.contains("Aes128 { .. }"),
            "unexpected Debug format: {debug}"
        );
    }

    #[test]
    fn cbc_reader_rejects_partial_blocks() {
        let data = [0u8; 20];
        assert_eq!(
            CbcReader::new(&data[..], &key(3), [0; 16]).err(),
            Some(CryptoError::NotBlockAligned { len: 20 })
        );
    }

    #[test]
    fn ctr_reader_switches_keys_inside_an_aes_block() {
        // key 5 only on 0x25..0x43; both ends fall inside an AES block, as at TLB ExeFS 0x5E2AF0
        let plain = pattern(0x80);
        let counter = [0x22; 16];
        let (mut with4, mut with5) = (plain.clone(), plain.clone());
        aes_ctr_apply(&key(4), &counter, &mut with4);
        aes_ctr_apply(&key(5), &counter, &mut with5);
        let mut encrypted = with4.clone();
        encrypted[0x25..0x43].copy_from_slice(&with5[0x25..0x43]);
        let mut keys = KeyMap::new(key(4));
        keys.insert(0x25..0x43, key(5)).unwrap();
        let reader = CtrReader::new(&encrypted[..], keys, counter);
        let mut buf = vec![0u8; 0x60];
        reader.read_exact_at(0x10, &mut buf).unwrap();
        assert_eq!(buf, plain[0x10..0x70]);
    }

    #[test]
    fn key_map_rejects_overlapping_ranges() {
        let mut keys = KeyMap::new(key(4));
        keys.insert(0x10..0x20, key(5)).unwrap();
        assert_eq!(
            keys.insert(0x1F..0x30, key(6)),
            Err(FormatError::BadValue {
                what: "key map range"
            })
        );
    }
}
