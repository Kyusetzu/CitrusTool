//! Real check of Game Freak text against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`,
//! read only; skipped without it). Run it in release with `--ignored --nocapture`.
//!
//! Every member of every GARC (whole views, no walk cache, so nothing is written) and every loose
//! file is judged by the header check and by the full strict check. Every accepted file must
//! rebuild byte for byte, through `GfFile` and through `TextFile`. The counts (files, lines,
//! commands, files without a terminator, near misses) and the code table (each code with its
//! parameter counts, numbers only) are printed: no names, paths or text.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Hooks, Seen, Step};
use citrustool_text::gftext::{self, GfFile};
use citrustool_text::lms::{TextFile, Token};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&p, out);
        } else if t.is_file() {
            out.push(p);
        }
    }
}

#[derive(Default)]
struct Tally {
    counts: BTreeMap<&'static str, u64>,
    errors: BTreeMap<String, u64>,
    codes: BTreeMap<u16, BTreeSet<usize>>,
}

impl Tally {
    fn add(&mut self, k: &'static str, n: u64) {
        *self.counts.entry(k).or_default() += n;
    }
    fn merge(&mut self, o: Tally) {
        for (k, v) in o.counts {
            self.add(k, v);
        }
        for (k, v) in o.errors {
            *self.errors.entry(k).or_default() += v;
        }
        for (k, v) in o.codes {
            self.codes.entry(k).or_default().extend(v);
        }
    }
}

fn judge(bytes: &[u8], t: &mut Tally) {
    let head = gftext::head_says_gf(bytes, bytes.len() as u64);
    let file = GfFile::parse(bytes);
    match (head, &file) {
        (false, Ok(_)) => t.add("accepted without its header", 1),
        (true, Err(e)) => {
            t.add("near misses", 1);
            *t.errors.entry(format!("near miss: {e}")).or_default() += 1;
        }
        _ => {}
    }
    let Ok(file) = file else { return };
    t.add("files", 1);
    t.add("lines", file.messages.len() as u64);
    match file.to_bytes() {
        Ok(b) if b == bytes => t.add("identical", 1),
        Ok(_) => t.add("differ", 1),
        Err(_) => t.add("rebuild fails", 1),
    }
    match TextFile::parse_gf(bytes) {
        Ok(tf) if tf.to_bytes() == bytes => t.add("identical as a text file", 1),
        Ok(_) => t.add("differ as a text file", 1),
        Err(_) => t.add("text file fails", 1),
    }
    for m in &file.messages {
        for token in m.tokens() {
            if let Token::Gf { code, params } = token {
                t.add("commands", 1);
                t.codes.entry(*code).or_default().insert(params.len());
            }
            if let Token::Pua(_) = token {
                t.add("private-use characters", 1);
            }
        }
    }
    // every line rebuilt fresh at once must read back with the same tokens
    let mut fresh = file.clone();
    for m in &mut fresh.messages {
        let tokens = m.tokens().to_vec();
        m.set_tokens(vec![Token::Text(String::from("\u{1}"))]);
        m.set_tokens(tokens);
    }
    match fresh.to_bytes().ok().and_then(|b| GfFile::parse(&b).ok()) {
        Some(again) => {
            let mut gained = false;
            for (i, m) in file.messages.iter().enumerate() {
                if again.messages[i].tokens() != m.tokens() {
                    t.add("lines that do not re-encode", 1);
                }
                gained |= file.stated_len(i) < again.stated_len(i);
            }
            if gained {
                t.add("files with a line that gains a terminator", 1);
            }
        }
        None => t.add("lines that do not re-encode", file.messages.len() as u64),
    }
}

