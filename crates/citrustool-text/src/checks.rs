//! Checks over a whole text file for the expert's Limits and Tags tabs: lines past the text box,
//! characters the font lacks, label rules, tags the project's MSBP does not list, the file's size;
//! and how often each tag is used.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::bcfnt::FontWidths;
use crate::lms::{TextFile, Token};
use crate::measure::measure;
use crate::msbp::Catalogue;
use crate::profile::{Profile, TextBox};

/// What a [`Violation`] breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rule {
    /// A line wider than the text box.
    BoxWidth,
    /// A page with more lines than the box, so the game turns a short rest onto a page of its own.
    BoxLines,
    /// An answer of a choice menu wider than the menu (only where the profile states its width).
    ChoiceWidth,
    /// A character the class's font has no glyph for.
    MissingGlyph,
    /// A message without a label in a file that labels its messages.
    LabelEmpty,
    /// A label a message before already has.
    LabelDuplicate,
    /// A label with characters LBL1 cannot hold as written: non-ASCII or control characters.
    LabelChars,
    /// A tag the project's MSBP does not list.
    UnknownTag,
    /// The file is larger than the game keeps for it.
    FileSize,
}

/// One broken rule: where (part and message index; both `None` for a file-wide rule such as
/// [`Rule::FileSize`]) and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub part: Option<usize>,
    pub message: Option<usize>,
    pub rule: Rule,
    pub detail: String,
}

/// How often a tag opens in a file, over all parts. `name` is left for the caller, who knows the
/// profile and catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagUse {
    pub group: u16,
    pub kind: u16,
    pub name: Option<String>,
    pub count: usize,
}

