//! The Game Freak text codes a user may type new, each with the parameter counts it takes. The
//! table is counted over the samples (`tests/real_gftext.rs`, numbers only); codes take no names.
//! A code outside it is kept where a line already holds it, but cannot be typed new.

use crate::gftext::PUA;
use crate::lms::Token;

/// (code, the parameter counts it takes), sorted by code.
pub const KNOWN: &[(u16, &[u8])] = &[
    (0x0100, &[1]),
    (0x0101, &[1]),
    (0x0102, &[1]),
    (0x0103, &[1]),
    (0x0104, &[1]),
    (0x0105, &[1]),
    (0x0106, &[1]),
    (0x0107, &[1]),
    (0x0108, &[1]),
    (0x0109, &[1]),
    (0x010A, &[1]),
    (0x010B, &[1]),
    (0x010C, &[1]),
    (0x010D, &[1]),
    (0x010E, &[1]),
    (0x0110, &[1]),
    (0x0112, &[1]),
    (0x0113, &[1]),
    (0x0114, &[1]),
    (0x011A, &[1]),
    (0x0122, &[1]),
    (0x0123, &[1]),
    (0x0124, &[1]),
    (0x0125, &[1]),
    (0x0127, &[1]),
    (0x012D, &[1]),
    (0x012E, &[1]),
    (0x0134, &[1]),
    (0x013E, &[1]),
    (0x0181, &[1]),
    (0x0184, &[1]),
    (0x0187, &[1]),
    (0x0188, &[1]),
    (0x0189, &[1]),
    (0x018A, &[1]),
    (0x018B, &[1]),
    (0x018C, &[1]),
    (0x018D, &[1]),
    (0x018E, &[1]),
    (0x018F, &[1]),
    (0x0190, &[1]),
    (0x0191, &[1]),
    (0x0192, &[1]),
    (0x0193, &[1]),
    (0x0194, &[1]),
    (0x0195, &[1]),
    (0x0196, &[1]),
    (0x0197, &[1]),
    (0x0198, &[1]),
    (0x0199, &[1]),
    (0x019A, &[1]),
    (0x019B, &[1]),
    (0x019C, &[1]),
    (0x019D, &[1]),
    (0x019E, &[1]),
    (0x019F, &[1]),
    (0x01A0, &[1]),
    (0x01A1, &[1]),
    (0x01A2, &[1]),
    (0x01A3, &[1]),
    (0x01A4, &[1]),
    (0x01A6, &[1]),
    (0x01A8, &[1]),
    (0x01A9, &[1]),
    (0x01AA, &[1]),
    (0x01AB, &[1]),
    (0x01AC, &[1]),
    (0x01AD, &[1]),
    (0x01AE, &[1]),
    (0x01AF, &[1]),
    (0x01B0, &[1]),
    (0x01B1, &[1]),
    (0x01B2, &[1]),
    (0x01B3, &[1]),
    (0x01B4, &[1]),
    (0x01B5, &[1]),
    (0x01B6, &[1]),
    (0x01B7, &[1]),
    (0x01B8, &[1]),
    (0x01B9, &[1]),
    (0x01BA, &[1]),
    (0x01BB, &[1]),
    (0x01BC, &[1]),
    (0x01BD, &[1]),
    (0x01BE, &[1]),
    (0x01BF, &[1]),
    (0x01C0, &[1]),
    (0x01C2, &[1]),
    (0x01C3, &[1]),
    (0x01C4, &[1]),
    (0x01C5, &[1]),
    (0x0200, &[1]),
    (0x0201, &[1]),
    (0x0202, &[1]),
    (0x0203, &[2]),
    (0x0204, &[2]),
    (0x0205, &[2]),
    (0x0206, &[2]),
    (0x0207, &[2]),
    (0x0208, &[2]),
    (0x0209, &[2]),
    (0x1000, &[0]),
    (0x1001, &[0]),
    (0x1002, &[0]),
    (0x1100, &[2, 3]),
    (0x1101, &[2]),
    (0x1102, &[3]),
    (0x1302, &[1]),
    (0x1303, &[1]),
    (0x1400, &[1]),
    (0x1401, &[1]),
    (0x1402, &[1]),
    (0x1403, &[1]),
    (0x1404, &[1]),
    (0x1406, &[1]),
    (0x1408, &[1]),
    (0x1500, &[1]),
    (0x1501, &[1]),
    (0x1502, &[1]),
    (0x1503, &[1]),
    (0x1504, &[1]),
    (0x1506, &[1]),
    (0x1508, &[1]),
    (0x1601, &[1]),
    (0x1602, &[1]),
    (0x1603, &[1]),
    (0x1604, &[1]),
    (0x1605, &[1]),
    (0x1606, &[1]),
    (0x1607, &[1]),
    (0x1700, &[1]),
    (0x1701, &[1]),
    (0x1702, &[1]),
    (0x1703, &[1]),
    (0x1704, &[1]),
    (0x1706, &[1]),
    (0x1708, &[1]),
    (0x1709, &[1]),
    (0x170A, &[1]),
    (0x1900, &[1]),
    (0xBD00, &[3]),
    (0xBD01, &[0]),
    (0xBD02, &[0]),
    (0xBD03, &[1]),
    (0xBD06, &[1]),
    (0xBDFF, &[1]),
    (0xBE00, &[0]),
    (0xBE01, &[0]),
    (0xBE02, &[1]),
    (0xBE04, &[0]),
    (0xBE05, &[1]),
    (0xFF00, &[1]),
];

