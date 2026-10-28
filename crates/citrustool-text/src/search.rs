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
}
