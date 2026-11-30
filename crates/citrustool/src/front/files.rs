//! A project's editable files as a tree, each marked with what changed since unpacking: the data
//! of a front end's Files view, built from [`LoadedProject`].

use citrus_core::output::Cancel;
use citrus_core::project::LoadedProject;

use crate::front::kinds::{Category, FileKind, VERDICT_JUDGE, VERDICT_TOOL, detect_kept};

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
    /// What the file is, read when the tree was built; None for folders and unknown files.
    pub kind: Option<FileKind>,
    pub children: Vec<FileNode>,
    /// The hash a hashed container table keys this member by (a hashed FARC's), shown with its
    /// name ([`crate::front::farc_names::show_in`]).
    pub hash: Option<u32>,
}

/// The project's editable files per content (ExHeader, logo, plain region, ExeFS, RomFS) and its
/// patches, each with its state.
pub fn file_tree(project: &LoadedProject) -> Vec<FileNode> {
    file_tree_until(project, &Cancel::default())
}

/// [`file_tree`], its compare of archives with their originals stopping once `cancel` is set
/// (the tree is then incomplete: the caller drops it).
pub fn file_tree_until(project: &LoadedProject, cancel: &Cancel) -> Vec<FileNode> {
    let root = &project.root;
    let size_on_disk = |path: &str| std::fs::metadata(root.join(path)).ok().map(|m| m.len());
    let mut flat: Vec<Flat> = Vec::new();
    // the kinds found by a costly check before, while their files stay as they were
    let mut verdicts =
        citrustool_archive::verdicts::Verdicts::open(root, VERDICT_TOOL, VERDICT_JUDGE);
    let system = || Some(FileKind::system());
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
                flat.push((blob.file.clone(), state, size_on_disk(&blob.file), system()));
            }
        }
        if let Some(exefs) = &ncch.exefs {
            for file in &exefs.files {
                let state = if changes.exefs.contains(&file.name) {
                    FileState::Changed
                } else {
                    FileState::Unchanged
                };
                let kind = if file.name.trim_start_matches('.') == "code" {
                    Some(FileKind::code())
                } else {
                    system()
                };
                flat.push((
                    file.file.file.clone(),
                    state,
                    size_on_disk(&file.file.file),
                    kind,
                ));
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
                    let kind = detect_kept(root, &path, &mut verdicts);
                    flat.push((path, state, size, kind));
                }
                for file in &romfs_changes.removed {
                    flat.push((format!("{romfs}/{file}"), FileState::Removed, None, None));
                }
            }
            (None, Some(index)) => {
                for file in &index.files {
                    let path = format!("{romfs}/{}", file.path);
                    let kind = detect_kept(root, &path, &mut verdicts);
                    flat.push((path, FileState::Unchanged, Some(file.size), kind));
                }
            }
            (None, None) => {}
        }
    }
    for patch in &project.patches {
        let path = format!("patches/{patch}");
        let size = size_on_disk(&path);
        flat.push((path, FileState::Patch, size, None));
    }
    verdicts.save_listing();
    let mut tree = tree_from(flat);
    attach_archives(root, &mut tree, cancel);
    crate::front::farc_names::show_in(root, &mut tree);
    tree
}

/// Puts each container's members below it, at every depth the kind cache knows (from its
/// tables and the cache; no member is read unless the file has a kept original to compare with).
fn attach_archives(root: &std::path::Path, nodes: &mut [FileNode], cancel: &Cancel) {
    for node in nodes {
        if cancel.is_cancelled() {
            return;
        }
        if node.dir {
            attach_archives(root, &mut node.children, cancel);
        } else if is_container(node) && node.state != FileState::Removed {
            let children = crate::front::archives::children(root, &node.path);
            set_entries(node, children);
            crate::front::archives::mark_changed_until(
                root,
                &node.path,
                &mut node.children,
                cancel,
            );
        }
    }
}

/// Puts `children` (its entries) below the archive `node`, its detail counting their empty slots
/// anew ("3 entries, 2 empty").
pub fn set_entries(node: &mut FileNode, children: Vec<FileNode>) {
    let empty = children
        .iter()
        .filter(|c| crate::front::archives::is_empty(c))
        .count();
    node.children = children;
    node.kind = node
        .kind
        .take()
        .map(|kind| crate::front::kinds::count_empty(kind, empty));
}

