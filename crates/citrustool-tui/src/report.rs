//! The report view: an action's notes, its text, and its result line.

use std::cell::Cell;

use citrustool::ops::Outcome;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph};

/// The lines of a report: notes (yellow), the text, then the result line (green or red).
pub fn lines(title: &str, outcome: &Result<Outcome, String>) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    match outcome {
        Err(error) => {
            for line in error.lines() {
                lines.push(Line::styled(line.to_string(), Style::new().fg(Color::Red)));
            }
        }
        Ok(outcome) => {
            for note in &outcome.notes {
                lines.push(Line::styled(note.clone(), Style::new().fg(Color::Yellow)));
            }
            if !outcome.notes.is_empty() {
                lines.push(Line::from(""));
            }
            lines.extend(
                outcome
                    .text
                    .lines()
                    .map(|line| Line::from(line.to_string())),
            );
            let verifying = title.starts_with("verify");
            match &outcome.failure {
                Some(failure) if verifying => lines.push(Line::styled(
                    format!("problems found: {failure:#}"),
                    Style::new().fg(Color::Red),
                )),
                Some(failure) => lines.push(Line::styled(
                    format!("{failure:#}"),
                    Style::new().fg(Color::Red),
                )),
                None if verifying => {
                    lines.push(Line::styled("verified", Style::new().fg(Color::Green)))
                }
                None => {}
            }
        }
    }
    lines
}

/// Draws `lines` into `area` from line `scroll` (clamped so the last line can reach the bottom),
/// and records the visible height and the line count in `view` for paging. Only the visible lines
/// are rendered, so the length of a report does not matter.
pub fn draw(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lines: &[Line<'static>],
    scroll: usize,
    view: &Cell<(usize, usize)>,
) {
    let height = usize::from(area.height.saturating_sub(2));
    view.set((height, lines.len()));
    let start = scroll.min(lines.len().saturating_sub(height));
    let visible = lines[start..(start + height).min(lines.len())].to_vec();
    frame.render_widget(
        Paragraph::new(visible).block(Block::bordered().title(format!(" {title} - Esc back "))),
        area,
    );
}

#[cfg(test)]
mod tests {
    use crate::app::tests::{key, screen};
    use crate::app::{App, Screen};
    use crate::browser::tests::fixture;
    use ratatui::crossterm::event::KeyCode;
    use std::path::Path;

    fn app_at(dir: &Path, keys: &Path, name: &str) -> App {
        let mut app = App::new(dir.into(), Some(keys.into()));
        app.run_now = true;
        while app.browser.selected().unwrap().name != name {
            app.handle(key(KeyCode::Down));
        }
        app
    }

    #[test]
    fn info_report_shows_the_cli_text() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('i')));
        let text = screen(&app, 100, 40);
        assert!(text.contains("Title ID"), "{text}");
        assert!(text.contains("0004000000ABC000"), "{text}");
        app.handle(key(KeyCode::Esc));
        assert!(matches!(app.screen, Screen::Browser));
        assert_eq!(app.browser.selected().unwrap().name, "game.cia");
    }

    #[test]
    fn info_of_a_project_shows_its_manifest() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('i')));
        assert!(screen(&app, 100, 40).contains("container"));
    }

    #[test]
    fn verify_marks_problems() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('v')));
        let text = screen(&app, 100, 60);
        assert!(text.contains("verified"), "{text}");
        let mut bytes = std::fs::read(f.dir.path().join("game.cia")).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xFF;
        std::fs::write(f.dir.path().join("game.cia"), bytes).unwrap();
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('v')));
        let text = screen(&app, 100, 60);
        assert!(text.contains("problems found"), "{text}");
    }

    #[test]
    fn long_report_scrolls_and_small_terminal_is_handled() {
        let mut app = App::new(".".into(), None);
        let text: String = (0..200).map(|i| format!("line {i} ä/ö\n")).collect();
        app.screen = Screen::report(
            "long".into(),
            Ok(citrustool::ops::Outcome {
                text,
                notes: vec![],
                failure: None,
            }),
        );
        let first = screen(&app, 80, 24);
        assert!(first.contains("line 0 ") && !first.contains("line 199"));
        app.handle(key(KeyCode::PageDown));
        assert!(!screen(&app, 80, 24).contains("line 0 "));
        app.handle(key(KeyCode::End));
        assert!(screen(&app, 80, 24).contains("line 199"));
        app.handle(key(KeyCode::PageUp));
        assert!(!screen(&app, 80, 24).contains("line 199"));
        assert!(screen(&app, 30, 8).contains("terminal too small"));
        for width in 10..=80 {
            screen(&app, width, 24);
        }
    }

    #[test]
    fn missing_keys_show_as_an_error() {
        let f = fixture();
        let mut app = App::new(
            f.dir.path().into(),
            Some(f.dir.path().join("nope/keys.txt")),
        );
        app.run_now = true;
        app.handle(key(KeyCode::Char('k')));
        let text = screen(&app, 100, 30);
        assert!(text.contains("no key file at"), "{text}");
    }

    #[test]
    fn huge_report_reaches_its_last_line() {
        let mut app = App::new(".".into(), None);
        let text: String = (0..70_000).map(|i| format!("line {i}\n")).collect();
        app.screen = Screen::report(
            "huge".into(),
            Ok(citrustool::ops::Outcome {
                text,
                notes: vec![],
                failure: None,
            }),
        );
        screen(&app, 80, 24);
        app.handle(key(KeyCode::End));
        assert!(screen(&app, 80, 24).contains("line 69999"));
    }
}
