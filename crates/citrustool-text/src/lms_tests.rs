use super::*;
use crate::testing::{Piece, message, msbt_bytes, msbt_raw, text, umsbt_bytes};

fn sample() -> Vec<u8> {
    let messages = vec![
        text("Hello\nthere"),
        message(&[
            Piece::Tag(0, 3, &[2, 0]),
            Piece::T("red"),
            Piece::End(0, 3),
            Piece::Tag(0, 4, &[]),
            Piece::T("next"),
        ]),
        text(""),
    ];
    msbt_raw(
        Some(&["001", "002", "003"]),
        &messages,
        &[(*b"XYZ1", vec![1, 2, 3, 4, 5])],
    )
}

#[test]
fn roundtrip_keeps_every_byte() {
    let bytes = sample();
    assert_eq!(Msbt::parse(&bytes).unwrap().to_bytes(), bytes);
}

#[test]
fn umsbt_roundtrip_keeps_every_byte() {
    let bytes = umsbt_bytes(&[sample(), msbt_bytes(&[("a", "b")]), sample()]);
    let file = TextFile::parse(&bytes, true).unwrap();
    assert_eq!(file.parts.len(), 3);
    assert_eq!(file.to_bytes(), bytes);
}

#[test]
fn tokens_split_text_tags_and_ends() {
    let msbt = Msbt::parse(&sample()).unwrap();
    assert_eq!(
        msbt.messages[1].tokens(),
        &[
            Token::Tag {
                group: 0,
                kind: 3,
                params: vec![2, 0]
            },
            Token::Text("red".into()),
            Token::End { group: 0, kind: 3 },
            Token::Tag {
                group: 0,
                kind: 4,
                params: vec![]
            },
            Token::Text("next".into()),
        ]
    );
    assert_eq!(msbt.messages[0].plain_text(), "Hello\nthere");
    assert!(msbt.messages[2].tokens().is_empty());
}

#[test]
fn editing_one_message_rewrites_only_txt2() {
    let mut msbt = Msbt::parse(&sample()).unwrap();
    msbt.messages[0].set_tokens(vec![Token::Text("A much longer greeting".into())]);
    assert!(msbt.messages[0].is_edited());
    let bytes = msbt.to_bytes();
    let again = Msbt::parse(&bytes).unwrap();
    assert_eq!(again.messages[0].plain_text(), "A much longer greeting");
    assert_eq!(
        again.messages[1],
        Msbt::parse(&sample()).unwrap().messages[1]
    );
    assert_eq!(again.labels, msbt.labels);
    let size = u32::from_le_bytes(bytes[0x12..0x16].try_into().unwrap()) as usize;
    assert_eq!(size, bytes.len());
    // the unknown section is still there, byte for byte
    let at = bytes.windows(4).position(|w| w == b"XYZ1").unwrap();
    assert_eq!(&bytes[at + 16..at + 21], &[1, 2, 3, 4, 5]);
    // the same tokens again are no edit
    let mut same = Msbt::parse(&sample()).unwrap();
    let tokens = same.messages[1].tokens().to_vec();
    same.messages[1].set_tokens(tokens);
    assert!(!same.messages[1].is_edited());
}

#[test]
fn labels_come_from_the_hash_table() {
    let msbt = Msbt::parse(&sample()).unwrap();
    assert_eq!(
        msbt.labels,
        vec![Some("001".into()), Some("002".into()), Some("003".into())]
    );
}

#[test]
fn msbt_without_labels_has_none() {
    let bytes = msbt_raw(None, &[text("x"), text("y")], &[]);
    let msbt = Msbt::parse(&bytes).unwrap();
    assert_eq!(msbt.labels, vec![None, None]);
    assert_eq!(msbt.to_bytes(), bytes);
}

#[test]
fn truncated_input_is_an_error_not_a_panic() {
    let bytes = sample();
    for len in 0..bytes.len() - 1 {
        let _ = Msbt::parse(&bytes[..len]);
    }
    let file = umsbt_bytes(&[sample(), sample()]);
    for len in 0..file.len() - 1 {
        let _ = TextFile::parse(&file[..len], true);
    }
    assert!(Msbt::parse(&bytes[..0x30]).is_err());
}

#[test]
fn big_endian_is_unsupported() {
    let mut bytes = sample();
    bytes[8] = 0xFE;
    bytes[9] = 0xFF;
    assert!(matches!(
        Msbt::parse(&bytes),
        Err(TextError::Unsupported(_))
    ));
}

