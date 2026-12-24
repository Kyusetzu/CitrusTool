//! `citrustool files`: a project's files with what each one is.

use std::path::Path;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrus_core::project::LoadedProject;

use crate::front::archives::{expand, is_empty};
use crate::front::files::{
    FileNode, FileState, file_tree, flatten_all, is_container, text_classes, word,
};
use crate::front::kinds::Category;
use crate::front::text::count;

/// One line per file: its word, path, format and detail, and its state; then the count. With
/// `archives`, each GARC's entries (their kinds read now, or from the cache) follow it; what could
/// not be read follows the count, and why kinds could not be cached once.
pub fn list_files(
    dir: &Path,
    kind: Option<Category>,
    changed: bool,
    archives: bool,
) -> Result<String> {
    let project = LoadedProject::load(dir, &Cancel::default())?;
    let mut tree = file_tree(&project);
    let mut notes = Notes::default();
    open_archives(dir, &mut tree, archives, &mut notes);
    crate::front::sarc_names::show_in_kept(dir, &mut tree, &Cancel::default());
    let classes = text_classes(dir, archives);
    let mut out = String::new();
    let (mut files, mut entries, mut empty) = (0, 0, 0);
    for (node, inside) in flatten_all(&tree) {
        if kind.is_some_and(|k| node.kind.as_ref().is_none_or(|n| n.category != k))
            || (changed && node.state == FileState::Unchanged)
        {
            continue;
        }
        if is_empty(node) {
            empty += 1;
        } else if inside {
            entries += 1;
        } else {
            files += 1;
        }
        let word = word(node, &classes).unwrap_or_else(|| "-".into());
        let mut facts: Vec<String> = node.kind.iter().map(|k| k.describe()).collect();
        facts.extend(node.state.word().map(str::to_string));
        // a member keyed by a hash alone: the name the project gives it
        let shown = match node.path.rsplit_once(citrustool_archive::address::JOIN) {
            Some((_, segment)) if segment.starts_with('#') => {
                crate::archive_cmd::shown_as(node, segment)
            }
            _ => String::new(),
        };
        out.push_str(&format!("{word:<12} {}", node.path));
        if !facts.is_empty() {
            out.push_str(&format!("  {}", facts.join(", ")));
        }
        out.push_str(&format!("{shown}\n"));
    }
    out.push_str(&count(files, "file", "files"));
    if entries > 0 {
        out.push_str(&format!(
            ", {}",
            count(entries, "archive entry", "archive entries")
        ));
    }
    if empty > 0 {
        out.push_str(&format!(", {empty} empty"));
    }
    out.push('\n');
    for problem in &notes.problems {
        out.push_str(&format!("{problem}\n"));
    }
    if let Some(why) = &notes.not_cached {
        out.push_str(&format!(
            "kinds of {} not cached: {why}\n",
            count(notes.uncached, "archive", "archives")
        ));
    }
    Ok(out)
}

/// What [`open_archives`] has to say after the listing.
#[derive(Default)]
struct Notes {
    problems: Vec<String>,
    /// The first reason kinds were not cached, and how many archives it hit.
    not_cached: Option<String>,
    uncached: usize,
}

/// Reads the kinds of every container's members, at every depth (or drops the members when
/// `archives` is off); a container whose members do not read keeps what its tables gave and is
/// named in the notes.
fn open_archives(dir: &Path, nodes: &mut [FileNode], archives: bool, notes: &mut Notes) {
    for node in nodes {
        if node.dir {
            open_archives(dir, &mut node.children, archives, notes);
        } else if !archives {
            node.children.clear();
        } else if is_container(node) && node.state != FileState::Removed {
            match expand(dir, &node.path, &Cancel::default()) {
                Ok((children, read)) => {
                    crate::front::files::set_entries(node, children);
                    notes.problems.extend(read.problem(&node.path));
                    if let Some(why) = read.not_cached {
                        notes.uncached += 1;
                        notes.not_cached.get_or_insert(why);
                    }
                }
                Err(e) => notes
                    .problems
                    .push(format!("{}: entries not read: {e:#}", node.path)),
            }
        }
    }
}

