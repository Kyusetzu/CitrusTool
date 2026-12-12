//! `citrustool audio`: list, export, import and replace a project's music and sound effects, and
//! restore files.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_audio::edit::{Edit, LoopChoice};
use citrustool_audio::folder::{self, Filter};

use citrustool_audio::project::{Others, Placement, Target};

use crate::front::audio::{
    export_summary, holder_word, import_summary, open, parse_range, tracks_line,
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
            let items = project.items(file)?;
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
    if out.exists() && std::fs::read_dir(out)?.next().is_some() && !choice.force {
        bail!(
            "{} is not empty (--force exports into it anyway)",
            out.display()
        );
    }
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
    let report = folder::import(&project, folder_path, apply, others, &Cancel::default())?;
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

fn edit_of(flags: &EditFlags, rate: u32) -> Result<Edit> {
    let range = |text: &str, what: &str| {
        parse_range(text, rate).with_context(|| {
            format!("{what} {text:?}: give start..end as samples, seconds or m:ss.mmm")
        })
    };
    let trim = flags.trim.map(|t| range(t, "--trim")).transpose()?;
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
            let edit = edit_of(flags, audio.rate)?;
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
        None => project.edit(target, &edit_of(flags, target.rate)?)?,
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
    Ok(crate::front::restore_said_by(
        dir,
        file,
        "CitrusTool-Audio",
        || project.restore(file),
    )?)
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
    fn loop_and_trim_are_both_in_the_source_time() {
        let flags = EditFlags {
            trim: Some("1000..5000"),
            looping: Some("2000..6000"),
            ..EditFlags::default()
        };
        let e = edit_of(&flags, 1000).unwrap();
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
}