/// The tags of `file` with their counts, by group and type.
pub fn tag_uses(file: &TextFile) -> Vec<TagUse> {
    let mut counts: BTreeMap<(u16, u16), usize> = BTreeMap::new();
    for message in file.parts.iter().flat_map(|p| &p.messages) {
        for token in message.tokens() {
            if let Token::Tag { group, kind, .. } = token {
                *counts.entry((*group, *kind)).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .map(|((group, kind), count)| TagUse {
            group,
            kind,
            name: None,
            count,
        })
        .collect()
}

/// Every rule `file` breaks. `path` is the file's RomFS-relative path (a project-relative one
/// works too); `font` is its class's font; `size_limit` what the game keeps for the file.
pub fn check(
    file: &TextFile,
    path: &str,
    profile: &Profile,
    font: Option<&FontWidths>,
    catalogue: Option<&Catalogue>,
    size_limit: Option<u64>,
) -> Vec<Violation> {
    let checker = Checker::new(path, profile, font, catalogue);
    let mut out = Vec::new();
    for (part, msbt) in file.parts.iter().enumerate() {
        let mut found: Vec<Violation> = msbt
            .messages
            .iter()
            .enumerate()
            .flat_map(|(message, m)| checker.message(part, message, m.tokens()))
            .collect();
        found.extend(label_violations(&msbt.labels, part));
        order(&mut found);
        out.extend(found);
    }
    if let Some(v) = size_limit.and_then(|limit| size_violation(file.to_bytes().len(), limit)) {
        out.insert(0, v);
    }
    out
}

/// The order [`check`] gives one part's violations in: by message, then rule (labels after the
/// message rules they share a message with, as found).
pub fn order(part: &mut [Violation]) {
    part.sort_by_key(|v| (v.message, v.rule));
}

/// The per-message rules of a file, set up once: so an editor can check only the messages that
/// changed. [`check`] is this over every message, plus [`label_violations`] and
/// [`size_violation`].
pub struct Checker<'a> {
    profile: &'a Profile,
    font: Option<&'a FontWidths>,
    text_box: Option<(&'a TextBox, &'a FontWidths)>,
    known: Option<HashSet<(u16, u16)>>,
}

impl<'a> Checker<'a> {
    /// The checks of the file at `path` (see [`check`]).
    pub fn new(
        path: &str,
        profile: &'a Profile,
        font: Option<&'a FontWidths>,
        catalogue: Option<&Catalogue>,
    ) -> Checker<'a> {
        let rel = path.split_once("/romfs/").map_or(path, |(_, rel)| rel);
        let text_box = profile
            .class_of(rel)
            .and_then(|c| c.text_box.as_ref())
            .zip(font);
        let known = catalogue.filter(|c| !c.groups.is_empty()).map(|c| {
            c.groups
                .iter()
                .flat_map(|g| g.tags.iter().map(|t| (g.index, t.index)))
                .collect()
        });
        Checker {
            profile,
            font,
            text_box,
            known,
        }
    }

    /// The rules message `message` of part `part` breaks with `tokens`: text box, glyphs and
    /// tags (labels and size are the file's).
    pub fn message(&self, part: usize, message: usize, tokens: &[Token]) -> Vec<Violation> {
        let mut found = Vec::new();
        let mut add = |rule: Rule, detail: String| {
            found.push(Violation {
                part: Some(part),
                message: Some(message),
                rule,
                detail,
            })
        };
        if let Some((text_box, font)) = self.text_box {
            fit_rules(tokens, self.profile, text_box, font, &mut add);
        }
        if let Some(font) = self.font {
            let mut missing: Vec<char> = Vec::new();
            for token in tokens {
                if let Token::Text(text) = token {
                    for c in text.chars() {
                        if c != '\n' && !font.has(c) && !missing.contains(&c) {
                            missing.push(c);
                        }
                    }
                }
            }
            if !missing.is_empty() {
                let list: Vec<String> = missing
                    .iter()
                    .map(|c| format!("{c} (U+{:04X})", u32::from(*c)))
                    .collect();
                add(
                    Rule::MissingGlyph,
                    format!("the font has no glyph for {}", list.join(", ")),
                );
            }
        }
        if let Some(known) = &self.known {
            let mut seen = BTreeSet::new();
            for token in tokens {
                let (group, kind, closing) = match token {
                    Token::Tag { group, kind, .. } => (*group, *kind, ""),
                    Token::End { group, kind } => (*group, *kind, "/"),
                    Token::Text(_) | Token::Gf { .. } | Token::Pua(_) => continue,
                };
                if !known.contains(&(group, kind)) && seen.insert((group, kind)) {
                    add(
                        Rule::UnknownTag,
                        format!("{{{closing}{group}.{kind}}} is not in the project's MSBP"),
                    );
                }
            }
        }
        found
    }
}

/// The label rules of part `part` (see [`Rule::LabelEmpty`] and the two after it).
pub fn label_violations(labels: &[Option<String>], part: usize) -> Vec<Violation> {
    let mut found = Vec::new();
    label_rules(labels, part, &mut found);
    found
}

/// [`Rule::FileSize`] for a file of `size` bytes, when the game keeps less than that.
pub fn size_violation(size: usize, limit: u64) -> Option<Violation> {
    let size = size as u64;
    (size > limit).then(|| Violation {
        part: None,
        message: None,
        rule: Rule::FileSize,
        detail: format!("the file is {size} bytes; the game keeps {limit} bytes for it"),
    })
}

/// The text box rules of one message: its lines and pages; with a choice width (and the tags that
/// open a menu) stated, the lines after a menu tag are its answers, measured against that width
/// alone. Without one, the answers are lines like any other.
fn fit_rules(
    tokens: &[Token],
    profile: &Profile,
    text_box: &TextBox,
    font: &FontWidths,
    add: &mut dyn FnMut(Rule, String),
) {
    let choice = text_box.choice_width.and_then(|width| {
        let at = tokens.iter().position(|t| {
            matches!(t, Token::Tag { group, kind, .. }
                if text_box.choice_tags.contains(&(*group, *kind)))
        })?;
        Some((at, width))
    });
    let (body, answers) = match choice {
        Some((at, _)) => (&tokens[..at], &tokens[at + 1..]),
        None => (tokens, &[][..]),
    };
    let fit = measure(body, profile, text_box, font);
    let mut number = 0;
    for (p, page) in fit.pages.iter().enumerate() {
        for (l, line) in page.iter().enumerate() {
            number += 1;
            if let Some(over) = line.over() {
                add(
                    Rule::BoxWidth,
                    format!(
                        "page {}, line {} (line {number}): {} px of {} ({over} px over)",
                        p + 1,
                        l + 1,
                        line.width,
                        line.limit
                    ),
                );
            }
        }
    }
    if let Some(lines) = text_box.lines.filter(|&n| n > 0) {
        let unpaged = TextBox {
            lines: None,
            ..text_box.clone()
        };
        let pages = measure(body, profile, &unpaged, font).pages;
        for (p, page) in pages.iter().enumerate() {
            let count = page.len() as u32;
            if count > lines && count % lines != 0 {
                add(
                    Rule::BoxLines,
                    format!(
                        "page {} has {count} lines; the box shows {lines}, so the last {} \
                         stand on a page of their own",
                        p + 1,
                        count % lines
                    ),
                );
            }
        }
    }
    if let Some((_, width)) = choice.filter(|_| !answers.is_empty()) {
        let unpaged = TextBox {
            lines: None,
            width,
            ..text_box.clone()
        };
        let fit = measure(answers, profile, &unpaged, font);
        let lines = fit
            .pages
            .iter()
            .flatten()
            .filter(|l| !l.text.is_empty() || l.width > 0);
        for (a, line) in lines.enumerate() {
            if let Some(over) = line.over() {
                add(
                    Rule::ChoiceWidth,
                    format!(
                        "answer {}: {} px of {} ({over} px over)",
                        a + 1,
                        line.width,
                        line.limit
                    ),
                );
            }
        }
    }
}

/// LibMessageStudio labels: present once a file labels any message, unique, printable ASCII.
fn label_rules(labels: &[Option<String>], part: usize, found: &mut Vec<Violation>) {
    if labels.iter().all(Option::is_none) {
        return;
    }
    let mut seen = HashSet::new();
    for (message, label) in labels.iter().enumerate() {
        let mut add = |rule: Rule, detail: String| {
            found.push(Violation {
                part: Some(part),
                message: Some(message),
                rule,
                detail,
            })
        };
        match label.as_deref() {
            None | Some("") => add(Rule::LabelEmpty, "the message has no label".into()),
            Some(label) => {
                if !seen.insert(label) {
                    add(
                        Rule::LabelDuplicate,
                        format!("the label {label} is used before"),
                    );
                }
                let bad: String = label
                    .chars()
                    .filter(|c| !c.is_ascii() || c.is_ascii_control())
                    .collect();
                if !bad.is_empty() {
                    add(
                        Rule::LabelChars,
                        format!(
                            "the label {label:?} holds {bad:?}; labels store printable ASCII only"
                        ),
                    );
                }
            }
        }
    }
}

/// The yardstick of a Game Freak text file, from its original: no box size can be read from the
/// game's data, so a changed line is measured against the file's own lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GfBox {
    /// The widest original line, in pixels with a font, else in characters.
    pub width: u32,
    /// The most lines on one original page.
    pub lines: u32,
    /// Whether `width` is in pixels.
    pub pixels: bool,
}

