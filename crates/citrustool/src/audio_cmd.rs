//! `citrustool audio`: list, export, import and replace a project's music and sound effects, and
//! restore files.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use citrus_core::output::{Cancel, WriteOptions, lies_inside, write_file_atomic};
use citrustool_audio::csar;
use citrustool_audio::edit::{Edit, LoopChoice};
use citrustool_audio::folder::{self, Filter};

use citrustool_audio::moflex;
use citrustool_audio::project::{Holder, Others, Placement, Target, VIDEO_ONLY_READ};
use citrustool_audio::score;

use crate::front::audio::{
    export_summary, heard, holder_word, import_summary, midi_files, midi_folder, open, parse_range,
    song_facts, song_wav, tracks_line,
};
use crate::front::text::count;

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// The audio files, or with `file` its items.
pub fn list_audio(dir: &Path, file: Option<&str>) -> Result<String> {
    let project = open(dir)?;
    let mut out = String::new();
    match file {
        Some(file) => {
            let (holder, bytes, items) = project.read_items(file)?;
            if holder == Holder::Video {
                for line in moflex::read(&bytes)?.pictures() {
                    out.push_str(&format!("{:<40} {line}\n", "pictures"));
                }
            }
            for i in &items {
                out.push_str(&format!("{:<40} {}", i.name, i.facts()));
                if let Some(line) = tracks_line(&i.tracks, &i.track_volumes) {
                    out.push_str(&format!(" · {line}"));
                }
                if !i.used_by.is_empty() {
                    let shown: Vec<&str> = i.used_by.iter().take(3).map(String::as_str).collect();
                    let more = i.used_by.len().saturating_sub(3);
                    out.push_str(&format!(" · used by {}", shown.join(", ")));
                    if more > 0 {
                        out.push_str(&format!(" and {more} more"));
                    }
                }
                out.push('\n');
            }
            out.push_str(&format!("{}\n", count(items.len(), "item", "items")));
            let (outside, cut) = csar::read(&bytes).map_or((0, false), |a| (a.outside(), a.cut()));
            if outside > 0 {
                let can = if cut { ": it can only be read" } else { "" };
                out.push_str(&format!(
                    "{} in loose group files that are not in this project{can}\n",
                    count(outside, "file", "files")
                ));
            }
        }
        None => {
            let files = project.files();
            for f in &files {
                let changed = if f.changed { ", changed" } else { "" };
                out.push_str(&format!(
                    "{:<14} {}{changed}\n",
                    holder_word(f.holder),
                    f.path
                ));
            }
            out.push_str(&format!(
                "{}\n",
                count(files.len(), "audio file", "audio files")
            ));
        }
    }
    Ok(out)
}

pub fn run_list(dir: &Path, file: Option<&str>) -> Result<()> {
    print(list_audio(dir, file)?)
}

/// What the sequence `target` plays or the instruments of the bank `target`: a file of its own,
/// or PATH#NAME in a sound archive. A sound archive alone lists its sequences and banks.
pub fn show_audio(dir: &Path, target: &str) -> Result<String> {
    let project = open(dir)?;
    let (path, name) = match target.split_once('#') {
        Some((path, name)) => (path, Some(name)),
        None => (target, None),
    };
    let bytes = project.bytes(path)?;
    let archive = bytes.starts_with(b"CSAR");
    let listing = match name {
        Some(name) if archive => score::find(&bytes, name)?,
        Some(_) => bail!("{path} is not a sound archive, so it has no {target}"),
        None if archive => {
            let entries = score::entries(&bytes)?;
            let mut out = String::new();
            for e in &entries {
                let kind = if e.bank { "Bank" } else { "Sequence" };
                let facts = match &e.facts {
                    Ok(facts) => facts.clone(),
                    Err(why) => format!("not read: {why}"),
                };
                out.push_str(&format!("{kind:<9} {:<32} {facts}\n", e.name));
            }
            let banks = entries.iter().filter(|e| e.bank).count();
            out.push_str(&format!(
                "{}, {}\n",
                count(entries.len() - banks, "sequence", "sequences"),
                count(banks, "bank", "banks")
            ));
            return Ok(out);
        }
        None if score::is_score(&bytes) => score::of_file(&bytes)?,
        None => bail!("{path} is neither a sequence, a bank nor a sound archive"),
    };
    let mut out = listing.lines.join("\n");
    out.push_str(&format!("\n{}\n", listing.facts));
    Ok(out)
}

