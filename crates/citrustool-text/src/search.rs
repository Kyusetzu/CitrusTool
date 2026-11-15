//! Searching a project's text, file by file.

use crate::markup;
use crate::project::TextProject;

/// What to look for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    pub text: String,
    /// A class id (`dialogue`, …); all editable classes when `None`.
    pub class: Option<String>,
    /// One part (language); all when `None`.
    pub part: Option<usize>,
    /// Match the markup (tags included) instead of the plain text.
    pub markup: bool,
}

/// One message that matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub class_label: String,
    pub part: usize,
    pub index: usize,
    pub label: Option<String>,
    /// The line of the message with the first match.
    pub line: String,
}

/// How a search went.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchSummary {
    pub files: usize,
    pub hits: usize,
    /// Files that could not be read, with why.
    pub unreadable: Vec<(String, String)>,
    pub cancelled: bool,
}

/// Searches `project`, calling `on_hit` per match; `cancel` is asked before each file.
pub fn search(
    project: &TextProject,
    query: &Query,
    cancel: &dyn Fn() -> bool,
    on_hit: &mut dyn FnMut(Hit),
) -> SearchSummary {
    let mut summary = SearchSummary::default();
    let needle = query.text.to_lowercase();
    if needle.is_empty() {
        return summary;
    }
    for entry in project.files() {
        let Some(class) = entry.class.as_ref().filter(|c| c.editable) else {
            continue;
        };
        if query.class.as_ref().is_some_and(|id| *id != class.id) {
            continue;
        }
        if cancel() {
            summary.cancelled = true;
            break;
        }
        summary.files += 1;
        let file = match project.load(&entry.path) {
            Ok(file) => file,
            Err(err) => {
                summary
                    .unreadable
                    .push((entry.path.clone(), err.to_string()));
                continue;
            }
        };
        for (part, msbt) in file.parts.iter().enumerate() {
            if query.part.is_some_and(|p| p != part) {
                continue;
            }
            for (index, message) in msbt.messages.iter().enumerate() {
                let haystack = if query.markup {
                    markup::print(message.tokens(), project.profile)
                } else {
                    message.plain_text()
                };
                let Some(line) = haystack
                    .lines()
                    .find(|line| line.to_lowercase().contains(&needle))
                else {
                    continue;
                };
                summary.hits += 1;
                on_hit(Hit {
                    path: entry.path.clone(),
                    class_label: class.label.clone(),
                    part,
                    index,
                    label: msbt.labels.get(index).cloned().flatten(),
                    line: line.to_string(),
                });
            }
        }
    }
    summary
}

/// A replacement in markup: `pattern` (plain text, or a regular expression with `regex`, whose
/// `with` may name groups as `$1` or `${name}`), case-sensitive with `case`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Replace {
    pub pattern: String,
    pub regex: bool,
    pub case: bool,
    pub with: String,
}

impl Replace {
    /// The pattern compiled once, for many messages; why it is not one otherwise.
    pub fn compile(&self) -> Result<Replacer, String> {
        if self.pattern.is_empty() {
            return Err("there is nothing to look for".into());
        }
        let pattern = if self.regex {
            self.pattern.clone()
        } else {
            regex::escape(&self.pattern)
        };
        let re = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!self.case)
            .size_limit(1 << 20)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Replacer {
            re,
            regex: self.regex,
            with: self.with.clone(),
        })
    }
}

/// A [`Replace`] compiled: see [`Replacer::replace_in`].
#[derive(Debug, Clone)]
pub struct Replacer {
    re: regex::Regex,
    regex: bool,
    with: String,
}

/// `markup` with every match outside its tags replaced, and how many were (see
/// [`Replacer::replace_in`]); compiles the pattern for this one call.
pub fn replace_in(markup: &str, r: &Replace) -> Result<(String, usize), String> {
    Ok(r.compile()?.replace_in(markup))
}

impl Replacer {
    /// How many matches `markup` has outside its tags (empty ones not counted).
    pub fn count(&self, markup: &str) -> usize {
        pieces(markup)
            .into_iter()
            .map(|piece| match piece {
                Piece::Tag(_) => 0,
                Piece::Text { text, .. } => {
                    self.re.find_iter(&text).filter(|m| !m.is_empty()).count()
                }
            })
            .sum()
    }

