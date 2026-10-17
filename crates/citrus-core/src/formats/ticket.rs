//! Tickets: the title key and the title they unlock.
//!
//! The parser never reads the personal fields: the ticket ID (0x1D0), the console ID (0x1D8)
//! and the eShop account ID (0x21C).

use super::{
    FormatError, ascii_field, header_bytes, read_array16, read_u16_be, read_u32_be, read_u64_be,
};
use crate::keys::{AesKey, COMMON_KEY_COUNT};

const MIN_LEN: usize = 0x2A4;
const RSA2048_SHA256: u32 = 0x10004;

/// The ticket fields CitrusTool uses. `Debug` never shows the title key.
#[derive(Debug, Clone)]
pub struct Ticket {
    pub issuer: String,
    pub title_id: u64,
    pub ticket_version: u16,
    pub license_type: u8,
    pub common_key_index: u8,
    /// The title key, still encrypted with the common key of `common_key_index`.
    pub encrypted_title_key: AesKey,
}

impl Ticket {
    pub fn parse(bytes: &[u8]) -> Result<Ticket, FormatError> {
        let ticket = header_bytes(bytes, MIN_LEN, "ticket")?;
        if read_u32_be(ticket, 0x000) != RSA2048_SHA256 {
            return Err(FormatError::Unsupported {
                what: "ticket signature type",
            });
        }
        if ticket[0x1BC] != 1 {
            return Err(FormatError::BadValue {
                what: "ticket format version",
            });
        }
        let common_key_index = ticket[0x1F1];
        if common_key_index >= COMMON_KEY_COUNT {
            return Err(FormatError::BadValue {
                what: "ticket common key index",
            });
        }
        Ok(Ticket {
            issuer: ascii_field(&ticket[0x140..0x180]),
            title_id: read_u64_be(ticket, 0x1DC),
            ticket_version: read_u16_be(ticket, 0x1E6),
            license_type: ticket[0x1F0],
            common_key_index,
            encrypted_title_key: AesKey::from_bytes(read_array16(ticket, 0x1BF)),
        })
    }
}

/// A 0x350-byte ticket for `title_id` as makerom lays it out (`tik.c`), for a CIA whose contents
/// are not encrypted: RSA-2048 signature type with a zero signature (it never verifies), issuer
/// `Root-CA00000003-XS0000000c`, format version 1, a zero title key, ticket and console ID 0,
/// common key index 0, and a v1 content index enabling exactly `contents` (bit i of byte i / 8,
/// least significant first, as in retail tickets).
pub fn build_ticket(title_id: u64, title_version: u16, contents: &[u16]) -> Vec<u8> {
    let mut ticket = vec![0u8; 0x350];
    let mut put = |at: usize, bytes: &[u8]| ticket[at..at + bytes.len()].copy_from_slice(bytes);
    put(0x000, &0x0001_0004u32.to_be_bytes());
    put(0x140, b"Root-CA00000003-XS0000000c");
    put(0x1BC, &[1]);
    put(0x1DC, &title_id.to_be_bytes());
    put(0x1E6, &title_version.to_be_bytes());
    // v1 content index: header, one section header, one record covering 1024 contents
    put(0x2A4, &1u16.to_be_bytes());
    put(0x2A6, &0x14u16.to_be_bytes());
    put(0x2A8, &0xACu32.to_be_bytes());
    put(0x2AC, &0x14u32.to_be_bytes());
    put(0x2B0, &1u16.to_be_bytes());
    put(0x2B2, &0x14u16.to_be_bytes());
    put(0x2B8, &0x28u32.to_be_bytes());
    put(0x2BC, &1u32.to_be_bytes());
    put(0x2C0, &0x84u32.to_be_bytes());
    put(0x2C4, &0x84u32.to_be_bytes());
    put(0x2C8, &3u16.to_be_bytes());
    for &index in contents {
        let index = usize::from(index);
        if index < 0x80 * 8 {
            ticket[0x2D0 + index / 8] |= 1 << (index % 8);
        }
    }
    ticket
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ticket_parses_back() {
        let bytes = super::build_ticket(0x0004_0000_0005_5E00, 0x0830, &[0, 1]);
        assert_eq!(bytes.len(), 0x350);
        let ticket = Ticket::parse(&bytes).unwrap();
        assert_eq!(ticket.issuer, "Root-CA00000003-XS0000000c");
        assert_eq!(ticket.title_id, 0x0004_0000_0005_5E00);
        assert_eq!(ticket.ticket_version, 0x0830);
        assert_eq!(ticket.common_key_index, 0);
        // content index bitmap: contents 0 and 1, as in a retail ticket
        assert_eq!(bytes[0x2D0], 0x03);
        assert!(bytes[0x2D1..0x350].iter().all(|&b| b == 0));
    }
    use crate::formats::FormatError;
    use crate::test_support::cia::{TicketSpec, build_ticket};

    fn spec() -> TicketSpec {
        TicketSpec {
            title_id: 0x0004_0000_00AB_C000,
            ticket_version: 0x0830,
            common_key_index: 1,
            encrypted_title_key: [0x3C; 16],
            ticket_id: 0x1122_3344_5566_7788,
            device_id: 0xA1B2_C3D4,
            account_id: 0x0BAD_F00D,
        }
    }

    #[test]
    fn parses_the_ticket_fields() {
        let ticket = Ticket::parse(&build_ticket(&spec())).unwrap();
        assert_eq!(ticket.issuer, "Root-CA00000003-XS0000000c");
        assert_eq!(
            (
                ticket.title_id,
                ticket.ticket_version,
                ticket.license_type,
                ticket.common_key_index
            ),
            (0x0004_0000_00AB_C000, 0x0830, 0, 1)
        );
        assert!(
            *ticket.encrypted_title_key.as_bytes() == [0x3C; 16],
            "encrypted title key differs"
        );
    }

    #[test]
    fn ticket_debug_shows_no_title_key_or_personal_ids() {
        let debug = format!("{:?}", Ticket::parse(&build_ticket(&spec())).unwrap()).to_lowercase();
        for secret in [
            "3c3c3c",
            "60, 60, 60",
            "1122334455667788",
            "1234605616436508552",
            "a1b2c3d4",
            "2712847316",
            "badf00d",
            "195948557",
        ] {
            assert!(
                !debug.contains(secret),
                "ticket Debug output shows a secret value"
            );
        }
    }

    #[test]
    fn unsupported_signature_and_bad_key_index_are_errors() {
        let mut ticket = build_ticket(&spec());
        ticket[0x1F1] = 6;
        assert_eq!(
            Ticket::parse(&ticket).unwrap_err(),
            FormatError::BadValue {
                what: "ticket common key index"
            }
        );
        ticket[0x1F1] = 0;
        ticket[3] = 0x03;
        assert_eq!(
            Ticket::parse(&ticket).unwrap_err(),
            FormatError::Unsupported {
                what: "ticket signature type"
            }
        );
    }
}