pub fn run_show(dir: &Path, target: &str) -> Result<()> {
    print(show_audio(dir, target)?)
}

/// Writes the sequence or bank `target` (as [`show_audio`] takes it) into the folder `out` for
/// other programs, or every sequence of a sound archive with the banks they play with.
/// `set`: the variables the game sets before.
pub fn midi_audio(
    dir: &Path,
    target: &str,
    out: &Path,
    set: &[(u8, i16)],
    force: bool,
) -> Result<String> {
    let project = open(dir)?;
    let (path, name) = match target.split_once('#') {
        Some((path, name)) => (path, Some(name)),
        None => (target, None),
    };
    let bytes = project.bytes(path)?;
    let archive = bytes.starts_with(b"CSAR");
    if !archive && (name.is_some() || !score::is_score(&bytes)) {
        bail!("{target} is neither a sequence, a bank nor a sound archive");
    }
    // a build would take the songs into the game
    if lies_inside(dir, out)? {
        bail!(
            "{} lies inside the project: write it elsewhere",
            out.display()
        );
    }
    new_folder(out, force)?;
    if archive && name.is_none() {
        return Ok(midi_folder(&bytes, out, set, &Cancel::default())?.join("\n") + "\n");
    }
    let files = midi_files(&bytes, path, name, set)?;
    std::fs::create_dir_all(out).with_context(|| out.display().to_string())?;
    let mut text = String::new();
    for f in &files {
        let to = out.join(&f.file);
        std::fs::write(&to, &f.bytes).with_context(|| to.display().to_string())?;
        text.push_str(&format!("wrote {}\n", to.display()));
        for note in &f.notes {
            text.push_str(&format!("  {note}\n"));
        }
    }
    Ok(text)
}

pub fn run_midi(
    dir: &Path,
    target: &str,
    out: &Path,
    set: &[(u8, i16)],
    force: bool,
) -> Result<()> {
    print(midi_audio(dir, target, out, set, force)?)
}

/// Writes the sequence `target` (`PATH#NAME`) as it sounds to the WAV file `out`.
pub fn render_audio(
    dir: &Path,
    target: &str,
    out: &Path,
    set: &[(u8, i16)],
    force: bool,
    cancel: &Cancel,
) -> Result<String> {
    let project = open(dir)?;
    let Some((path, name)) = target.split_once('#') else {
        bail!("{target} names no sequence: name one in a sound archive as PATH#NAME");
    };
    // a build would take it into the game
    if lies_inside(dir, out)? {
        bail!(
            "{} lies inside the project: write it elsewhere",
            out.display()
        );
    }
    // told before the work, not after it
    if out.exists() && !force {
        let target = out.to_path_buf();
        return Err(citrus_core::output::OutputError::Exists { target }.into());
    }
    let song = heard(&project.bytes(path)?, name, set, cancel)?;
    let options = WriteOptions {
        force,
        ..WriteOptions::default()
    };
    write_file_atomic(out, &[], options, |f| {
        f.write_all(&song_wav(&song.channels, song.looped))
    })?;
    let mut text = format!("{name}: {}\nwrote {}\n", song_facts(&song), out.display());
    for note in &song.notes {
        text.push_str(&format!("  {note}\n"));
    }
    Ok(text)
}

/// Whether an export may write into `out`: a new or an empty folder, any with `force`.
fn new_folder(out: &Path, force: bool) -> Result<()> {
    if out.exists() && std::fs::read_dir(out)?.next().is_some() && !force {
        bail!(
            "{} is not empty (--force exports into it anyway)",
            out.display()
        );
    }
    Ok(())
}

/// What an export takes.
pub struct ExportChoice<'a> {
    pub prefix: Option<&'a str>,
    pub changed: bool,
    pub streams: bool,
    pub effects: bool,
    pub force: bool,
}

/// Exports to `out`, which must be new or empty unless `force`.
pub fn export_audio(dir: &Path, out: &Path, choice: &ExportChoice) -> Result<String> {
    let project = open(dir)?;
    new_folder(out, choice.force)?;
    // neither flag means both
    let both = !choice.streams && !choice.effects;
    let filter = Filter {
        prefix: choice.prefix.map(str::to_string),
        romfs: None,
        only_changed: choice.changed,
        streams: choice.streams || both,
        effects: choice.effects || both,
    };
    let report = folder::export(&project, &filter, out, &Cancel::default())?;
    Ok(export_summary(&report, out))
}

