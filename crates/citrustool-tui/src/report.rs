//! The report view: an action's notes, its text, and its result line.

use std::cell::Cell;

use citrustool::front::summary::Ready;
use citrustool::front::tone::{Tone, exception_suffix, exceptions, verify_tones};
use citrustool::ops::Outcome;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

/// Warnings: yellow, and bold, since yellow is pale on light terminal palettes.
pub(crate) fn warn_style() -> Style {
    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
}

/// The colour of a report row of `tone` (the terminal's palette decides the shade).
fn tone_style(tone: Tone) -> Style {
    match tone {
        Tone::Plain => Style::new(),
        Tone::Warn => warn_style(),
        Tone::Error | Tone::Failed => Style::new().fg(Color::Red),
        Tone::Ok => Style::new().fg(Color::Green),
    }
}

/// The lines of a report: the verdict or error first (green or red, with the number of
/// exceptions), then the title summary (what it is, emulator, console), then the notes (yellow),
/// then the text with its rows toned.
pub fn lines(title: &str, outcome: &Result<Outcome, String>) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    match outcome {
        Err(error) => {
            for line in error.lines() {
                lines.push(Line::styled(line.to_string(), Style::new().fg(Color::Red)));
            }
        }
        Ok(outcome) => {
            let verifying = title.starts_with("verify");
            let text: Vec<&str> = outcome.text.lines().collect();
            let tones = if verifying {
                verify_tones(&text)
            } else {
                Vec::new()
            };
            let counted = exception_suffix(exceptions(&tones));
            let verdict = match &outcome.failure {
                Some(failure) if verifying => {
                    Some((format!("problems found: {failure:#}"), Color::Red))
                }
                Some(failure) => Some((format!("{failure:#}"), Color::Red)),
                None if verifying => Some(("verified".to_string(), Color::Green)),
                None => None,
            };
            if let Some((verdict, colour)) = verdict {
                let mut spans = vec![Span::styled(verdict, Style::new().fg(colour))];
                if !counted.is_empty() {
                    spans.push(Span::styled(counted, warn_style()));
                }
                lines.push(Line::from(spans));
                lines.push(Line::from(""));
            }
            if let Some(summary) = &outcome.summary {
                let tone = |ready: Ready| match ready {
                    Ready::Yes => Style::new().fg(Color::Green),
                    Ready::No => warn_style(),
                    Ready::Unknown => Style::new(),
                };
                let tones = [
                    Style::new(),
                    tone(summary.emulator.ready),
                    tone(summary.console.ready),
                ];
                for (line, style) in summary.lines().into_iter().zip(tones) {
                    lines.push(Line::styled(line, style));
                }
                lines.push(Line::from(""));
            }
            for note in &outcome.notes {
                lines.push(Line::styled(note.clone(), warn_style()));
            }
            if !outcome.notes.is_empty() {
                lines.push(Line::from(""));
            }
            for (i, line) in text.iter().enumerate() {
                let tone = tones.get(i).copied().unwrap_or(Tone::Plain);
                lines.push(Line::styled(line.to_string(), tone_style(tone)));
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
        Paragraph::new(visible).block(Block::bordered().title(format!(" Esc back · {title} "))),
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
    fn summary_lines_come_first() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('i')));
        let text = screen(&app, 120, 40);
        let title = text.find("Title: game · Game · v2.3.0").expect(&text);
        assert!(
            text.contains("Emulator: Not for the emulator yet"),
            "{text}"
        );
        let cia = text
            .find("\nCIA")
            .or_else(|| text.find("│CIA"))
            .expect(&text);
        assert!(title < cia, "{text}");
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
                summary: None,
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
    fn verdict_comes_first_with_its_exceptions() {
        let text = format!(
            "Signatures\n  {:<32}  valid\n  {:<32}  invalid (needs signature patches to install)\nresult: ok\n",
            "TMD", "ticket"
        );
        let outcome = Ok(citrustool::ops::Outcome {
            text,
            notes: vec![],
            failure: None,
            summary: None,
        });
        let lines = super::lines("verify x.cia", &outcome);
        assert_eq!(lines[0].to_string(), "verified, 1 exception");
        let colours: Vec<_> = lines[0].spans.iter().map(|span| span.style.fg).collect();
        assert_eq!(
            colours,
            [
                Some(ratatui::style::Color::Green),
                Some(ratatui::style::Color::Yellow)
            ]
        );
        let ticket = lines
            .iter()
            .find(|l| l.to_string().contains("invalid"))
            .unwrap();
        assert_eq!(ticket.style.fg, Some(ratatui::style::Color::Yellow));
        assert!(!lines.iter().skip(1).any(|l| l.to_string() == "verified"));
    }

    #[test]
    fn the_way_back_survives_a_narrow_terminal() {
        let mut app = App::new(".".into(), None);
        app.screen = Screen::report(
            "verify a very long title name (Europe) (En,Fr,De).cia".into(),
            Ok(citrustool::ops::Outcome {
                text: "x\n".into(),
                notes: vec![],
                failure: None,
                summary: None,
            }),
        );
        let text = screen(&app, 40, crate::app::MIN_HEIGHT);
        assert!(text.contains("Esc back"), "{text}");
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
                summary: None,
            }),
        );
        screen(&app, 80, 24);
        app.handle(key(KeyCode::End));
        assert!(screen(&app, 80, 24).contains("line 69999"));
    }
}
