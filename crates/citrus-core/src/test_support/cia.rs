//! Builders for synthetic CIA parts: certificates, tickets and TMDs.

use sha2::{Digest, Sha256};

use crate::crypto::aes_cbc_encrypt;
use crate::formats::tmd::ContentChunk;
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};
use crate::test_support::ncch::{NcchSpec, build_ncch_spec};

const RSA2048_SHA256: u32 = 0x10004;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// Length of the signature block (type, signature, padding, issuer) for `signature_type`.
fn signature_block_len(signature_type: u32) -> usize {
    match signature_type {
        0x10000 | 0x10003 => 0x280,
        0x10001 | 0x10004 => 0x180,
        _ => 0xC0,
    }
}

/// A certificate with a zero signature; an RSA key has modulus bytes 0xA5 and exponent 65537.
pub fn build_cert(signature_type: u32, issuer: &str, key_type: u32, subject: &str) -> Vec<u8> {
    let block = signature_block_len(signature_type);
    let key_len = match key_type {
        0 => 0x238,
        1 => 0x138,
        _ => 0x78,
    };
    let mut cert = vec![0u8; block + 0x48 + key_len];
    put(&mut cert, 0, &signature_type.to_be_bytes());
    put(&mut cert, block - 0x40, issuer.as_bytes());
    put(&mut cert, block, &key_type.to_be_bytes());
    put(&mut cert, block + 4, subject.as_bytes());
    let modulus_len = match key_type {
        0 => 0x200,
        1 => 0x100,
        _ => 0,
    };
    if modulus_len > 0 {
        cert[block + 0x48..block + 0x48 + modulus_len].fill(0xA5);
        put(
            &mut cert,
            block + 0x48 + modulus_len,
            &0x0001_0001u32.to_be_bytes(),
        );
    }
    cert
}

/// Signs `message` with the test key into the RSA-2048 signature slot (offset 4) of `object`.
fn sign_with_test_key(object: &mut [u8], message_range: std::ops::Range<usize>) {
    let (modulus, private) = crate::test_support::rsa::test_rsa_key();
    let signature =
        crate::crypto::rsa_pkcs1_sha256_sign(&object[message_range], &modulus, &private)
            .expect("valid test key");
    object[4..0x104].copy_from_slice(signature.as_bytes());
}

/// The retail-shaped chain with the test key as the modulus of all three certificates. XS and CP
/// are signed by the "CA" (the test key); the CA's own Root signature stays zero.
pub fn build_signed_cert_chain() -> Vec<u8> {
    let (modulus, _) = crate::test_support::rsa::test_rsa_key();
    let with_key = |signature_type, issuer, subject| {
        let mut cert = build_cert(signature_type, issuer, 1, subject);
        let block = signature_block_len(signature_type);
        cert[block + 0x48..block + 0x48 + 0x100].copy_from_slice(&modulus);
        if signature_type == RSA2048_SHA256 {
            let len = cert.len();
            sign_with_test_key(&mut cert, block - 0x40..len);
        }
        cert
    };
    let mut chain = with_key(0x10003, "Root", "CA00000003");
    chain.extend(with_key(RSA2048_SHA256, "Root-CA00000003", "XS0000000c"));
    chain.extend(with_key(RSA2048_SHA256, "Root-CA00000003", "CP0000000b"));
    chain
}

/// The retail-shaped chain: CA00000003 (0x400), XS0000000c and CP0000000b (0x300 each).
pub fn build_cert_chain() -> Vec<u8> {
    let mut chain = build_cert(0x10003, "Root", 1, "CA00000003");
    chain.extend(build_cert(
        RSA2048_SHA256,
        "Root-CA00000003",
        1,
        "XS0000000c",
    ));
    chain.extend(build_cert(
        RSA2048_SHA256,
        "Root-CA00000003",
        1,
        "CP0000000b",
    ));
    chain
}