#[test]
fn eight_bit_files_read_as_utf8_or_latin1() {
    let mut utf8 = msbt_raw(None, &["Grüße\0".as_bytes().to_vec()], &[]);
    utf8[0x0C] = 0;
    let msbt = Msbt::parse(&utf8).unwrap();
    assert_eq!(msbt.encoding, Encoding::Utf8);
    assert_eq!(msbt.messages[0].plain_text(), "Grüße");
    assert_eq!(msbt.to_bytes(), utf8);
    let latin_body = b"Maulw\xfcrfe\n\x0e\x01\x00\x02\x00\x00\x00\0".to_vec();
    let mut latin = msbt_raw(None, &[latin_body], &[]);
    latin[0x0C] = 0;
    let mut msbt = Msbt::parse(&latin).unwrap();
    assert_eq!(msbt.encoding, Encoding::Latin1);
    assert_eq!(msbt.messages[0].plain_text(), "Maulwürfe\n");
    assert_eq!(
        msbt.messages[0].tokens()[1],
        Token::Tag {
            group: 1,
            kind: 2,
            params: vec![]
        }
    );
    assert_eq!(msbt.to_bytes(), latin);
    assert!(!Encoding::Latin1.can_encode("€"));
    // edited back to the same tokens, it is written the same way
    let tokens = msbt.messages[0].tokens().to_vec();
    msbt.messages[0].set_tokens(vec![Token::Text("x".into())]);
    msbt.messages[0].set_tokens(tokens);
    assert_eq!(msbt.to_bytes(), latin);
}

#[test]
fn bytes_after_the_last_section_survive_an_edit() {
    let mut bytes = sample();
    bytes.extend_from_slice(&[9, 8, 7, 6, 5]);
    assert_eq!(Msbt::parse(&bytes).unwrap().to_bytes(), bytes);
    let mut msbt = Msbt::parse(&bytes).unwrap();
    msbt.messages[0].set_tokens(vec![Token::Text("Hi".into())]);
    assert!(msbt.to_bytes().ends_with(&[9, 8, 7, 6, 5]));
    // a last section without padding stays without it
    let mut bare = msbt_raw(None, &[text("x")], &[(*b"XYZ1", vec![1, 2, 3])]);
    while bare.last() == Some(&0xAB) {
        bare.pop();
    }
    let size = bare.len() as u32;
    bare[0x12..0x16].copy_from_slice(&size.to_le_bytes());
    assert_eq!(Msbt::parse(&bare).unwrap().to_bytes(), bare);
}

#[test]
fn utf8_with_binary_tag_parameters_stays_utf8() {
    let mut body = "Grüße".as_bytes().to_vec();
    body.extend_from_slice(&[0x0E, 1, 0, 2, 0, 2, 0, 0xFF, 0xFE, 0]);
    let mut bytes = msbt_raw(None, &[body], &[]);
    bytes[0x0C] = 0;
    let msbt = Msbt::parse(&bytes).unwrap();
    assert_eq!(msbt.encoding, Encoding::Utf8);
    assert_eq!(msbt.messages[0].plain_text(), "Grüße");
}

#[test]
fn a_umsbt_without_parts_is_an_error() {
    assert!(TextFile::parse(&[0u8; 16], true).is_err());
}

#[test]
fn attributes_are_read_per_message() {
    let mut bytes = msbt_raw(Some(&["a", "b"]), &[text("x"), text("y")], &[]);
    // the test MSBT's ATR1 holds 4 zero bytes per message; make the second one distinct
    let at = bytes.windows(4).position(|w| w == b"ATR1").unwrap() + 16 + 8 + 4;
    bytes[at..at + 4].copy_from_slice(&[1, 2, 3, 4]);
    let msbt = Msbt::parse(&bytes).unwrap();
    assert_eq!(msbt.attribute(0), Some(&[0u8, 0, 0, 0][..]));
    assert_eq!(msbt.attribute(1), Some(&[1u8, 2, 3, 4][..]));
    assert_eq!(msbt.attribute(2), None);
}

