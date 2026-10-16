//! Builds RomFS level-3 metadata (header, hash tables, directory and file tables) by makerom's
//! rules, for a tree whose file data is streamed in separately.

use super::FormatError;
use crate::project::RomFsFilePart;

/// The tree to build: '/'-joined paths without a leading '/'. `dirs` may list empty directories;
/// parents of files need not be listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RomFsInput {
    pub dirs: Vec<String>,
    pub files: Vec<(String, u64)>,
}

/// The built metadata and where each file's data goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomFsMeta {
    /// Level 3 up to `data_offset`.
    pub bytes: Vec<u8>,
    pub data_offset: u64,
    /// Files in table order; `data_offset` relative to [`RomFsMeta::data_offset`], `sha256` empty.
    pub files: Vec<RomFsFilePart>,
    /// Bytes of file data after `data_offset` (level-3 size = `data_offset + data_size`).
    pub data_size: u64,
}

const NONE: u32 = 0xFFFF_FFFF;
const HEADER_LEN: usize = 0x28;
const DATA_ALIGN: u64 = 0x10;

/// makerom's hash bucket count for `n` entries.
pub(crate) fn bucket_count(n: usize) -> usize {
    if n < 3 {
        3
    } else if n < 19 {
        n | 1
    } else {
        (n..)
            .find(|m| [2, 3, 5, 7, 11, 13, 17].iter().all(|p| m % p != 0))
            .expect("a bucket count exists")
    }
}

/// The hash of a name under its parent directory's table offset.
pub(crate) fn name_hash(parent: u32, name: &[u16]) -> u32 {
    name.iter().fold(parent ^ 123_456_789, |h, &unit| {
        h.rotate_right(5) ^ u32::from(unit)
    })
}

/// Sort key of Nintendo's sibling order: UTF-16 code units with ASCII a-z folded to A-Z.
pub(crate) fn sort_key(name: &str) -> Vec<u16> {
    name.encode_utf16()
        .map(|u| {
            if (0x61..=0x7A).contains(&u) {
                u - 0x20
            } else {
                u
            }
        })
        .collect()
}

#[derive(Default)]
struct Node {
    dirs: Vec<(String, Node)>,
    files: Vec<(String, u64)>,
}

impl Node {
    fn dir(&mut self, name: &str) -> &mut Node {
        let index = match self.dirs.iter().position(|(n, _)| n == name) {
            Some(index) => index,
            None => {
                self.dirs.push((name.to_string(), Node::default()));
                self.dirs.len() - 1
            }
        };
        &mut self.dirs[index].1
    }

    fn insert_dir(&mut self, path: &[&str]) {
        if let [first, rest @ ..] = path {
            self.dir(first).insert_dir(rest);
        }
    }

    fn insert_file(&mut self, path: &[&str], size: u64) {
        match path {
            [name] => self.files.push((name.to_string(), size)),
            [dir, rest @ ..] => self.dir(dir).insert_file(rest, size),
            [] => {}
        }
    }

    /// Sorts siblings into Nintendo's order and refuses names that collide when case is ignored.
    fn sort(&mut self, path: &str) -> Result<(), FormatError> {
        self.dirs.sort_by_key(|(name, _)| sort_key(name));
        self.files.sort_by_key(|(name, _)| sort_key(name));
        let mut seen = std::collections::HashSet::new();
        for name in self
            .dirs
            .iter()
            .map(|(n, _)| n)
            .chain(self.files.iter().map(|(n, _)| n))
        {
            if !seen.insert(name.to_uppercase().to_lowercase()) {
                return Err(FormatError::CaseCollision {
                    path: format!("{path}{name}"),
                });
            }
        }
        for (name, dir) in &mut self.dirs {
            dir.sort(&format!("{path}{name}/"))?;
        }
        Ok(())
    }
}

struct DirRec {
    name: Vec<u16>,
    parent: usize,
    children: Vec<usize>,
    files: Vec<usize>,
}

struct FileRec {
    name: Vec<u16>,
    path: String,
    parent: usize,
    size: u64,
}

/// Emits `node` (already in the dir list at `index`) in Nintendo's table order: its files, then
/// its child dirs, then each child recursively.
fn emit(node: &Node, index: usize, path: &str, dirs: &mut Vec<DirRec>, files: &mut Vec<FileRec>) {
    for (name, size) in &node.files {
        dirs[index].files.push(files.len());
        files.push(FileRec {
            name: name.encode_utf16().collect(),
            path: format!("{path}{name}"),
            parent: index,
            size: *size,
        });
    }
    let first_child = dirs.len();
    for (name, _) in &node.dirs {
        let child = dirs.len();
        dirs[index].children.push(child);
        dirs.push(DirRec {
            name: name.encode_utf16().collect(),
            parent: index,
            children: vec![],
            files: vec![],
        });
    }
    for (i, (name, child)) in node.dirs.iter().enumerate() {
        emit(
            child,
            first_child + i,
            &format!("{path}{name}/"),
            dirs,
            files,
        );
    }
}