pub fn run_files(dir: &Path, kind: Option<&str>, changed: bool, archives: bool) -> Result<()> {
    let kind = match kind {
        Some(word) => Some(Category::parse(word).ok_or_else(|| {
            let all: Vec<String> = Category::ALL
                .iter()
                .map(|c| c.label().to_lowercase())
                .collect();
            anyhow::anyhow!("unknown kind {word:?}; one of: {}", all.join(", "))
        })?),
        None => None,
    };
    use std::io::Write;
    crate::stdout().write_all(list_files(dir, kind, changed, archives)?.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_kinds_and_filters() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        std::fs::write(project.join("0000/romfs/t.msbt"), b"MsgStdBn").unwrap();
        let all = list_files(&project, None, false, true).unwrap();
        assert!(
            all.contains("Messages     0000/romfs/t.msbt  MSBT, new\n"),
            "{all}"
        );
        assert!(all.contains("-            0000/romfs/a.txt\n"), "{all}");
        assert!(
            all.contains("Code         0000/exefs/code.bin  ExeFS code\n"),
            "{all}"
        );
        let text = list_files(&project, Some(Category::Text), false, true).unwrap();
        assert_eq!(text, "Messages     0000/romfs/t.msbt  MSBT, new\n1 file\n");
        let changed = list_files(&project, None, true, true).unwrap();
        assert!(changed.ends_with("1 file\n"), "{changed}");
    }

    #[test]
    fn files_cmd_lists_entries() {
        use citrustool_archive::testing::garc_bytes;
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let mut msbt = b"MsgStdBn".to_vec();
        msbt.extend([0u8; 24]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, citrustool_archive::lz11::compress(&msbt), 0)],
                vec![(0, b"raw".to_vec(), 0), (1, b"CSTM----".to_vec(), 0)],
            ],
        );
        std::fs::create_dir_all(project.join("0000/romfs/a/0")).unwrap();
        std::fs::write(project.join("0000/romfs/a/0/1"), garc).unwrap();
        let all = list_files(&project, None, false, true).unwrap();
        assert!(
            all.contains(
                "Archive      0000/romfs/a/0/1  GARC, 2 entries, new\n\
                 Text         0000/romfs/a/0/1::0000  MSBT, LZ11\n\
                 -            0000/romfs/a/0/1::0001\n\
                 Sound        0000/romfs/a/0/1::0001.1  BCSTM\n"
            ),
            "{all}"
        );
        assert!(all.ends_with("archive entries\n"), "{all}");
        let sound = list_files(&project, Some(Category::Sound), false, true).unwrap();
        assert_eq!(
            sound,
            "Sound        0000/romfs/a/0/1::0001.1  BCSTM\n0 files, 1 archive entry\n"
        );
        let skipped = list_files(&project, None, false, false).unwrap();
        assert!(!skipped.contains("::"), "{skipped}");
        assert!(
            skipped.contains("0000/romfs/a/0/1  GARC, 2 entries, new\n"),
            "{skipped}"
        );
    }

    #[test]
    fn sarc_lists_in_files() {
        use citrustool_archive::testing::sarc_bytes;
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let mut msbt = b"MsgStdBn".to_vec();
        msbt.extend([0u8; 24]);
        let sarc = sarc_bytes(false, 4, &[("msg/a.msbt", &msbt), ("b.bcstm", b"CSTM----")]);
        std::fs::write(project.join("0000/romfs/s.sarc"), &sarc).unwrap();
        // a Yaz0-packed SARC opens straight as a folder
        let szs = citrustool_archive::yaz0::compress(&sarc);
        std::fs::write(project.join("0000/romfs/s.szs"), szs).unwrap();
        let all = list_files(&project, None, false, true).unwrap();
        for file in ["s.sarc", "s.szs"] {
            assert!(
                all.contains(&format!("Sound        0000/romfs/{file}::b.bcstm  BCSTM\n")),
                "{all}"
            );
            assert!(
                all.contains(&format!(" 0000/romfs/{file}::msg/a.msbt  MSBT\n")),
                "{all}"
            );
        }
        assert!(all.contains(", 4 archive entries\n"), "{all}");
    }

    #[test]
    fn a_nameless_sarcs_members_show_their_names() {
        use citrustool_archive::{sarc, testing::sarc_bytes};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let layout = b"CLYT\xFF\xFE\0\0cup.bin\0";
        let sarc = sarc_bytes(false, 4, &[("#cup.bin", b"plain"), ("#x.y", layout)]);
        std::fs::write(project.join("0000/romfs/s.sarc"), &sarc).unwrap();
        let hash = |n: &str| sarc::hash_segment(sarc::hash(n.as_bytes(), sarc::MULTIPLIER));
        let all = list_files(&project, None, false, true).unwrap();
        let named = format!(" 0000/romfs/s.sarc::{}  (cup.bin)\n", hash("cup.bin"));
        assert!(all.contains(&named), "{all}");
        assert!(
            all.contains(&format!("::{}  BCLYT\n", hash("x.y"))),
            "{all}"
        );
    }

    /// A project with an RZPK, a hashed FARC, a CPK, an LZ chain, a NARC with a Camelot member,
    /// a DARC holding a chain and a stream with data after it, in its romfs.
    pub(crate) fn new_kinds_project() -> (crate::front::testing::Fixture, std::path::PathBuf) {
        use citrustool_archive::testing::{
            cpk_bytes, crilayla_literals, darc_bytes, farc_bytes, narc_bytes, rzpk_bytes,
        };
        use citrustool_archive::{camelot, lz11};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let r = project.join("0000/romfs");
        let c = citrustool_model::testing::cgfx_model();
        let w = |name: &str, b: &[u8]| std::fs::write(r.join(name), b).unwrap();
        w("b.ndcf", &citrustool_archive::ndcf::compress(&c).unwrap());
        w("c.cam", &camelot::compress(&c).unwrap());
        w(
            "d.rzpk",
            &rzpk_bytes(true, (1, 2), &[("m.bcres", &c), ("n.bin", b"blob")]),
        );
        w(
            "e.farc",
            &farc_bytes(5, true, &[("x.bcres", &c), ("y.bin", b"blob")]),
        );
        // a loose file of the name a hashed member has: the name set knows it
        w("x.bcres", b"not a model");
        let cri = crilayla_literals(&c);
        let acb = b"AFS2\x01\x04\x02\x00 and a wave bank".to_vec();
        // a wave bank larger than the head the kind pass reads of a plain member
        let mut awb = b"AFS2\x01\x04\x02\x00".to_vec();
        awb.resize(70_000, 0x5A);
        w(
            "f.cpk",
            &cpk_bytes(
                0x20,
                &[
                    (&cri, c.len() as u64),
                    (&c, c.len() as u64),
                    (&acb, acb.len() as u64),
                    (&awb, awb.len() as u64),
                ],
            ),
        );
        let chain = |parts: &[&[u8]]| {
            let mut b = Vec::new();
            for p in parts {
                b.extend(lz11::compress(p));
                b.resize(b.len().div_ceil(4) * 4, 0);
            }
            b
        };
        w("g.bin", &chain(&[&c, b"just some bytes"]));
        let mut junk = lz11::compress(&c);
        junk.resize(junk.len().div_ceil(4) * 4, 0);
        junk.extend([0x11, 0x20, 0, 0, 0x55, 0x55, 0x55, 0x55]);
        w("j.bin", &junk);
        let cam = camelot::compress(&c).unwrap();
        w("h.narc", &narc_bytes(false, true, 4, &[("p.bcres", &cam)]));
        w("i.arc", &darc_bytes(&[("k.bin", chain(&[&c, &c]))]));
        (f, project)
    }

    #[test]
    fn a_warm_listing_of_nested_bch_parses_nothing() {
        use citrustool_archive::testing::{
            bg4_bytes, farc_bytes, garc_bytes, narc_bytes, pack_bytes, rzpk_bytes,
        };
        use citrustool_archive::{camelot, lh, verdicts, wrap};
        use citrustool_h3d::testing::{bch_animated, bch_model, parsed_so_far};
        verdicts::trust_fresh_files(true);
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let r = project.join("0000/romfs");
        let w = |name: &str, b: &[u8]| std::fs::write(r.join(name), b).unwrap();
        let cam = camelot::compress(&bch_animated()).unwrap();
        w(
            "b.rzpk",
            &rzpk_bytes(true, (1, 2), &[("m.bch", &bch_model())]),
        );
        // a Camelot BCH in a NARC in a NARC, as Mario Golf and Mario Tennis store some
        let inner = narc_bytes(false, true, 4, &[("p.bch", &cam)]);
        w(
            "c.narc",
            &narc_bytes(false, true, 4, &[("in.narc", &inner)]),
        );
        // one member in each other container kind: GARC with a Game Freak pack in it, FARC and
        // BG4 (a NARC under CX LH, a loose packed file, follows below)
        let model = bch_model();
        let pack = pack_bytes(b"PK", 0x80, &[&model]);
        w(
            "d.garc",
            &garc_bytes(
                0x0400,
                4,
                &[vec![(0, model.clone(), 0)], vec![(0, pack, 0)]],
            ),
        );
        w("e.farc", &farc_bytes(4, false, &[("m.bch", &model)]));
        w("f.bg4", &bg4_bytes(&[("m.bch", false, &model)], 0, &[]));
        let names = [
            "a.cam", "b.rzpk", "c.narc", "d.garc", "e.farc", "f.bg4", "g.cx",
        ];
        let run = || {
            let all = list_files(&project, None, false, true).unwrap();
            all.lines()
                .filter(|l| names.iter().any(|n| l.contains(n)))
                .map(|l| format!("{l}\n"))
                .collect::<String>()
        };
        // slots 11 to 13 of the fixture are raw: not read yet
        let a = "BCH, 1 model, 1 texture, 3 animations, partly not read yet";
        let m = "BCH, 1 model, 1 texture";
        let nested = format!(
            "Archive      0000/romfs/b.rzpk  RZPK, 1 member, new\n\
             Model        0000/romfs/b.rzpk::m.bch  BCH, 1 model, 1 texture, zlib\n\
             Archive      0000/romfs/c.narc  NARC, new\n\
             Archive      0000/romfs/c.narc::in.narc  NARC\n\
             Model        0000/romfs/c.narc::in.narc::p.bch  {a}, Camelot 0x60\n\
             Archive      0000/romfs/d.garc  GARC, 2 entries, new\n\
             Model        0000/romfs/d.garc::0000  {m}\n\
             Archive      0000/romfs/d.garc::0001  Pack, PK, 1 member\n\
             Model        0000/romfs/d.garc::0001::0  {m}\n\
             Archive      0000/romfs/e.farc  FARC, 1 member, new\n\
             Model        0000/romfs/e.farc::m.bch  {m}\n\
             Archive      0000/romfs/f.bg4  BG4, 1 member, new\n\
             Model        0000/romfs/f.bg4::m.bch  {m}\n"
        );
        let (decodes, parses) = (wrap::decoded_so_far().0, parsed_so_far());
        assert_eq!(run(), nested);
        assert!(
            wrap::decoded_so_far().0 > decodes,
            "the cold listing unpacks"
        );
        // the tag is told by the content header alone: no listing parses a BCH
        assert_eq!(parsed_so_far(), parses, "BCH parses on the cold listing");
        let (decodes, parses) = (wrap::decoded_so_far().0, parsed_so_far());
        assert_eq!(run(), nested, "warm equals cold");
        assert_eq!(
            wrap::decoded_so_far().0 - decodes,
            0,
            "decodes on a warm listing"
        );
        assert_eq!(parsed_so_far() - parses, 0, "BCH parses on a warm listing");
        // a loose Camelot BCH and a NARC under CX LH: their kinds are kept, but the container
        // probe of a loose packed file unpacks its stream on every listing, as for a loose
        // Camelot CGFX; no BCH is parsed
        w("a.cam", &cam);
        w(
            "g.cx",
            &lh::compress(&narc_bytes(false, true, 4, &[("m.bch", &model)])),
        );
        let both = format!(
            "Model        0000/romfs/a.cam  {a}, Camelot 0x60, new\n{nested}\
             Archive      0000/romfs/g.cx  NARC, CX LH, new\n\
             Model        0000/romfs/g.cx::m.bch  {m}\n"
        );
        assert_eq!(run(), both);
        let parses = parsed_so_far();
        assert_eq!(run(), both, "warm equals cold");
        assert_eq!(parsed_so_far() - parses, 0, "BCH parses on a warm listing");
        verdicts::trust_fresh_files(false);
    }

    #[test]
    fn rzpk_farc_cpk_chain_in_the_tree() {
        let (_f, project) = new_kinds_project();
        let run = || {
            let all = list_files(&project, None, false, true).unwrap();
            all.lines()
                .filter(|l| l.contains("romfs/") && !l.contains("romfs/x.bcres"))
                .filter(|l| {
                    ["b.", "c.", "d.", "e.", "f.", "g.", "h.", "i.", "j."]
                        .iter()
                        .any(|p| l.contains(&format!("romfs/{p}")))
                })
                .map(|l| format!("{l}\n"))
                .collect::<String>()
        };
        let cold = run();
        // (a CRILAYLA member's 0x100 plain bytes hold no model records: its header counts)
        let m = "CGFX, 1 model, 1 particle set, 1 texture";
        assert_eq!(
            cold,
            format!(
                "Model        0000/romfs/b.ndcf  {m}, NDCF, new\n\
                 Model        0000/romfs/c.cam  {m}, Camelot 0x60, new\n\
                 Archive      0000/romfs/d.rzpk  RZPK, 2 members, new\n\
                 Model        0000/romfs/d.rzpk::m.bcres  {m}, zlib\n\
                 Compressed   0000/romfs/d.rzpk::n.bin  zlib\n\
                 Archive      0000/romfs/e.farc  FARC, 2 members, new\n\
                 Model        0000/romfs/e.farc::0  {m}\n\
                 -            0000/romfs/e.farc::1\n\
                 Archive      0000/romfs/f.cpk  CPK, 4 members, new\n\
                 Model        0000/romfs/f.cpk::0  CGFX, 2 models, 1 texture, CRILAYLA\n\
                 Model        0000/romfs/f.cpk::1  {m}\n\
                 Sound        0000/romfs/f.cpk::2  CRI audio\n\
                 Sound        0000/romfs/f.cpk::3  CRI audio\n\
                 Archive      0000/romfs/g.bin  LZ11 chain, 2 streams, new\n\
                 Model        0000/romfs/g.bin::0  {m}, LZ11\n\
                 Compressed   0000/romfs/g.bin::1  LZ11\n\
                 Archive      0000/romfs/h.narc  NARC, new\n\
                 Model        0000/romfs/h.narc::p.bcres  {m}, Camelot 0x60\n\
                 Archive      0000/romfs/i.arc  DARC, 1 file, new\n\
                 Archive      0000/romfs/i.arc::k.bin  LZ11 chain, 2 streams\n\
                 Model        0000/romfs/i.arc::k.bin::0  {m}, LZ11\n\
                 Model        0000/romfs/i.arc::k.bin::1  {m}, LZ11\n\
                 -            0000/romfs/j.bin  new\n"
            )
        );
        // from the caches, the same
        assert_eq!(run(), cold);
        // the hashed member is shown by its number, its name and its hash
        let loaded = LoadedProject::load(&project, &Cancel::default()).unwrap();
        let tree = file_tree(&loaded);
        let farc = flatten_all(&tree)
            .into_iter()
            .map(|(n, _)| n)
            .find(|n| n.path == "0000/romfs/e.farc::0")
            .unwrap();
        let hash =
            citrustool_archive::farc::farc_hash(&citrustool_archive::farc::utf16le("x.bcres"));
        assert_eq!(farc.name, format!("0 x.bcres {hash:08x}"));
        // listing and opening agree: a tagged chain opens as one, the stream with data after it
        // opens as none
        use citrustool_archive::{container::Kind, members};
        assert_eq!(
            members::list(&project, "0000/romfs/g.bin").unwrap().0,
            Kind::LzChain
        );
        assert_eq!(
            members::list(&project, "0000/romfs/i.arc::k.bin")
                .unwrap()
                .0,
            Kind::LzChain
        );
        assert!(members::list(&project, "0000/romfs/j.bin").is_err());
    }

    #[test]
    fn new_kinds_open_in_their_tools() {
        let (_f, project) = new_kinds_project();
        let models = crate::model_cmd::list_models(&project, None).unwrap();
        let files: Vec<&str> = models
            .lines()
            .filter_map(|l| l.split_once(": ").map(|(f, _)| f))
            .collect();
        assert_eq!(
            files,
            [
                "0000/romfs/b.ndcf",
                "0000/romfs/c.cam",
                "0000/romfs/d.rzpk::m.bcres",
                "0000/romfs/e.farc::0",
                "0000/romfs/f.cpk::0",
                "0000/romfs/f.cpk::1",
                "0000/romfs/g.bin::0",
                "0000/romfs/h.narc::p.bcres",
                "0000/romfs/i.arc::k.bin::0",
                "0000/romfs/i.arc::k.bin::1",
            ],
            "{models}"
        );
        // each opens in Model
        let project_m = citrustool_model::project::ModelProject::open(&project).unwrap();
        for f in &files {
            assert!(!project_m.models(f).unwrap().is_empty(), "{f}");
        }
    }

    #[test]
    fn a_chain_of_packed_darcs_lists_without_a_problem() {
        use citrustool_archive::{lz11, testing::darc_bytes};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let darc = darc_bytes(&[("a.bin", b"data".to_vec())]);
        let mut chain = lz11::compress(&darc);
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(lz11::compress(&darc));
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        std::fs::write(project.join("0000/romfs/UI_bin.bin"), chain).unwrap();
        std::fs::write(project.join("0000/romfs/one.bin"), lz11::compress(&darc)).unwrap();
        let all = list_files(&project, None, false, true).unwrap();
        assert!(
            all.contains("Archive      0000/romfs/UI_bin.bin  LZ11 chain, 2 streams, new\n"),
            "{all}"
        );
        assert!(
            all.contains("Archive      0000/romfs/UI_bin.bin::1  DARC, 1 file, LZ11\n"),
            "{all}"
        );
        assert!(!all.contains("not read"), "{all}");
        assert!(all.contains(" 0000/romfs/one.bin::a.bin\n"), "{all}");
    }

    /// A BG4 of three BLZ-packed members (a text, a SARC holding a text, a blob) and a plain
    /// one, in the romfs of a fresh project.
    fn packed_bg4_project() -> (crate::front::testing::Fixture, std::path::PathBuf) {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes, sarc_bytes};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let mut text = b"MsgStdBn".to_vec();
        text.extend(b"some text, some more text ".repeat(400));
        let sarc = sarc_bytes(false, 4, &[("in.msbt", &text)]);
        let blob = b"0123456789abcdef".repeat(300);
        let bg4 = bg4_bytes(
            &[
                ("a.msbt", true, &blz_bytes(&text)),
                ("s.sarc", true, &blz_bytes(&sarc)),
                ("b.bin", true, &blz_bytes(&blob)),
                ("p.bin", false, b"plain"),
            ],
            0,
            &[],
        );
        std::fs::write(project.join("0000/romfs/t.dat"), bg4).unwrap();
        (f, project)
    }

    #[test]
    fn an_uncached_files_run_unpacks_each_packed_member_once() {
        use citrustool_archive::wrap;
        let (_f, project) = packed_bg4_project();
        let (before, _) = wrap::unpacked_so_far();
        let all = list_files(&project, None, false, true).unwrap();
        let unpacks = wrap::unpacked_so_far().0 - before;
        let inside: String = all
            .lines()
            .filter(|l| l.contains("t.dat"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            inside,
            "Archive      0000/romfs/t.dat  BG4, 4 members, new\n\
             Messages     0000/romfs/t.dat::a.msbt  MSBT, BLZ\n\
             Archive      0000/romfs/t.dat::s.sarc  SARC, 1 file, BLZ\n\
             Messages     0000/romfs/t.dat::s.sarc::in.msbt  MSBT\n\
             Compressed   0000/romfs/t.dat::b.bin  BLZ\n\
             -            0000/romfs/t.dat::p.bin\n"
        );
        assert_eq!(
            unpacks, 3,
            "each packed member once, the SARC's text counted once"
        );
    }

    #[test]
    fn a_packed_tops_uncached_files_run_unpacks_the_top_once() {
        use citrustool_archive::testing::sarc_bytes;
        use citrustool_archive::{wrap, yaz0};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let mut text = b"MsgStdBn".to_vec();
        text.extend(b"some text, some more text ".repeat(40));
        let sarc = sarc_bytes(false, 4, &[("a.msbt", &text), ("b.bin", b"plain bytes")]);
        std::fs::write(project.join("0000/romfs/t.szs"), yaz0::compress(&sarc)).unwrap();
        let (before, _) = wrap::unpacked_so_far();
        let all = list_files(&project, None, false, true).unwrap();
        let unpacks = wrap::unpacked_so_far().0 - before;
        let inside: String = all
            .lines()
            .filter(|l| l.contains("t.szs"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            inside,
            "Archive      0000/romfs/t.szs  SARC, 2 files, Yaz0, new\n\
             -            0000/romfs/t.szs::b.bin\n\
             Messages     0000/romfs/t.szs::a.msbt  MSBT\n"
        );
        assert_eq!(unpacks, 1, "the packed top once, its members are plain");
    }

    #[test]
    fn a_files_run_with_the_walk_cache_alone_lists_the_same() {
        let (_f, project) = packed_bg4_project();
        let first = list_files(&project, None, false, true).unwrap();
        // the kind cache gone, the walk cache kept: the kind pass is shown members short
        std::fs::remove_dir_all(project.join(crate::front::archives::KINDS)).unwrap();
        let again = list_files(&project, None, false, true).unwrap();
        assert_eq!(again, first);
    }

    #[test]
    fn a_member_changed_after_a_cold_files_run_is_not_taken_from_its_walk_cache() {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes};
        let (_f, project) = packed_bg4_project();
        list_files(&project, None, false, true).unwrap();
        assert!(
            project.join(".citrus/archive-walk").is_dir(),
            "the cold run kept a walk cache"
        );
        // the text member packed anew as other bytes, the rest as before
        let blob = b"fedcba9876543210".repeat(500);
        let bg4 = bg4_bytes(
            &[
                ("a.msbt", true, &blz_bytes(&blob)),
                ("p.bin", false, b"plain"),
            ],
            0,
            &[],
        );
        std::fs::write(project.join("0000/romfs/t.dat"), bg4).unwrap();
        // the kind cache gone, the walk cache kept from the cold run
        std::fs::remove_dir_all(project.join(crate::front::archives::KINDS)).unwrap();
        let warm = list_files(&project, None, false, true).unwrap();
        for cache in [crate::front::archives::KINDS, ".citrus/archive-walk"] {
            let _ = std::fs::remove_dir_all(project.join(cache));
        }
        let cold = list_files(&project, None, false, true).unwrap();
        assert_eq!(warm, cold);
        // the text's kind is not the old record's
        assert!(warm.contains("t.dat::a.msbt  BLZ\n"), "{warm}");
        assert!(warm.contains("t.dat  BG4, 2 members, new\n"), "{warm}");
    }

    #[test]
    fn small_members_from_the_walk_cache_keep_their_kinds_and_codecs() {
        use citrustool_archive::lz11;
        use citrustool_archive::testing::{bg4_bytes, blz_bytes, sarc_bytes};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let mut small = b"MsgStdBn".to_vec();
        small.resize(40, 0);
        let long = b"some text, some more text ".repeat(40);
        let sarc = sarc_bytes(
            false,
            4,
            &[
                ("in.msbt", &small),
                ("z.msbt", &lz11::compress(&small)),
                ("pad.bin", &long),
            ],
        );
        let bg4 = bg4_bytes(&[("s.sarc", true, &blz_bytes(&sarc))], 0, &[]);
        std::fs::write(project.join("0000/romfs/t.dat"), bg4).unwrap();
        let cold = list_files(&project, None, false, true).unwrap();
        assert!(
            cold.contains("t.dat::s.sarc::z.msbt  MSBT, LZ11\n"),
            "{cold}"
        );
        assert!(cold.contains("t.dat::s.sarc::in.msbt  MSBT\n"), "{cold}");
        std::fs::remove_dir_all(project.join(crate::front::archives::KINDS)).unwrap();
        let warm = list_files(&project, None, false, true).unwrap();
        assert_eq!(warm, cold);
    }

    #[test]
    fn a_nested_packed_bg4_member_keeps_its_tag_chain() {
        use citrustool_archive::lz11;
        use citrustool_archive::testing::{bg4_bytes, blz_bytes, sarc_bytes};
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let mut text = b"MsgStdBn".to_vec();
        text.extend(b"some text, some more text ".repeat(400));
        let deep = sarc_bytes(false, 4, &[("x.msbt", &text)]);
        let sarc = sarc_bytes(
            false,
            4,
            &[("in.msbt", &text), ("z.sarc", &lz11::compress(&deep))],
        );
        let bg4 = bg4_bytes(&[("s.sarc", true, &blz_bytes(&sarc))], 0, &[]);
        std::fs::write(project.join("0000/romfs/t.dat"), bg4).unwrap();
        let all = list_files(&project, None, false, true).unwrap();
        let inside: String = all
            .lines()
            .filter(|l| l.contains("t.dat"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            inside,
            "Archive      0000/romfs/t.dat  BG4, 1 member, new\n\
             Archive      0000/romfs/t.dat::s.sarc  SARC, 2 files, BLZ\n\
             Messages     0000/romfs/t.dat::s.sarc::in.msbt  MSBT\n\
             Archive      0000/romfs/t.dat::s.sarc::z.sarc  SARC, 1 file, LZ11\n\
             Messages     0000/romfs/t.dat::s.sarc::z.sarc::x.msbt  MSBT\n"
        );
    }

    #[test]
    fn files_cmd_marks_empty_slots() {
        use citrustool_archive::testing::garc_bytes;
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, b"CSTM----".to_vec(), 0)],
                vec![(0, Vec::new(), 0)],
                vec![(0, Vec::new(), 0)],
            ],
        );
        std::fs::create_dir_all(project.join("0000/romfs/g")).unwrap();
        std::fs::write(project.join("0000/romfs/g/1"), garc).unwrap();
        let all = list_files(&project, None, false, true).unwrap();
        assert!(
            all.contains(
                "Archive      0000/romfs/g/1  GARC, 3 entries, 2 empty, new\n\
                 Sound        0000/romfs/g/1::0000  BCSTM\n\
                 Empty        0000/romfs/g/1::0001  Empty\n\
                 Empty        0000/romfs/g/1::0002  Empty\n"
            ),
            "{all}"
        );
        assert!(all.contains(", 1 archive entry, 2 empty\n"), "{all}");
        let empty = list_files(&project, Some(Category::Empty), false, true).unwrap();
        assert!(empty.ends_with("0 files, 2 empty\n"), "{empty}");
    }

    #[test]
    fn files_cmd_names_what_it_could_not_read_or_cache() {
        use citrustool_archive::testing::garc_bytes;
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let good = garc_bytes(0x0400, 4, &[vec![(0, b"CSTM----".to_vec(), 0)]]);
        let mut broken = good.clone();
        let fimb = broken.windows(4).position(|w| w == b"BMIF").unwrap();
        broken[fimb..fimb + 4].copy_from_slice(b"XXXX");
        std::fs::create_dir_all(project.join("0000/romfs/g")).unwrap();
        for (name, bytes) in [("1", &good), ("2", &good), ("3", &broken)] {
            std::fs::write(project.join("0000/romfs/g").join(name), bytes).unwrap();
        }
        // a file where the cache folder belongs: no cache can be written, on any system (a link
        // out of the project is refused as well, see the archives' tests)
        let kinds = project.join(crate::front::archives::KINDS);
        std::fs::create_dir_all(kinds.parent().unwrap()).unwrap();
        std::fs::write(&kinds, b"not a folder").unwrap();
        let out = list_files(&project, None, false, true).unwrap();
        let after = out.split_once("2 archive entries\n").unwrap().1;
        let lines: Vec<&str> = after.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        assert!(
            lines[0].starts_with("0000/romfs/g/3: entries not read: "),
            "{out}"
        );
        assert!(
            lines[1].starts_with("kinds of 2 archives not cached: "),
            "{out}"
        );
        assert!(
            out.contains("Sound        0000/romfs/g/2::0000  BCSTM\n"),
            "{out}"
        );
        assert_eq!(std::fs::read(&kinds).unwrap(), b"not a folder");
    }
}
