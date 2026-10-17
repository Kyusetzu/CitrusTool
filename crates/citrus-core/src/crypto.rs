//! Cryptographic primitives used to derive and apply 3DS keys.

use std::fmt;

use aes::Aes128;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, KeyIvInit, StreamCipher, StreamCipherSeek};
use num_bigint::BigUint;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::keys::AesKey;

const BLOCK_LEN: usize = 16;
const RSA_LEN: usize = 256;
/// DER prefix of a PKCS#1 v1.5 DigestInfo for SHA-256 (RFC 8017, section 9.2).
const SHA256_DIGEST_INFO: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// A 2048-bit RSA value (modulus, exponent or signature), big-endian.
///
/// The bytes are wiped on drop and never appear in `Debug` output; there is no `Display`.
pub struct RsaBytes(Zeroizing<[u8; RSA_LEN]>);

impl RsaBytes {
    pub fn from_bytes(bytes: [u8; RSA_LEN]) -> RsaBytes {
        RsaBytes(Zeroizing::new(bytes))
    }

    /// All zero bytes, to be filled in place through [`RsaBytes::as_mut_bytes`] so that no
    /// unwiped copy of the value is left behind.
    pub(crate) fn zeroed() -> RsaBytes {
        RsaBytes(Zeroizing::new([0; RSA_LEN]))
    }

    pub fn as_bytes(&self) -> &[u8; RSA_LEN] {
        &self.0
    }

    pub(crate) fn as_mut_bytes(&mut self) -> &mut [u8; RSA_LEN] {
        &mut self.0
    }
}

impl fmt::Debug for RsaBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RsaBytes(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    #[error("data length {len} is not a multiple of 16")]
    NotBlockAligned { len: usize },
    #[error("RSA modulus is zero")]
    InvalidRsaModulus,
    #[error("invalid AES-CCM parameters: {reason}")]
    InvalidCcm { reason: &'static str },
}

fn cipher(key: &AesKey) -> Aes128 {
    Aes128::new(key.as_bytes().into())
}

pub fn aes_ecb_decrypt_block(key: &AesKey, block: &[u8; 16]) -> [u8; 16] {
    let mut out = (*block).into();
    cipher(key).decrypt_block(&mut out);
    out.into()
}

pub fn aes_ecb_encrypt_block(key: &AesKey, block: &[u8; 16]) -> [u8; 16] {
    let mut out = (*block).into();
    cipher(key).encrypt_block(&mut out);
    out.into()
}

/// AES-128-CTR with a 128-bit big-endian counter. Encryption and decryption are the same operation.
pub fn aes_ctr_apply(key: &AesKey, counter: &[u8; 16], data: &mut [u8]) {
    let mut ctr = ctr::Ctr128BE::<Aes128>::new(key.as_bytes().into(), counter.into());
    ctr.apply_keystream(data);
}

/// [`aes_ctr_apply`] starting `byte_offset` bytes into the key stream of `counter`.
///
/// The counter is a 128-bit big-endian number, so the carry runs across both 64-bit halves.
pub fn aes_ctr_apply_at(key: &AesKey, counter: &[u8; 16], byte_offset: u64, data: &mut [u8]) {
    let mut ctr = ctr::Ctr128BE::<Aes128>::new(key.as_bytes().into(), counter.into());
    ctr.seek(byte_offset);
    ctr.apply_keystream(data);
}

fn check_block_aligned(data: &[u8]) -> Result<(), CryptoError> {
    if data.len() % BLOCK_LEN == 0 {
        Ok(())
    } else {
        Err(CryptoError::NotBlockAligned { len: data.len() })
    }
}

pub fn aes_cbc_decrypt(key: &AesKey, iv: &[u8; 16], data: &mut [u8]) -> Result<(), CryptoError> {
    check_block_aligned(data)?;
    let mut previous = *iv;
    for chunk in data.chunks_exact_mut(BLOCK_LEN) {
        let ciphertext: [u8; BLOCK_LEN] = (&*chunk).try_into().expect("chunk is one block");
        let plaintext = aes_ecb_decrypt_block(key, &ciphertext);
        for ((out, p), prev) in chunk.iter_mut().zip(plaintext).zip(previous) {
            *out = p ^ prev;
        }
        previous = ciphertext;
    }
    Ok(())
}

pub fn aes_cbc_encrypt(key: &AesKey, iv: &[u8; 16], data: &mut [u8]) -> Result<(), CryptoError> {
    check_block_aligned(data)?;
    let mut previous = *iv;
    for chunk in data.chunks_exact_mut(BLOCK_LEN) {
        let mut block = [0u8; BLOCK_LEN];
        for ((b, p), prev) in block.iter_mut().zip(&*chunk).zip(previous) {
            *b = p ^ prev;
        }
        previous = aes_ecb_encrypt_block(key, &block);
        chunk.copy_from_slice(&previous);
    }
    Ok(())
}

/// Streams AES-128-CBC encryption into `inner`: full 16-byte blocks are encrypted as they arrive,
/// at most 15 bytes wait in a buffer. [`CbcEncryptWriter::finish`] fails if bytes remain.
pub struct CbcEncryptWriter<W: std::io::Write> {
    inner: W,
    cipher: Box<Aes128>,
    chain: [u8; 16],
    pending: Vec<u8>,
}

impl<W: std::io::Write> CbcEncryptWriter<W> {
    pub fn new(inner: W, key: &AesKey, iv: [u8; 16]) -> CbcEncryptWriter<W> {
        CbcEncryptWriter {
            inner,
            cipher: Box::new(cipher(key)),
            chain: iv,
            pending: Vec::with_capacity(BLOCK_LEN),
        }
    }

    fn encrypt_block(&mut self, block: &[u8]) -> std::io::Result<()> {
        let mut data = [0u8; 16];
        for (out, (plain, chain)) in data.iter_mut().zip(block.iter().zip(self.chain)) {
            *out = plain ^ chain;
        }
        let mut out = data.into();
        self.cipher.encrypt_block(&mut out);
        self.chain = out.into();
        self.inner.write_all(&self.chain)
    }

    /// Returns the inner writer; fails with `InvalidInput` when the data was not block-aligned.
    pub fn finish(mut self) -> std::io::Result<W> {
        if !self.pending.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "AES-CBC data is not a multiple of 16 bytes",
            ));
        }
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: std::io::Write> std::io::Write for CbcEncryptWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut rest = buf;
        if !self.pending.is_empty() {
            let take = (BLOCK_LEN - self.pending.len()).min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.pending.len() == BLOCK_LEN {
                let block = std::mem::take(&mut self.pending);
                self.encrypt_block(&block)?;
            }
        }
        let full = rest.len() / BLOCK_LEN * BLOCK_LEN;
        for block in rest[..full].chunks_exact(BLOCK_LEN) {
            self.encrypt_block(block)?;
        }
        self.pending.extend_from_slice(&rest[full..]);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Checks an RSA PKCS#1 v1.5 signature over SHA-256(`message`) against a public key (big-endian