#[test]
#[ignore = "real check over the samples"]
fn gf_text_round_trips_in_the_samples() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    let projects = PathBuf::from(dir).join("projects");
    let mut roots: Vec<PathBuf> = std::fs::read_dir(&projects)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    roots.sort();
    let mut jobs = Vec::new();
    for root in &roots {
        let mut all = Vec::new();
        files(root, &mut all);
        jobs.extend(all.into_iter().map(|f| (root.clone(), f)));
    }
    let next = AtomicUsize::new(0);
    let total = Mutex::new(Tally::default());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let mut t = Tally::default();
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((root, path)) = jobs.get(k) else {
                        break;
                    };
                    let mut head = [0u8; 0x14];
                    let n = std::fs::File::open(path)
                        .and_then(|mut f| f.read(&mut head))
                        .unwrap_or(0);
                    let len = std::fs::metadata(path).map_or(0, |m| m.len());
                    if head[..n].starts_with(b"CRAG") {
                        t.add("GARCs", 1);
                        let rel = path
                            .strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned();
                        let mut admit = |_: &str, _: u64| true;
                        let mut listed = |_: &str, _, _: &[citrustool_archive::Member], _: bool| {};
                        let mut hooks = Hooks {
                            admit: &mut admit,
                            listed: &mut listed,
                            whole: true,
                        };
                        let _ = members::walk_admitted(
                            root,
                            &rel,
                            false,
                            &mut hooks,
                            &mut |s: &Seen| {
                                t.add("GARC members", 1);
                                judge(s.head, &mut t);
                                Step::Skip
                            },
                        );
                    } else {
                        t.add("loose files", 1);
                        // only a file whose header says so is read whole
                        if gftext::head_says_gf(&head[..n], len)
                            && let Ok(b) = std::fs::read(path)
                        {
                            t.add("loose GF text by its header", 1);
                            judge(&b, &mut t);
                        }
                    }
                }
                total.lock().unwrap().merge(t);
            });
        }
    });
    let t = total.into_inner().unwrap();
    for (k, v) in &t.counts {
        println!("{k}: {v}");
    }
    for (k, v) in &t.errors {
        println!("error {v}: {k}");
    }
    let pairs: usize = t.codes.values().map(BTreeSet::len).sum();
    println!("codes: {}, code/arity pairs: {pairs}", t.codes.len());
    for (code, counts) in &t.codes {
        let counts: Vec<String> = counts.iter().map(usize::to_string).collect();
        println!("code {code:04X}: {}", counts.join(","));
    }
    let get = |k| t.counts.get(k).copied().unwrap_or(0);
    assert_eq!(get("files"), get("identical"));
    assert_eq!(get("files"), get("identical as a text file"));
    assert_eq!(get("lines that do not re-encode"), 0);
}

/// One GF member per project (in the overlay only: it writes): a character appended to the
/// first line with text saves, reads back, and the restore brings the GARC back byte for byte.
/// Counts only.
#[test]
#[ignore]
fn gf_text_edit_and_restore_in_the_samples() {
    use citrustool_text::project::TextProject;
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    let projects = PathBuf::from(dir).join("projects");
    let mut roots: Vec<PathBuf> = std::fs::read_dir(&projects)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    roots.sort();
    let mut t = Tally::default();
    for root in roots {
        // the Game Freak titles keep their GARCs under romfs/a
        if !root.join("0000/romfs/a").is_dir() {
            continue;
        }
        t.add("projects with romfs/a", 1);
        let Ok(project) = TextProject::open(&root, None) else {
            t.add("projects that do not open", 1);
            continue;
        };
        // the first GF member with a line of text
        let found = project
            .files()
            .into_iter()
            .filter(|e| e.path.contains("::"))
            .find_map(|e| {
                let file = project.load(&e.path).ok().filter(TextFile::is_gf)?;
                let i = file.parts[0]
                    .messages
                    .iter()
                    .position(|m| !m.plain_text().is_empty())?;
                Some((e.path, file, i))
            });
        let Some((path, mut file, i)) = found else {
            continue;
        };
        t.add("projects with GF text", 1);
        let garc = root.join(path.split("::").next().unwrap());
        let before = std::fs::read(&garc).unwrap();
        let old = file.parts[0].messages[i].plain_text();
        let mut tokens = file.parts[0].messages[i].tokens().to_vec();
        tokens.push(Token::Text("x".into()));
        file.parts[0].messages[i].set_tokens(tokens);
        if project.save(&path, &file).is_err() {
            t.add("saves refused", 1);
            continue;
        }
        let again = project.load(&path).unwrap();
        if again.parts[0].messages[i].plain_text() == format!("{old}x") {
            t.add("edits read back", 1);
        }
        // the limits of the edit, against the file's own originals
        if project.gf_font().is_some() {
            t.add("projects with a font for GF text", 1);
        }
        let tree = TextProject::open(&root, None).map(|p| p.leave_nested_to_tree());
        if tree.is_ok_and(|p| p.gf_font().is_some()) {
            t.add("projects with a font for GF text (tree mode)", 1);
        }
        if let (Ok(Some(original)), Ok(base)) = (project.original(&path), project.gf_box(&path)) {
            use citrustool_text::checks::{Rule, gf_limits};
            t.add("boxes from originals", 1);
            let found = gf_limits(&again, &original, &base, project.gf_font());
            for (rule, name) in [
                (Rule::BoxWidth, "edits over the file's widest line"),
                (Rule::BoxLines, "edits over the file's fullest page"),
                (Rule::MissingGlyph, "edits with glyphs the font lacks"),
            ] {
                t.add(name, found.iter().filter(|v| v.rule == rule).count() as u64);
            }
        }
        if project.restore_file(&path).is_ok() && std::fs::read(&garc).unwrap() == before {
            t.add("restores byte-identical", 1);
        }
    }
    for (k, v) in &t.counts {
        println!("{k}: {v}");
    }
    let n = t.counts.get("projects with GF text").copied().unwrap_or(0);
    assert!(n > 0, "no GF text found");
    assert_eq!(t.counts.get("edits read back").copied().unwrap_or(0), n);
    assert_eq!(
        t.counts
            .get("restores byte-identical")
            .copied()
            .unwrap_or(0),
        n
    );
}