pub fn run_export(dir: &Path, out: &Path, choice: &ExportChoice) -> Result<()> {
    print(export_audio(dir, out, choice)?)
}

pub fn import_audio(
    dir: &Path,
    folder_path: &Path,
    apply: bool,
    others: Option<Others>,
) -> Result<String> {
    let project = open(dir)?;
    let stop = crate::signals::after_writing();
    let report = folder::import(&project, folder_path, apply, others, &stop)?;
    Ok(import_summary(&report, apply))
}

pub fn run_import(
    dir: &Path,
    folder_path: &Path,
    apply: bool,
    others: Option<Others>,
) -> Result<()> {
    print(import_audio(dir, folder_path, apply, others)?)
}

/// How a replace or edit changes the item, as typed.
#[derive(Default)]
pub struct EditFlags<'a> {
    pub looping: Option<&'a str>,
    pub no_loop: bool,
    pub trim: Option<&'a str>,
    pub gain: Option<f32>,
    pub normalise: bool,
    /// One track to replace (from 1), for a stream of several.
    pub track: Option<usize>,
    /// What happens to the other tracks when a whole piece replaces a stream of several.
    pub others: Option<Others>,
}

/// Fewer samples than this are a click at any rate: seconds may have been meant.
const SHORTEST: usize = 600;

/// `flags` for a source of `len` samples at `rate`.
fn edit_of(flags: &EditFlags, rate: u32, len: usize) -> Result<Edit> {
    let range = |text: &str, what: &str| {
        parse_range(text, rate).with_context(|| {
            format!("{what} {text:?}: give start..end as samples, seconds or m:ss.mmm")
        })
    };
    let trim = flags.trim.map(|t| range(t, "--trim")).transpose()?;
    // in a sound of less than a second only samples can be meant; else say which one is
    if let (Some((a, b)), Some(text)) = (trim, flags.trim)
        && b - a < SHORTEST
        && len >= rate as usize
        && !text.replace("..", "").contains(['.', ':'])
    {
        bail!(
            "--trim {text} would keep {} samples, which nobody hears: whole numbers are samples, \
             write seconds as {a}.0..{b}.0",
            b - a
        );
    }
    // both are given in the source's time; the edit counts the loop from the trim start
    let (start, end) = trim.unwrap_or((0, usize::MAX));
    Ok(Edit {
        trim,
        gain_db: flags.gain.unwrap_or(0.0),
        normalise: flags.normalise.then_some(0.98),
        looping: match (flags.no_loop, flags.looping) {
            (true, _) => LoopChoice::Off,
            (false, Some(l)) => {
                let (a, b) = range(l, "--loop")?;
                LoopChoice::At(a.saturating_sub(start), b.min(end).saturating_sub(start))
            }
            (false, None) => LoopChoice::Keep,
        },
    })
}

