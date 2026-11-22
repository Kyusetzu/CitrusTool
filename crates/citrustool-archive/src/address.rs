//! Addresses of files inside containers: the top file's path followed by one `::<segment>` per
//! container level, up to [`MAX_DEPTH`](crate::container::MAX_DEPTH) levels. What a segment means
//! depends on the container found at that level: a GARC entry (`0012`, `0012.1` for its second
//! sub-file), a pack member (`3`) or a DARC member's path (`message/b.msbt`).
//! `0000/romfs/a/0/8/0::0012::3` is member 3 of the pack in entry 12 of that GARC.
//!
//! The text of today's addresses is unchanged: [`split`] and [`join`] give it back as it was.
//! [`Address`], [`parse`] and [`format`] are the older two-level GARC view, kept for its callers.

/// An address split into its top file and one segment per container level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    /// The top file's path (as the project names it).
    pub file: String,
    /// One member per level, outermost first; empty for the top file itself.
    pub segments: Vec<String>,
}

/// What joins the levels of an address.
pub const JOIN: &str = "::";

/// `address` split at every `::`, or `None` when the file or a segment is empty.
pub fn split(address: &str) -> Option<Path> {
    let mut parts = address.split(JOIN);
    let file = parts.next().filter(|f| !f.is_empty())?;
    let segments: Vec<String> = parts.map(str::to_string).collect();
    if segments.iter().any(String::is_empty) {
        return None;
    }
    Some(Path {
        file: file.to_string(),
        segments,
    })
}

/// The text of `p`: what [`split`] read it from.
pub fn join(p: &Path) -> String {
    let mut out = p.file.clone();
    for s in &p.segments {
        out.push_str(JOIN);
        out.push_str(s);
    }
    out
}

/// The top file of `address`: everything before the first `::` (all of it when there is none).
pub fn top(address: &str) -> &str {
    address.split_once(JOIN).map_or(address, |(file, _)| file)
}

/// The address of the container holding `address`: everything before the last `::`, or `None`
/// for a top file.
pub fn parent(address: &str) -> Option<&str> {
    address.rsplit_once(JOIN).map(|(up, _)| up)
}

/// The segment of sub-file `sub` of GARC entry `entry`: at least four digits, sub-file 0 left out.
pub fn garc_segment(entry: usize, sub: usize) -> String {
    if sub == 0 {
        format!("{entry:04}")
    } else {
        format!("{entry:04}.{sub}")
    }
}

/// The entry and sub-file a GARC segment names (`12`, `0012`, `0012.0` and `0012.1` all read).
pub fn garc_entry(segment: &str) -> Option<(usize, usize)> {
    match segment.split_once('.') {
        Some((e, s)) => Some((number(e)?, number(s)?)),
        None => Some((number(segment)?, 0)),
    }
}

/// The index a numbered segment names (digits only).
pub fn number(s: &str) -> Option<usize> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A sub-file of a GARC entry, or a member of the pack inside it: the older two-level view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// The GARC's path (as the project names it).
    pub file: String,
    pub entry: usize,
    pub sub: usize,
    pub member: Option<usize>,
}

/// The address `address` names, or `None` when it is not one.
pub fn parse(address: &str) -> Option<Address> {
    let p = split(address)?;
    if p.segments.len() > 2 {
        return None;
    }
    let (entry, sub) = garc_entry(p.segments.first()?)?;
    let member = match p.segments.get(1) {
        Some(m) => Some(number(m)?),
        None => None,
    };
    Some(Address {
        file: p.file,
        entry,
        sub,
        member,
    })
}

/// The canonical text of `a`.
pub fn format(a: &Address) -> String {
    let mut out = format!("{}{JOIN}{}", a.file, garc_segment(a.entry, a.sub));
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

    #[test]
    fn split_and_join_keep_the_text() {
        for text in [
            "0000/romfs/a/0/8/0::0012",
            "0000/romfs/a/0/8/0::0012.1::3::0",
            "0000/romfs/a_LZ.bin.en::message/b.msbt",
            "0000/romfs/a.arc",
        ] {
            let p = split(text).unwrap();
            assert_eq!(join(&p), text);
        }
        let p = split("f::0012::a/b.msbt::7").unwrap();
        assert_eq!(p.file, "f");
        assert_eq!(p.segments, ["0012", "a/b.msbt", "7"]);
        for bad in ["", "::x", "f::", "f::::x", "f::x::"] {
            assert_eq!(split(bad), None, "{bad}");
        }
        assert_eq!(top("f::1::2"), "f");
        assert_eq!(top("f"), "f");
        assert_eq!(parent("f::1::2"), Some("f::1"));
        assert_eq!(parent("f::1"), Some("f"));
        assert_eq!(parent("f"), None);
        assert_eq!(garc_entry("0012.1"), Some((12, 1)));
        assert_eq!(garc_segment(12, 1), "0012.1");
        assert_eq!(garc_segment(65535, 0), "65535");
    }
}