/// The fields of a synthetic ticket, including the personal ones parsers must never read.
#[derive(Debug, Clone)]
pub struct TicketSpec {
    pub title_id: u64,
    pub ticket_version: u16,
    pub common_key_index: u8,
    pub encrypted_title_key: [u8; 16],
    pub ticket_id: u64,
    pub device_id: u32,
    pub account_id: u32,
}

/// A 0x350-byte ticket with a v1 content-index section that enables every content.
pub fn build_ticket(spec: &TicketSpec) -> Vec<u8> {
    let mut ticket = vec![0u8; 0x350];
    put(&mut ticket, 0x000, &RSA2048_SHA256.to_be_bytes());
    put(&mut ticket, 0x140, b"Root-CA00000003-XS0000000c");
    ticket[0x1BC] = 1;
    put(&mut ticket, 0x1BF, &spec.encrypted_title_key);
    put(&mut ticket, 0x1D0, &spec.ticket_id.to_be_bytes());
    put(&mut ticket, 0x1D8, &spec.device_id.to_be_bytes());
    put(&mut ticket, 0x1DC, &spec.title_id.to_be_bytes());
    put(&mut ticket, 0x1E6, &spec.ticket_version.to_be_bytes());
    ticket[0x1F1] = spec.common_key_index;
    put(&mut ticket, 0x21C, &spec.account_id.to_le_bytes());
    // v1 header, one section header, one content-index record
    put(&mut ticket, 0x2A4, &1u16.to_be_bytes());
    put(&mut ticket, 0x2A6, &0x14u16.to_be_bytes());
    put(&mut ticket, 0x2A8, &0xACu32.to_be_bytes());
    put(&mut ticket, 0x2AC, &0x14u32.to_be_bytes());
    put(&mut ticket, 0x2B0, &1u16.to_be_bytes());
    put(&mut ticket, 0x2B2, &0x14u16.to_be_bytes());
    put(&mut ticket, 0x2B8, &0x28u32.to_be_bytes());
    put(&mut ticket, 0x2BC, &1u32.to_be_bytes());
    put(&mut ticket, 0x2C0, &0x84u32.to_be_bytes());
    put(&mut ticket, 0x2C4, &0x84u32.to_be_bytes());
    put(&mut ticket, 0x2C8, &3u16.to_be_bytes());
    ticket[0x2D0..0x350].fill(0xFF);
    ticket
}

/// A TMD whose single content info record covers every chunk; all hashes are computed.
pub fn build_tmd(
    title_id: u64,
    title_version: u16,
    save_data_size: u32,
    chunks: &[ContentChunk],
) -> Vec<u8> {
    let mut tmd = vec![0u8; 0xB04 + 0x30 * chunks.len()];
    put(&mut tmd, 0x000, &RSA2048_SHA256.to_be_bytes());
    put(&mut tmd, 0x140, b"Root-CA00000003-CP0000000b");
    tmd[0x180] = 1;
    put(&mut tmd, 0x18C, &title_id.to_be_bytes());
    put(&mut tmd, 0x194, &0x40u32.to_be_bytes());
    put(&mut tmd, 0x19A, &save_data_size.to_le_bytes());
    put(&mut tmd, 0x1DC, &title_version.to_be_bytes());
    put(&mut tmd, 0x1DE, &(chunks.len() as u16).to_be_bytes());
    for (i, chunk) in chunks.iter().enumerate() {
        let at = 0xB04 + 0x30 * i;
        put(&mut tmd, at, &chunk.id.to_be_bytes());
        put(&mut tmd, at + 4, &chunk.index.to_be_bytes());
        put(&mut tmd, at + 6, &chunk.content_type.to_be_bytes());
        put(&mut tmd, at + 8, &chunk.size.to_be_bytes());
        put(&mut tmd, at + 0x10, &chunk.hash);
    }
    put(&mut tmd, 0x206, &(chunks.len() as u16).to_be_bytes());
    let records = Sha256::digest(&tmd[0xB04..]);
    put(&mut tmd, 0x208, &records);
    let infos = Sha256::digest(&tmd[0x204..0xB04]);
    put(&mut tmd, 0x1E4, &infos);
    tmd
}

