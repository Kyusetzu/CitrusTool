use super::*;

fn acnl() -> &'static Profile {
    Profile::for_title(Some(0x0004_0000_0019_8F00))
}

fn tag(group: u16, kind: u16, params: &[u8]) -> Token {
    Token::Tag {
        group,
        kind,
        params: params.to_vec(),
    }
}

fn utf16_strings(prefix: &[u8], forms: &[&str]) -> Vec<u8> {
    let mut out = prefix.to_vec();
    for form in forms {
        let units: Vec<u16> = form.encode_utf16().collect();
        out.extend_from_slice(&((units.len() * 2) as u16).to_le_bytes());
        units
            .iter()
            .for_each(|u| out.extend_from_slice(&u.to_le_bytes()));
    }
    out
}

#[test]
fn print_then_parse_is_identity() {
    let p = acnl();
    let tokens = vec![
        tag(3, 15, &[]),
        Token::Text("Hey {you}!\nLine two".into()),
        tag(7, 0, &[20, 0, 0, 0]),
        tag(0, 3, &[2, 0]),
        Token::Text("red".into()),
        Token::End { group: 0, kind: 3 },
        tag(0, 4, &[]),
        tag(13, 4, &[0x02, 0xCD]),
        tag(14, 6, &utf16_strings(&[], &["o", "a"])),
        tag(14, 18, &utf16_strings(&[0x10, 0x01], &["el", "la|x}", ""])),
        Token::End { group: 13, kind: 4 },
    ];
    let text = print(&tokens, p);
    assert_eq!(
        text,
        "{emote_alarmed}Hey {{you}}!\nLine two{wait_frames:20}{color:2}red{/color}{page}\
         {npc_effect_start:02cd}{gender_player|o|a}{agreement:1001|el|la\\|x\\}|}\
         {/npc_effect_start}"
    );
    assert_eq!(parse(&text, p).unwrap(), tokens);
}

#[test]
fn named_and_numbered_forms_both_parse() {
    let p = acnl();
    assert_eq!(parse("{0.4}", p).unwrap(), parse("{page}", p).unwrap());
    assert_eq!(
        parse("{7.0:14000000}", p).unwrap(),
        parse("{pause:20}", p).unwrap()
    );
    assert_eq!(parse("{/0.3}", p).unwrap(), parse("{/color}", p).unwrap());
    assert_eq!(parse("", p).unwrap(), vec![]);
}

#[test]
fn bad_markup_reports_line_and_column() {
    let p = acnl();
    let err = |text: &str| parse(text, p).unwrap_err();
    let e = err("ok\nab{page");
    assert_eq!((e.line, e.column), (2, 3));
    assert!(e.what.contains("not closed"), "{}", e.what);
    let e = err("{3.1:0g}");
    assert_eq!((e.line, e.column), (1, 1));
    assert!(e.what.contains("hex"), "{}", e.what);
    assert!(err("{nosuchtag}").what.contains("nosuchtag"));
    assert!(err("x}y").what.contains("}}"));
    assert!(err("{pause:many}").what.contains("number"));
    assert!(err("{pause:99999999999}").what.contains("number"));
    assert!(err("{size:70000}").what.contains("number"));
    assert!(err("{3.1|a}").what.contains("forms"));
}

#[test]
fn string_params_keep_their_prefix_bytes() {
    let p = acnl();
    let params = utf16_strings(&[0x13, 0x00], &["eins", "eine"]);
    let tokens = parse("{forms:1300|eins|eine}", p).unwrap();
    assert_eq!(tokens, vec![tag(14, 18, &params)]);
    // parameters that are not strings after all stay hex
    let odd = tag(14, 6, &[1, 2, 3]);
    let text = print(std::slice::from_ref(&odd), p);
    assert_eq!(text, "{gender_player:010203}");
    assert_eq!(parse(&text, p).unwrap(), vec![odd]);
}

#[test]
fn generic_profile_numbers_game_tags() {
    let p = Profile::generic();
    let tokens = vec![tag(7, 0, &[20, 0, 0, 0]), tag(0, 4, &[])];
    assert_eq!(print(&tokens, p), "{7.0:14000000}{page}");
}

#[test]
fn control_characters_that_would_break_the_file_are_refused() {
    let p = acnl();
    for bad in ["a\u{0}b", "a\u{e}b", "a\u{f}b"] {
        let err = parse(bad, p).unwrap_err();
        assert!(err.what.contains("control character"), "{}", err.what);
        assert_eq!((err.line, err.column), (1, 2));
    }
    assert!(parse("tab\tand\nline", p).is_ok());
}

#[test]
fn tags_are_the_brace_pieces() {
    assert_eq!(
        tags("a{pause:30}b{{c}}{color:2}d"),
        vec!["{pause:30}", "{color:2}"]
    );
    assert_eq!(tags("plain"), Vec::<&str>::new());
    // an unclosed brace runs to the end: it is a tag too
    assert_eq!(tags("a{pau"), vec!["{pau"]);
}

#[test]
fn protected_edits_keep_every_tag() {
    let old = "Hi {player}, {pause:30}bye";
    assert!(protected_edit(old, "Hello {player}, {pause:30}see you"));
    assert!(!protected_edit(old, "Hi , {pause:30}bye"));
    assert!(!protected_edit(old, "Hi {player}, {pause:31}bye"));
    assert!(!protected_edit(old, "Hi {player}, {pause:30}b{ye"));
    assert!(!protected_edit(old, "Hi {pause:30}{player}, bye"));
    assert!(protected_edit(old, "Hi {player}, {pause:30}{{bye}}"));
}

