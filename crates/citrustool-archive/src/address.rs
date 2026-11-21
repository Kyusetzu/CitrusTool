//! Addresses of files inside a GARC, joined with `::` like text's archive paths:
//! `0000/romfs/a/0/8/0::0012` is entry 12, `…::0012.1` its second sub-file, `…::0012::3` member 3
//! of the pack in it. Entries are written with at least four digits; sub-file 0 is left out.

/// A sub-file of a GARC entry, or a member of the pack inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// The GARC's path (as the project names it).
    pub file: String,
    pub entry: usize,
    pub sub: usize,
    pub member: Option<usize>,
}

const JOIN: &str = "::";

fn number(s: &str) -> Option<usize> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// The address `address` names, or `None` when it is not one.
pub fn parse(address: &str) -> Option<Address> {
    let mut parts = address.split(JOIN);
    let file = parts.next().filter(|f| !f.is_empty())?;
    let part = parts.next()?;
    let (entry, sub) = match part.split_once('.') {
        Some((e, s)) => (number(e)?, number(s)?),
        None => (number(part)?, 0),
    };
    let member = match parts.next() {
        Some(m) => Some(number(m)?),
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Address {
        file: file.to_string(),
        entry,
        sub,
        member,
    })
}

/// The canonical text of `a`.
pub fn format(a: &Address) -> String {
    let mut out = format!("{}{JOIN}{:04}", a.file, a.entry);
    if a.sub != 0 {
        out.push_str(&format!(".{}", a.sub));
    }
    if let Some(m) = a.member {
        out.push_str(&format!("{JOIN}{m}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(entry: usize, sub: usize, member: Option<usize>) -> Address {
        Address {
            file: "0000/romfs/a/0/8/0".into(),
            entry,
            sub,
            member,
        }
    }

    #[test]
    fn address_parse_format() {
        for (text, a) in [
            ("0000/romfs/a/0/8/0::0012", at(12, 0, None)),
            ("0000/romfs/a/0/8/0::0012.1", at(12, 1, None)),
            ("0000/romfs/a/0/8/0::0012::3", at(12, 0, Some(3))),
            ("0000/romfs/a/0/8/0::0012.2::0", at(12, 2, Some(0))),
            ("0000/romfs/a/0/8/0::65535", at(65535, 0, None)),
        ] {
            assert_eq!(parse(text), Some(a.clone()), "{text}");
            assert_eq!(format(&a), text);
            assert_eq!(parse(&format(&a)), Some(a));
        }
        // other spellings of the same address
        assert_eq!(parse("0000/romfs/a/0/8/0::12"), Some(at(12, 0, None)));
        assert_eq!(parse("0000/romfs/a/0/8/0::0012.0"), Some(at(12, 0, None)));
        for bad in [
            "",
            "file",
            "::0001",
            "file::",
            "file::x1",
            "file::1.",
            "file::1::",
            "file::1::2::3",
            "file::-1",
            "file::1.+2",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