/// A 0x2020-byte CIA header with the given section sizes; `included` sets the content index bits.
pub fn build_cia_header(
    cert: u32,
    ticket: u32,
    tmd: u32,
    meta: u32,
    content: u64,
    included: &[u16],
) -> Vec<u8> {
    let mut header = vec![0u8; 0x2020];
    put(&mut header, 0x00, &0x2020u32.to_le_bytes());
    put(&mut header, 0x08, &cert.to_le_bytes());
    put(&mut header, 0x0C, &ticket.to_le_bytes());
    put(&mut header, 0x10, &tmd.to_le_bytes());
    put(&mut header, 0x14, &meta.to_le_bytes());
    put(&mut header, 0x18, &content.to_le_bytes());
    for &index in included {
        header[0x20 + usize::from(index) / 8] |= 0x80 >> (index % 8);
    }
    header
}

/// A CIA meta section: dependencies, core version and, with `icon`, a 0x36C0-byte SMDH.
pub fn build_meta(dependencies: &[u64], core_version: u32, icon: bool) -> Vec<u8> {
    let mut meta = vec![0u8; if icon { 0x400 + 0x36C0 } else { 0x400 }];
    for (i, dependency) in dependencies.iter().enumerate() {
        put(&mut meta, 8 * i, &dependency.to_le_bytes());
    }
    put(&mut meta, 0x300, &core_version.to_le_bytes());
    if icon {
        put(&mut meta, 0x400, b"SMDH");
    }
    meta
}

/// One content of a synthetic CIA.
#[derive(Debug, Clone)]
pub struct CiaContentSpec {
    pub index: u16,
    pub id: u32,
    pub data: Vec<u8>,
    pub encrypted: bool,
    /// The TMD's encrypted bit when it differs from `encrypted` (a tool decrypted the data but
    /// left the bit set).
    pub tmd_encrypted_flag: Option<bool>,
}

/// Everything a synthetic CIA is built from. `ticket.encrypted_title_key` is ignored:
/// [`build_cia`] encrypts `title_key` with the common key.
#[derive(Debug, Clone)]
pub struct CiaSpec {
    pub ticket: TicketSpec,
    pub title_key: [u8; 16],
    pub title_version: u16,
    pub save_data_size: u32,
    pub contents: Vec<CiaContentSpec>,
    pub included: Vec<u16>,
    pub meta: Option<Vec<u8>>,
    /// Sign the chain, ticket and TMD with the test key (see [`build_signed_cert_chain`]).
    pub sign: bool,
    /// Certificates appended to the chain (for signer-lookup tests).
    pub extra_certs: Vec<u8>,
}

impl CiaSpec {
    /// Two encrypted contents: a 7.x CXI at index 0 (ID 2) and a manual CFA at index 1 (ID 1).
    pub fn sample(keys: &KeySet) -> CiaSpec {
        CiaSpec {
            ticket: TicketSpec {
                title_id: 0x0004_0000_00AB_C000,
                ticket_version: 0x0830,
                common_key_index: 0,
                encrypted_title_key: [0; 16],
                ticket_id: 0x1122_3344_5566_7788,
                device_id: 0xA1B2_C3D4,
                account_id: 0x0BAD_F00D,
            },
            title_key: [0x7E; 16],
            title_version: 0x0830,
            save_data_size: 0x40_0000,
            contents: vec![
                CiaContentSpec {
                    index: 0,
                    id: 2,
                    data: build_ncch_spec(&NcchSpec::sample_cxi(), keys),
                    encrypted: true,
                    tmd_encrypted_flag: None,
                },
                CiaContentSpec {
                    index: 1,
                    id: 1,
                    data: build_ncch_spec(&NcchSpec::sample_cfa(), keys),
                    encrypted: true,
                    tmd_encrypted_flag: None,
                },
            ],
            included: vec![0, 1],
            meta: Some(build_meta(&[0x0004_0130_0000_2402], 2, true)),
            sign: false,
            extra_certs: Vec::new(),
        }
    }
}

