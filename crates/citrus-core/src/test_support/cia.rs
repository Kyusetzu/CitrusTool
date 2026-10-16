//! Builders for synthetic CIA parts: certificates, tickets and TMDs.

use sha2::{Digest, Sha256};

use crate::formats::tmd::ContentChunk;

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