/// Replaces an item (`file`, or `file#NAME/003` for an archive wave) with the audio in `source`,
/// or with no `source` applies the edits to the item as it is.
pub fn replace_item(
    dir: &Path,
    item: &str,
    source: Option<&Path>,
    flags: &EditFlags,
) -> Result<String> {
    let project = open(dir)?;
    let (file, name) = match item.split_once('#') {
        Some((f, n)) => (f, Some(n)),
        None => (item, None),
    };
    if project.holder(file)? == Holder::Video {
        bail!("{file}: {VIDEO_ONLY_READ}");
    }
    let items = project.items(file)?;
    let target = items
        .iter()
        .find(|i| match name {
            Some(n) => i.wave.is_some() && i.name == n,
            None => i.wave.is_none(),
        })
        .with_context(|| match name {
            Some(n) => format!("{file} has no wave {n} (citrustool audio list shows them)"),
            None => format!("{file} is a sound archive; name a wave as {file}#NAME"),
        })?;
    match source {
        Some(path) => {
            let mut bytes = Vec::new();
            {
                use std::io::Read;
                // a long lossless track fits; a mistaken disk image does not
                const MAX_SOURCE: u64 = 2 << 30;
                std::fs::File::open(path)
                    .and_then(|f| f.take(MAX_SOURCE + 1).read_to_end(&mut bytes))
                    .with_context(|| path.display().to_string())?;
                if bytes.len() as u64 > MAX_SOURCE {
                    bail!("{} is larger than 2 GiB", path.display());
                }
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase());
            let audio = citrustool_audio::decode::read(&bytes, ext.as_deref())?;
            // trim and loop are given in the source's own time, before it is converted
            let edit = edit_of(flags, audio.rate, audio.len())?;
            let scale = f64::from(target.rate) / f64::from(audio.rate);
            let at = |v: usize| (v as f64 * scale).round() as usize;
            let edit = Edit {
                trim: edit.trim.map(|(a, b)| (at(a), at(b))),
                looping: match edit.looping {
                    LoopChoice::At(a, b) => LoopChoice::At(at(a), at(b)),
                    other => other,
                },
                ..edit
            };
            let placement = Placement {
                target: match flags.track {
                    Some(0) => bail!("--track counts from 1"),
                    Some(t) => Target::Track(t - 1),
                    None => Target::Whole,
                },
                others: flags.others,
            };
            project.replace_placed(target, &audio, &edit, placement)?;
        }
        None if flags.track.is_some() => bail!("--track needs a SOURCE file for the track"),
        None => project.edit(
            target,
            &edit_of(flags, target.rate, target.samples as usize)?,
        )?,
    }
    let now = project
        .items(file)?
        .into_iter()
        .find(|i| i.key() == target.key())
        .map(|i| i.facts())
        .unwrap_or_default();
    Ok(format!("replaced {}: {now}\n", target.key()))
}

pub fn run_replace(dir: &Path, item: &str, source: Option<&Path>, flags: &EditFlags) -> Result<()> {
    print(replace_item(dir, item, source, flags)?)
}

/// Puts a changed file back.
pub fn restore_audio(dir: &Path, file: &str) -> Result<String> {
    let project = open(dir)?;
    let with = project.goes_with(file);
    let mut said =
        crate::front::restore_said_by(dir, file, "CitrusTool-Audio", || project.restore(file))?;
    if !with.is_empty() {
        said.push_str(&format!(
            "a sound archive and its loose group files belong together; back too: {}\n",
            with.join(", ")
        ));
    }
    Ok(said)
}