fn entry_len(fixed: usize, name: &[u16]) -> usize {
    fixed + (name.len() * 2).next_multiple_of(4)
}

fn split(path: &str) -> Result<Vec<&str>, FormatError> {
    let parts: Vec<&str> = path.split('/').collect();
    for part in &parts {
        super::romfs::check_entry_name(part)?;
    }
    Ok(parts)
}

fn too_large() -> FormatError {
    FormatError::BadValue {
        what: "RomFS metadata size",
    }
}

/// Builds the metadata of `input` by makerom's rules: siblings sorted by [`sort_key`], table
/// order files-then-dirs depth first, hash buckets by [`bucket_count`] and [`name_hash`], file
/// data 0x10-aligned and empty files at offset 0.
pub fn build_romfs_meta(input: &RomFsInput) -> Result<RomFsMeta, FormatError> {
    let mut root = Node::default();
    for dir in &input.dirs {
        root.insert_dir(&split(dir)?);
    }
    for (path, size) in &input.files {
        root.insert_file(&split(path)?, *size);
    }
    root.sort("")?;
    let mut dirs = vec![DirRec {
        name: vec![],
        parent: 0,
        children: vec![],
        files: vec![],
    }];
    let mut file_recs = Vec::new();
    emit(&root, 0, "", &mut dirs, &mut file_recs);

    let offsets =
        |lens: &mut dyn Iterator<Item = usize>| -> Result<(Vec<u32>, usize), FormatError> {
            let mut out = Vec::new();
            let mut at = 0usize;
            for len in lens {
                out.push(u32::try_from(at).map_err(|_| too_large())?);
                at += len;
            }
            Ok((out, at))
        };
    let (dir_offsets, dir_table_len) = offsets(&mut dirs.iter().map(|d| entry_len(0x18, &d.name)))?;
    let (file_offsets, file_table_len) =
        offsets(&mut file_recs.iter().map(|f| entry_len(0x20, &f.name)))?;

    let mut files = Vec::new();
    let mut data_size = 0u64;
    for file in &file_recs {
        let data_offset = if file.size == 0 {
            0
        } else {
            let start = data_size.next_multiple_of(DATA_ALIGN);
            data_size = start.checked_add(file.size).ok_or_else(too_large)?;
            start
        };
        files.push(RomFsFilePart {
            path: file.path.clone(),
            data_offset,
            size: file.size,
            sha256: String::new(),
        });
    }

    let dir_buckets = bucket_count(dirs.len());
    let file_buckets = bucket_count(file_recs.len());
    let mut dir_heads = vec![NONE; dir_buckets];
    let mut file_heads = vec![NONE; file_buckets];
    let mut dir_table = Vec::with_capacity(dir_table_len);
    for (i, dir) in dirs.iter().enumerate() {
        let parent = dir_offsets[dir.parent];
        let bucket = name_hash(parent, &dir.name) as usize % dir_buckets;
        let sibling = if i == 0 {
            NONE
        } else {
            let siblings = &dirs[dir.parent].children;
            let pos = siblings.iter().position(|&s| s == i).expect("listed");
            siblings.get(pos + 1).map_or(NONE, |&s| dir_offsets[s])
        };
        let fields = [
            parent,
            sibling,
            dir.children.first().map_or(NONE, |&c| dir_offsets[c]),
            dir.files.first().map_or(NONE, |&f| file_offsets[f]),
            dir_heads[bucket],
            (dir.name.len() * 2) as u32,
        ];
        dir_heads[bucket] = dir_offsets[i];
        fields
            .iter()
            .for_each(|v| dir_table.extend_from_slice(&v.to_le_bytes()));
        dir.name
            .iter()
            .for_each(|u| dir_table.extend_from_slice(&u.to_le_bytes()));
        dir_table.resize(dir_table.len().next_multiple_of(4), 0);
    }
    let mut file_table = Vec::with_capacity(file_table_len);
    for (i, file) in file_recs.iter().enumerate() {
        let parent = dir_offsets[file.parent];
        let bucket = name_hash(parent, &file.name) as usize % file_buckets;
        let siblings = &dirs[file.parent].files;
        let pos = siblings.iter().position(|&s| s == i).expect("listed");
        let sibling = siblings.get(pos + 1).map_or(NONE, |&s| file_offsets[s]);
        file_table.extend_from_slice(&parent.to_le_bytes());
        file_table.extend_from_slice(&sibling.to_le_bytes());
        file_table.extend_from_slice(&files[i].data_offset.to_le_bytes());
        file_table.extend_from_slice(&file.size.to_le_bytes());
        file_table.extend_from_slice(&file_heads[bucket].to_le_bytes());
        file_table.extend_from_slice(&((file.name.len() * 2) as u32).to_le_bytes());
        file_heads[bucket] = file_offsets[i];
        file.name
            .iter()
            .for_each(|u| file_table.extend_from_slice(&u.to_le_bytes()));
        file_table.resize(file_table.len().next_multiple_of(4), 0);
    }

    let dir_hash_off = HEADER_LEN;
    let dir_table_off = dir_hash_off + dir_buckets * 4;
    let file_hash_off = dir_table_off + dir_table_len;
    let file_table_off = file_hash_off + file_buckets * 4;
    let data_off = (file_table_off + file_table_len).next_multiple_of(DATA_ALIGN as usize);
    if data_off as u64 > super::romfs::MAX_ROMFS_META {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(data_off);
    for value in [
        HEADER_LEN,
        dir_hash_off,
        dir_buckets * 4,
        dir_table_off,
        dir_table_len,
        file_hash_off,
        file_buckets * 4,
        file_table_off,
        file_table_len,
        data_off,
    ] {
        bytes.extend_from_slice(&(value as u32).to_le_bytes());
    }
    dir_heads
        .iter()
        .for_each(|v| bytes.extend_from_slice(&v.to_le_bytes()));
    bytes.extend_from_slice(&dir_table);
    file_heads
        .iter()
        .for_each(|v| bytes.extend_from_slice(&v.to_le_bytes()));
    bytes.extend_from_slice(&file_table);
    bytes.resize(data_off, 0);
    Ok(RomFsMeta {
        bytes,
        data_offset: data_off as u64,
        files,
        data_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::romfs::RomFsTree;
    use crate::test_support::romfs::{build_romfs, sample_romfs_files};

    fn input(files: &[(&str, u64)], dirs: &[&str]) -> RomFsInput {
        RomFsInput {
            dirs: dirs.iter().map(|d| d.to_string()).collect(),
            files: files.iter().map(|(p, n)| (p.to_string(), *n)).collect(),
        }
    }

    #[test]
    fn meta_matches_the_test_builder() {
        let files = sample_romfs_files();
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        let image = build_romfs(&refs);
        let meta = build_romfs_meta(&RomFsInput {
            dirs: vec![],
            files: files
                .iter()
                .map(|(p, d)| (p.to_string(), d.len() as u64))
                .collect(),
        })
        .unwrap();
        assert_eq!(meta.bytes, image[..meta.data_offset as usize]);
        assert_eq!(meta.data_offset + meta.data_size, image.len() as u64);
        let tree = RomFsTree::parse(&image[..meta.data_offset as usize]).unwrap();
        let expected: Vec<(String, u64)> = tree
            .files
            .iter()
            .map(|f| (f.path.join("/"), f.data_offset))
            .collect();
        let actual: Vec<(String, u64)> = meta
            .files
            .iter()
            .map(|f| (f.path.clone(), f.data_offset))
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn romfs_empty_and_removed_dirs() {
        let meta = build_romfs_meta(&input(&[("x.bin", 1)], &["a", "a/b"])).unwrap();
        let tree = RomFsTree::parse(&meta.bytes).unwrap();
        let dirs: Vec<String> = tree.dirs.iter().map(|d| d.path.join("/")).collect();
        assert_eq!(dirs, ["", "a", "a/b"]);
        let without = build_romfs_meta(&input(&[("x.bin", 1)], &[])).unwrap();
        assert_eq!(RomFsTree::parse(&without.bytes).unwrap().dirs.len(), 1);
    }

    #[test]
    fn grown_file_is_repacked() {
        let before = build_romfs_meta(&input(&[("a.bin", 0x20), ("b.bin", 0x10)], &[])).unwrap();
        assert_eq!(before.files[1].data_offset, 0x20);
        let after = build_romfs_meta(&input(&[("a.bin", 0x51), ("b.bin", 0x10)], &[])).unwrap();
        assert_eq!(after.files[1].data_offset, 0x60);
        assert_eq!(after.data_size, 0x70);
    }

    #[test]
    fn empty_files_get_offset_zero() {
        let meta = build_romfs_meta(&input(&[("a.bin", 0), ("b.bin", 3)], &[])).unwrap();
        assert_eq!(
            (meta.files[0].data_offset, meta.files[1].data_offset),
            (0, 0)
        );
    }

    #[test]
    fn unsafe_name_is_refused() {
        assert!(build_romfs_meta(&input(&[("a/../b", 1)], &[])).is_err());
        assert!(matches!(
            build_romfs_meta(&input(&[("A.bin", 1), ("a.bin", 1)], &[])),
            Err(FormatError::CaseCollision { .. })
        ));
    }

    #[test]
    fn many_entries_pick_the_prime_bucket_count() {
        let names: Vec<String> = (0..200).map(|i| format!("f{i:03}.bin")).collect();
        let files: Vec<(&str, u64)> = names.iter().map(|n| (n.as_str(), 1)).collect();
        let meta = build_romfs_meta(&input(&files, &[])).unwrap();
        let tree = RomFsTree::parse(&meta.bytes).unwrap();
        assert_eq!(tree.header.file_hash_size as usize, bucket_count(200) * 4);
        assert_eq!(bucket_count(200), 211);
    }
}
