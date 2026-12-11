use super::*;

/// One synthetic line: its plain words as stored (terminator and trailing zero words included),
/// its extra field and its pad bytes (`None`: zero pad).
pub(crate) struct Line {
    pub words: Vec<u16>,
    pub extra: u16,
    pub pad: Option<[u8; 2]>,
}

pub(crate) fn line(words: &[u16]) -> Line {
    Line {
        words: words.to_vec(),
        extra: 0,
        pad: None,
    }
}

fn text(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A Game Freak text file of `lines`, encrypted with the key.
pub(crate) fn build(lines: &[Line]) -> Vec<u8> {
    let start = 4 + 8 * lines.len();
    let mut table = Vec::new();
    let mut data = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let offset = start + data.len();
        let mut w = l.words.clone();
        crypt(&mut w, i);
        table.extend_from_slice(&(offset as u32).to_le_bytes());
        table.extend_from_slice(&(w.len() as u16).to_le_bytes());
        table.extend_from_slice(&l.extra.to_le_bytes());
        data.extend(w.iter().flat_map(|x| x.to_le_bytes()));
        if data.len() % 4 != 0 {
            data.extend_from_slice(&l.pad.unwrap_or([0, 0]));
        }
    }
    let length = (start + data.len()) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(lines.len() as u16).to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0x10u32.to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend(table);
    out.extend(data);
    out
}

/// Three lines: text with a command and a private-use character (odd length, non-zero pad, a
/// trailing zero word, an extra field); a line ending in its command with no terminator; plain
/// text with a non-zero pad.
pub(crate) fn sample() -> Vec<u8> {
    let mut first = text("Hi ");
    first.extend([0x0010, 3, 0x0100, 7, 9]);
    first.extend([0xE07F]);
    first.extend(text("!"));
    first.extend([0, 0, 0]);
    let mut third = text("abc");
    third.push(0);
    build(&[
        Line {
            words: first,
            extra: 0x00D8,
            pad: Some([0x12, 0x34]),
        },
        line(&[0x0010, 1, 0xBE01]),
        Line {
            words: third,
            extra: 0,
            pad: Some([0xAB, 0xCD]),
        },
    ])
}

fn words(f: &GfFile, i: usize) -> &[Token] {
    f.messages[i].tokens()
}

#[test]
fn an_unchanged_file_is_byte_identical() {
    let bytes = sample();
    let file = GfFile::parse(&bytes).unwrap();
    assert_eq!(file.to_bytes().unwrap(), bytes);
    assert_eq!(file.extras, vec![0x00D8, 0, 0]);
}

#[test]
fn the_key_runs_per_word_and_per_line() {
    let bytes = build(&[line(&[0x41, 0x42, 0]), line(&[0x43, 0])]);
    let at = |k: usize| u16::from_le_bytes([bytes[k], bytes[k + 1]]);
    // line 0 starts at section offset 4 + 16 = 20, so file offset 0x24
    assert_eq!(at(0x24), 0x41 ^ 0x7C89);
    assert_eq!(at(0x26), 0x42 ^ 0x7C89u16.rotate_left(3));
    // line 1 starts after line 0's 6 bytes and 2 pad bytes
    assert_eq!(at(0x2C), 0x43 ^ 0x7C89u16.wrapping_add(0x2983));
}

#[test]
fn commands_and_pua_read_as_tokens() {
    let file = GfFile::parse(&sample()).unwrap();
    assert_eq!(
        words(&file, 0),
        [
            Token::Text("Hi ".into()),
            Token::Gf {
                code: 0x0100,
                params: vec![7, 9]
            },
            Token::Pua(0xE07F),
            Token::Text("!".into()),
        ]
    );
    assert_eq!(
        words(&file, 1),
        [Token::Gf {
            code: 0xBE01,
            params: vec![]
        }]
    );
}

#[test]
fn only_the_changed_line_and_later_offsets_differ() {
    let bytes = sample();
    let mut file = GfFile::parse(&bytes).unwrap();
    let old_line0 = file.messages[0].raw_bytes().unwrap().to_vec();
    let old_line2 = file.messages[2].raw_bytes().unwrap().to_vec();
    file.messages[1].set_tokens(vec![Token::Text("longer".into())]);
    let out = file.to_bytes().unwrap();
    let again = GfFile::parse(&out).unwrap();
    assert_eq!(again.messages[0].raw_bytes().unwrap(), old_line0);
    assert_eq!(again.messages[2].raw_bytes().unwrap(), old_line2);
    assert_eq!(words(&again, 1), [Token::Text("longer".into())]);
    assert_eq!(again.extras, vec![0x00D8, 0, 0]);
    let section = &out[0x10..];
    let entry = |i: usize| entry(section, i).unwrap();
    // "longer" plus a terminator, zero pad, its extra field kept
    assert_eq!(entry(1).1, 7);
    assert_eq!(entry(1).2, 0);
    let stored = again.messages[1].raw_bytes().unwrap();
    assert_eq!(stored.len(), 16);
    assert_eq!(&stored[14..], [0, 0]);
    // line 0's stated length still holds its trailing zero words
    assert_eq!(entry(0).1, GfFile::parse(&bytes).unwrap().stated[0]);
    // the header follows
    assert_eq!(u32_at(&out, 4).unwrap() as usize, out.len() - 0x10);
    assert_eq!(&out[..4], &bytes[..4]);
}

