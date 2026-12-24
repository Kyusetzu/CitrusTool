//! Every sequence and every bank of real titles reads. Set `CITRUSTOOL_PROJECTS_DIR` to a folder
//! of unpacked projects; without it the test does nothing.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use citrustool_audio::csar::{self, SoundKind};
use citrustool_audio::{bank, seq};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// Each file of `magic` inside `b`, by its own size field.
fn inside<'a>(b: &'a [u8], magic: &'a [u8; 6]) -> impl Iterator<Item = &'a [u8]> {
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(i) = b[at..].windows(6).position(|w| w == magic) {
            let start = at + i;
            at = start + 6;
            let size = b
                .get(start + 12..start + 16)
                .map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize)?;
            if let Some(f) = start.checked_add(size).and_then(|end| b.get(start..end)) {
                return Some(f);
            }
        }
        None
    })
}

#[test]
fn every_sequence_and_bank_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    let mut seen = HashSet::new();
    let mut problems = Vec::new();
    let (mut sequences, mut banks, mut starts, mut empty, mut commands, mut regions) =
        (0, 0, 0, 0, 0, 0);
    for path in files {
        // sequences lie in sound archives, and in one archive of their own per Pokemon title,
        // which its start tells
        let mut head = Vec::new();
        let read = std::fs::File::open(&path).and_then(|f| {
            use std::io::Read;
            f.take(4 << 20).read_to_end(&mut head)
        });
        let archive = head.starts_with(b"CSAR");
        if read.is_err()
            || !archive
                && !(head.starts_with(b"CRAG") && inside(&head, b"CSEQ\xFF\xFE").next().is_some())
        {
            continue;
        }
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        if !seen.insert(hash(&b)) {
            continue;
        }
        for f in inside(&b, b"CSEQ\xFF\xFE") {
            if !seen.insert(hash(f)) {
                continue;
            }
            sequences += 1;
            match seq::read(f) {
                Ok(s) => {
                    commands += s.commands.len();
                    let names = s.names();
                    for row in s.all_rows() {
                        assert!(!s.text(row, &names).is_empty());
                    }
                }
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
        if !archive {
            continue;
        }
        let a = match csar::read(&b) {
            Ok(a) => a,
            Err(e) => {
                problems.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        // the listing's limits hold for every retail archive
        for e in citrustool_audio::score::entries(&b).unwrap() {
            if e.facts.is_err_and(|why| why.contains("too often")) {
                problems.push(format!("{}: {} is over a limit", path.display(), e.name));
            }
        }
        for (i, s) in a.sounds.iter().enumerate() {
            if s.kind != SoundKind::Sequence {
                continue;
            }
            // a few sounds name files of no bytes
            match a.file(&b, s.file) {
                None | Some([]) => empty += 1,
                Some(f) => {
                    let read = seq::read(f);
                    let start = s.start.unwrap();
                    match read {
                        Ok(q) if !q.reached(start).is_empty() => starts += 1,
                        Ok(_) => problems.push(format!("{} sound {i}: {start:#x}", path.display())),
                        Err(e) => problems.push(format!("{} sound {i}: {e}", path.display())),
                    }
                }
            }
        }
        for (i, x) in a.banks.iter().enumerate() {
            let Some(f) = a.file(&b, x.file).filter(|f| !f.is_empty()) else {
                continue;
            };
            if !seen.insert(hash(f)) {
                continue;
            }
            banks += 1;
            match bank::read(f) {
                Ok(k) => {
                    regions += k.instruments.iter().flatten().map(Vec::len).sum::<usize>();
                    // every retail region has an envelope
                    assert!(
                        k.instruments
                            .iter()
                            .flatten()
                            .flatten()
                            .all(|r| r.envelope.is_some_and(|e| e.iter().all(|&v| v < 128)))
                    );
                    assert!(
                        k.lines(&|w, i| format!("{w}/{i}")).len()
                            >= k.instruments.iter().flatten().count()
                    );
                }
                Err(e) => problems.push(format!("{} bank {i}: {e}", path.display())),
            }
        }
    }
    println!(
        "RESULT {sequences} sequences, {commands} commands, {starts} starts, {empty} without a file, {banks} banks, {regions} regions, {} problems",
        problems.len()
    );
    assert!(
        problems.is_empty(),
        "{:#?}",
        &problems[..problems.len().min(20)]
    );
}