    /// `markup` with every match outside its tags replaced, and how many were. Each text piece
    /// between tags is searched on its own, so `^` and `$` anchor at a tag as at the message's
    /// start and end; empty matches are skipped (neither counted nor replaced).
    pub fn replace_in(&self, markup: &str) -> (String, usize) {
        let re = &self.re;
        let mut out = String::with_capacity(markup.len());
        let mut count = 0;
        for piece in pieces(markup) {
            match piece {
                Piece::Tag(tag) => out.push_str(tag),
                Piece::Text {
                    markup: as_written,
                    text,
                } => {
                    // an empty match (`^`, `$`, `\b`, `x*` between letters) replaces nothing
                    let mut replaced = String::with_capacity(text.len());
                    let mut last = 0;
                    let mut found = 0;
                    for caps in re.captures_iter(&text) {
                        let Some(m) = caps.get(0).filter(|m| !m.is_empty()) else {
                            continue;
                        };
                        found += 1;
                        replaced.push_str(&text[last..m.start()]);
                        if self.regex {
                            caps.expand(&self.with, &mut replaced);
                        } else {
                            replaced.push_str(&self.with);
                        }
                        last = m.end();
                    }
                    if found == 0 {
                        out.push_str(as_written);
                        continue;
                    }
                    replaced.push_str(&text[last..]);
                    count += found;
                    for c in replaced.chars() {
                        match c {
                            '{' => out.push_str("{{"),
                            '}' => out.push_str("}}"),
                            c => out.push(c),
                        }
                    }
                }
            }
        }
        (out, count)
    }
}

