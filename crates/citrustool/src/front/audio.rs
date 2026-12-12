//! What every front end of CitrusTool-Audio shows the same way: the words for audio files, times
//! as typed, and the texts of an export or import.

use std::path::Path;

use citrustool_audio::folder::{ExportReport, ImportReport};
use citrustool_audio::inspect::StreamFacts;
use citrustool_audio::project::{AudioItem, AudioProject, Holder, Others};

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
        Holder::Banner => "Title banner sound",
        Holder::Wave => "Sound",
        Holder::WaveArchive => "Wave archive",
        Holder::CriBank => "Wave bank",
        Holder::CriCue => "Cue sheet",
    }
}

/// What an item is, over its name in the simple view: a stream is music, anything else a sound.
pub fn kind_word(stream: bool, loops: bool) -> &'static str {
    match (stream, loops) {
        (true, true) => "Music, loops",
        (true, false) => "Music",
        (false, true) => "Sound, loops",
        (false, false) => "Sound effect",
    }
}

/// Samples per block of a stream (`None` for a wave, which has no blocks).
pub fn block_samples(facts: &StreamFacts) -> Option<u32> {
    let bytes = facts.block_size;
    let samples = match facts.codec.as_str() {
        "PCM8" => bytes,
        "PCM16" => bytes / 2,
        // DSP-ADPCM: 14 samples in a frame of 8 bytes
        _ => bytes / 8 * 14,
    };
    (samples > 0).then_some(samples)
}

/// "14,336".
fn grouped(v: u32) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "a block of 14,336 samples", or "a block" when the block size is not known.
fn a_block(block: Option<u32>) -> String {
    block.map_or_else(
        || "a block".to_string(),
        |n| format!("a block of {} samples", grouped(n)),
    )
}

/// How the game starts a stream's loop, for the expert's loop markers.
pub fn loop_block_note(block: Option<u32>) -> String {
    format!(
        "The game starts a loop on {}: a loop start between blocks is moved there by playing the \
         loop's first part once more at the end, so it sounds the same.",
        a_block(block)
    )
}

/// How a replacement for `item` (of a stream when `stream`, with `block` samples per block) is
/// made to fit: its rate, channels and tracks, and what becomes of the loop.
pub fn replace_line(item: &AudioItem, stream: bool, block: Option<u32>) -> String {
    let mut fit = vec![
        format!("{} Hz", item.rate),
        count(item.channels, "channel", "channels"),
    ];
    if item.tracks.len() > 1 {
        fit.push(count(item.tracks.len(), "track", "tracks"));
    }
    let looping = match (item.looping.is_some(), stream) {
        (true, true) => format!(
            "It loops like the original, over your file's own loop or else all of it, the loop \
             start moved onto {}.",
            a_block(block)
        ),
        (true, false) => {
            "It loops like the original, over your file's own loop or else all of it.".to_string()
        }
        (false, _) => "It plays once, like the original, unless your file has a loop.".to_string(),
    };
    format!(
        "Any WAV, FLAC, OGG or MP3 works. It is made to fit the game: {}. {looping}",
        fit.join(", ")
    )
}

/// A length as "3:02" (rounded to the second), for lists.
pub fn length(samples: u32, rate: u32) -> String {
    let s = (f64::from(samples) / f64::from(rate.max(1))).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What happens to a stream's other tracks, as typed: "mute" or "keep".
pub fn parse_others(text: &str) -> Option<Others> {
    match text.trim().to_ascii_lowercase().as_str() {
        "mute" => Some(Others::Mute),
        "keep" => Some(Others::Keep),
        _ => None,
    }
}

/// "tracks 1: channels 0, 1 at 118 · 2: channels 2, 3 at 58", for a stream of several tracks.
pub fn tracks_line(tracks: &[Vec<u8>], volumes: &[u8]) -> Option<String> {
    if tracks.len() < 2 {
        return None;
    }
    let parts: Vec<String> = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let ch: Vec<String> = t.iter().map(u8::to_string).collect();
            let what = if t.len() == 1 { "channel" } else { "channels" };
            format!(
                "{}: {what} {} at {}",
                i + 1,
                ch.join(", "),
                volumes.get(i).copied().unwrap_or(127)
            )
        })
        .collect();
    Some(format!("tracks {}", parts.join(" · ")))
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
    if !report.ask_others.is_empty() {
        text.push_str(&format!(
            "note: {} replace a stream of several tracks; --others mute silences its other tracks, --others keep keeps them\n",
            count(report.ask_others.len(), "whole piece", "whole pieces")
        ));
    }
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
        assert_eq!(length(182_400, 1000), "3:02");
        assert_eq!(length(7_000, 1000), "0:07");
    }

    #[test]
    fn others_and_tracks() {
        assert_eq!(parse_others(" Mute"), Some(Others::Mute));
        assert_eq!(parse_others("x"), None);
        assert_eq!(
            tracks_line(&[vec![0, 1], vec![2]], &[118, 58]).unwrap(),
            "tracks 1: channels 0, 1 at 118 · 2: channel 2 at 58"
        );
        assert_eq!(tracks_line(&[vec![0, 1]], &[127]), None);
    }

    fn item(channels: usize, tracks: usize, looping: bool) -> AudioItem {
        AudioItem {
            file: "a.bcstm".into(),
            wave: None,
            name: "a".into(),
            rate: 32_728,
            channels,
            samples: 40_000,
            looping: looping.then_some((0, 40_000)),
            tracks: (0..tracks)
                .map(|t| vec![2 * t as u8, 2 * t as u8 + 1])
                .collect(),
            track_volumes: vec![127; tracks],
            used_by: Vec::new(),
            codec: None,
        }
    }

    #[test]
    fn kinds_and_the_replace_line() {
        assert_eq!(kind_word(true, true), "Music, loops");
        assert_eq!(kind_word(true, false), "Music");
        assert_eq!(kind_word(false, true), "Sound, loops");
        assert_eq!(kind_word(false, false), "Sound effect");
        assert_eq!(
            replace_line(&item(2, 1, true), true, Some(14_336)),
            "Any WAV, FLAC, OGG or MP3 works. It is made to fit the game: 32728 Hz, 2 channels. \
             It loops like the original, over your file's own loop or else all of it, the loop \
             start moved onto a block of 14,336 samples."
        );
        assert!(
            replace_line(&item(2, 1, true), true, Some(1024))
                .ends_with("onto a block of 1,024 samples.")
        );
        assert!(replace_line(&item(2, 1, true), true, None).ends_with("onto a block."));
        assert!(
            loop_block_note(Some(512))
                .starts_with("The game starts a loop on a block of 512 samples:")
        );
        assert!(loop_block_note(None).starts_with("The game starts a loop on a block:"));
        assert_eq!(
            replace_line(&item(4, 2, false), false, None),
            "Any WAV, FLAC, OGG or MP3 works. It is made to fit the game: 32728 Hz, 4 channels, \
             2 tracks. It plays once, like the original, unless your file has a loop."
        );
        assert!(replace_line(&item(1, 0, true), false, None).contains("1 channel. It loops"));
    }
}
