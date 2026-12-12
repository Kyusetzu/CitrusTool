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

/// The waves of a level: the entries of its banks and of its sheets' memory banks.
fn waves(level: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut bank = |b: &[u8]| {
        if let Ok(a) = awb::read(b) {
            out.extend(a.entries.iter().map(|r| b[r.clone()].to_vec()));
        }
    };
    for m in level {
        if awb::is_awb(m) {
            bank(m);
        } else if acb::is_acb(m) {
            if let Ok(Some(acb::Memory::Awb(r))) = acb::read(m).map(|a| a.memory) {
                bank(&m[r]);
            }
        }
    }
    out
}

/// ffmpeg's 16-bit samples (interleaved) of `b` read as `format`.
fn ffmpeg(format: &str, b: &[u8]) -> Option<Vec<i16>> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            format,
            "-i",
            "-",
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = c.stdin.take()?;
    let data = b.to_vec();
    let w = std::thread::spawn(move || stdin.write_all(&data));
    let out = c.wait_with_output().ok()?;
    let _ = w.join();
    out.status.success().then(|| {
        out.stdout
            .chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]))
            .collect()
    })
}

/// Largest difference of ours (per channel) against ffmpeg's interleaved samples, over the
/// length both have.
fn worst(ours: &[Vec<i16>], theirs: &[i16]) -> (u32, usize) {
    let ch = ours.len();
    let n = ours[0].len().min(theirs.len() / ch);
    let mut w = 0u32;
    for k in 0..n {
        for (c, o) in ours.iter().enumerate() {
            w = w.max(o[k].abs_diff(theirs[k * ch + c]).into());
        }
    }
    (w, n)
}

#[test]
#[ignore]
fn cri_codecs_decode_like_ffmpeg() {
    use citrustool_audio::{adx, hca};
    let mut t = Tally::default();
    let (mut seen_hca, mut seen_adx) = (0u64, 0u64);
    let ran = each_level(|level| {
        for w in waves(level) {
            if hca::is_hca(&w) {
                seen_hca += 1;
                let Ok(i) = hca::info(&w) else {
                    t.add("hca header refused", 1);
                    continue;
                };
                let Ok(raw) = hca::decode_untrimmed(&w, &i) else {
                    t.add("hca frames refused", 1);
                    continue;
                };
                t.add("hca decoded", 1);
                if seen_hca % 25 != 1 {
                    continue;
                }
                let ours: Vec<Vec<i16>> = raw
                    .iter()
                    .map(|c| c.iter().map(|&x| hca::to_i16(x)).collect())
                    .collect();
                let Some(theirs) = ffmpeg("hca", &w) else {
                    t.add("hca compared: ffmpeg failed", 1);
                    continue;
                };
                let (d, n) = worst(&ours, &theirs);
                t.add(format!("hca compared: max diff {}", d.min(2)), 1);
                if n != ours[0].len() {
                    t.add("hca compared: lengths differ", 1);
                }
            } else if adx::is_adx(&w) {
                seen_adx += 1;
                let Ok((_, ours)) = adx::decode(&w) else {
                    t.add("adx refused", 1);
                    continue;
                };
                t.add("adx decoded", 1);
                if seen_adx % 10 != 1 {
                    continue;
                }
                let Some(theirs) = ffmpeg("adx", &w) else {
                    t.add("adx compared: ffmpeg failed", 1);
                    continue;
                };
                let (d, _) = worst(&ours, &theirs);
                t.add(format!("adx compared: max diff {}", d.min(2)), 1);
            } else {
                let m: String = w
                    .iter()
                    .take(4)
                    .map(|&c| {
                        if c.is_ascii_alphanumeric() {
                            c as char
                        } else {
                            '.'
                        }
                    })
                    .collect();
                t.add(format!("other waves: {m}"), 1);
            }
        }
    });
    if !ran {
        return;
    }
    for (k, v) in &t.0 {
        println!("{k}: {v}");
    }
    assert_eq!(t.0.get("hca header refused"), None);
    assert_eq!(t.0.get("hca frames refused"), None);
    assert_eq!(t.0.get("adx refused"), None);
    assert_eq!(t.0.get("hca compared: max diff 2"), None);
    assert_eq!(t.0.get("adx compared: max diff 1"), None);
    assert_eq!(t.0.get("adx compared: max diff 2"), None);
}

fn snr(a: &[i16], b: &[i16]) -> f64 {
    let s: f64 = a.iter().map(|&x| f64::from(x).powi(2)).sum();
    let e: f64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
        .sum();
    if e == 0.0 || s == 0.0 {
        99.0
    } else {
        10.0 * (s / e).log10()
    }
}

fn spread(name: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    if let (Some(lo), Some(hi)) = (v.first(), v.last()) {
        println!(
            "{name}: {} waves, SNR min {lo:.1} median {:.1} max {hi:.1} dB",
            v.len(),
            v[v.len() / 2]
        );
    }
}

#[test]
#[ignore]
fn cri_waves_reencode() {
    use citrustool_audio::{adx, hca};
    let (mut h, mut a) = (Vec::new(), Vec::new());
    let (mut seen_h, mut seen_a) = (0u64, 0u64);
    let mut t = Tally::default();
    let ran = each_level(|level| {
        for w in waves(level) {
            if hca::is_hca(&w) {
                seen_h += 1;
                if seen_h % 250 != 1 || h.len() >= 100 {
                    continue;
                }
                let (i, pcm) = hca::decode(&w).unwrap();
                let b = hca::encode(&i, &pcm, i.looping()).unwrap();
                let (j, back) = hca::decode(&b).expect("our HCA decodes, CRCs hold");
                assert_eq!((j.looping(), j.samples()), (i.looping(), i.samples()));
                let s = pcm
                    .iter()
                    .zip(&back)
                    .map(|(x, y)| snr(x, y))
                    .fold(f64::MAX, f64::min);
                h.push(s);
                if let Some(theirs) = ffmpeg("hca", &b) {
                    let raw = hca::decode_untrimmed(&b, &j).unwrap();
                    let ours: Vec<Vec<i16>> = raw
                        .iter()
                        .map(|c| c.iter().map(|&x| hca::to_i16(x)).collect())
                        .collect();
                    t.add(
                        format!(
                            "hca re-encoded, ffmpeg max diff {}",
                            worst(&ours, &theirs).0.min(2)
                        ),
                        1,
                    );
                } else {
                    t.add("hca re-encoded, ffmpeg failed", 1);
                }
            } else if adx::is_adx(&w) {
                seen_a += 1;
                if seen_a % 13 != 1 || a.len() >= 100 {
                    continue;
                }
                let (i, pcm) = adx::decode(&w).unwrap();
                let b = adx::encode(&w, &pcm, i.looping).unwrap();
                let (j, back) = adx::decode(&b).unwrap();
                assert_eq!((j.looping, j.samples), (i.looping, i.samples));
                let s = pcm
                    .iter()
                    .zip(&back)
                    .map(|(x, y)| snr(x, y))
                    .fold(f64::MAX, f64::min);
                a.push(s);
                match ffmpeg("adx", &b) {
                    Some(theirs) => t.add(
                        format!(
                            "adx re-encoded, ffmpeg max diff {}",
                            worst(&back, &theirs).0.min(2)
                        ),
                        1,
                    ),
                    None => t.add("adx re-encoded, ffmpeg failed", 1),
                }
            }
        }
    });
    if !ran {
        return;
    }
    spread("hca", h);
    spread("adx", a);
    for (k, v) in &t.0 {
        println!("{k}: {v}");
    }
}