/// The tree without its empty archive slots (kind Empty), as the GUI shows it: their parents'
/// details count them.
pub fn hide_empty(tree: Vec<FileNode>) -> Vec<FileNode> {
    tree.into_iter()
        .filter(|node| !crate::front::archives::is_empty(node))
        .map(|node| FileNode {
            children: hide_empty(node.children),
            ..node
        })
        .collect()
}

/// Whether `node` is a GARC archive (its entries are its children).
pub fn is_garc(node: &FileNode) -> bool {
    !node.dir && node.kind.as_ref().is_some_and(|k| k.format == "GARC")
}

/// Whether `node` is a container whose members are its children: a GARC, a pack, a SARC, a NARC,
/// a DARC, an OBT or a BG4, plain or packed (a BG4 index has its data elsewhere: no members).
pub fn is_container(node: &FileNode) -> bool {
    !node.dir
        && node.kind.as_ref().is_some_and(|k| {
            matches!(
                k.format,
                "GARC"
                    | "Pack"
                    | "SARC"
                    | "NARC"
                    | "DARC"
                    | "OBT"
                    | "BG4"
                    | "RZPK"
                    | "FARC"
                    | "CPK"
                    | "LZ10 chain"
                    | "LZ11 chain"
            )
        })
}

/// A file of the tree before it is one: path, state, size, kind.
type Flat = (String, FileState, Option<u64>, Option<FileKind>);

