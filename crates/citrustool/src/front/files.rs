//! A project's editable files as a tree, each marked with what changed since unpacking: the data
//! of a front end's Files view, built from [`LoadedProject`].

use citrus_core::project::LoadedProject;

/// What happened to a file since the project was unpacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Unchanged,
    Changed,
    New,
    Removed,
    /// An IPS or BPS file in `patches/`.
    Patch,
}

/// A file or folder of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNode {
    /// Project-relative, '/'-joined.
    pub path: String,
    pub name: String,
    pub dir: bool,
    /// A folder is Changed when anything below it is not Unchanged.
    pub state: FileState,
    pub size: Option<u64>,
    pub children: Vec<FileNode>,
}

/// The project's editable files per content (ExHeader, logo, plain region, ExeFS, RomFS) and its
/// patches, each with its state.
pub fn file_tree(project: &LoadedProject) -> Vec<FileNode> {
    let root = &project.root;
    let size_on_disk = |path: &str| std::fs::metadata(root.join(path)).ok().map(|m| m.len());
    let mut flat: Vec<(String, FileState, Option<u64>)> = Vec::new();
    for (i, content) in project.manifest.content.iter().enumerate() {
        let changes = &project.changes[i];
        let ncch = &content.ncch;
        for (blob, changed) in [
            (&ncch.exheader, changes.exheader),
            (&ncch.logo, changes.logo),
            (&ncch.plain, changes.plain),
        ] {
            if let Some(blob) = blob {
                let state = if changed {
                    FileState::Changed
                } else {
                    FileState::Unchanged
                };
                flat.push((blob.file.clone(), state, size_on_disk(&blob.file)));
            }
        }
        if let Some(exefs) = &ncch.exefs {
            for file in &exefs.files {
                let state = if changes.exefs.contains(&file.name) {
                    FileState::Changed
                } else {
                    FileState::Unchanged
                };
                flat.push((file.file.file.clone(), state, size_on_disk(&file.file.file)));
            }
        }
        let romfs = format!("{}/romfs", content.folder);
        match (&changes.romfs, &project.romfs[i]) {
            (Some(romfs_changes), _) => {
                for file in &romfs_changes.files {
                    let state = if romfs_changes.added.contains(file) {
                        FileState::New
                    } else if romfs_changes.changed.contains(file) {
                        FileState::Changed
                    } else {
                        FileState::Unchanged
                    };
                    let path = format!("{romfs}/{file}");
                    let size = size_on_disk(&path);
                    flat.push((path, state, size));
                }
                for file in &romfs_changes.removed {
                    flat.push((format!("{romfs}/{file}"), FileState::Removed, None));
                }
            }
            (None, Some(index)) => {
                for file in &index.files {
                    let path = format!("{romfs}/{}", file.path);
                    flat.push((path, FileState::Unchanged, Some(file.size)));
                }
            }
            (None, None) => {}
        }
    }
    for patch in &project.patches {
        let path = format!("patches/{patch}");
        let size = size_on_disk(&path);
        flat.push((path, FileState::Patch, size));
    }
    tree_from(flat)
}

/// The tree of the flat (path, state, size) list; each level is looked up by name, so a
/// folder of thousands of files builds in linear time.
fn tree_from(flat: Vec<(String, FileState, Option<u64>)>) -> Vec<FileNode> {
    #[derive(Default)]
    struct Level {
        nodes: Vec<FileNode>,
        index: std::collections::HashMap<String, usize>,
        below: Vec<Level>,
    }
    fn insert(level: &mut Level, rest: &str, prefix: &str, state: FileState, size: Option<u64>) {
        let (head, tail) = match rest.split_once('/') {
            Some((head, tail)) => (head, Some(tail)),
            None => (rest, None),
        };
        let at = match level.index.get(head) {
            Some(&at) => at,
            None => {
                let path = if prefix.is_empty() {
                    head.to_string()
                } else {
                    format!("{prefix}/{head}")
                };
                level.nodes.push(FileNode {
                    path,
                    name: head.to_string(),
                    dir: tail.is_some(),
                    state: FileState::Unchanged,
                    size: None,
                    children: Vec::new(),
                });
                level.below.push(Level::default());
                level.index.insert(head.to_string(), level.nodes.len() - 1);
                level.nodes.len() - 1
            }
        };
        match tail {
            Some(tail) => {
                let path = level.nodes[at].path.clone();
                insert(&mut level.below[at], tail, &path, state, size);
            }
            None => {
                level.nodes[at].state = state;
                level.nodes[at].size = size;
            }
        }
    }
    fn into_nodes(level: Level) -> Vec<FileNode> {
        level
            .nodes
            .into_iter()
            .zip(level.below)
            .map(|(mut node, below)| {
                node.children = into_nodes(below);
                node
            })
            .collect()
    }
    let mut root = Level::default();
    for (path, state, size) in flat {
        insert(&mut root, &path, "", state, size);
    }
    let mut tree = into_nodes(root);
    finish(&mut tree);
    tree
}

