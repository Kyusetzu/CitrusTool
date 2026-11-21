//! `citrustool files`: a project's files with what each one is.

use std::path::Path;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrus_core::project::LoadedProject;

use crate::front::archives::expand;
use crate::front::files::{FileNode, FileState, file_tree, flatten, is_garc, text_classes, word};
use crate::front::kinds::Category;
use crate::front::text::count;

/// One line per file: its word, path, format and detail, and its state; then the count. With
/// `archives`, each GARC's entries (their kinds read now, or from the cache) follow it.
pub fn list_files(
    dir: &Path,
    kind: Option<Category>,
    changed: bool,
    archives: bool,
) -> Result<String> {
    let project = LoadedProject::load(dir, &Cancel::default())?;
    let mut tree = file_tree(&project);
    let mut problems = Vec::new();
    open_archives(dir, &mut tree, archives, &mut problems);
    let classes = text_classes(dir);
    let mut out = String::new();
    let (mut files, mut entries) = (0, 0);
    for node in flatten(&tree) {
        if kind.is_some_and(|k| node.kind.as_ref().is_none_or(|n| n.category != k))
            || (changed && node.state == FileState::Unchanged)
        {
            continue;
        }
        if node.path.contains("::") {
            entries += 1;
        } else {
            files += 1;
        }
        let word = word(node, &classes).unwrap_or_else(|| "-".into());
        let mut facts: Vec<String> = node.kind.iter().map(|k| k.describe()).collect();
        facts.extend(node.state.word().map(str::to_string));
        out.push_str(
            &format!("{word:<12} {}  {}\n", node.path, facts.join(", ")).replace("  \n", "\n"),
        );
    }
    out.push_str(&count(files, "file", "files"));
    if entries > 0 {
        out.push_str(&format!(
            ", {}",
            count(entries, "archive entry", "archive entries")
        ));
    }
    out.push('\n');
    for problem in problems {
        out.push_str(&format!("{problem}\n"));
    }
    Ok(out)
}

/// Reads the kinds of every GARC's entries (or drops the entries when `archives` is off); an
/// archive whose entries do not read keeps what its tables gave and is named in `problems`.
fn open_archives(dir: &Path, nodes: &mut [FileNode], archives: bool, problems: &mut Vec<String>) {
    for node in nodes {
        if node.dir {
            open_archives(dir, &mut node.children, archives, problems);
        } else if !archives {
            node.children.clear();
        } else if is_garc(node) && node.state != FileState::Removed {
            match expand(dir, &node.path, &Cancel::default()) {
                Ok(children) => node.children = children,
                Err(e) => problems.push(format!("{}: entries not read: {e:#}", node.path)),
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
    print!("{}", list_files(dir, kind, changed, archives)?);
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
                "Archive      0000/romfs/a/0/1  GARC · 2 entries, new\n\
                 Text         0000/romfs/a/0/1::0000  MSBT · LZ11\n\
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
            skipped.contains("0000/romfs/a/0/1  GARC · 2 entries, new\n"),
            "{skipped}"
        );
    }
}