/// The widths of the lines of one Game Freak message and the line counts of its pages; the
/// characters `font` lacks go to `missing`. Word and number codes count nothing; `\n` ends a
/// line, 0xBE00 and 0xBE01 a line and a page.
fn gf_measure(
    tokens: &[Token],
    font: Option<&FontWidths>,
    missing: &mut Vec<char>,
) -> (Vec<u32>, Vec<u32>) {
    let mut put = |c: char, width: &mut u32| {
        if let Some(f) = font {
            if !f.has(c) && !missing.contains(&c) {
                missing.push(c);
            }
            *width += f.advance(c);
        } else {
            *width += 1;
        }
    };
    let (mut widths, mut pages) = (Vec::new(), Vec::new());
    let (mut width, mut lines) = (0, 1);
    for t in tokens {
        match t {
            Token::Text(s) => {
                for c in s.chars() {
                    if c == '\n' {
                        widths.push(std::mem::take(&mut width));
                        lines += 1;
                    } else {
                        put(c, &mut width);
                    }
                }
            }
            Token::Pua(u) => {
                let c = crate::gfcodes::glyph(*u)
                    .or_else(|| char::from_u32(u32::from(*u)))
                    .unwrap_or('?');
                put(c, &mut width);
            }
            Token::Gf {
                code: 0xBE00 | 0xBE01,
                ..
            } => {
                widths.push(std::mem::take(&mut width));
                pages.push(std::mem::replace(&mut lines, 1));
            }
            _ => {}
        }
    }
    widths.push(width);
    pages.push(lines);
    (widths, pages)
}

