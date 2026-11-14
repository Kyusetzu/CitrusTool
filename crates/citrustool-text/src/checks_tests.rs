use super::*;
use crate::markup;
use crate::msbp::{TagGroup, TagInfo};
use crate::testing::{bcfnt_bytes, msbt_bytes, umsbt_bytes};

const TALK: &str = "Script/Talk/A.umsbt";

fn acnl() -> &'static Profile {
    Profile::for_title(Some(0x0004_0000_0019_8F00))
}

fn font() -> FontWidths {
    // every letter is 10 px, a space 4, the fallback '?' 7
    let mut widths = vec![('?', 7u8), (' ', 4)];
    widths.extend(('a'..='z').map(|c| (c, 10)));
    FontWidths::parse(&bcfnt_bytes(&widths)).unwrap()
}

/// A one-part file whose messages are `markups` (ACNL names), labelled m0, m1, …
fn file(markups: &[&str]) -> TextFile {
    let labels: Vec<String> = (0..markups.len()).map(|i| format!("m{i}")).collect();
    let pairs: Vec<(&str, &str)> = labels.iter().map(|l| (l.as_str(), "")).collect();
    let mut file = TextFile::parse(&msbt_bytes(&pairs), false).unwrap();
    for (message, m) in file.parts[0].messages.iter_mut().zip(markups) {
        message.set_tokens(markup::parse(m, acnl()).unwrap());
    }
    file
}

fn rules(found: &[Violation]) -> Vec<(usize, Rule)> {
    found
        .iter()
        .map(|v| (v.message.expect("a message rule"), v.rule))
        .collect()
}

fn run(
    f: &TextFile,
    profile: &Profile,
    path: &str,
    font: Option<&FontWidths>,
) -> Vec<(usize, Rule)> {
    rules(&check(f, path, profile, font, None, None))
}

#[test]
fn box_width_over() {
    let font = font();
    let long = "a".repeat(33);
    let fits = "a".repeat(32);
    let over_by_player = format!("{}{{player}}", "a".repeat(25));
    let f = file(&[&long, &fits, &over_by_player]);
    let found = check(&f, TALK, acnl(), Some(&font), None, None);
    assert_eq!(
        rules(&found),
        vec![(0, Rule::BoxWidth), (2, Rule::BoxWidth)]
    );
    assert!(found[0].detail.contains("330"), "{}", found[0].detail);
    assert!(found[0].detail.contains("320"), "{}", found[0].detail);
    // a project-relative path finds the same class
    assert_eq!(
        run(&f, acnl(), "0000/romfs/Script/Talk/A.umsbt", Some(&font)).len(),
        2
    );
}

#[test]
fn box_lines_leave_a_short_page() {
    let font = font();
    let f = file(&[
        "a\nb\nc\nd",
        "a\nb\nc\nd\ne\nf",
        "a\nb\nc{page}d\ne\nf",
        "a\nb",
    ]);
    assert_eq!(
        run(&f, acnl(), TALK, Some(&font)),
        vec![(0, Rule::BoxLines)]
    );
    // a box without a line count has no line rule
    let letter = "Script/MailN/x/A.umsbt";
    assert!(run(&f, acnl(), letter, Some(&font)).is_empty());
}

/// The ACNL profile with a dialogue box that states a choice menu width and menu tag.
fn with_choice_width(width: u32) -> Profile {
    let mut p = acnl().clone();
    let dialogue = p.classes.iter_mut().find(|c| c.id == "dialogue").unwrap();
    let text_box = dialogue.text_box.as_mut().unwrap();
    text_box.choice_width = Some(width);
    text_box.choice_tags = vec![(15, 0)];
    p
}

#[test]
fn choice_width_only_with_a_stated_width() {
    let font = font();
    let wide = format!("pick one{{choice_2}}\n{}\nno", "a".repeat(12));
    let f = file(&[&wide, "pick{choice_2}\nyes\nno"]);
    // no profile states a choice width today: answers are lines like any other
    assert!(run(&f, acnl(), TALK, Some(&font)).is_empty());
    let long = format!("pick{{choice_2}}\n{}", "a".repeat(33));
    assert_eq!(
        run(&file(&[&long]), acnl(), TALK, Some(&font)),
        vec![(0, Rule::BoxWidth)]
    );
    // with one, the answers after the menu tag are measured against it
    let p = with_choice_width(100);
    let found = check(&f, TALK, &p, Some(&font), None, None);
    assert_eq!(rules(&found), vec![(0, Rule::ChoiceWidth)]);
    assert!(found[0].detail.contains("answer 1"), "{}", found[0].detail);
    assert!(
        found[0].detail.contains("120 px of 100"),
        "{}",
        found[0].detail
    );
}