#[test]
fn a_changed_line_drops_its_trailing_zero_words() {
    let mut file = GfFile::parse(&sample()).unwrap();
    let mut tokens = file.messages[0].tokens().to_vec();
    tokens.pop();
    tokens.push(Token::Text("!?".into()));
    file.messages[0].set_tokens(tokens.clone());
    let out = file.to_bytes().unwrap();
    let again = GfFile::parse(&out).unwrap();
    assert_eq!(again.messages[0].tokens(), tokens);
    // "Hi " 3 + command 5 + pua 1 + "!?" 2 + terminator 1
    assert_eq!(entry(&out[0x10..], 0).unwrap().1, 12);
    assert_eq!(again.extras[0], 0x00D8);
}

#[test]
fn an_edited_line_without_terminator_gains_one() {
    let mut file = GfFile::parse(&sample()).unwrap();
    let tokens = file.messages[1].tokens().to_vec();
    file.messages[1].set_tokens(vec![Token::Text(String::new())]);
    file.messages[1].set_tokens(tokens.clone());
    let out = file.to_bytes().unwrap();
    let again = GfFile::parse(&out).unwrap();
    assert_eq!(again.messages[1].tokens(), tokens);
    // the command's 3 words and a terminator
    assert_eq!(entry(&out[0x10..], 1).unwrap().1, 4);
}

#[test]
fn an_msbt_tag_is_refused() {
    let mut file = GfFile::parse(&sample()).unwrap();
    file.messages[2].set_tokens(vec![Token::Tag {
        group: 0,
        kind: 3,
        params: vec![],
    }]);
    assert!(file.to_bytes().is_err());
}

#[test]
fn a_file_with_no_lines_round_trips() {
    let bytes = build(&[]);
    assert_eq!(bytes.len(), 20);
    let file = GfFile::parse(&bytes).unwrap();
    assert!(file.messages.is_empty());
    assert_eq!(file.to_bytes().unwrap(), bytes);
    assert!(head_says_gf(&bytes, 20));
}

#[test]
fn hostile_tables_are_refused() {
    let good = sample();
    let set32 =
        |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let set16 =
        |b: &mut Vec<u8>, at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_le_bytes());
    let mut cases = Vec::new();
    let mut b = good.clone();
    set16(&mut b, 2, 200); // more lines than the section holds
    cases.push(b);
    let mut b = good.clone();
    set32(&mut b, 0x14, 0xFFFF_FF00); // an offset past the section
    cases.push(b);
    let mut b = good.clone();
    set16(&mut b, 0x18, 0xFFFF); // a length past the section
    cases.push(b);
    let mut b = good.clone();
    set32(&mut b, 0x14, 4); // an offset inside the table
    cases.push(b);
    let mut b = good.clone();
    set32(&mut b, 4, 0xFFFF_FFF0); // a 4 GB section
    set32(&mut b, 0x10, 0xFFFF_FFF0);
    cases.push(b);
    let mut b = good.clone();
    b.push(0); // one byte too long
    cases.push(b);
    let mut b = good.clone();
    set32(&mut b, 8, 1); // a non-zero initial key
    cases.push(b);
    for (k, case) in cases.iter().enumerate() {
        assert!(GfFile::parse(case).is_err(), "case {k}");
    }
    for n in 0..good.len() {
        assert!(GfFile::parse(&good[..n]).is_err(), "prefix {n}");
    }
}

#[test]
fn a_command_past_its_line_is_refused() {
    let bytes = build(&[line(&[0x0010, 5, 0x0100, 0])]);
    assert!(GfFile::parse(&bytes).is_err());
}

#[test]
fn random_buffers_are_not_gf_text() {
    // xorshift, seeded: the same buffers every run
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut forced_ok = 0;
    for k in 0..100_000 {
        let len = 20 + (next() % 4077) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        assert!(!head_says_gf(&b, len as u64), "buffer {k}");
        assert!(!is_gf_text(&b), "buffer {k}");
        // force a valid header over a random table
        let lines = (next() % 8) as u16;
        let length = (len - 0x10) as u32;
        if u64::from(length) < 4 + 8 * u64::from(lines) {
            continue;
        }
        b[0..2].copy_from_slice(&1u16.to_le_bytes());
        b[2..4].copy_from_slice(&lines.to_le_bytes());
        b[4..8].copy_from_slice(&length.to_le_bytes());
        b[8..12].copy_from_slice(&0u32.to_le_bytes());
        b[12..16].copy_from_slice(&0x10u32.to_le_bytes());
        b[16..20].copy_from_slice(&length.to_le_bytes());
        if lines > 0 && is_gf_text(&b) {
            forced_ok += 1;
        }
    }
    assert_eq!(forced_ok, 0);
}

#[test]
fn lines_must_follow_each_other_in_order() {
    let mut bytes = sample();
    // line 1 points back at line 0: an overlap, and no file the game wrote
    let first: [u8; 4] = bytes[0x14..0x18].try_into().unwrap();
    bytes[0x1C..0x20].copy_from_slice(&first);
    assert!(GfFile::parse(&bytes).is_err());
    assert!(!is_gf_text(&bytes));
    // a gap of four bytes before line 1 reads, but would not rebuild as it was
    let mut bytes = crate::testing::gf_text(&["ab", "cd"]);
    assert!(is_gf_text(&bytes));
    let at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let line1 = at(&bytes, 0x1C);
    bytes.splice(0x10 + line1 as usize..0x10 + line1 as usize, [0u8; 4]);
    bytes[0x1C..0x20].copy_from_slice(&(line1 + 4).to_le_bytes());
    for o in [4, 0x10] {
        let n = at(&bytes, o) + 4;
        bytes[o..o + 4].copy_from_slice(&n.to_le_bytes());
    }
    assert!(GfFile::parse(&bytes).is_err());
}

#[test]
fn a_command_mark_or_nul_in_text_is_refused() {
    for c in ['\u{0}', '\u{10}'] {
        assert!(words_of(&[Token::Text(format!("a{c}b"))]).is_err(), "{c:?}");
    }
}