/// modulus of 256 or 512 bytes, small public exponent). Any malformed input gives `false`.
pub fn rsa_pkcs1_sha256_verify(
    message: &[u8],
    signature: &[u8],
    modulus: &[u8],
    exponent: u32,
) -> bool {
    let len = modulus.len();
    if signature.len() != len || len < SHA256_DIGEST_INFO.len() + 32 + 11 {
        return false;
    }
    let n = BigUint::from_bytes_be(modulus);
    let s = BigUint::from_bytes_be(signature);
    if s >= n {
        return false;
    }
    let m = s.modpow(&BigUint::from(exponent), &n).to_bytes_be();
    if m.len() > len {
        return false;
    }
    let mut encoded = vec![0u8; len - m.len()];
    encoded.extend_from_slice(&m);
    let digest = Sha256::digest(message);
    let mut expected = vec![0xFFu8; len];
    expected[0] = 0x00;
    expected[1] = 0x01;
    let info_start = len - SHA256_DIGEST_INFO.len() - digest.len();
    expected[info_start - 1] = 0x00;
    expected[info_start..len - digest.len()].copy_from_slice(&SHA256_DIGEST_INFO);
    expected[len - digest.len()..].copy_from_slice(&digest);
    encoded == expected
}

/// RSA-2048 PKCS#1 v1.5 signature over SHA-256(`message`) with a raw modulus and exponent, both big-endian.
///
/// Fails with [`CryptoError::InvalidRsaModulus`] when the modulus is zero; it never panics.
pub fn rsa_pkcs1_sha256_sign(
    message: &[u8],
    modulus: &[u8; 256],
    exponent: &[u8; 256],
) -> Result<RsaBytes, CryptoError> {
    if modulus.iter().all(|&byte| byte == 0) {
        return Err(CryptoError::InvalidRsaModulus);
    }
    let digest = Zeroizing::new(<[u8; 32]>::from(Sha256::digest(message)));
    let mut encoded = Zeroizing::new([0xFFu8; RSA_LEN]);
    encoded[0] = 0x00;
    encoded[1] = 0x01;
    let digest_info_start = RSA_LEN - SHA256_DIGEST_INFO.len() - digest.len();
    encoded[digest_info_start - 1] = 0x00;
    encoded[digest_info_start..RSA_LEN - digest.len()].copy_from_slice(&SHA256_DIGEST_INFO);
    encoded[RSA_LEN - digest.len()..].copy_from_slice(&digest[..]);

    // num-bigint 0.4 has no zeroize feature, so the BigUint values below (the encoded message,
    // the exponent, the signature and modpow's intermediates) are freed without being wiped.
    // Only the byte buffers around them are. Fixing that needs a different big-integer crate.
    let signature = BigUint::from_bytes_be(&encoded[..]).modpow(
        &BigUint::from_bytes_be(exponent),
        &BigUint::from_bytes_be(modulus),
    );
    let bytes = Zeroizing::new(signature.to_bytes_be());
    let mut out = RsaBytes::zeroed();
    out.as_mut_bytes()[RSA_LEN - bytes.len()..].copy_from_slice(&bytes);
    Ok(out)
}