#[test]
fn crafted_label_table_reads_in_linear_time() {
    // every slot points at the same long run of entries: read naively, each slot walks it again
    let (slots, entries) = (20_000usize, 20_000usize);
    let table = 4 + 8 * slots;
    let mut data = (slots as u32).to_le_bytes().to_vec();
    for _ in 0..slots {
        data.extend_from_slice(&(entries as u32).to_le_bytes());
        data.extend_from_slice(&(table as u32).to_le_bytes());
    }
    for _ in 0..entries {
        // an empty name for a message that does not exist
        data.push(0);
        data.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    let start = std::time::Instant::now();
    assert!(
        parse_labels(&data, 1).is_err(),
        "overlapping slots claim more labels than bytes"
    );
    assert!(
        start.elapsed() < std::time::Duration::from_millis(500),
        "{:?}",
        start.elapsed()
    );
    // one slot over the same run is a fine table
    let mut one = 1u32.to_le_bytes().to_vec();
    one.extend_from_slice(&3u32.to_le_bytes());
    one.extend_from_slice(&12u32.to_le_bytes());
    for (name, index) in [(&b"ab"[..], 0u32), (b"c", 2), (b"zz", 9)] {
        one.push(name.len() as u8);
        one.extend_from_slice(name);
        one.extend_from_slice(&index.to_le_bytes());
    }
    assert_eq!(
        parse_labels(&one, 3).unwrap(),
        vec![Some("ab".into()), None, Some("c".into())]
    );
}

#[test]
fn sections_say_where_each_section_lies_as_written() {
    let mut msbt = Msbt::parse(&sample()).unwrap();
    for edited in [false, true] {
        if edited {
            msbt.messages[0].set_tokens(vec![Token::Text("a longer first message".into())]);
        }
        let bytes = msbt.to_bytes();
        let sections = msbt.sections();
        let names: Vec<String> = sections.iter().map(|s| s.name()).collect();
        assert_eq!(names, ["LBL1", "ATR1", "TXT2", "XYZ1"], "edited: {edited}");
        assert_eq!(sections[0].offset, 0x20);
        for s in &sections {
            let at = s.offset as usize;
            assert_eq!(&bytes[at..at + 4], &s.magic, "edited: {edited}");
            assert_eq!(read_u32(&bytes, at + 4), Some(s.size), "edited: {edited}");
        }
        assert_eq!(sections[3].size, 5);
    }
}

#[test]
fn header_says_what_the_file_holds_as_written() {
    let mut msbt = Msbt::parse(&sample()).unwrap();
    for edited in [false, true] {
        if edited {
            msbt.messages[0].set_tokens(vec![Token::Text("a longer first message".into())]);
        }
        let bytes = msbt.to_bytes();
        let head = msbt.header_info();
        assert_eq!(&head.magic, b"MsgStdBn");
        assert_eq!(head.bom, [0xFF, 0xFE]);
        assert_eq!(head.encoding, 1, "UTF-16");
        assert_eq!(head.version, 3);
        assert_eq!(head.section_count, 4);
        assert_eq!(
            head.file_size,
            read_u32(&bytes, 0x12).unwrap(),
            "edited: {edited}"
        );
    }
}

#[test]
fn label_table_slots_and_libms_hash() {
    let msbt = Msbt::parse(&sample()).unwrap();
    assert_eq!(msbt.label_slots(), Some(7), "the test writer uses 7 slots");
    // h = h * 0x492 + byte, over the label's bytes
    assert_eq!(label_hash("ab", u32::MAX), 0x61 * 0x492 + 0x62);
    assert_eq!(label_hash("ab", 7), (0x61 * 0x492 + 0x62) % 7);
    assert_eq!(label_hash("x", 0), 0, "no slots, no panic");
    let without = Msbt::parse(&msbt_raw(None, &[text("x")], &[])).unwrap();
    assert_eq!(without.label_slots(), None);
}

#[test]
fn section_data_by_magic() {
    let msbt = Msbt::parse(&sample()).unwrap();
    let atr = msbt.section_data(b"ATR1").unwrap();
    assert_eq!(read_u32(atr, 0), Some(msbt.messages.len() as u32));
    assert!(msbt.section_data(b"TSY1").is_none());
}

#[test]
fn a_gf_text_file_round_trips_through_text_file() {
    let bytes = crate::gftext::tests::sample();
    let mut file = TextFile::parse_gf(&bytes).unwrap();
    assert!(file.is_gf());
    assert_eq!(file.parts[0].messages.len(), 3);
    assert_eq!(file.parts[0].labels, vec![None, None, None]);
    assert_eq!(file.to_bytes(), bytes);
    // an edit writes what the codec writes for the same edit
    let mut gf = crate::gftext::GfFile::parse(&bytes).unwrap();
    gf.messages[1].set_tokens(vec![Token::Text("new".into())]);
    file.parts[0].messages[1].set_tokens(vec![Token::Text("new".into())]);
    assert_eq!(file.problem(), None);
    assert_eq!(file.to_bytes(), gf.to_bytes().unwrap());
    // an MSBT tag has no place in it
    file.parts[0].messages[1].set_tokens(vec![Token::Tag {
        group: 0,
        kind: 0,
        params: vec![],
    }]);
    assert!(file.problem().is_some());
}

#[test]
fn an_msbt_refuses_a_gf_token() {
    let bytes = crate::testing::msbt_bytes(&[("a", "one"), ("b", "two")]);
    let mut file = TextFile::parse(&bytes, false).unwrap();
    assert!(!file.is_gf());
    assert_eq!(file.problem(), None);
    assert_eq!(file.to_bytes(), bytes);
    file.parts[0].messages[0].set_tokens(vec![Token::Gf {
        code: 1,
        params: vec![],
    }]);
    assert!(file.problem().unwrap().contains("no place in an MSBT"));
    // nor a Game Freak private-use mark
    file.parts[0].messages[0].set_tokens(vec![Token::Pua(0xE000)]);
    assert!(file.problem().unwrap().contains("no place in an MSBT"));
}