pub fn run_restore(dir: &Path, file: &str) -> Result<()> {
    print(restore_audio(dir, file)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_audio::testing::{ARCHIVE, STREAM, sample_project, tone};
    use citrustool_audio::wav;

    #[test]
    fn list_files_and_items() {
        let dir = sample_project();
        let files = list_audio(dir.path(), None).unwrap();
        assert!(
            files.contains("Sound archive  0000/romfs/Sound/game.bcsar"),
            "{files}"
        );
        assert!(files.ends_with("2 audio files\n"));
        let waves = list_audio(dir.path(), Some(ARCHIVE)).unwrap();
        assert!(waves.contains("BANK_A/000"), "{waves}");
        assert!(waves.contains("used by BANK_A, SE_SEQ"), "{waves}");
    }

    #[test]
    fn a_video_lists_its_pictures_and_its_sound() {
        use citrustool_audio::testing::{SILENT_VIDEO, VIDEO, add_videos};
        let dir = sample_project();
        add_videos(dir.path());
        let files = list_audio(dir.path(), None).unwrap();
        assert!(
            files.contains("Video          0000/romfs/Movie/fs1.dat"),
            "{files}"
        );
        let one = list_audio(dir.path(), Some(VIDEO)).unwrap();
        let lines: Vec<String> = (one.lines())
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            lines,
            [
                "pictures 400 x 240, 29.9 pictures a second, 0.3 s, 3D, left eye first",
                "fs1 IMA-ADPCM · 2 channels · 32,728 Hz · 0.3 s",
                "1 item"
            ]
        );
        let silent = list_audio(dir.path(), Some(SILENT_VIDEO)).unwrap();
        assert!(silent.ends_with("0 items\n"), "{silent}");
    }

    #[test]
    fn show_lists_sequences_and_banks() {
        let dir = sample_project();
        let all = show_audio(dir.path(), ARCHIVE).unwrap();
        assert!(
            all.contains("Sequence  SE_SEQ") && all.contains("1 track, 120 BPM"),
            "{all}"
        );
        assert!(all.ends_with("1 sequence, 1 bank\n"), "{all}");
        let one = show_audio(dir.path(), &format!("{ARCHIVE}#SE_SEQ")).unwrap();
        assert!(one.contains("  0003  tempo 120 BPM\n"), "{one}");
        let bank = show_audio(dir.path(), &format!("{ARCHIVE}#BANK_A")).unwrap();
        assert!(bank.contains("all keys: BANK_A/000"), "{bank}");
        assert!(show_audio(dir.path(), &format!("{ARCHIVE}#NOTHING")).is_err());
        assert!(show_audio(dir.path(), STREAM).is_err());
        // a sequence in a file of its own
        let own = "0000/romfs/Sound/own.bcseq";
        std::fs::write(
            dir.path().join(own),
            citrustool_audio::testing::sample_sequence(),
        )
        .unwrap();
        let own = show_audio(dir.path(), own).unwrap();
        assert!(
            own.starts_with("SE_OTHER:\n") && own.ends_with("8 commands, 2 notes\n"),
            "{own}"
        );
        assert!(show_audio(dir.path(), "../citrus.toml").is_err());
    }

    #[test]
    fn midi_writes_a_sequence_with_its_soundfont_and_a_whole_archive() {
        let dir = sample_project();
        let out = tempfile::tempdir().unwrap();
        let to = |name: &str| out.path().join(name);
        let one = midi_audio(
            dir.path(),
            &format!("{ARCHIVE}#SE_SEQ"),
            &to("one"),
            &[],
            false,
        )
        .unwrap();
        assert_eq!(one.lines().count(), 2, "{one}");
        let b = std::fs::read(to("one/SE_SEQ.mid")).unwrap();
        let (_, events) = citrustool_audio::testing::midi_events(&b);
        assert_eq!(events.iter().filter(|e| e.2[0] == 0x90).count(), 2);
        let font = std::fs::read(to("one/BANK_A.sf2")).unwrap();
        assert_eq!(citrustool_audio::testing::sf2_zones(&font).len(), 1);
        // a bank alone
        midi_audio(
            dir.path(),
            &format!("{ARCHIVE}#BANK_A"),
            &to("bank"),
            &[],
            false,
        )
        .unwrap();
        assert_eq!(std::fs::read(to("bank/BANK_A.sf2")).unwrap(), font);
        // all of it, into a folder that is new or named with --force
        let refused = midi_audio(dir.path(), ARCHIVE, &to("one"), &[], false).unwrap_err();
        assert!(refused.to_string().contains("--force"), "{refused}");
        // not into the project, where a build would take them into the game
        let inside = dir.path().join("0000/romfs/songs");
        for force in [false, true] {
            let refused = midi_audio(dir.path(), ARCHIVE, &inside, &[], force).unwrap_err();
            assert!(refused.to_string().contains("lies inside"), "{refused}");
        }
        assert!(!inside.exists());
        let all = midi_audio(dir.path(), ARCHIVE, &to("all"), &[], false).unwrap();
        assert!(
            all.starts_with("wrote 1 sequence and 1 SoundFont to "),
            "{all}"
        );
        assert_eq!(
            std::fs::read_to_string(to("all/songs.txt")).unwrap(),
            "SE_SEQ.mid plays with BANK_A.sf2\n"
        );
        for wrong in [STREAM.to_string(), format!("{ARCHIVE}#NOTHING")] {
            assert!(midi_audio(dir.path(), &wrong, &to("no"), &[], false).is_err());
        }
    }

    #[test]
    fn render_writes_a_sequence_as_it_sounds() {
        let dir = sample_project();
        let out = tempfile::tempdir().unwrap();
        let wav = out.path().join("song.wav");
        let go = Cancel::default();
        let render = |target: &str, to: &Path, force: bool| {
            render_audio(dir.path(), target, to, &[], force, &go)
        };
        let song = format!("{ARCHIVE}#SE_SEQ");
        let said = render(&song, &wav, false).unwrap();
        assert!(said.starts_with("SE_SEQ: 0:0"), "{said}");
        let samples = citrustool_audio::wav::read(&std::fs::read(&wav).unwrap()).unwrap();
        assert_eq!(samples.rate, citrustool_audio::synth::RATE);
        assert!(samples.channels[1].iter().any(|v| *v != 0.0));
        // only over a file that is there where asked to
        assert!(render(&song, &wav, false).is_err());
        render(&song, &wav, true).unwrap();
        // not into the project, and only sequences
        let refused = render(&song, &dir.path().join("0000/romfs/song.wav"), false).unwrap_err();
        assert!(refused.to_string().contains("lies inside"), "{refused}");
        let no = out.path().join("no.wav");
        for wrong in [
            ARCHIVE.to_string(),
            format!("{ARCHIVE}#BANK_A"),
            format!("{STREAM}#SE_SEQ"),
        ] {
            assert!(render(&wrong, &no, false).is_err());
        }
        let stop = Cancel::default();
        stop.cancel();
        let render = |to: &Path| render_audio(dir.path(), &song, to, &[], false, &stop);
        assert!(crate::is_cancelled(&render(&no).unwrap_err()));
        assert!(!no.exists());
        // a file that is there is told before the work, which would have been cancelled
        let there = render(&wav).unwrap_err().to_string();
        assert!(there.contains("already exists; use --force"), "{there}");
    }

    #[test]
    fn audio_list_shows_cri_waves() {
        let dir = citrustool_audio::testing::cri_project();
        let files = list_audio(dir.path(), None).unwrap();
        assert!(files.contains("Wave bank"), "{files}");
        assert!(files.contains("Cue sheet"), "{files}");
        let cue = files
            .lines()
            .find(|l| l.starts_with("Cue sheet"))
            .and_then(|l| l.split_whitespace().last())
            .unwrap();
        let waves = list_audio(dir.path(), Some(cue)).unwrap();
        assert!(
            waves.contains("jump") && waves.contains("HCA · 1 channel"),
            "{waves}"
        );
        assert!(
            waves.contains("voice") && waves.contains("ADX · 1 channel"),
            "{waves}"
        );
        let bank = files
            .lines()
            .find(|l| l.starts_with("Wave bank"))
            .and_then(|l| l.split_whitespace().last())
            .unwrap();
        let waves = list_audio(dir.path(), Some(bank)).unwrap();
        assert!(waves.contains("song") && waves.contains("HCA"), "{waves}");
    }

    #[test]
    fn replace_with_flags_then_restore() {
        let dir = sample_project();
        let src = dir.path().join("../new-theme.wav");
        let ch = tone(32_000, 32_000, 330.0, 9000.0);
        std::fs::write(&src, wav::write(32_000, &[ch.clone(), ch], None)).unwrap();
        let flags = EditFlags {
            looping: Some("0.25..1.0"),
            trim: Some("0..1.0"),
            ..EditFlags::default()
        };
        let text = replace_item(dir.path(), STREAM, Some(&src), &flags).unwrap();
        assert!(
            text.starts_with("replaced 0000/romfs/Sound/stream/town.bcstm: 2 channels"),
            "{text}"
        );
        assert!(text.contains("loops"), "{text}");
        // an edit without a source: no loop now
        let text = replace_item(
            dir.path(),
            STREAM,
            None,
            &EditFlags {
                no_loop: true,
                ..EditFlags::default()
            },
        )
        .unwrap();
        assert!(!text.contains("loops"), "{text}");
        assert!(replace_item(dir.path(), ARCHIVE, Some(&src), &EditFlags::default()).is_err());
        let wave = format!("{ARCHIVE}#SE_WAVE/000");
        assert!(
            replace_item(
                dir.path(),
                &wave,
                Some(&src),
                &EditFlags {
                    gain: Some(-3.0),
                    ..EditFlags::default()
                }
            )
            .is_ok()
        );
        assert!(
            list_audio(dir.path(), None)
                .unwrap()
                .contains("game.bcsar, changed")
        );
        std::fs::remove_file(src).unwrap();
    }

    #[test]
    fn export_and_import_round() {
        let dir = sample_project();
        let out = tempfile::tempdir().unwrap();
        let choice = ExportChoice {
            prefix: None,
            changed: false,
            streams: true,
            effects: false,
            force: false,
        };
        let text = export_audio(dir.path(), out.path(), &choice).unwrap();
        assert!(text.starts_with("exported 1 item of 1 file"), "{text}");
        assert!(export_audio(dir.path(), out.path(), &choice).is_err());
        let text = import_audio(dir.path(), out.path(), false, None).unwrap();
        assert!(
            text.contains("0 items change, 0 refused, 1 unchanged"),
            "{text}"
        );
    }

    #[test]
    fn seconds_typed_as_samples_are_noticed() {
        let trim = |text: &'static str| {
            let flags = EditFlags {
                trim: Some(text),
                ..EditFlags::default()
            };
            edit_of(&flags, 32_000, 40 * 32_000)
        };
        let err = trim("0..10").unwrap_err().to_string();
        assert!(err.contains("write seconds as 0.0..10.0"), "{err}");
        // also past the end of the sound
        assert!(trim("5..90").is_err());
        assert_eq!(trim("0.0..10.0").unwrap().trim, Some((0, 320_000)));
        assert_eq!(trim("0:00..0:10").unwrap().trim, Some((0, 320_000)));
        // a click cut out by the sample, and a short one in seconds
        assert_eq!(trim("100..800").unwrap().trim, Some((100, 800)));
        assert_eq!(trim("0.0..0.01").unwrap().trim, Some((0, 320)));
        // a game's own click: only samples can be meant
        let short = EditFlags {
            trim: Some("0..300"),
            ..EditFlags::default()
        };
        assert_eq!(edit_of(&short, 22_050, 404).unwrap().trim, Some((0, 300)));
    }

    #[test]
    fn loop_and_trim_are_both_in_the_source_time() {
        let flags = EditFlags {
            trim: Some("1000..5000"),
            looping: Some("2000..6000"),
            ..EditFlags::default()
        };
        let e = edit_of(&flags, 1000, 10_000).unwrap();
        // the edit counts the loop from the trim start, and it ends with the trim
        assert_eq!(e.looping, LoopChoice::At(1000, 4000));
    }

    #[test]
    fn tracks_in_list_and_replace() {
        let dir = sample_project();
        let (a, b) = (
            tone(40_000, 32_728, 300.0, 9000.0),
            tone(40_000, 32_728, 800.0, 3000.0),
        );
        let shop = "0000/romfs/Sound/stream/shop.bcstm";
        let bytes = citrustool_audio::testing::cstm_bytes(
            &[a.clone(), a, b.clone(), b],
            32_728,
            Some(&[&[0, 1], &[2, 3]]),
            Some(14_336),
        );
        std::fs::write(dir.path().join(shop), bytes).unwrap();
        let list = list_audio(dir.path(), Some(shop)).unwrap();
        assert!(
            list.contains("tracks 1: channels 0, 1 at 100 · 2: channels 2, 3 at 100"),
            "{list}"
        );
        let src = dir.path().join("../layer.wav");
        let c = tone(8000, 22_050, 600.0, 9000.0);
        std::fs::write(&src, wav::write(22_050, &[c], None)).unwrap();
        let whole = replace_item(dir.path(), shop, Some(&src), &EditFlags::default());
        assert!(whole.unwrap_err().to_string().contains("2 tracks"));
        let text = replace_item(
            dir.path(),
            shop,
            Some(&src),
            &EditFlags {
                track: Some(2),
                ..EditFlags::default()
            },
        )
        .unwrap();
        assert!(text.contains("loops"), "the stream keeps its loop: {text}");
        assert!(
            replace_item(
                dir.path(),
                shop,
                None,
                &EditFlags {
                    track: Some(2),
                    ..EditFlags::default()
                }
            )
            .is_err()
        );
        assert!(
            replace_item(
                dir.path(),
                shop,
                Some(&src),
                &EditFlags {
                    others: Some(Others::Mute),
                    ..EditFlags::default()
                }
            )
            .is_ok()
        );
        std::fs::remove_file(src).unwrap();
    }

    #[test]
    fn replacing_in_a_video_says_what_it_is() {
        use citrustool_audio::testing::{SILENT_VIDEO, VIDEO, add_videos};
        let dir = sample_project();
        add_videos(dir.path());
        let wav = dir.path().join("new.wav");
        let sound = [tone(4000, 32_728, 440.0, 9000.0)];
        std::fs::write(&wav, wav::write(32_728, &sound, None)).unwrap();
        for video in [SILENT_VIDEO, VIDEO] {
            for source in [Some(wav.as_path()), None] {
                let err = replace_item(dir.path(), video, source, &EditFlags::default());
                let err = format!("{:#}", err.unwrap_err());
                assert!(err.contains("the sound of a video"), "{err}");
            }
        }
    }
}