/// AES-CCM encryption (NIST SP 800-38C): returns the ciphertext and the `tag_len`-byte tag of
/// `plaintext` under `key`, authenticating `aad` too. The nonce is 7 to 13 bytes (the length field
/// then takes the remaining `15 - nonce.len()` bytes); the tag length is even, 4 to 16.
pub fn aes_ccm_encrypt(
    key: &AesKey,
    nonce: &[u8],
    aad: &[u8],
    plaintext: &[u8],
    tag_len: usize,
) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
    if !(7..=13).contains(&nonce.len()) {
        return Err(CryptoError::InvalidCcm {
            reason: "the nonce must be 7 to 13 bytes",
        });
    }
    if !(4..=16).contains(&tag_len) || tag_len % 2 != 0 {
        return Err(CryptoError::InvalidCcm {
            reason: "the tag must be an even 4 to 16 bytes",
        });
    }
    let length_len = 15 - nonce.len();
    if length_len < 8 && (plaintext.len() as u64) >> (8 * length_len) != 0 {
        return Err(CryptoError::InvalidCcm {
            reason: "the plaintext is too long for the nonce",
        });
    }
    if aad.len() >= 0xFF00 {
        return Err(CryptoError::InvalidCcm {
            reason: "associated data of 0xFF00 bytes or more is not supported",
        });
    }
    let cipher = cipher(key);
    let encrypt = |block: &mut [u8; 16]| {
        let mut b = aes::Block::from(*block);
        cipher.encrypt_block(&mut b);
        block.copy_from_slice(&b);
    };
    // CBC-MAC over B0, the encoded associated data and the plaintext, each zero-padded to 16
    let mut b0 = [0u8; 16];
    b0[0] = (u8::from(!aad.is_empty()) << 6)
        | (((tag_len - 2) / 2) as u8) << 3
        | (length_len - 1) as u8;
    b0[1..1 + nonce.len()].copy_from_slice(nonce);
    let length = (plaintext.len() as u64).to_be_bytes();
    b0[16 - length_len..].copy_from_slice(&length[8 - length_len..]);
    let mut mac = b0;
    encrypt(&mut mac);
    let mut absorb = |data: &[u8]| {
        for chunk in data.chunks(16) {
            for (m, d) in mac.iter_mut().zip(chunk) {
                *m ^= d;
            }
            encrypt(&mut mac);
        }
    };
    if !aad.is_empty() {
        let mut encoded = (aad.len() as u16).to_be_bytes().to_vec();
        encoded.extend_from_slice(aad);
        absorb(&encoded);
    }
    absorb(plaintext);
    // CTR: counter block i = flags (L - 1), nonce, i in L bytes
    let counter = |i: u64| {
        let mut block = [0u8; 16];
        block[0] = (length_len - 1) as u8;
        block[1..1 + nonce.len()].copy_from_slice(nonce);
        block[16 - length_len..].copy_from_slice(&i.to_be_bytes()[8 - length_len..]);
        encrypt(&mut block);
        block
    };
    let mut ciphertext = plaintext.to_vec();
    for (i, chunk) in ciphertext.chunks_mut(16).enumerate() {
        let stream = counter(i as u64 + 1);
        for (c, s) in chunk.iter_mut().zip(stream) {
            *c ^= s;
        }
    }
    let s0 = counter(0);
    let tag = mac[..tag_len].iter().zip(s0).map(|(m, s)| m ^ s).collect();
    Ok((ciphertext, tag))
}

