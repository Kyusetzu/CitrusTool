//! A message's changes against its original, word by word: what the editor's Diff toggle shows.

use similar::{ChangeTag, TextDiff};

/// A piece of the diff, in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Same(String),
    Added(String),
    Removed(String),
}

/// The words of markup: a tag (`{…}`, escapes inside kept) is one word, as is a run of spaces,
/// a run of punctuation (`{{` and `}}` count as punctuation) and a run of other characters, so
/// "there," is "there" and ",".
fn words<'a>(markup: &'a str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let bytes = markup.as_bytes();
    let mut i = 0;
    let mut start = 0;
    // 0: none yet, 1: spaces, 2: other text, 3: punctuation
    let mut run = 0u8;
    let cut = |out: &mut Vec<&'a str>, from: &mut usize, to: usize| {
        if to > *from {
            out.push(&markup[*from..to]);
        }
        *from = to;
    };
    while i < markup.len() {
        let rest = &markup[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            if run != 3 {
                cut(&mut out, &mut start, i);
                run = 3;
            }
            i += 2;
        } else if bytes[i] == b'{' {
            cut(&mut out, &mut start, i);
            let mut j = i + 1;
            while j < markup.len() {
                match bytes[j] {
                    b'\\' => j += 2,
                    b'}' => break,
                    _ => j += 1,
                }
            }
            let end = (j + 1).min(markup.len());
            // an escape before the end can leave `j` inside a character
            let end = (end..=markup.len())
                .find(|&e| markup.is_char_boundary(e))
                .unwrap_or(markup.len());
            cut(&mut out, &mut start, end);
            i = end;
            run = 0;
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            let kind = if c.is_whitespace() {
                1
            } else if c.is_alphanumeric() {
                2
            } else {
                3
            };
            if kind != run {
                cut(&mut out, &mut start, i);
                run = kind;
            }
            i += c.len_utf8();
        }
    }
    cut(&mut out, &mut start, markup.len());
    out
}

/// The word-level diff of two markups; a tag is always whole, never split.
pub fn message_diff(original: &str, now: &str) -> Vec<Span> {
    let old = words(original);
    let new = words(now);
    let diff = TextDiff::from_slices(&old, &new);
    let mut spans: Vec<Span> = Vec::new();
    for change in diff.iter_all_changes() {
        let text = change.value();
        match (change.tag(), spans.last_mut()) {
            (ChangeTag::Equal, Some(Span::Same(s)))
            | (ChangeTag::Insert, Some(Span::Added(s)))
            | (ChangeTag::Delete, Some(Span::Removed(s))) => s.push_str(text),
            (ChangeTag::Equal, _) => spans.push(Span::Same(text.to_string())),
            (ChangeTag::Insert, _) => spans.push(Span::Added(text.to_string())),
            (ChangeTag::Delete, _) => spans.push(Span::Removed(text.to_string())),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_is_a_word_of_its_own() {
        assert_eq!(
            message_diff("Hello there", "Hello there,"),
            vec![Span::Same("Hello there".into()), Span::Added(",".into())]
        );
        assert_eq!(
            message_diff("Wait... what?!", "Wait... who?!"),
            vec![
                Span::Same("Wait... ".into()),
                Span::Removed("what".into()),
                Span::Added("who".into()),
                Span::Same("?!".into()),
            ]
        );
    }

    #[test]
    fn diff_marks_words_and_keeps_tags_whole() {
        let spans = message_diff(
            "Hello {player}, the cat sat.",
            "Hello {player:2}, the dog sat.",
        );
        assert_eq!(
            spans,
            vec![
                Span::Same("Hello ".into()),
                Span::Removed("{player}".into()),
                Span::Added("{player:2}".into()),
                Span::Same(", the ".into()),
                Span::Removed("cat".into()),
                Span::Added("dog".into()),
                Span::Same(" sat.".into()),
            ]
        );
        // equal text is one span; a tag with an escaped brace stays whole
        assert_eq!(message_diff("a b", "a b"), vec![Span::Same("a b".into())]);
        let spans = message_diff("x {f|a\\}b} y", "x y");
        assert!(
            spans
                .iter()
                .any(|s| matches!(s, Span::Removed(r) if r.contains("{f|a\\}b}"))),
            "{spans:?}"
        );
        // literal braces are text (punctuation), not tags
        assert_eq!(words("{{a}} b"), vec!["{{", "a", "}}", " ", "b"]);
        // an unclosed tag runs to the end
        assert_eq!(words("a {b"), vec!["a", " ", "{b"]);
    }
}
