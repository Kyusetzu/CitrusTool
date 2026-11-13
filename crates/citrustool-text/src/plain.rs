//! Plain text files: loose `.txt` files and LZ11-packed XML. Their encoding and line ends stay as
//! they are: UTF-8 when the bytes are that, else Shift_JIS, as the games\' own text files are.

use crate::TextError;

/// How a plain file is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    ShiftJis,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::ShiftJis => "Shift_JIS",
        }
    }
}

/// The text of the bytes, and how they were stored. Bytes that are neither are refused.
pub fn decode(bytes: &[u8]) -> Result<(String, Encoding), TextError> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok((text.to_string(), Encoding::Utf8));
    }
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|t| (t.into_owned(), Encoding::ShiftJis))
        .ok_or_else(|| TextError::format("plain text", "neither UTF-8 nor Shift_JIS"))
}

/// The bytes of `text` in `encoding`; a character it cannot hold is refused.
pub fn encode(text: &str, encoding: Encoding) -> Result<Vec<u8>, TextError> {
    match encoding {
        Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
        Encoding::ShiftJis => {
            let (bytes, _, unmappable) = encoding_rs::SHIFT_JIS.encode(text);
            if unmappable {
                let c = text
                    .chars()
                    .find(|c| {
                        let mut buf = [0u8; 4];
                        encoding_rs::SHIFT_JIS.encode(c.encode_utf8(&mut buf)).2
                    })
                    .unwrap_or(' ');
                return Err(TextError::format(
                    "plain text",
                    format!("{c} has no place in Shift_JIS"),
                ));
            }
            Ok(bytes.into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_stays_utf8_and_shift_jis_stays_shift_jis() {
        let (t, e) = decode(b"// a\r\nb").unwrap();
        assert_eq!((t.as_str(), e), ("// a\r\nb", Encoding::Utf8));
        let sjis = encoding_rs::SHIFT_JIS
            .encode("// \u{76ee}\r\n1")
            .0
            .into_owned();
        let (t, e) = decode(&sjis).unwrap();
        assert_eq!(e, Encoding::ShiftJis);
        assert_eq!(encode(&t, e).unwrap(), sjis);
    }

    #[test]
    fn what_shift_jis_cannot_hold_is_refused() {
        let why = encode("\u{1F600}", Encoding::ShiftJis)
            .unwrap_err()
            .to_string();
        assert!(why.contains("Shift_JIS"), "{why}");
        assert!(decode(&[0xFF, 0xFF, 0x80]).is_err());
    }
}