/// The yardstick of `original` (a Game Freak text file): its widest line and fullest page.
pub fn gf_box(original: &TextFile, font: Option<&FontWidths>) -> GfBox {
    let mut b = GfBox {
        width: 0,
        lines: 0,
        pixels: font.is_some(),
    };
    for m in original.parts.iter().flat_map(|p| &p.messages) {
        let (widths, pages) = gf_measure(m.tokens(), font, &mut Vec::new());
        b.width = b.width.max(widths.into_iter().max().unwrap_or(0));
        b.lines = b.lines.max(pages.into_iter().max().unwrap_or(0));
    }
    b
}

/// The rules the changed lines of the Game Freak text `file` break against `base` (from
/// [`gf_box`] of `original`): wider than any original line, more lines on a page than any original
/// page, and with a font, characters it lacks. Lines as in the original are not judged.
pub fn gf_limits(
    file: &TextFile,
    original: &TextFile,
    base: &GfBox,
    font: Option<&FontWidths>,
) -> Vec<Violation> {
    let mut out = Vec::new();
    let Some(part) = file.parts.first() else {
        return out;
    };
    for (i, m) in part.messages.iter().enumerate() {
        let was = original.parts.first().and_then(|p| p.messages.get(i));
        if was.is_some_and(|w| w.tokens() == m.tokens()) {
            continue;
        }
        let mut missing = Vec::new();
        let (widths, pages) = gf_measure(m.tokens(), font, &mut missing);
        // what the original line already lacked is no finding of the edit
        if let Some(was) = was {
            let mut before = Vec::new();
            gf_measure(was.tokens(), font, &mut before);
            missing.retain(|c| !before.contains(c));
        }
        let mut add = |rule, detail: String| {
            out.push(Violation {
                part: Some(0),
                message: Some(i),
                rule,
                detail,
            })
        };
        let unit = if base.pixels { "px" } else { "characters" };
        let wide = widths.into_iter().max().unwrap_or(0);
        if wide > base.width {
            add(
                Rule::BoxWidth,
                format!(
                    "wider than any original line of this file ({wide} > {} {unit})",
                    base.width
                ),
            );
        }
        let full = pages.into_iter().max().unwrap_or(0);
        if full > base.lines {
            add(
                Rule::BoxLines,
                format!(
                    "more lines on a page than any original page of this file ({full} > {})",
                    base.lines
                ),
            );
        }
        if !missing.is_empty() {
            let list: Vec<String> = missing
                .iter()
                .map(|c| format!("{c} (U+{:04X})", u32::from(*c)))
                .collect();
            add(
                Rule::MissingGlyph,
                format!("the font has no glyph for {}", list.join(", ")),
            );
        }
    }
    out
}

#[cfg(test)]
#[path = "checks_tests.rs"]
mod tests;
