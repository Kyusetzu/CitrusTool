//! Plain text files: loose `.txt` files and LZ11-packed XML; parameter tables ([`crate::table`]) as CSV. Their encoding and line ends stay as
//! they are: UTF-8 when the bytes are that, else Shift_JIS, as the games\' own text files are.

use crate::TextError;

/// How a plain file is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    ShiftJis,
    /// No text file: a parameter table, its text is CSV.
    Table,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::ShiftJis => "Shift_JIS",
            Encoding::Table => "a table, as CSV",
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
        // a table's bytes need the table: [`encode_keeping`]
        Encoding::Utf8 | Encoding::Table => Ok(text.as_bytes().to_vec()),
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

/// The bytes of `text`, the lines that did not change keeping the bytes they had: two codes can stand
/// for one character in Shift_JIS, and a line untouched must not move to the other.
pub fn encode_keeping(
    text: &str,
    encoding: Encoding,
    old_text: &str,
    old_bytes: &[u8],
) -> Result<Vec<u8>, TextError> {
    if encoding == Encoding::Table {
        return crate::table::from_csv(old_bytes, text);
    }
    let old_lines: Vec<&str> = old_text.split('\n').collect();
    let old_raw: Vec<&[u8]> = old_bytes.split(|&b| b == b'\n').collect();
    let mut out = Vec::with_capacity(old_bytes.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(b'\n');
        }
        match (old_lines.get(i), old_raw.get(i)) {
            (Some(old), Some(raw)) if *old == line && old_lines.len() == old_raw.len() => {
                out.extend_from_slice(raw);
            }
            _ => out.extend(encode(line, encoding)?),
        }
    }
    Ok(out)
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
