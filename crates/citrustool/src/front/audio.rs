//! What every front end of CitrusTool-Audio shows the same way: the words for audio files, times
//! as typed, and the texts of an export or import.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use citrustool_audio::folder::{ExportReport, ImportReport};
use citrustool_audio::inspect::StreamFacts;
use citrustool_audio::project::{AudioItem, AudioProject, Holder, Others};
use citrustool_audio::score::{self, Written};
use citrustool_audio::synth::{self, Heard};
use citrustool_audio::{AudioError, wav};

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
        Holder::Video => "Video",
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
        "IMA-ADPCM" => bytes * 2,
        // DSP-ADPCM: 14 samples in a frame of 8 bytes
        _ => bytes / 8 * 14,
    };
    (samples > 0).then_some(samples)
}

/// Samples between the places a stream's loop may start at: its blocks, in IMA-ADPCM the turns
/// its channels take.
pub fn loop_step(facts: &StreamFacts) -> Option<u32> {
    match facts.codec.as_str() {
        "IMA-ADPCM" => Some(citrustool_audio::ima::TURN_SAMPLES as u32),
        _ => block_samples(facts),
    }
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

/// Why a stream cannot be replaced: it is only read.
pub fn read_only_line(facts: &StreamFacts) -> Option<String> {
    facts.read_only.as_ref().map(|why| {
        format!(
            "This stream {why}: it plays and goes out as a WAV, but a new one cannot be written \
             yet."
        )
    })
}

/// What writing back keeps of a stream or, without `stream`, of a wave.
pub fn writing_back(stream: Option<&StreamFacts>) -> String {
    let Some(facts) = stream else {
        return "Writing back keeps the rate and the channels; each channel's ADPCM state is \
                worked out anew."
            .into();
    };
    if let Some(line) = read_only_line(facts) {
        return line;
    }
    let keeps = "Writing back keeps the codec, the rate, the channels, the tracks and the block \
                 size.";
    if facts.codec == "IMA-ADPCM" {
        let step = loop_step(facts).map_or_else(|| "whole".into(), grouped);
        return format!(
            "{keeps} A loop start moves to the next step of {step} samples, and each channel's \
             ADPCM state there is worked out anew."
        );
    }
    let seek = if facts.seek_entries > 0 {
        "the seek table and "
    } else {
        ""
    };
    format!(
        "{keeps} A loop start between blocks moves to the next block start, and {seek}each \
         channel's ADPCM state are worked out anew."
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
        // CRI waves loop from any sample
        (true, false) if item.codec.is_some_and(|c| c != "CWAV") => {
            "It loops like the original, over your file's own loop or else all of it.".to_string()
        }
        (true, false) => format!(
            "It loops like the original, over your file's own loop or else all of it, the loop \
             start moved onto a step of {} samples.",
            grouped(citrustool_audio::cwav::LOOP_ALIGN as u32)
        ),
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

/// The files of the sequence or bank `name` of the sound archive `b`: a sequence as MIDI and, where
/// its banks read, the SoundFont it plays with; a bank as a SoundFont. Without `name`, `b` is a
/// sequence in a file of its own, called `file`. `set`: the variables the game sets before.
pub fn midi_files(
    b: &[u8],
    file: &str,
    name: Option<&str>,
    set: &[(u8, i16)],
) -> Result<Vec<Written>, AudioError> {
    let Some(name) = name else {
        let name = file.rsplit(['/', ':']).next().unwrap_or(file);
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        return Ok(vec![score::file_as_midi(b, stem, set)?]);
    };
    let mut w = score::Writer::new(b)?;
    if let Some(bank) = w.bank(name) {
        return Ok(vec![w.font(&[bank])?]);
    }
    let mut song = w.midi(name, set)?;
    let banks = w.banks_of(name);
    Ok(match w.font(&banks) {
        Ok(font) => vec![song, font],
        Err(why) => {
            song.notes.push(format!("no SoundFont: {why}"));
            vec![song]
        }
    })
}

/// The sequence `name` of the sound archive `b` as the console plays it; `set`: the variables
/// the game sets before.
pub fn heard(
    b: &[u8],
    name: &str,
    set: &[(u8, i16)],
    cancel: &Cancel,
) -> Result<Heard, AudioError> {
    if !b.starts_with(b"CSAR") {
        return Err(AudioError::Audio(
            "only a sound archive says which instruments a sequence plays with".into(),
        ));
    }
    score::Writer::new(b)?.heard(name, set, &|| cancel.is_cancelled())
}

/// The samples of a [`heard`] song as a WAV file, its loop marked.
pub fn song_wav(channels: &[Vec<i16>], looped: Option<(usize, usize)>) -> Vec<u8> {
    wav::write(synth::RATE, channels, looped)
}

/// "2:03.500, goes round from 0:06.100 on".
pub fn song_facts(song: &Heard) -> String {
    let len = song.channels.first().map_or(0, Vec::len);
    match song.looped {
        // the first round ends where the second starts
        Some((from, to)) => format!(
            "{}, goes round from {} on",
            time(from, synth::RATE),
            time((2 * from).saturating_sub(to), synth::RATE)
        ),
        None => time(len, synth::RATE),
    }
}

/// "0=1" as a variable's number and its value; the numbers are those a listing shows, up to 31.
pub fn parse_variable(text: &str) -> Option<(u8, i16)> {
    let (n, v) = text.split_once('=')?;
    let n = n.trim().parse().ok().filter(|n| *n < 32)?;
    Some((n, v.trim().parse().ok()?))
}

/// The list [`midi_folder`] writes beside the songs.
const SONGS: &str = "songs.txt";

/// The most bytes [`midi_folder`] writes: many sets of banks may share the same waves, and each
/// SoundFont holds its own copy of them.
const MAX_MIDI_FOLDER: u64 = 8 << 30;

/// Writes every sequence of the sound archive `b` as MIDI into the folder `out`, each set of
/// banks they play with as a SoundFont, and a list that says which goes with which; returns what
/// it wrote in a line, and a line for each one it could not. An export that fails or is stopped
/// takes the files it wrote away again.
pub fn midi_folder(
    b: &[u8],
    out: &Path,
    set: &[(u8, i16)],
    cancel: &Cancel,
) -> Result<Vec<String>, AudioError> {
    midi_folder_within(b, out, set, cancel, MAX_MIDI_FOLDER)
}

fn midi_folder_within(
    b: &[u8],
    out: &Path,
    set: &[(u8, i16)],
    cancel: &Cancel,
    most: u64,
) -> Result<Vec<String>, AudioError> {
    let new = !out.exists();
    let mut written = Vec::new();
    let done = write_songs(b, out, set, cancel, most, &mut written);
    if done.is_err() {
        for path in &written {
            // what cannot be removed stays; the error says why the export ended
            let _ = std::fs::remove_file(path);
        }
        if new {
            let _ = std::fs::remove_dir(out);
        }
    }
    done
}

/// [`midi_folder_within`], noting in `written` the files it made.
fn write_songs(
    b: &[u8],
    out: &Path,
    set: &[(u8, i16)],
    cancel: &Cancel,
    most: u64,
    written: &mut Vec<PathBuf>,
) -> Result<Vec<String>, AudioError> {
    let mut w = score::Writer::new(b)?;
    let names = w.names().0;
    if names.is_empty() {
        return Err(AudioError::Audio("the archive has no sequences".into()));
    }
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| AudioError::Io { path, source }
    };
    std::fs::create_dir_all(out).map_err(io(out))?;
    // one that was there before is not this export's to remove
    let mut write = |path: PathBuf, bytes: &[u8]| {
        let there = path.exists();
        let done = std::fs::write(&path, bytes).map_err(io(&path));
        if !there {
            written.push(path);
        }
        done
    };
    let mut taken = HashSet::new();
    let mut left = most;
    let mut put = |w: &Written| -> Result<String, AudioError> {
        left = left.checked_sub(w.bytes.len() as u64).ok_or_else(|| {
            AudioError::Audio(format!(
                "the sequences and their SoundFonts take more than {} MB; export single ones",
                most / 1_000_000
            ))
        })?;
        // names that differ only in what a file name cannot hold
        let (stem, end) = w.file.rsplit_once('.').unwrap_or((&w.file, ""));
        let mut file = w.file.clone();
        let mut n = 2;
        while !taken.insert(file.to_lowercase()) {
            file = format!("{stem}_{n}.{end}");
            n += 1;
        }
        write(out.join(&file), &w.bytes)?;
        Ok(file)
    };
    let mut fonts: HashMap<Vec<usize>, Option<String>> = HashMap::new();
    let mut failed = Vec::new();
    let mut list = String::new();
    let mut songs = 0;
    for name in names {
        if cancel.is_cancelled() {
            return Err(AudioError::Cancelled);
        }
        let song = match w.midi(&name, set) {
            Ok(song) => song,
            Err(why) => {
                failed.push(format!("not written: {name}: {why}"));
                continue;
            }
        };
        let banks = w.banks_of(&name);
        if !fonts.contains_key(&banks) {
            let font = match w.font(&banks) {
                Ok(font) => {
                    let file = put(&font)?;
                    for note in &font.notes {
                        list.push_str(&format!("{file}: {note}\n"));
                    }
                    Some(file)
                }
                Err(why) => {
                    failed.push(format!("no SoundFont for {name}: {why}"));
                    None
                }
            };
            fonts.insert(banks.clone(), font);
        }
        let file = put(&song)?;
        songs += 1;
        match &fonts[&banks] {
            Some(font) => list.push_str(&format!("{file} plays with {font}\n")),
            None => list.push_str(&format!("{file} has no SoundFont\n")),
        }
        for note in &song.notes {
            list.push_str(&format!("    {note}\n"));
        }
    }
    write(out.join(SONGS), list.as_bytes())?;
    let mut lines = vec![format!(
        "wrote {} and {} to {}; {SONGS} says which go together",
        count(songs, "sequence", "sequences"),
        count(fonts.values().flatten().count(), "SoundFont", "SoundFonts"),
        out.display()
    )];
    lines.extend(failed);
    Ok(lines)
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
    fn a_midi_folder_that_grows_too_large_or_is_stopped_leaves_nothing() {
        use citrustool_audio::testing::{ARCHIVE, sample_project};
        let b = std::fs::read(sample_project().path().join(ARCHIVE)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("songs");
        let go = Cancel::default();
        let err = midi_folder_within(&b, &out, &[], &go, 100).unwrap_err();
        assert!(err.to_string().contains("export single ones"), "{err}");
        assert!(!out.exists());
        // files of others stay
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("mine.txt"), "mine").unwrap();
        let stop = Cancel::default();
        stop.cancel();
        assert!(matches!(
            midi_folder(&b, &out, &[], &stop),
            Err(AudioError::Cancelled)
        ));
        assert!(midi_folder_within(&b, &out, &[], &go, 100).is_err());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
        assert!(midi_folder(&b, &out, &[], &go).is_ok());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 4);
        // written over in part: what an earlier export left stays, the SoundFont first
        let mut font = 0;
        for e in std::fs::read_dir(&out).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_some_and(|e| e == "sf2") {
                font = std::fs::metadata(&path).unwrap().len();
            }
        }
        assert!(font > 0 && midi_folder_within(&b, &out, &[], &go, font).is_err());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 4);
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
        use citrustool_audio::testing::{cstm_bytes, cstm_ima_bytes};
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
        let song = cstm_ima_bytes(&[vec![0; 2000], vec![0; 2000]], 22_050, None);
        let facts = citrustool_audio::inspect::stream_facts(&song).unwrap();
        assert_eq!(read_only_line(&facts), None);
        assert_eq!(block_samples(&facts), Some(16_384));
        assert_eq!(loop_step(&facts), Some(1024));
        let pcm16 = StreamFacts {
            codec: "PCM16".into(),
            read_only: Some("is stored in PCM16".into()),
            ..facts.clone()
        };
        assert!(read_only_line(&pcm16).unwrap().contains("in PCM16:"));
        assert_eq!(writing_back(Some(&pcm16)), read_only_line(&pcm16).unwrap());
        assert!(writing_back(Some(&facts)).contains("the next step of 1,024 samples"));
        assert!(writing_back(None).contains("the rate and the channels;"));
        let usual = cstm_bytes(&[vec![0; 2000]], 22_050, None, None);
        let facts = citrustool_audio::inspect::stream_facts(&usual).unwrap();
        assert_eq!(read_only_line(&facts), None);
        assert_eq!(loop_step(&facts), Some(14_336));
        assert!(writing_back(Some(&facts)).contains("block start, and the seek table and each"));
        let wave = replace_line(&item(1, 0, true), false, None);
        assert!(wave.contains("1 channel. It loops"));
        assert!(wave.ends_with("the loop start moved onto a step of 896 samples."));
        let hca = AudioItem {
            codec: Some("HCA"),
            ..item(1, 0, true)
        };
        assert!(replace_line(&hca, false, None).ends_with("or else all of it."));
    }
}
