//! The fit check: how wide each line of a message is drawn and where its pages break.

use crate::bcfnt::FontWidths;
use crate::lms::Token;
use crate::profile::{Profile, TextBox};

/// One line: its width and the box's limit, in pixels, and its text (a variable shown as
/// ‹name›), and the same line as runs for a preview that draws colours, sizes and tags.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineFit {
    pub width: u32,
    pub limit: u32,
    pub text: String,
    pub runs: Vec<Run>,
}

/// A piece of a line drawn one way: text in a colour (an index into the project's colours,
/// None for the default) and a size in percent, or (`marker`) a tag shown by its markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub color: Option<u16>,
    pub size: u16,
    pub marker: bool,
}

/// The colour tag's value that ends a coloured run.
const DEFAULT_COLOR: u16 = 0xFFFF;

/// Adds `text` to the line's runs, joining the last run when it is drawn the same way.
fn push_run(runs: &mut Vec<Run>, text: &str, color: Option<u16>, size: u16, marker: bool) {
    match runs.last_mut() {
        Some(last) if !marker && !last.marker && last.color == color && last.size == size => {
            last.text.push_str(text);
        }
        _ => runs.push(Run {
            text: text.to_string(),
            color,
            size,
            marker,
        }),
    }
}

impl LineFit {
    /// The pixels past the limit.
    pub fn over(&self) -> Option<u32> {
        self.width.checked_sub(self.limit).filter(|&o| o > 0)
    }
}

/// A message's pages of lines, and what the check could not count.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fit {
    pub pages: Vec<Vec<LineFit>>,
    pub notes: Vec<String>,
}

impl Fit {
    /// How many lines are too wide.
    pub fn over_count(&self) -> usize {
        self.pages
            .iter()
            .flatten()
            .filter(|l| l.over().is_some())
            .count()
    }
}

/// Measures `tokens` in `text_box` with `font`.
pub fn measure(tokens: &[Token], profile: &Profile, text_box: &TextBox, font: &FontWidths) -> Fit {
    let size_tag = profile.tag_named("size").map(|t| (t.group, t.kind));
    let color_tag = profile.tag_named("color").map(|t| (t.group, t.kind));
    let mut runs: Vec<Run> = Vec::new();
    let mut color: Option<u16> = None;
    let mut percent: u16 = 100;
    let mut fit = Fit::default();
    let mut page: Vec<LineFit> = Vec::new();
    let mut width = 0.0f64;
    let mut line = String::new();
    let mut scale = 1.0f64;
    let limit = text_box.width;
    let end_line =
        |page: &mut Vec<LineFit>, width: &mut f64, line: &mut String, runs: &mut Vec<Run>| {
            page.push(LineFit {
                width: width.round() as u32,
                limit,
                text: std::mem::take(line),
                runs: std::mem::take(runs),
            });
            *width = 0.0;
        };
    for token in tokens {
        // a known private-use character is measured and shown as its glyph
        let glyph = match token {
            Token::Pua(u) => crate::gfcodes::glyph(*u).map(|g| Token::Text(g.to_string())),
            _ => None,
        };
        let token = glyph.as_ref().unwrap_or(token);
        match token {
            Token::Text(text) => {
                for c in text.chars() {
                    if c == '\n' {
                        end_line(&mut page, &mut width, &mut line, &mut runs);
                        if text_box.lines.is_some_and(|n| page.len() as u32 >= n) {
                            fit.pages.push(std::mem::take(&mut page));
                        }
                    } else {
                        width += f64::from(font.advance(c)) * scale;
                        line.push(c);
                        let mut buf = [0u8; 4];
                        push_run(&mut runs, c.encode_utf8(&mut buf), color, percent, false);
                    }
                }
            }
            Token::Tag {
                group,
                kind,
                params,
            } => {
                if profile.is_page(*group, *kind) {
                    end_line(&mut page, &mut width, &mut line, &mut runs);
                    fit.pages.push(std::mem::take(&mut page));
                } else if size_tag == Some((*group, *kind)) && params.len() >= 2 {
                    // percent of the normal size; 101 leaves the size as it is
                    // (docs/research/2026-10-28-acnl-text-tags.md)
                    let value = u16::from_le_bytes([params[0], params[1]]);
                    if value != 101 {
                        percent = value;
                        scale = f64::from(value) / 100.0;
                    }
                } else if color_tag == Some((*group, *kind)) && params.len() >= 2 {
                    let value = u16::from_le_bytes([params[0], params[1]]);
                    // 0 is the project's default colour, as 0xFFFF ends a coloured run
                    color = (value != DEFAULT_COLOR && value != 0).then_some(value);
                } else {
                    let shown = crate::markup::print(std::slice::from_ref(token), profile);
                    let shown = shown.trim_start_matches('{').trim_end_matches('}');
                    push_run(&mut runs, shown, color, percent, true);
                    if let Some(room) = profile.variable_width(*group, *kind) {
                        width += f64::from(room) * scale;
                        line.push_str(&variable_name(profile, *group, *kind));
                    } else if profile.variable_groups.contains(group) {
                        line.push_str(&variable_name(profile, *group, *kind));
                        let note = "a variable is not counted".to_string();
                        if !fit.notes.contains(&note) {
                            fit.notes.push(note);
                        }
                    }
                }
            }
            Token::End { .. } => {}
            // Game Freak codes and private-use characters: no box measures them yet
            Token::Gf { .. } | Token::Pua(_) => {
                let shown = crate::markup::print(std::slice::from_ref(token), profile);
                let shown = shown.trim_start_matches('{').trim_end_matches('}');
                push_run(&mut runs, shown, color, percent, true);
            }
        }
    }
    // the last line, unless the message ended right after a page break
    if width > 0.0 || !line.is_empty() || !page.is_empty() || fit.pages.is_empty() {
        end_line(&mut page, &mut width, &mut line, &mut runs);
    }
    if !page.is_empty() {
        fit.pages.push(page);
    }
    fit
}

