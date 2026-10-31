//! What every front end of CitrusTool-Audio shows the same way: the words for audio files, times
//! as typed, and the texts of an export or import.

use std::path::Path;

use citrustool_audio::folder::{ExportReport, ImportReport};
use citrustool_audio::project::{AudioProject, Holder};

use crate::front::text::count;

/// The project's audio.
pub fn open(dir: &Path) -> Result<AudioProject, citrustool_audio::AudioError> {
    AudioProject::open(dir)
}

/// What an audio file is: "Music stream", "Sound archive".
pub fn holder_word(holder: Holder) -> &'static str {
    match holder {
        Holder::Stream => "Music stream",
        Holder::Archive => "Sound archive",
    }
}

/// A time as typed: samples ("14336"), seconds ("12.5") or minutes and seconds ("1:02.250").
pub fn parse_time(text: &str, rate: u32) -> Option<usize> {
    let text = text.trim();
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().ok();
    }
    let (minutes, seconds) = match text.split_once(':') {
        Some((m, s)) => (m.trim().parse::<u32>().ok()?, s.trim()),
        None => (0, text),
    };
    let seconds: f64 = seconds
        .parse()
        .ok()
        .filter(|s: &f64| s.is_finite() && *s >= 0.0)?;
    Some(((f64::from(minutes) * 60.0 + seconds) * f64::from(rate)).round() as usize)
}

/// A range as typed: "start..end" in any form [`parse_time`] takes.
pub fn parse_range(text: &str, rate: u32) -> Option<(usize, usize)> {
    let (a, b) = text.split_once("..")?;
    let (a, b) = (parse_time(a, rate)?, parse_time(b, rate)?);
    (a < b).then_some((a, b))
}

/// "1:02.250" for `samples` at `rate`.
pub fn time(samples: usize, rate: u32) -> String {
    let ms = (samples as f64 * 1000.0 / f64::from(rate.max(1))).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// "exported 412 items of 2 files to out/", then the files that could not be read.
pub fn export_summary(report: &ExportReport, out: &Path) -> String {
    let mut text = format!(
        "exported {} of {} to {}\n",
        count(report.items, "item", "items"),
        count(report.files, "file", "files"),
        out.display()
    );
    for (file, why) in &report.skipped {
        text.push_str(&format!("not exported: {file}: {why}\n"));
    }
    text.push_str(
        "note: edit the WAVs (loops are in their smpl chunk) or put a .flac, .ogg or .mp3 of the same name beside them; import converts the rate and channels\n",
    );
    text
}

/// What an import changes (dry run) or changed.
pub fn import_summary(report: &ImportReport, applied: bool) -> String {
    let mut text = String::new();
    for (file, item) in &report.changes {
        text.push_str(&format!("{file} -> {item}\n"));
    }
    for (file, why) in &report.refused {
        text.push_str(&format!("refused: {file}: {why}\n"));
    }
    text.push_str(&format!(
        "{} change, {} refused, {} unchanged\n",
        count(report.changes.len(), "item", "items"),
        report.refused.len(),
        report.unchanged
    ));
    if applied {
        text.push_str(&format!(
            "wrote {}\n",
            count(report.written.len(), "file", "files")
        ));
    } else if !report.changes.is_empty() {
        text.push_str("dry run: nothing was written (--apply writes)\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_ranges() {
        assert_eq!(parse_time("14336", 32_728), Some(14_336));
        assert_eq!(parse_time("0.5", 32_000), Some(16_000));
        assert_eq!(parse_time("1:02.25", 1000), Some(62_250));
        assert_eq!(parse_time("x", 1000), None);
        assert_eq!(parse_time("-1", 1000), None);
        assert_eq!(parse_range("1..2.5", 1000), Some((1, 2500)));
        assert_eq!(parse_range("5..5", 1000), None);
        assert_eq!(time(62_250, 1000), "1:02.250");
    }
}
