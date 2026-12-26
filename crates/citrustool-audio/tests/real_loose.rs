//! Opt-in: sound archives cut on purpose, with their loose group files, under the projects in
//! `CITRUSTOOL_PROJECTS_DIR` (a folder of project folders). Joined, every file but those of groups
//! the title does not ship is there and every wave plays; a wave replaced in a loose group reads
//! back, every other file keeps its bytes, and a restore brings all files back byte for byte. It
//! writes into the project, so run it on a copy or an overlay, with `--release`. Prints counts only.
//! Skipped without the variable.

use std::path::Path;

use citrustool_audio::csar::{self, Archive};
use citrustool_audio::edit::Edit;
use citrustool_audio::project::{AudioProject, Holder};
use citrustool_audio::wav::Audio;
use citrustool_audio::{loose, testing};

/// The files of the sound folder that belong together: path, bytes.
fn state(folder: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(f) = folders.pop() {
        for e in std::fs::read_dir(f).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                folders.push(p);
            } else if p.extension().is_some_and(|e| e == "bcsar" || e == "bcgrp") {
                out.push((p.clone(), std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// Every file of the archive, by ID.
fn files<'a>(a: &Archive, b: &'a [u8]) -> Vec<Option<&'a [u8]>> {
    (0..a.files.len() as u32).map(|id| a.file(b, id)).collect()
}

#[test]
fn cut_archives_go_with_their_loose_groups() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let project = AudioProject::open(&root).unwrap();
        for file in project.loose_files() {
            let full = root.join(&file.path);
            let short = std::fs::read(&full).unwrap();
            if file.holder != Holder::Archive || !loose::is_cut(&short, short.len() as u64) {
                continue;
            }
            let folder = full.parent().unwrap();
            let before = state(folder);
            let (holder, bytes, items) = project.read_items(&file.path).unwrap();
            assert_eq!(holder.read_only(&bytes), None);
            let a = csar::read(&bytes).unwrap();
            let all = loose::groups(&csar::read(&short).unwrap());
            // joined and split again, all is as before
            let ids: Vec<u32> = all.iter().map(|g| g.file).collect();
            let (s, parts) = loose::split(&bytes, &a, &ids).unwrap();
            assert!(s == short);
            let there = parts.iter().filter(|p| p.starts_with(b"CGRP")).count();
            assert_eq!(there + 1, before.len());
            for item in &items {
                let pcm = project.pcm(item);
                assert!(pcm.is_ok_and(|p| p[0].len() == item.samples as usize));
                if items.len() > 400 {
                    break;
                }
            }
            // a wave of every sixth group that is there
            let mut changed = 0;
            for group in a.groups.iter().filter(|g| ids.contains(&g.file)).step_by(6) {
                let mut held = a.wave_archives.iter().enumerate();
                let Some((warc, _)) = held.find(|(_, w)| group.embeds(w.file)) else {
                    continue;
                };
                let item = items.iter().find(|i| i.wave.is_some_and(|w| w.0 == warc));
                let item = item.unwrap();
                let len = 20_000 + changed;
                let tone = testing::tone(len, item.rate, 440.0, 8000.0);
                let new = Audio {
                    rate: item.rate,
                    channels: vec![tone.iter().map(|&v| f32::from(v) / 32768.0).collect()],
                    looping: None,
                };
                project.replace(item, &new, &Edit::default()).unwrap();
                let (_, now, list) = project.read_items(&file.path).unwrap();
                let same = |i: &&citrustool_audio::project::AudioItem| i.key() == item.key();
                assert_eq!(list.iter().find(same).unwrap().samples as usize, len);
                let n = csar::read(&now).unwrap();
                assert_eq!((n.outside(), n.cut()), (a.outside(), false));
                let (old, new) = (files(&a, &bytes), files(&n, &now));
                let differ: Vec<usize> = (0..old.len()).filter(|&i| old[i] != new[i]).collect();
                // the wave archive and the groups that hold it
                let held = |i: &usize| {
                    *i as u32 == a.wave_archives[warc].file
                        || (a.groups.iter())
                            .any(|g| g.file == *i as u32 && g.embeds(a.wave_archives[warc].file))
                };
                assert!(!differ.is_empty() && differ.iter().all(held), "{differ:?}");
                assert!(project.changed(&file.path));
                assert!(project.restore(&file.path).unwrap());
                assert!(state(folder) == before);
                changed += 1;
            }
            eprintln!(
                "RESULT {}: {} waves, {there} of {} groups, {} files not there, {changed} changed",
                file.path,
                items.len(),
                all.len(),
                a.outside()
            );
        }
    }
}