/// The tree of the flat (path, state, size, kind) list; each level is looked up by name, so a
/// folder of thousands of files builds in linear time.
fn tree_from(flat: Vec<Flat>) -> Vec<FileNode> {
    #[derive(Default)]
    struct Level {
        nodes: Vec<FileNode>,
        index: std::collections::HashMap<String, usize>,
        below: Vec<Level>,
    }
    fn insert(
        level: &mut Level,
        rest: &str,
        prefix: &str,
        file: (FileState, Option<u64>, Option<FileKind>),
    ) {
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
                    kind: None,
                    children: Vec::new(),
                    hash: None,
                });
                level.below.push(Level::default());
                level.index.insert(head.to_string(), level.nodes.len() - 1);
                level.nodes.len() - 1
            }
        };
        match tail {
            Some(tail) => {
                let path = level.nodes[at].path.clone();
                insert(&mut level.below[at], tail, &path, file);
            }
            None => {
                (
                    level.nodes[at].state,
                    level.nodes[at].size,
                    level.nodes[at].kind,
                ) = file;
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
    for (path, state, size, kind) in flat {
        insert(&mut root, &path, "", (state, size, kind));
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

/// Every file of the tree (not folders), depth first: the files on disk, without the entries of
/// archives (see [`flatten_all`]).
pub fn flatten(tree: &[FileNode]) -> Vec<&FileNode> {
    let mut out = Vec::new();
    for node in tree {
        if node.dir {
            out.extend(flatten(&node.children));
        } else {
            out.push(node);
        }
    }
    out
}

/// [`flatten`] with each archive's entries (and a pack's members) after the file holding them;
/// `true` beside a node inside a file.
pub fn flatten_all(tree: &[FileNode]) -> Vec<(&FileNode, bool)> {
    fn walk<'a>(nodes: &'a [FileNode], inside: bool, out: &mut Vec<(&'a FileNode, bool)>) {
        for node in nodes {
            if !node.dir {
                out.push((node, inside));
            }
            walk(&node.children, inside || !node.dir, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, false, &mut out);
    out
}

/// The tree reduced to files whose name or path contains `query` (case-insensitive) and, when given,
/// whose category is `category`; folders stay when they hold a match. Empty query, no category: as is.
pub fn filter_tree(tree: &[FileNode], query: &str, category: Option<Category>) -> Vec<FileNode> {
    let query = query.trim().to_lowercase();
    if query.is_empty() && category.is_none() {
        return tree.to_vec();
    }
    tree.iter()
        .filter_map(|node| {
            if node.dir {
                let children = filter_tree(&node.children, &query, category);
                (!children.is_empty()).then(|| FileNode {
                    children,
                    ..node.clone()
                })
            } else {
                let name_ok = query.is_empty()
                    || node.name.to_lowercase().contains(&query)
                    || node.path.to_lowercase().contains(&query);
                let cat_ok =
                    category.is_none_or(|c| node.kind.as_ref().map(|k| k.category) == Some(c));
                if name_ok && cat_ok {
                    return Some(node.clone());
                }
                // an archive stays when one of its entries matches, with those entries only
                let children = filter_tree(&node.children, &query, category);
                (!children.is_empty()).then(|| FileNode {
                    children,
                    ..node.clone()
                })
            }
        })
        .collect()
}

/// The text class of each text file the project's text profile names ("Dialogue"), by path;
/// with `archives`, of those inside archives too (which walks them), else of the loose ones only.
pub fn text_classes(
    project: &std::path::Path,
    archives: bool,
) -> std::collections::HashMap<String, String> {
    let Ok(text) = crate::front::text::open(project) else {
        return Default::default();
    };
    let files = if archives {
        text.files()
    } else {
        text.files_so_far()
    };
    files
        .into_iter()
        .filter_map(|entry| Some((entry.class.as_ref()?.label.clone(), entry.path)))
        .map(|(label, path)| (path, label))
        .collect()
}

/// The word shown beside a file: its text class, else its category.
pub fn word(
    node: &FileNode,
    classes: &std::collections::HashMap<String, String>,
) -> Option<String> {
    classes
        .get(&node.path)
        .cloned()
        .or_else(|| node.kind.as_ref().map(|k| k.category.label().to_string()))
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

    fn leaf(path: &str, cat: Option<Category>) -> FileNode {
        FileNode {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            dir: false,
            state: FileState::Unchanged,
            size: None,
            kind: cat.map(|category| FileKind {
                category,
                format: "x",
                detail: None,
            }),
            children: vec![],
            hash: None,
        }
    }

    fn dir(path: &str, children: Vec<FileNode>) -> FileNode {
        FileNode {
            path: path.into(),
            name: path.into(),
            dir: true,
            state: FileState::Unchanged,
            size: None,
            kind: None,
            children,
            hash: None,
        }
    }

    #[test]
    fn set_entries_counts_empty_slots_anew() {
        let mut garc = leaf("a/garc", Some(Category::Archive));
        garc.kind.as_mut().unwrap().detail = Some("3 entries".into());
        let empty = |path: &str| FileNode {
            kind: Some(FileKind::empty()),
            ..leaf(path, None)
        };
        let two = vec![
            empty("a/garc::0000"),
            empty("a/garc::0001"),
            leaf("a/garc::0002", None),
        ];
        set_entries(&mut garc, two.clone());
        set_entries(&mut garc, two);
        assert_eq!(
            garc.kind.as_ref().unwrap().describe(),
            "x, 3 entries, 2 empty"
        );
        set_entries(&mut garc, vec![empty("a/garc::0000")]);
        assert_eq!(
            garc.kind.as_ref().unwrap().describe(),
            "x, 3 entries, 1 empty"
        );
        set_entries(&mut garc, Vec::new());
        assert_eq!(garc.kind.as_ref().unwrap().describe(), "x, 3 entries");
        assert!(garc.children.is_empty());
    }

    fn sample() -> Vec<FileNode> {
        vec![
            dir(
                "romfs",
                vec![
                    leaf("romfs/Msg/Hello.msbt", Some(Category::Text)),
                    leaf("romfs/Gfx/Logo.bclim", Some(Category::Texture)),
                ],
            ),
            dir("empty", vec![leaf("empty/a.bin", None)]),
        ]
    }

    #[test]
    fn filter_keeps_folders_of_matches() {
        let out = filter_tree(&sample(), "hello", None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].path, "romfs");
        assert_eq!(out[0].children.len(), 1);
        assert_eq!(out[0].children[0].path, "romfs/Msg/Hello.msbt");
    }

    #[test]
    fn filter_by_category() {
        let out = filter_tree(&sample(), "", Some(Category::Texture));
        let files = flatten(&out);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "romfs/Gfx/Logo.bclim");
    }

    #[test]
    fn archive_entries_flatten_and_filter() {
        let mut garc = leaf("romfs/a/0", Some(Category::Archive));
        garc.children = vec![
            leaf("romfs/a/0::0000", Some(Category::Text)),
            leaf("romfs/a/0::0001", Some(Category::Model)),
        ];
        let tree = vec![dir("romfs", vec![garc])];
        // the files on disk only
        let paths: Vec<&str> = flatten(&tree).iter().map(|n| n.path.as_str()).collect();
        assert_eq!(paths, ["romfs/a/0"]);
        let all: Vec<(&str, bool)> = flatten_all(&tree)
            .iter()
            .map(|(n, inside)| (n.path.as_str(), *inside))
            .collect();
        assert_eq!(
            all,
            [
                ("romfs/a/0", false),
                ("romfs/a/0::0000", true),
                ("romfs/a/0::0001", true)
            ]
        );
        let models = filter_tree(&tree, "", Some(Category::Model));
        let paths: Vec<&str> = flatten_all(&models)
            .iter()
            .map(|(n, _)| n.path.as_str())
            .collect();
        assert_eq!(paths, ["romfs/a/0", "romfs/a/0::0001"]);
        let archives = filter_tree(&tree, "", Some(Category::Archive));
        assert_eq!(flatten_all(&archives).len(), 3);
    }

    #[test]
    fn empty_filter_is_identity() {
        assert_eq!(filter_tree(&sample(), "", None), sample());
    }

    #[test]
    fn filter_combines_query_and_category() {
        let out = filter_tree(&sample(), "o", Some(Category::Texture));
        let files = flatten(&out);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "romfs/Gfx/Logo.bclim");
        assert!(filter_tree(&sample(), "hello", Some(Category::Texture)).is_empty());
    }

    #[test]
    fn an_empty_folder_never_shows_under_a_query() {
        let tree = vec![
            dir("hollow", vec![]),
            dir("hollow2", vec![dir("deep", vec![])]),
        ];
        assert!(filter_tree(&tree, "hollow", None).is_empty());
        assert!(filter_tree(&tree, "", Some(Category::Text)).is_empty());
    }

    #[test]
    fn filter_is_case_insensitive() {
        assert_eq!(flatten(&filter_tree(&sample(), "LOGO", None)).len(), 1);
        assert_eq!(flatten(&filter_tree(&sample(), "gfx/", None)).len(), 1);
    }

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
    fn a_rewrite_cut_off_leaves_nothing_in_the_tree() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        std::fs::write(project.join("0000/romfs/Dir/.b.bin.citrus-new"), b"half").unwrap();
        let loaded = LoadedProject::load(&project, &Cancel::default()).unwrap();
        let tree = file_tree(&loaded);
        assert!(find(&tree, "0000/romfs/Dir/.b.bin.citrus-new").is_none());
        assert_eq!(changed_count(&tree), 0);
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
    fn files_carry_their_kind() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        std::fs::write(project.join("0000/romfs/t.msbt"), b"MsgStdBn").unwrap();
        let loaded = LoadedProject::load(&project, &Cancel::default()).unwrap();
        let tree = file_tree(&loaded);
        let kind = |path: &str| find(&tree, path).and_then(|n| n.kind.clone());
        assert_eq!(kind("0000/romfs/t.msbt").unwrap().format, "MSBT");
        assert_eq!(kind("0000/romfs/a.txt"), None);
        let system = find_where(&tree, &|n| n.name.starts_with("exheader")).unwrap();
        assert_eq!(system.kind, Some(FileKind::system()));
    }

    fn find_where<'a>(
        nodes: &'a [FileNode],
        f: &dyn Fn(&FileNode) -> bool,
    ) -> Option<&'a FileNode> {
        nodes.iter().find_map(|n| {
            if !n.dir && f(n) {
                Some(n)
            } else {
                find_where(&n.children, f)
            }
        })
    }

    #[test]
    fn a_flat_folder_of_many_files_builds_fast() {
        let flat: Vec<Flat> = (0..40_000)
            .map(|i| {
                (
                    format!("0000/romfs/f{i:05}.bin"),
                    FileState::Unchanged,
                    Some(1),
                    None,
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
