//! `citrustool files`: a project's files with what each one is.

use std::path::Path;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrus_core::project::LoadedProject;

use crate::front::files::{FileState, file_tree, flatten, text_classes, word};
use crate::front::kinds::Category;
use crate::front::text::count;

/// One line per file: its word, path, format and detail, and its state; then the count.
pub fn list_files(dir: &Path, kind: Option<Category>, changed: bool) -> Result<String> {
    let project = LoadedProject::load(dir, &Cancel::default())?;
    let tree = file_tree(&project);
    let classes = text_classes(dir);
    let mut out = String::new();
    let mut listed = 0;
    for node in flatten(&tree) {
        if kind.is_some_and(|k| node.kind.as_ref().is_none_or(|n| n.category != k))
            || (changed && node.state == FileState::Unchanged)
        {
            continue;
        }
        listed += 1;
        let word = word(node, &classes).unwrap_or_else(|| "-".into());
        let mut facts: Vec<String> = node.kind.iter().map(|k| k.describe()).collect();
        facts.extend(node.state.word().map(str::to_string));
        out.push_str(
            &format!("{word:<12} {}  {}\n", node.path, facts.join(", ")).replace("  \n", "\n"),
        );
    }
    out.push_str(&format!("{}\n", count(listed, "file", "files")));
    Ok(out)
}

pub fn run_files(dir: &Path, kind: Option<&str>, changed: bool) -> Result<()> {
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
    print!("{}", list_files(dir, kind, changed)?);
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
        let all = list_files(&project, None, false).unwrap();
        assert!(
            all.contains("Messages     0000/romfs/t.msbt  MSBT, new\n"),
            "{all}"
        );
        assert!(all.contains("-            0000/romfs/a.txt\n"), "{all}");
        assert!(
            all.contains("Code         0000/exefs/code.bin  ExeFS code\n"),
            "{all}"
        );
        let text = list_files(&project, Some(Category::Text), false).unwrap();
        assert_eq!(text, "Messages     0000/romfs/t.msbt  MSBT, new\n1 file\n");
        let changed = list_files(&project, None, true).unwrap();
        assert!(changed.ends_with("1 file\n"), "{changed}");
    }
}