#[test]
fn no_profile_no_box_rules() {
    let font = font();
    let f = file(&[&"a".repeat(40), "a\nb\nc\nd"]);
    // the generic profile has no text box, a class without a box neither, and no font no widths
    assert!(run(&f, Profile::generic(), TALK, Some(&font)).is_empty());
    assert!(run(&f, acnl(), "Script/Str/B.umsbt", Some(&font)).is_empty());
    assert!(run(&f, acnl(), TALK, None).is_empty());
}

#[test]
fn missing_glyph_found() {
    let font = font();
    let f = file(&["abc", "ab\u{416}c\u{416}x\u{4E00}", "a\nb"]);
    let found = check(&f, "Script/Str/B.umsbt", acnl(), Some(&font), None, None);
    assert_eq!(rules(&found), vec![(1, Rule::MissingGlyph)]);
    assert!(found[0].detail.contains('\u{416}') && found[0].detail.contains('\u{4E00}'));
    assert_eq!(
        found[0].detail.matches('\u{416}').count(),
        1,
        "each character once"
    );
    assert!(run(&f, acnl(), "Script/Str/B.umsbt", None).is_empty());
}

#[test]
fn labels_empty_duplicate_and_chars() {
    let mut f = file(&["", "", "", "", "", "", ""]);
    f.parts[0].labels = vec![
        Some("ok_1".into()),
        Some(String::new()),
        Some("ok_1".into()),
        Some("bad\u{e9}".into()),
        None,
        Some("Fine_09-a.b@c".into()),
        Some("tab\there".into()),
    ];
    assert_eq!(
        run(&f, acnl(), "Script/Str/B.umsbt", None),
        vec![
            (1, Rule::LabelEmpty),
            (2, Rule::LabelDuplicate),
            (3, Rule::LabelChars),
            (4, Rule::LabelEmpty),
            (6, Rule::LabelChars),
        ]
    );
    // a file without labels breaks no label rule
    f.parts[0].labels = vec![None; 7];
    assert!(run(&f, acnl(), "Script/Str/B.umsbt", None).is_empty());
}

#[test]
fn unknown_tag_against_catalogue() {
    let f = file(&["{0.3:0200}x{/0.3}", "{9.9}y{9.9}{/8.8}", "z"]);
    let known = Catalogue {
        groups: vec![TagGroup {
            index: 0,
            name: "System".into(),
            tags: vec![TagInfo {
                index: 3,
                name: "Color".into(),
                params: Vec::new(),
            }],
        }],
        ..Catalogue::default()
    };
    let found = check(&f, "Script/Str/B.umsbt", acnl(), None, Some(&known), None);
    assert_eq!(
        rules(&found),
        vec![(1, Rule::UnknownTag), (1, Rule::UnknownTag)]
    );
    assert!(found[0].detail.contains("9.9") && found[1].detail.contains("8.8"));
    // no catalogue, or one whose tag list could not be read, knows no tags to miss
    assert!(run(&f, acnl(), "Script/Str/B.umsbt", None).is_empty());
    let empty = Catalogue::default();
    assert!(check(&f, "Script/Str/B.umsbt", acnl(), None, Some(&empty), None).is_empty());
}

#[test]
fn file_size_over_limit() {
    let f = file(&["abc"]);
    let size = f.to_bytes().len() as u64;
    let over = check(&f, TALK, acnl(), None, None, Some(size - 1));
    assert_eq!(over.len(), 1);
    assert_eq!(
        (over[0].part, over[0].message, over[0].rule),
        (None, None, Rule::FileSize)
    );
    assert!(over[0].detail.contains(&size.to_string()));
    assert!(check(&f, TALK, acnl(), None, None, Some(size)).is_empty());
}

#[test]
fn tag_uses_counts() {
    let a = msbt_bytes(&[("a", "x"), ("b", "y")]);
    let mut f = TextFile::parse(&umsbt_bytes(&[a.clone(), a]), true).unwrap();
    let p = acnl();
    f.parts[0].messages[0].set_tokens(markup::parse("{0.3:0200}x{/0.3}{9.9}", p).unwrap());
    f.parts[0].messages[1].set_tokens(markup::parse("{9.9}{0.4}", p).unwrap());
    f.parts[1].messages[0].set_tokens(markup::parse("{0.3:0300}{9.9:01}", p).unwrap());
    let uses: Vec<(u16, u16, usize)> = tag_uses(&f)
        .iter()
        .map(|u| (u.group, u.kind, u.count))
        .collect();
    assert_eq!(uses, vec![(0, 3, 2), (0, 4, 1), (9, 9, 3)]);
}