#[cfg(test)]
mod tests {
    #[test]
    fn cbc_writer_matches_whole_buffer_encryption() {
        let key = AesKey::from_bytes([0x33; 16]);
        let data: Vec<u8> = (0..80).map(|i| (i * 5) as u8).collect();
        let mut expected = data.clone();
        aes_cbc_encrypt(&key, &[7; 16], &mut expected).unwrap();
        let mut writer = CbcEncryptWriter::new(Vec::new(), &key, [7; 16]);
        let mut at = 0;
        for piece in [1, 15, 17, 40, 7] {
            std::io::Write::write_all(&mut writer, &data[at..at + piece]).unwrap();
            at += piece;
        }
        assert!(writer.finish().unwrap() == expected, "streamed CBC differs");
        let mut partial = CbcEncryptWriter::new(Vec::new(), &key, [7; 16]);
        std::io::Write::write_all(&mut partial, &data[..73]).unwrap();
        assert_eq!(
            partial.finish().unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn verify_accepts_its_own_encoding_and_rejects_changes() {
        let mut e1 = [0u8; 256];
        e1[255] = 1;
        let modulus = [0xFFu8; 256];
        let sig = rsa_pkcs1_sha256_sign(b"citrus", &modulus, &e1).unwrap();
        let sig = sig.as_bytes().to_vec();
        assert!(rsa_pkcs1_sha256_verify(b"citrus", &sig, &modulus, 1));
        assert!(!rsa_pkcs1_sha256_verify(b"citruz", &sig, &modulus, 1));
        let mut flipped = sig.clone();
        flipped[255] ^= 1;
        assert!(!rsa_pkcs1_sha256_verify(b"citrus", &flipped, &modulus, 1));
        assert!(!rsa_pkcs1_sha256_verify(
            b"citrus",
            &sig[..255],
            &modulus,
            1
        ));
        assert!(!rsa_pkcs1_sha256_verify(
            b"citrus",
            &[0xFF; 256],
            &modulus,
            1
        ));
    }

    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    fn nist_key() -> AesKey {
        AesKey::from_hex("404142434445464748494a4b4c4d4e4f").unwrap()
    }

    #[test]
    fn ccm_matches_nist_example_1() {
        let (ciphertext, tag) = aes_ccm_encrypt(
            &nist_key(),
            &hex("10111213141516"),
            &hex("0001020304050607"),
            &hex("20212223"),
            4,
        )
        .unwrap();
        assert_eq!([ciphertext, tag].concat(), hex("7162015b4dac255d"));
    }

    #[test]
    fn ccm_matches_nist_example_2() {
        let (ciphertext, tag) = aes_ccm_encrypt(
            &nist_key(),
            &hex("1011121314151617"),
            &hex("000102030405060708090a0b0c0d0e0f"),
            &hex("202122232425262728292a2b2c2d2e2f"),
            6,
        )
        .unwrap();
        assert_eq!(
            [ciphertext, tag].concat(),
            hex("d2a1f0e051ea5f62081a7792073d593d1fc64fbfaccd")
        );
    }

    #[test]
    fn ccm_refuses_bad_parameters() {
        assert!(aes_ccm_encrypt(&nist_key(), &[0; 6], &[], &[1], 4).is_err());
        assert!(aes_ccm_encrypt(&nist_key(), &[0; 12], &[], &[1], 5).is_err());
        assert!(aes_ccm_encrypt(&nist_key(), &[0; 12], &[], &[1], 18).is_err());
    }
    use crate::keys::AesKey;
    use sha2::{Digest, Sha256};

    fn hex_bytes<const N: usize>(s: &str) -> [u8; N] {
        assert_eq!(s.len(), N * 2, "test vector has the wrong length");
        std::array::from_fn(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
    }

    fn h(s: &str) -> [u8; 16] {
        hex_bytes(s)
    }

    fn h19(s: &str) -> [u8; 19] {
        hex_bytes(s)
    }

    #[test]
    fn ecb_matches_fips197_c1() {
        let key = AesKey::from_bytes(h("000102030405060708090a0b0c0d0e0f"));
        let ct = aes_ecb_encrypt_block(&key, &h("00112233445566778899aabbccddeeff"));
        assert_eq!(ct, h("69c4e0d86a7b0430d8cdb78070b4c55a"));
        assert_eq!(
            aes_ecb_decrypt_block(&key, &ct),
            h("00112233445566778899aabbccddeeff")
        );
    }

    #[test]
    fn ctr_matches_sp800_38a_f51_first_block() {
        let key = AesKey::from_bytes(h("2b7e151628aed2a6abf7158809cf4f3c"));
        let mut data = h("6bc1bee22e409f96e93d7e117393172a").to_vec();
        aes_ctr_apply(&key, &h("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff"), &mut data);
        assert_eq!(data, h("874d6191b620e3261bef6864990db6ce").to_vec());
    }

    #[test]
    fn cbc_matches_sp800_38a_f22_first_block() {
        let key = AesKey::from_bytes(h("2b7e151628aed2a6abf7158809cf4f3c"));
        let mut data = h("7649abac8119b246cee98e9b12e9197d").to_vec();
        aes_cbc_decrypt(&key, &h("000102030405060708090a0b0c0d0e0f"), &mut data).unwrap();
        assert_eq!(data, h("6bc1bee22e409f96e93d7e117393172a").to_vec());
    }

    #[test]
    fn cbc_round_trips_and_rejects_partial_blocks() {
        let key = AesKey::from_bytes([7; 16]);
        let mut data = vec![0x5Au8; 48];
        aes_cbc_encrypt(&key, &[1; 16], &mut data).unwrap();
        assert_ne!(data, vec![0x5Au8; 48]);
        aes_cbc_decrypt(&key, &[1; 16], &mut data).unwrap();
        assert_eq!(data, vec![0x5Au8; 48]);
        assert_eq!(
            aes_cbc_decrypt(&key, &[1; 16], &mut [0u8; 15]),
            Err(CryptoError::NotBlockAligned { len: 15 })
        );
    }

    #[test]
    fn rsa_sign_with_exponent_one_returns_the_pkcs1_encoding() {
        let mut exponent = [0u8; 256];
        exponent[255] = 1;
        let sig = rsa_pkcs1_sha256_sign(b"citrus", &[0xFF; 256], &exponent).unwrap();
        let sig = sig.as_bytes();
        assert_eq!(&sig[..2], &[0x00, 0x01]);
        assert!(sig[2..204].iter().all(|&b| b == 0xFF));
        assert_eq!(sig[204], 0x00);
        assert_eq!(
            &sig[205..224],
            &h19("3031300d060960864801650304020105000420")
        );
        assert_eq!(&sig[224..], Sha256::digest(b"citrus").as_slice());
    }

    #[test]
    fn aes_and_ctr_state_is_wiped_on_drop() {
        fn wiped_on_drop<T: zeroize::ZeroizeOnDrop>() {}
        wiped_on_drop::<Aes128>();
        wiped_on_drop::<ctr::Ctr128BE<Aes128>>();
    }

    #[test]
    fn rsa_sign_with_zero_modulus_is_an_error() {
        let mut exponent = [0u8; 256];
        exponent[255] = 1;
        let result = rsa_pkcs1_sha256_sign(b"citrus", &[0; 256], &exponent);
        assert!(
            matches!(result, Err(CryptoError::InvalidRsaModulus)),
            "expected InvalidRsaModulus"
        );
        assert_eq!(
            CryptoError::InvalidRsaModulus.to_string(),
            "RSA modulus is zero"
        );
    }

    #[test]
    fn rsa_bytes_debug_is_redacted() {
        let bytes = RsaBytes::from_bytes([0xA5; 256]);
        assert_eq!(format!("{bytes:?}"), "RsaBytes(<redacted>)");
        assert!(
            *bytes.as_bytes() == [0xA5; 256],
            "as_bytes returns other bytes"
        );
    }

    #[test]
    fn rsa_signature_debug_output_is_redacted() {
        let mut exponent = [0u8; 256];
        exponent[255] = 1;
        let sig = rsa_pkcs1_sha256_sign(b"citrus", &[0xFF; 256], &exponent).unwrap();
        assert!(
            format!("{sig:?}") == "RsaBytes(<redacted>)",
            "signature Debug output is not redacted"
        );
    }
}