/// A piece of markup: a tag as written, or text as written and as it reads.
enum Piece<'a> {
    Tag(&'a str),
    Text { markup: &'a str, text: String },
}

/// `markup` cut into tags and the text between them; a tag runs to its first unescaped `}`.
fn pieces<'a>(markup: &'a str) -> Vec<Piece<'a>> {
    let bytes = markup.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut start) = (0, 0);
    let mut text = String::new();
    let flush = |out: &mut Vec<Piece<'a>>, text: &mut String, from: usize, to: usize| {
        if to > from {
            out.push(Piece::Text {
                markup: &markup[from..to],
                text: std::mem::take(text),
            });
        }
    };
    while i < markup.len() {
        let rest = &markup[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            text.push(char::from(bytes[i]));
            i += 2;
        } else if bytes[i] == b'{' {
            flush(&mut out, &mut text, start, i);
            let mut j = i + 1;
            while j < markup.len() && bytes[j] != b'}' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            let end = (j + 1).min(markup.len());
            let end = (end..=markup.len())
                .find(|&e| markup.is_char_boundary(e))
                .unwrap_or(markup.len());
            out.push(Piece::Tag(&markup[i..end]));
            i = end;
            start = end;
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            text.push(c);
            i += c.len_utf8();
        }
    }
    flush(&mut out, &mut text, start, markup.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Piece, message, msbt_raw, project_with, umsbt_bytes};

    const TALK: &str = "0000/romfs/Script/Talk/A.umsbt";
    const STR: &str = "0000/romfs/Script/Str/B.umsbt";

    fn project() -> (tempfile::TempDir, TextProject) {
        let talk = umsbt_bytes(&[
            msbt_raw(
                Some(&["001", "002"]),
                &[
                    message(&[Piece::T("Good morning!\nNice Weather.")]),
                    message(&[Piece::Tag(7, 0, &[20, 0, 0, 0]), Piece::T("Bye")]),
                ],
                &[],
            ),
            msbt_raw(
                Some(&["001", "002"]),
                &[
                    message(&[Piece::T("Buenos días")]),
                    message(&[Piece::T("weather")]),
                ],
                &[],
            ),
        ]);
        let strings = umsbt_bytes(&[msbt_raw(None, &[message(&[Piece::T("weather vane")])], &[])]);
        let dir = project_with(&[
            (TALK, talk),
            (STR, strings),
            ("0000/romfs/Script/Talk/Broken.umsbt", vec![1, 2, 3]),
        ]);
        let project = TextProject::open(dir.path(), Some(0x0004_0000_0019_8F00)).unwrap();
        (dir, project)
    }

    fn run(project: &TextProject, query: Query) -> (Vec<Hit>, SearchSummary) {
        let mut hits = Vec::new();
        let summary = search(project, &query, &|| false, &mut |h| hits.push(h));
        (hits, summary)
    }

    #[test]
    fn search_finds_case_insensitively_in_plain_text() {
        let (_dir, project) = project();
        let (hits, summary) = run(
            &project,
            Query {
                text: "WEATHER".into(),
                ..Query::default()
            },
        );
        let found: Vec<(&str, usize, usize, Option<&str>, &str)> = hits
            .iter()
            .map(|h| {
                (
                    h.path.as_str(),
                    h.part,
                    h.index,
                    h.label.as_deref(),
                    h.line.as_str(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                (STR, 0, 0, None, "weather vane"),
                (TALK, 0, 0, Some("001"), "Nice Weather."),
                (TALK, 1, 1, Some("002"), "weather"),
            ]
        );
        assert_eq!(hits[1].class_label, "Dialogue");
        assert_eq!((summary.files, summary.hits), (3, 3));
        assert_eq!(summary.unreadable.len(), 1);
        let (hits, _) = run(
            &project,
            Query {
                text: "weather".into(),
                class: Some("strings".into()),
                ..Query::default()
            },
        );
        assert_eq!(hits.len(), 1);
        let (hits, _) = run(
            &project,
            Query {
                text: "weather".into(),
                part: Some(1),
                ..Query::default()
            },
        );
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn markup_search_finds_tags() {
        let (_dir, project) = project();
        let (hits, _) = run(
            &project,
            Query {
                text: "{wait_frames".into(),
                ..Query::default()
            },
        );
        assert!(hits.is_empty());
        let (hits, _) = run(
            &project,
            Query {
                text: "{wait_frames".into(),
                markup: true,
                ..Query::default()
            },
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line, "{wait_frames:20}Bye");
    }

    #[test]
    fn search_stops_when_cancelled() {
        let (_dir, project) = project();
        let mut hits = Vec::new();
        let summary = search(
            &project,
            &Query {
                text: "e".into(),
                ..Query::default()
            },
            &|| true,
            &mut |h| hits.push(h),
        );
        assert!(summary.cancelled);
        assert!(hits.is_empty());
        assert_eq!(summary.files, 0);
    }

    fn plain(pattern: &str, with: &str) -> Replace {
        Replace {
            pattern: pattern.into(),
            with: with.into(),
            ..Replace::default()
        }
    }

    #[test]
    fn replace_skips_tags() {
        let (out, n) = replace_in(
            "color {color:2}color{/color} {f|color\\}x} x",
            &plain("color", "hue"),
        )
        .unwrap();
        assert_eq!(out, "hue {color:2}hue{/color} {f|color\\}x} x");
        assert_eq!(n, 2);
        // a match never spans a tag, and a brace in the replacement stays text
        let (out, n) = replace_in("ab{x}cd", &plain("bc", "?")).unwrap();
        assert_eq!((out.as_str(), n), ("ab{x}cd", 0));
        let (out, _) = replace_in("a {{b}}", &plain("a", "{y}")).unwrap();
        assert_eq!(out, "{{y}} {{b}}");
        // literal braces are text and can be found
        let (out, n) = replace_in("{{b}}", &plain("{b}", "c")).unwrap();
        assert_eq!((out.as_str(), n), ("c", 1));
    }

    #[test]
    fn replace_regex_groups() {
        let r = Replace {
            pattern: r"(\w+)@(?<n>\d+)".into(),
            regex: true,
            case: true,
            with: "${n}:$1".into(),
        };
        let (out, n) = replace_in("ab@12 {t:ab@12} cd@3", &r).unwrap();
        assert_eq!((out.as_str(), n), ("12:ab {t:ab@12} 3:cd", 2));
        // a plain pattern takes `$` and regex signs literally
        let (out, n) = replace_in("a.b a+b", &plain("a.b", "$1")).unwrap();
        assert_eq!((out.as_str(), n), ("$1 a+b", 1));
    }

    #[test]
    fn replace_invalid_regex_is_an_error() {
        let r = Replace {
            pattern: "(unclosed".into(),
            regex: true,
            ..Replace::default()
        };
        assert!(replace_in("x", &r).is_err());
        assert!(
            replace_in("x", &plain("", "y")).is_err(),
            "an empty pattern"
        );
    }

    #[test]
    fn replace_ignores_empty_matches() {
        for pattern in ["^", "$", r"\b", "x*", "()"] {
            let r = Replace {
                pattern: pattern.into(),
                regex: true,
                with: "#".into(),
                ..Replace::default()
            };
            let (out, n) = replace_in("ab cd{t}ef", &r).unwrap();
            assert_eq!((out.as_str(), n), ("ab cd{t}ef", 0), "{pattern}");
        }
        // `^` and `$` anchor at each text piece between tags
        let r = Replace {
            pattern: "^a|f$".into(),
            regex: true,
            with: "#".into(),
            ..Replace::default()
        };
        assert_eq!(replace_in("ab{t}af", &r).unwrap(), ("#b{t}##".into(), 3));
        // a pattern that can be empty still replaces where it is not
        let r = Replace {
            pattern: "x*".into(),
            regex: true,
            with: "#".into(),
            ..Replace::default()
        };
        assert_eq!(replace_in("axxb", &r).unwrap(), ("a#b".into(), 1));
    }

    #[test]
    fn replace_counts() {
        let (out, n) = replace_in("Aa aA {a}", &plain("a", "b")).unwrap();
        assert_eq!((out.as_str(), n), ("bb bb {a}", 4));
        let mut r = plain("a", "b");
        r.case = true;
        let (out, n) = replace_in("Aa aA {a}", &r).unwrap();
        assert_eq!((out.as_str(), n), ("Ab bA {a}", 2));
        let (out, n) = replace_in("none here", &plain("zz", "b")).unwrap();
        assert_eq!((out.as_str(), n), ("none here", 0));
    }

    #[test]
    fn a_compiled_pattern_counts_and_replaces_as_replace_in() {
        let mut r = plain("a", "b");
        let compiled = r.compile().unwrap();
        for markup in ["Aa aA {a}", "none here", "{a}a{/a}"] {
            let (out, n) = replace_in(markup, &r).unwrap();
            assert_eq!(compiled.replace_in(markup), (out, n));
            assert_eq!(compiled.count(markup), n);
        }
        r.regex = true;
        r.pattern = "x*".into();
        assert_eq!(
            r.compile().unwrap().count("abc"),
            0,
            "empty matches are not counted"
        );
        r.pattern = "(".into();
        assert!(r.compile().is_err());
    }
}