/// The parameter counts `code` takes, if it is known.
pub fn arity(code: u16) -> Option<&'static [u8]> {
    KNOWN
        .binary_search_by_key(&code, |(c, _)| *c)
        .ok()
        .map(|k| KNOWN[k].1)
}

/// Whether the tokens `new` of an edited line may replace `old`: every code is known with a count
/// of parameters it takes, or is one the old line already holds with those very parameters; every
/// private-use character is one.
pub fn check_new(old: &[Token], new: &[Token]) -> Result<(), String> {
    for token in new {
        match token {
            Token::Gf { code, params } => match arity(*code) {
                Some(counts) if u8::try_from(params.len()).is_ok_and(|n| counts.contains(&n)) => {}
                Some(counts) => {
                    let counts: Vec<String> = counts.iter().map(u8::to_string).collect();
                    return Err(format!(
                        "{{gf:{code:04X}}} takes {} parameters, not {}",
                        counts.join(" or "),
                        params.len()
                    ));
                }
                None if old.contains(token) => {}
                None => {
                    return Err(format!(
                        "{{gf:{code:04X}}} is no known code; only codes the line already holds stay"
                    ));
                }
            },
            Token::Pua(u) if !PUA.contains(u) => {
                return Err(format!("U+{u:04X} is not a private-use character"));
            }
            Token::Tag { .. } | Token::End { .. } => {
                return Err("an MSBT tag has no place in Game Freak text".into());
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gf(code: u16, params: &[u16]) -> Token {
        Token::Gf {
            code,
            params: params.to_vec(),
        }
    }

    #[test]
    fn the_table_is_sorted_and_holds_the_survey_codes() {
        assert!(KNOWN.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(KNOWN.len(), 152);
        assert_eq!(KNOWN.iter().map(|(_, a)| a.len()).sum::<usize>(), 153);
        assert_eq!(arity(0x1100), Some(&[2u8, 3][..]));
        assert_eq!(arity(0xBE01), Some(&[0u8][..]));
        assert_eq!(arity(0xFF00), Some(&[1u8][..]));
    }

    #[test]
    fn typed_codes_are_checked_for_arity_and_kind() {
        // a count past 255 does not wrap round to a known one
        let many = Token::Gf {
            code: 0xBE01,
            params: vec![0; 256],
        };
        assert!(check_new(&[], &[many]).is_err());
        let none: &[Token] = &[];
        assert!(check_new(none, &[gf(0x1100, &[1, 2])]).is_ok());
        assert!(check_new(none, &[gf(0x1100, &[1, 2, 3])]).is_ok());
        let wrong = check_new(none, &[gf(0x1100, &[1])]).unwrap_err();
        assert!(wrong.contains("2 or 3"), "{wrong}");
        // an unknown code stays only where the line holds it already
        let unknown = gf(0x7777, &[5]);
        assert!(check_new(none, std::slice::from_ref(&unknown)).is_err());
        assert!(
            check_new(
                std::slice::from_ref(&unknown),
                std::slice::from_ref(&unknown)
            )
            .is_ok()
        );
        assert!(check_new(none, &[Token::Pua(0x0041)]).is_err());
        assert!(check_new(none, &[Token::Pua(0xE07F)]).is_ok());
    }
}