/// How a variable shows in a line's text: ‹player›, or ‹5.30› without a name.
fn variable_name(profile: &Profile, group: u16, kind: u16) -> String {
    match profile.tag(group, kind) {
        Some(named) => format!("‹{}›", named.name),
        None => format!("‹{group}.{kind}›"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup;
    use crate::testing::bcfnt_bytes;

    fn acnl() -> &'static Profile {
        Profile::for_title(Some(0x0004_0000_0019_8F00))
    }

    fn font() -> FontWidths {
        // every letter is 10 px, the fallback '?' 7
        let mut widths = vec![('?', 7u8), (' ', 4)];
        widths.extend(('a'..='z').map(|c| (c, 10)));
        FontWidths::parse(&bcfnt_bytes(&widths)).unwrap()
    }

    fn fit(markup: &str, lines: Option<u32>, width: u32) -> Fit {
        let p = acnl();
        let tokens = markup::parse(markup, p).unwrap();
        let text_box = TextBox {
            lines,
            width,
            font: String::new(),
            choice_width: None,
            choice_tags: Vec::new(),
        };
        measure(&tokens, p, &text_box, &font())
    }

    fn widths(fit: &Fit) -> Vec<Vec<u32>> {
        fit.pages
            .iter()
            .map(|p| p.iter().map(|l| l.width).collect())
            .collect()
    }

    #[test]
    fn known_private_use_characters_show_as_glyphs() {
        let f = fit("a{pua:E08E}b{pua:E000}", Some(3), 320);
        assert!(
            f.pages[0][0].text.starts_with("a\u{2642}b"),
            "{:?}",
            f.pages[0][0].text
        );
    }

    #[test]
    fn three_lines_then_auto_page() {
        let f = fit("ab\ncd\nef\ngh\nij", Some(3), 320);
        assert_eq!(f.pages[1][1].text, "ij");
        assert_eq!(widths(&f), vec![vec![20, 20, 20], vec![20, 20]]);
        assert_eq!(f.over_count(), 0);
    }

    #[test]
    fn page_tag_starts_a_page() {
        let f = fit("ab{page}c\nd e", Some(3), 320);
        assert_eq!(widths(&f), vec![vec![20], vec![10, 24]]);
        // no empty page after a closing page tag
        assert_eq!(widths(&fit("ab{page}", Some(3), 320)), vec![vec![20]]);
        // without a line count, only the tag breaks pages
        assert_eq!(
            widths(&fit("a\nb\nc\nd", None, 256)),
            vec![vec![10, 10, 10, 10]]
        );
    }

    #[test]
    fn size_percent_scales_the_width() {
        let f = fit("{size:75}abcd{size:100}ab", Some(3), 320);
        assert_eq!(widths(&f), vec![vec![50]]);
    }

    #[test]
    fn variable_reserves_its_width() {
        let f = fit("hi {player}", Some(3), 320);
        assert_eq!(f.pages[0][0].text, "hi ‹player_nickname›");
        assert_eq!(widths(&f), vec![vec![20 + 4 + 80]]);
        assert!(f.notes.is_empty());
    }

    #[test]
    fn uncounted_variable_adds_a_note() {
        let f = fit("{5.30}{5.31}x", Some(3), 320);
        assert_eq!(widths(&f), vec![vec![10]]);
        assert_eq!(f.notes, vec!["a variable is not counted".to_string()]);
    }

    #[test]
    fn over_is_the_excess() {
        let f = fit("abcdefgh", Some(3), 50);
        assert_eq!(f.pages[0][0].over(), Some(30));
        assert_eq!(f.over_count(), 1);
        assert_eq!(
            LineFit {
                width: 50,
                limit: 50,
                ..LineFit::default()
            }
            .over(),
            None
        );
    }

    fn runs(fit: &Fit, page: usize, line: usize) -> Vec<(String, Option<u16>, u16, bool)> {
        fit.pages[page][line]
            .runs
            .iter()
            .map(|r| (r.text.clone(), r.color, r.size, r.marker))
            .collect()
    }

    #[test]
    fn runs_carry_colour_size_and_markers() {
        let f = fit(
            "a{color:2}bc{color:65535}d\n{size:150}e{pause:30}{player}",
            Some(3),
            320,
        );
        assert_eq!(
            runs(&f, 0, 0),
            vec![
                ("a".into(), None, 100, false),
                ("bc".into(), Some(2), 100, false),
                ("d".into(), None, 100, false),
            ]
        );
        // the colour and size carry over line breaks; tags show as markers
        assert_eq!(
            runs(&f, 0, 1),
            vec![
                ("e".into(), None, 150, false),
                ("wait_frames:30".into(), None, 150, true),
                ("player_nickname".into(), None, 150, true),
            ]
        );
        // the line text stays as before: variables only
        assert_eq!(f.pages[0][1].text, "e‹player_nickname›");
    }

    #[test]
    fn sizes_are_percent_of_normal() {
        // the game's own text repeats {size:150} up to seven times in one message, so the
        // values do not multiply; 101 leaves the size as it is
        let f = fit(
            "{size:150}a{size:150}b{size:100}c{size:200}{size:101}d",
            Some(3),
            320,
        );
        let sizes: Vec<u16> = f.pages[0][0].runs.iter().map(|r| r.size).collect();
        assert_eq!(sizes, vec![150, 100, 200]);
        assert_eq!(widths(&f), vec![vec![15 + 15 + 10 + 20]]);
    }

    #[test]
    fn colour_zero_is_the_default_colour() {
        let f = fit("{color:0}a{color:3}b", Some(3), 320);
        let colours: Vec<Option<u16>> = f.pages[0][0].runs.iter().map(|r| r.color).collect();
        assert_eq!(colours, vec![None, Some(3)]);
    }

    #[test]
    fn unknown_characters_use_the_fallback_width() {
        assert_eq!(widths(&fit("Жa", Some(3), 320)), vec![vec![17]]);
    }
}