impl CiaSpec {
    /// [`CiaSpec::sample`] with real RomFS images in both contents; `compressed` as in
    /// [`NcchSpec::sample_cxi_with_romfs`].
    pub fn sample_with_romfs(keys: &KeySet, compressed: bool) -> CiaSpec {
        let mut spec = CiaSpec::sample(keys);
        spec.contents[0].data = build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(compressed), keys);
        spec.contents[1].data = build_ncch_spec(&NcchSpec::sample_cfa_with_romfs(), keys);
        spec
    }
}

fn common_normal_key(keys: &KeySet, index: u8) -> AesKey {
    let x = keys
        .get(KeyName::Slot {
            slot: 0x3D,
            kind: KeyKind::X,
        })
        .expect("the builder needs slot0x3DKeyX");
    let y = keys
        .get(KeyName::CommonY { index })
        .expect("the builder needs the common KeyY");
    scramble(x, y)
}

fn pad_to(file: &mut Vec<u8>, align: usize) {
    let len = file.len().next_multiple_of(align);
    file.resize(len, 0);
}

/// Builds the CIA described by `spec`; see the M2a plan, Task 10.
pub fn build_cia(spec: &CiaSpec, keys: &KeySet) -> Vec<u8> {
    let mut title_key_iv = [0u8; 16];
    title_key_iv[..8].copy_from_slice(&spec.ticket.title_id.to_be_bytes());
    let mut encrypted_title_key = spec.title_key;
    aes_cbc_encrypt(
        &common_normal_key(keys, spec.ticket.common_key_index),
        &title_key_iv,
        &mut encrypted_title_key,
    )
    .expect("one block");
    let mut ticket = build_ticket(&TicketSpec {
        encrypted_title_key,
        ..spec.ticket.clone()
    });
    let chunks: Vec<ContentChunk> = spec
        .contents
        .iter()
        .map(|content| ContentChunk {
            id: content.id,
            index: content.index,
            content_type: u16::from(content.tmd_encrypted_flag.unwrap_or(content.encrypted)),
            size: content.data.len() as u64,
            hash: Sha256::digest(&content.data).into(),
        })
        .collect();
    let mut tmd = build_tmd(
        spec.ticket.title_id,
        spec.title_version,
        spec.save_data_size,
        &chunks,
    );
    if spec.sign {
        let len = ticket.len();
        sign_with_test_key(&mut ticket, 0x140..len);
        sign_with_test_key(&mut tmd, 0x140..0x204);
    }
    let title_key = AesKey::from_bytes(spec.title_key);
    let mut content_section = Vec::new();
    let mut sum = 0usize;
    for content in spec
        .contents
        .iter()
        .filter(|c| spec.included.contains(&c.index))
    {
        content_section.resize(sum.next_multiple_of(16), 0);
        let mut data = content.data.clone();
        if content.encrypted {
            let mut iv = [0u8; 16];
            iv[..2].copy_from_slice(&content.index.to_be_bytes());
            aes_cbc_encrypt(&title_key, &iv, &mut data).expect("contents are whole blocks");
        }
        content_section.extend_from_slice(&data);
        sum += data.len();
    }
    let mut certs = if spec.sign {
        build_signed_cert_chain()
    } else {
        build_cert_chain()
    };
    certs.extend_from_slice(&spec.extra_certs);
    let meta = spec.meta.clone().unwrap_or_default();
    let mut cia = build_cia_header(
        certs.len() as u32,
        ticket.len() as u32,
        tmd.len() as u32,
        meta.len() as u32,
        content_section.len() as u64,
        &spec.included,
    );
    for section in [&certs, &ticket, &tmd, &content_section, &meta] {
        if !section.is_empty() {
            pad_to(&mut cia, 64);
            cia.extend_from_slice(section);
        }
    }
    cia
}
