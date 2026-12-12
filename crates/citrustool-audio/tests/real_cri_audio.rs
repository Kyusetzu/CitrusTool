//! Real checks of the CRI audio in the Mario & Sonic CPKs (`$CITRUSTOOL_CIA_DIR/projects/`, read
//! only; run in the bwrap overlay, release, `--ignored --nocapture`). Counts only.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind, Stated};
use citrustool_archive::wrap::Wrap;
use citrustool_archive::{cpk, crilayla};
use citrustool_audio::{acb, awb};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[derive(Default)]
pub struct Tally(pub BTreeMap<String, u64>);

impl Tally {
    pub fn add(&mut self, k: impl Into<String>, n: u64) {
        *self.0.entry(k.into()).or_default() += n;
    }
}

/// The members of `blob` (a CPK; CRILAYLA ones decoded), and the nested CPKs' members as levels
/// of their own.
fn levels(blob: &[u8], out: &mut Vec<Vec<Vec<u8>>>, depth: u32) {
    let Ok(m) = container::list(Kind::Cpk, &mut Cursor::new(blob), blob.len() as u64) else {
        return;
    };
    let mut here = Vec::new();
    for mem in &m {
        let s = &blob[mem.range.start as usize..mem.range.end as usize];
        let plain = if mem.stated == Stated::Packed(Wrap::Crilayla) {
            crilayla::decompress(s).unwrap_or_default()
        } else {
            s.to_vec()
        };
        if plain.starts_with(cpk::MAGIC) && depth < 4 {
            levels(&plain, out, depth + 1);
        } else {
            here.push(plain);
        }
    }
    out.push(here);
}

/// Every CPK level of the samples, one at a time.
pub fn each_level(mut f: impl FnMut(&[Vec<u8>])) -> bool {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return false;
    };
    let mut files = Vec::new();
    walk(&PathBuf::from(dir).join("projects"), &mut files);
    for path in files {
        let mut magic = [0u8; 4];
        if !File::open(&path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok_and(|_| &magic == cpk::MAGIC)
        {
            continue;
        }
        let mut out = Vec::new();
        levels(&fs::read(&path).unwrap(), &mut out, 0);
        for level in &out {
            f(level);
        }
    }
    true
}

#[test]
#[ignore]
fn cri_banks_and_sheets_rebuild() {
    let mut t = Tally::default();
    let ran = each_level(|level| {
        let banks: Vec<&Vec<u8>> = level.iter().filter(|s| awb::is_awb(s)).collect();
        for b in &banks {
            match awb::read(b) {
                Ok(a) => {
                    t.add("banks", 1);
                    t.add("bank entries", a.entries.len() as u64);
                    let same = awb::replace(b, &BTreeMap::new()).is_ok_and(|o| o == **b);
                    let first = a.entries.first().map(|r| b[r.clone()].to_vec());
                    let by_itself = first.is_none_or(|f| {
                        awb::replace(b, &BTreeMap::from([(0, f)])).is_ok_and(|o| o == **b)
                    });
                    t.add("banks identical unchanged", u64::from(same));
                    t.add(
                        "banks identical with entry 0 by itself",
                        u64::from(by_itself),
                    );
                }
                Err(_) => t.add("BANKS THAT DO NOT READ", 1),
            }
        }
        for s in level.iter().filter(|s| acb::is_acb(s)) {
            let Ok(a) = acb::read(s) else {
                t.add("SHEETS THAT DO NOT READ", 1);
                continue;
            };
            t.add("sheets", 1);
            t.add("waveform rows", a.waves.len() as u64);
            t.add("waveform rows named", a.names.len() as u64);
            match &a.memory {
                Some(acb::Memory::Awb(r)) | Some(acb::Memory::Cpk(r)) => {
                    let kind = if matches!(a.memory, Some(acb::Memory::Awb(_))) {
                        "bank"
                    } else {
                        "CPK"
                    };
                    t.add(format!("sheets with a memory {kind}"), 1);
                    let same = acb::with_memory(s, &s[r.clone()]).is_ok_and(|o| o == *s);
                    t.add(
                        format!("memory {kind} written back by itself identical"),
                        u64::from(same),
                    );
                    if kind == "bank" {
                        let ok = awb::read(&s[r.clone()]).is_ok();
                        t.add("memory banks that read", u64::from(ok));
                    }
                }
                None => {}
            }
            if a.stream_header.is_some() || !a.stream_hashes.is_empty() {
                t.add("sheets with a streamed bank", 1);
                let pairs: Vec<&&Vec<u8>> = banks.iter().filter(|b| a.pairs(s, b)).collect();
                t.add(
                    format!("streamed sheets pairing with {} banks", pairs.len().min(2)),
                    1,
                );
                if let [b] = pairs[..] {
                    let same = acb::with_stream(s, b, b).is_ok_and(|o| o == *s);
                    t.add(
                        "sheets following their bank unchanged identical",
                        u64::from(same),
                    );
                }
            }
        }
    });
    if ran {
        for (k, v) in &t.0 {
            println!("{k}: {v}");
        }
    }
}