#[test]
fn old_tag_names_still_parse_and_print_by_the_new_name() {
    let p = acnl();
    let tokens = parse("{pause:30}a", p).unwrap();
    assert_eq!(tokens[0], tag(7, 0, &30u32.to_le_bytes()));
    assert_eq!(print(&tokens, p), "{wait_frames:30}a");
    assert!(
        p.tag(7, 0)
            .unwrap()
            .description
            .as_deref()
            .is_some_and(|d| d.contains("frames"))
    );
}

#[test]
fn raw_round_trips_every_token() {
    let tokens = vec![
        Token::Text("a [b] {c}\nd".into()),
        tag(0, 3, &[2, 0]),
        tag(5, 30, &[]),
        tag(65535, 65535, &[0xAB, 0xCD, 0xEF]),
        tag(1, 2, &[0x01]),
        Token::Text("é ∑".into()),
        Token::End { group: 0, kind: 3 },
    ];
    let raw = print_raw(&tokens);
    assert_eq!(
        raw,
        "a [[b]] {c}\nd[0.3:0200][5.30][65535.65535:abcdef][1.2:01]é ∑[/0.3]"
    );
    assert_eq!(parse_raw(&raw).unwrap(), tokens);
    assert_eq!(parse_raw("").unwrap(), Vec::<Token>::new());
    // upper-case hex reads too
    assert_eq!(parse_raw("[1.2:AB]").unwrap(), vec![tag(1, 2, &[0xAB])]);
}

#[test]
fn raw_errors_say_where() {
    for (bad, column) in [
        ("ab]", 3),
        ("[1.2", 1),
        ("x[1.2:abc]", 2),
        ("[name]", 1),
        ("[1.70000]", 1),
        ("[/1.2:00]", 1),
        ("a\u{e}", 2),
        ("[+1.2]", 1),
        ("[1.+2]", 1),
        ("[/+1.2]", 1),
    ] {
        let err = parse_raw(bad).unwrap_err();
        assert_eq!((err.line, err.column), (1, column), "{bad}: {err}");
    }
    assert_eq!(parse_raw("a\n[").unwrap_err().line, 2);
}

#[test]
fn raw_form_rebuilds_a_file_byte_for_byte() {
    use crate::lms::TextFile;
    use crate::testing::{Piece, message, msbt_raw, umsbt_bytes};
    let part = msbt_raw(
        Some(&["a", "b", "c"]),
        &[
            message(&[
                Piece::T("x [y] {z}\n"),
                Piece::Tag(0, 3, &[2, 0]),
                Piece::End(0, 3),
            ]),
            message(&[
                Piece::Tag(9, 9, &[1, 2, 3]),
                Piece::T("\u{e9}"),
                Piece::Tag(0, 4, &[]),
            ]),
            message(&[]),
        ],
        &[],
    );
    let bytes = umsbt_bytes(&[part.clone(), part]);
    let mut file = TextFile::parse(&bytes, true).unwrap();
    for message in file.parts.iter_mut().flat_map(|p| p.messages.iter_mut()) {
        let tokens = parse_raw(&print_raw(message.tokens())).unwrap();
        // through other tokens first, so the file is written from the tokens
        message.set_tokens(vec![Token::Text("\u{1}".into())]);
        message.set_tokens(tokens);
        assert!(message.is_edited());
    }
    assert_eq!(file.to_bytes(), bytes);
}

#[test]
fn gf_markup_round_trips() {
    let gf = |code: u16, params: &[u16]| Token::Gf {
        code,
        params: params.to_vec(),
    };
    let tokens = vec![
        Token::Text("a {b} ".into()),
        gf(0xBE01, &[]),
        gf(0x0100, &[7]),
        gf(0x1100, &[0xFFFF, 2]),
        gf(0xBD00, &[1, 2, 3]),
        Token::Pua(0xE07F),
    ];
    for p in [Profile::generic(), acnl()] {
        let shown = print(&tokens, p);
        assert_eq!(
            shown,
            "a {{b}} {gf:BE01}{gf:0100:7}{gf:1100:FFFF,2}{gf:BD00:1,2,3}{pua:E07F}"
        );
        assert_eq!(parse(&shown, p).unwrap(), tokens);
        assert_eq!(parse_raw(&print_raw(&tokens)).unwrap(), tokens);
    }
}

#[test]
fn bad_gf_markup_is_refused() {
    let p = Profile::generic();
    for bad in [
        "{pua:0041}",
        "{pua:}",
        "{gf:}",
        "{gf:12345}",
        "{gf:01:x}",
        "{gf:01:1,}",
    ] {
        assert!(parse(bad, p).is_err(), "{bad}");
    }
}

#[test]
fn names_parse_like_their_code() {
    let p = crate::profile::Profile::generic();
    let by_name = parse("a{gf:colour:2}b{gf:trainer_name}", p).unwrap();
    let by_hex = parse("a{gf:FF00:2}b{gf:0100}", p).unwrap();
    assert_eq!(by_name, by_hex);
    // printed as hex, as before
    assert_eq!(print(&by_name, p), "a{gf:FF00:2}b{gf:0100}");
    let raw = parse_raw("[gf:wait_clear]").unwrap();
    assert_eq!(raw, parse_raw("[gf:BE01]").unwrap());
    // hex wins over a name; an unknown name is refused
    assert!(
        parse("{gf:no_such_code}", p)
            .unwrap_err()
            .to_string()
            .contains("no code is called")
    );
    // what looks like a number is judged as one
    for bad in ["{gf:}", "{gf:0FF00}"] {
        assert!(
            parse(bad, p)
                .unwrap_err()
                .to_string()
                .contains("hex digits"),
            "{bad}"
        );
    }
}
