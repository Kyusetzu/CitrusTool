//! The fit check: how wide each line of a message is drawn and where its pages break.

use crate::bcfnt::FontWidths;
use crate::lms::Token;
use crate::profile::{Profile, TextBox};

/// One line: its width and the box's limit, in pixels, and its text (a variable shown as
/// ‹name›).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineFit {
    pub width: u32,
    pub limit: u32,
    pub text: String,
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
    let mut fit = Fit::default();
    let mut page: Vec<LineFit> = Vec::new();
    let mut width = 0.0f64;
    let mut line = String::new();
    let mut scale = 1.0f64;
    let limit = text_box.width;
    let end_line = |page: &mut Vec<LineFit>, width: &mut f64, line: &mut String| {
        page.push(LineFit {
            width: width.round() as u32,
            limit,
            text: std::mem::take(line),
        });
        *width = 0.0;
    };
    for token in tokens {
        match token {
            Token::Text(text) => {
                for c in text.chars() {
                    if c == '\n' {
                        end_line(&mut page, &mut width, &mut line);
                        if text_box.lines.is_some_and(|n| page.len() as u32 >= n) {
                            fit.pages.push(std::mem::take(&mut page));
                        }
                    } else {
                        width += f64::from(font.advance(c)) * scale;
                        line.push(c);
                    }
                }
            }
            Token::Tag {
                group,
                kind,
                params,
            } => {
                if profile.is_page(*group, *kind) {
                    end_line(&mut page, &mut width, &mut line);
                    fit.pages.push(std::mem::take(&mut page));
                } else if size_tag == Some((*group, *kind)) && params.len() >= 2 {
                    scale = f64::from(u16::from_le_bytes([params[0], params[1]])) / 100.0;
                } else if let Some(room) = profile.variable_width(*group, *kind) {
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
            Token::End { .. } => {}
        }
    }
    // the last line, unless the message ended right after a page break
    if width > 0.0 || !line.is_empty() || !page.is_empty() || fit.pages.is_empty() {
        end_line(&mut page, &mut width, &mut line);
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
        assert_eq!(f.pages[0][0].text, "hi ‹player›");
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
                text: String::new(),
            }
            .over(),
            None
        );
    }

    #[test]
    fn unknown_characters_use_the_fallback_width() {
        assert_eq!(widths(&fit("Жa", Some(3), 320)), vec![vec![17]]);
    }
}
