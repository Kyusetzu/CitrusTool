//! Survey for the Game Freak text box (`$CITRUSTOOL_CIA_DIR/projects/`, read only; run it in the
//! bwrap overlay, release, `--ignored --nocapture`).
//!
//! Per Pokémon project: the fonts (BCFNT members of its GARCs) and, measured with the font that has
//! the most glyphs, the width of every original line of Game Freak text and the lines per page
//! (pages end at the wait codes 0xBE00 and 0xBE01). Numbers only: no text.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use citrustool_archive::members::{self, Hooks, Seen, Step};
use citrustool_text::bcfnt::FontWidths;
use citrustool_text::gftext::{self, GfFile};
use citrustool_text::lms::Token;

fn garcs(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != ".citrus") {
                garcs(&p, root, out);
            }
        } else if std::fs::read(&p).is_ok_and(|b| b.starts_with(b"CRAG")) {
            out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
        }
    }
}

#[derive(Default)]
struct Garc {
    files: usize,
    widths: Vec<u32>,
    plain: Vec<u32>,
    pages: Vec<u32>,
    missing: usize,
    chars: usize,
}

fn pct(v: &mut [u32], p: f64) -> u32 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[((v.len() - 1) as f64 * p).round() as usize]
}

/// Widths of the lines of `file` with `font`, and the lines per page.
fn measure(file: &GfFile, font: &FontWidths, g: &mut Garc) {
    for m in &file.messages {
        let (mut width, mut variable, mut lines) = (0u32, false, 1u32);
        let end_line = |width: &mut u32, variable: &mut bool, g: &mut Garc| {
            g.widths.push(*width);
            if !*variable {
                g.plain.push(*width);
            }
            *width = 0;
            *variable = false;
        };
        for t in m.tokens() {
            match t {
                Token::Text(s) => {
                    for c in s.chars() {
                        if c == '\n' {
                            end_line(&mut width, &mut variable, g);
                            lines += 1;
                            continue;
                        }
                        g.chars += 1;
                        if !font.has(c) {
                            g.missing += 1;
                        }
                        width += font.advance(c);
                    }
                }
                Token::Pua(u) => {
                    let c = char::from_u32(u32::from(*u)).unwrap();
                    g.chars += 1;
                    if !font.has(c) {
                        g.missing += 1;
                    }
                    width += font.advance(c);
                }
                Token::Gf {
                    code: 0xBE00 | 0xBE01,
                    ..
                } => {
                    end_line(&mut width, &mut variable, g);
                    g.pages.push(lines);
                    lines = 1;
                }
                Token::Gf { code, .. } if code >> 8 == 1 || code >> 8 == 2 => variable = true,
                _ => {}
            }
        }
        end_line(&mut width, &mut variable, g);
        g.pages.push(lines);
    }
}

#[test]
#[ignore]
fn gf_text_box_survey() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    let projects = PathBuf::from(dir).join("projects");
    let mut roots: Vec<PathBuf> = std::fs::read_dir(&projects)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    roots.retain(|r| r.join("0000/romfs/a").is_dir());
    roots.sort();
    let out = std::sync::Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for root in &roots {
            let out = &out;
            scope.spawn(move || {
                let mut list = Vec::new();
                garcs(&root.join("0000/romfs"), root, &mut list);
                let mut fonts: Vec<(String, FontWidths)> = Vec::new();
                let mut texts: BTreeMap<String, Vec<GfFile>> = BTreeMap::new();
                for rel in &list {
                    let mut admit = |_: &str, _: u64| true;
                    let mut listed = |_: &str, _, _: &[citrustool_archive::Member], _: bool| {};
                    let mut hooks = Hooks {
                        admit: &mut admit,
                        listed: &mut listed,
                        whole: true,
                    };
                    let _ = members::walk_admitted(root, rel, false, &mut hooks, &mut |s: &Seen| {
                        if s.head.starts_with(b"CFNT")
                            && let Ok(f) = FontWidths::parse(s.head)
                        {
                            fonts.push((s.address.to_string(), f));
                        } else if gftext::head_says_gf(s.head, s.head.len() as u64)
                            && let Ok(f) = GfFile::parse(s.head)
                        {
                            texts.entry(rel.clone()).or_default().push(f);
                        }
                        Step::Skip
                    });
                }
                let mut report = String::new();
                for (a, f) in &fonts {
                    let a = a.trim_start_matches("0000/romfs/");
                    report.push_str(&format!(
                        "  font {a}: {} glyphs, line feed {}, widest {}\n",
                        f.glyph_count(),
                        f.line_feed,
                        f.widest()
                    ));
                }
                let Some((_, font)) = fonts.iter().max_by_key(|(_, f)| f.glyph_count()) else {
                    out.lock().unwrap().insert(root.clone(), report + "  no font\n");
                    return;
                };
                let mut rows: Vec<(String, Garc)> = texts
                    .iter()
                    .map(|(rel, files)| {
                        let mut g = Garc {
                            files: files.len(),
                            ..Default::default()
                        };
                        for f in files {
                            measure(f, font, &mut g);
                        }
                        (rel.clone(), g)
                    })
                    .collect();
                rows.sort_by_key(|(_, g)| std::cmp::Reverse(g.widths.len()));
                for (rel, mut g) in rows.into_iter().take(6) {
                    let rel = rel.trim_start_matches("0000/romfs/");
                    report.push_str(&format!(
                        "  {rel}: {} files, {} lines, width p50 {} p99 {} max {} (no variable: p99 {} max {}), lines/page p99 {} max {}, missing {}/{}\n",
                        g.files,
                        g.widths.len(),
                        pct(&mut g.widths, 0.5),
                        pct(&mut g.widths, 0.99),
                        pct(&mut g.widths, 1.0),
                        pct(&mut g.plain, 0.99),
                        pct(&mut g.plain, 1.0),
                        pct(&mut g.pages, 0.99),
                        pct(&mut g.pages, 1.0),
                        g.missing,
                        g.chars
                    ));
                }
                out.lock().unwrap().insert(root.clone(), report);
            });
        }
    });
    for (root, report) in out.into_inner().unwrap() {
        println!("{}", root.file_name().unwrap().to_string_lossy());
        print!("{report}");
    }
}
