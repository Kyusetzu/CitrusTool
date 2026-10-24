//! What every front end of CitrusTool-Text shows the same way: opening a project's text, the
//! fit check as text, and what a save did.

use std::path::Path;

use citrustool_text::TextError;
use citrustool_text::measure::Fit;
use citrustool_text::project::{SaveReport, TextEntry, TextProject};

use crate::front::listing::project_title;

/// The text of the project at `dir`, with the profile of its title.
pub fn open(dir: &Path) -> Result<TextProject, TextError> {
    TextProject::open(dir, project_title(dir).title_id)
}

/// The class label of a listed file ("Dialogue"), or "Text file" without a class.
pub fn class_word(entry: &TextEntry) -> &str {
    entry
        .class
        .as_ref()
        .map_or("Text file", |c| c.label.as_str())
}

/// The widths of each page, e.g. "page 1: 212, 180 of 320 px · page 2: 90 of 320 px".
pub fn fit_summary(fit: &Fit) -> String {
    fit.pages
        .iter()
        .enumerate()
        .map(|(p, lines)| {
            let widths: Vec<String> = lines.iter().map(|l| l.width.to_string()).collect();
            let limit = lines.first().map_or(0, |l| l.limit);
            format!("page {}: {} of {limit} px", p + 1, widths.join(", "))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One sentence per line that is too wide, then the notes.
pub fn fit_problems(fit: &Fit) -> Vec<String> {
    let mut out = Vec::new();
    for (p, lines) in fit.pages.iter().enumerate() {
        for (l, line) in lines.iter().enumerate() {
            if let Some(over) = line.over() {
                out.push(format!(
                    "page {}, line {} is {over} px too wide",
                    p + 1,
                    l + 1
                ));
            }
        }
    }
    out.extend(fit.notes.iter().cloned());
    out
}

/// What a save did: "3 messages changed · 7.5 KB (original 7.4 KB)".
pub fn save_summary(report: &SaveReport) -> String {
    let messages = match report.changed {
        1 => "1 message changed".to_string(),
        n => format!("{n} messages changed"),
    };
    format!(
        "{messages} · {} (original {})",
        crate::deliver::size_text(report.size),
        crate::deliver::size_text(report.original_size)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_text::measure::LineFit;

    #[test]
    fn fit_reads_per_page_and_names_each_wide_line() {
        let fit = Fit {
            pages: vec![
                vec![
                    LineFit {
                        width: 212,
                        limit: 320,
                    },
                    LineFit {
                        width: 335,
                        limit: 320,
                    },
                ],
                vec![LineFit {
                    width: 90,
                    limit: 320,
                }],
            ],
            notes: vec!["a variable is not counted".into()],
        };
        assert_eq!(
            fit_summary(&fit),
            "page 1: 212, 335 of 320 px · page 2: 90 of 320 px"
        );
        assert_eq!(
            fit_problems(&fit),
            vec![
                "page 1, line 2 is 15 px too wide",
                "a variable is not counted"
            ]
        );
    }

    #[test]
    fn save_summary_counts_messages_and_sizes() {
        let report = SaveReport {
            changed: 1,
            size: 2048,
            original_size: 1024,
            ..SaveReport::default()
        };
        assert_eq!(
            save_summary(&report),
            "1 message changed · 2.0 KB (original 1.0 KB)"
        );
    }
}