/// Sorts every level (folders first, then by name) and marks the folders holding changes.
fn finish(nodes: &mut [FileNode]) {
    nodes.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    for node in nodes.iter_mut().filter(|node| node.dir) {
        finish(&mut node.children);
        if node
            .children
            .iter()
            .any(|child| child.state != FileState::Unchanged)
        {
            node.state = FileState::Changed;
        }
    }
}

/// The tree with only what changed, and the folders on the way to it.
pub fn changes_only(tree: &[FileNode]) -> Vec<FileNode> {
    tree.iter()
        .filter(|node| node.state != FileState::Unchanged)
        .map(|node| FileNode {
            children: changes_only(&node.children),
            ..node.clone()
        })
        .collect()
}

/// How many files (not folders) changed, are new, removed or patches.
pub fn changed_count(tree: &[FileNode]) -> usize {
    tree.iter()
        .map(|node| {
            if node.dir {
                changed_count(&node.children)
            } else {
                usize::from(node.state != FileState::Unchanged)
            }
        })
        .sum()
}

impl FileState {
    /// The word a front end shows beside a file; none for an unchanged one.
    pub fn word(self) -> Option<&'static str> {
        match self {
            FileState::Unchanged => None,
            FileState::Changed => Some("changed"),
            FileState::New => Some("new"),
            FileState::Removed => Some("removed"),
            FileState::Patch => Some("patch"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::output::Cancel;

    fn find<'a>(nodes: &'a [FileNode], path: &str) -> Option<&'a FileNode> {
        nodes.iter().find_map(|node| {
            if node.path == path {
                Some(node)
            } else {
                find(&node.children, path)
            }
        })
    }

    #[test]
    fn tree_marks_changed_new_removed_and_patches() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        std::fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
        std::fs::write(project.join("0000/romfs/new.bin"), b"new").unwrap();
        std::fs::remove_file(project.join("0000/romfs/Z.bin")).unwrap();
        std::fs::create_dir_all(project.join("patches")).unwrap();
        std::fs::write(project.join("patches/x.ips"), b"PATCHEOF").unwrap();
        let loaded = LoadedProject::load(&project, &Cancel::default()).unwrap();
        let tree = file_tree(&loaded);
        let state = |path: &str| find(&tree, path).map(|node| node.state);
        assert_eq!(state("0000/romfs/a.txt"), Some(FileState::Changed));
        assert_eq!(state("0000/romfs/new.bin"), Some(FileState::New));
        assert_eq!(state("0000/romfs/Z.bin"), Some(FileState::Removed));
        assert_eq!(state("0000/romfs/Dir/b.bin"), Some(FileState::Unchanged));
        assert_eq!(state("0000/romfs/Dir"), Some(FileState::Unchanged));
        assert_eq!(state("0000/romfs"), Some(FileState::Changed));
        assert_eq!(state("patches/x.ips"), Some(FileState::Patch));
        assert_eq!(find(&tree, "0000/romfs/a.txt").unwrap().size, Some(6));
        assert_eq!(changed_count(&tree), 4);
    }

    #[test]
    fn changes_only_keeps_ancestors() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        std::fs::write(project.join("0000/romfs/Dir/Sub/c.bin"), b"edited").unwrap();
        let loaded = LoadedProject::load(&project, &Cancel::default()).unwrap();
        let only = changes_only(&file_tree(&loaded));
        assert!(find(&only, "0000/romfs/Dir/Sub/c.bin").is_some());
        assert!(find(&only, "0000/romfs/Dir").is_some());
        assert!(find(&only, "0000/romfs/Dir/b.bin").is_none());
        assert!(find(&only, "0000/romfs/a.txt").is_none());
    }

    #[test]
    fn unchanged_project_has_no_changes() {
        let f = crate::front::testing::fixture();
        let loaded =
            LoadedProject::load(&f.dir.path().join("project"), &Cancel::default()).unwrap();
        let tree = file_tree(&loaded);
        assert_eq!(changed_count(&tree), 0);
        assert!(changes_only(&tree).is_empty());
        assert!(find(&tree, "0000/romfs/a.txt").is_some());
    }

    #[test]
    fn a_flat_folder_of_many_files_builds_fast() {
        let flat: Vec<(String, FileState, Option<u64>)> = (0..40_000)
            .map(|i| {
                (
                    format!("0000/romfs/f{i:05}.bin"),
                    FileState::Unchanged,
                    Some(1),
                )
            })
            .collect();
        let started = std::time::Instant::now();
        let tree = tree_from(flat);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(tree[0].children[0].children.len(), 40_000);
    }
}
