//! Builders for synthetic RomFS images: the IVFC hash tree and the RomFS level-3 tables.

use sha2::{Digest, Sha256};

const BLOCK: usize = 0x1000;

fn align(value: usize, to: usize) -> usize {
    value.next_multiple_of(to)
}

/// SHA-256 of every `BLOCK`-sized block of `level` (the last one zero-padded).
fn block_hashes(level: &[u8]) -> Vec<u8> {
    level
        .chunks(BLOCK)
        .flat_map(|chunk| {
            let mut block = chunk.to_vec();
            block.resize(BLOCK, 0);
            Sha256::digest(&block).to_vec()
        })
        .collect()
}

/// An IVFC image around `level3` as makerom builds it: 0x1000-byte blocks, logical offsets
/// 0 then 0x1000-aligned, physical order header + master hash, level 2 (data), level 0, level 1,
/// each 0x1000-aligned, zero padding.
pub fn build_ivfc(level3: &[u8]) -> Vec<u8> {
    let level1 = block_hashes(level3);
    let level0 = block_hashes(&level1);
    let master = block_hashes(&level0);
    let logical0 = 0usize;
    let logical1 = align(logical0 + level0.len(), BLOCK);
    let logical2 = align(logical1 + level1.len(), BLOCK);
    let mut image = vec![0u8; 0x60];
    image[0..4].copy_from_slice(b"IVFC");
    image[4..8].copy_from_slice(&0x1_0000u32.to_le_bytes());
    image[8..12].copy_from_slice(&(master.len() as u32).to_le_bytes());
    for (i, (logical, size)) in [
        (logical0, level0.len()),
        (logical1, level1.len()),
        (logical2, level3.len()),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 0x0C + 0x18 * i;
        image[at..at + 8].copy_from_slice(&(logical as u64).to_le_bytes());
        image[at + 8..at + 16].copy_from_slice(&(size as u64).to_le_bytes());
        image[at + 16..at + 20].copy_from_slice(&12u32.to_le_bytes());
    }
    image[0x54..0x58].copy_from_slice(&0x5Cu32.to_le_bytes());
    image.extend_from_slice(&master);
    for level in [level3, &level0, &level1] {
        image.resize(align(image.len(), BLOCK), 0);
        image.extend_from_slice(level);
    }
    image.resize(align(image.len(), BLOCK), 0);
    image
}

const NONE: u32 = 0xFFFF_FFFF;

/// The files of the sample RomFS: nested dirs, an empty file, and names whose ASCII-uppercase
/// order differs from their byte order.
pub fn sample_romfs_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("a.txt", b"hello".to_vec()),
        ("Dir/b.bin", (0..0x1234).map(|i| (i * 3) as u8).collect()),
        ("Dir/Sub/c.bin", vec![0xCC; 0x10]),
        ("dir2/empty.bin", vec![]),
        ("Z.bin", vec![0x5A; 0x21]),
    ]
}

/// makerom's hash bucket count for `n` entries.
fn bucket_count(n: usize) -> usize {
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

fn name_hash(parent: u32, name: &[u16]) -> u32 {
    name.iter().fold(parent ^ 123_456_789, |h, &unit| {
        h.rotate_right(5) ^ u32::from(unit)
    })
}

/// Sort key of Nintendo's sibling order: UTF-16 code units with ASCII a-z folded to A-Z.
fn sort_key(name: &str) -> Vec<u16> {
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
    files: Vec<(String, Vec<u8>)>,
}

impl Node {
    fn insert(&mut self, path: &[&str], data: &[u8]) {
        match path {
            [name] => self.files.push((name.to_string(), data.to_vec())),
            [dir, rest @ ..] => {
                let index = match self.dirs.iter().position(|(name, _)| name == dir) {
                    Some(index) => index,
                    None => {
                        self.dirs.push((dir.to_string(), Node::default()));
                        self.dirs.len() - 1
                    }
                };
                self.dirs[index].1.insert(rest, data);
            }
            [] => {}
        }
    }

    fn sort(&mut self) {
        self.dirs.sort_by_key(|(name, _)| sort_key(name));
        self.files.sort_by_key(|(name, _)| sort_key(name));
        for (_, dir) in &mut self.dirs {
            dir.sort();
        }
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
    parent: usize,
    data: Vec<u8>,
}

/// Emits `node` (already in the dir list at `index`) in Nintendo's table order: its files, then
/// its child dirs, then each child recursively.
fn emit(node: &Node, index: usize, dirs: &mut Vec<DirRec>, files: &mut Vec<FileRec>) {
    for (name, data) in &node.files {
        let file = files.len();
        dirs[index].files.push(file);
        files.push(FileRec {
            name: name.encode_utf16().collect(),
            parent: index,
            data: data.clone(),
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
    for (i, (_, child)) in node.dirs.iter().enumerate() {
        emit(child, first_child + i, dirs, files);
    }
}

fn entry_len(fixed: usize, name: &[u16]) -> usize {
    fixed + (name.len() * 2).next_multiple_of(4)
}

/// A RomFS level-3 image of `files` ('/'-separated paths), built by makerom's rules in Nintendo's
/// order. Names are not validated, so tests can build hostile images.
pub fn build_romfs(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut root = Node::default();
    for (path, data) in files {
        root.insert(&path.split('/').collect::<Vec<_>>(), data);
    }
    root.sort();
    let mut dirs = vec![DirRec {
        name: vec![],
        parent: 0,
        children: vec![],
        files: vec![],
    }];
    let mut file_recs = Vec::new();
    emit(&root, 0, &mut dirs, &mut file_recs);

    let mut dir_offsets = Vec::new();
    let mut at = 0;
    for dir in &dirs {
        dir_offsets.push(at as u32);
        at += entry_len(0x18, &dir.name);
    }
    let dir_table_len = at;
    let mut file_offsets = Vec::new();
    at = 0;
    for file in &file_recs {
        file_offsets.push(at as u32);
        at += entry_len(0x20, &file.name);
    }
    let file_table_len = at;

    let mut data = Vec::new();
    let mut data_offsets = Vec::new();
    for file in &file_recs {
        if file.data.is_empty() {
            data_offsets.push(0u64);
        } else {
            data.resize(data.len().next_multiple_of(0x10), 0);
            data_offsets.push(data.len() as u64);
            data.extend_from_slice(&file.data);
        }
    }

    let dir_buckets = bucket_count(dirs.len());
    let file_buckets = bucket_count(file_recs.len());
    let mut dir_heads = vec![NONE; dir_buckets];
    let mut file_heads = vec![NONE; file_buckets];
    let mut dir_table = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let parent = dir_offsets[dir.parent];
        let bucket = name_hash(parent, &dir.name) as usize % dir_buckets;
        let siblings = &dirs[dir.parent].children;
        let sibling = if i == 0 {
            NONE
        } else {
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
    let mut file_table = Vec::new();
    for (i, file) in file_recs.iter().enumerate() {
        let parent = dir_offsets[file.parent];
        let bucket = name_hash(parent, &file.name) as usize % file_buckets;
        let siblings = &dirs[file.parent].files;
        let pos = siblings.iter().position(|&s| s == i).expect("listed");
        let sibling = siblings.get(pos + 1).map_or(NONE, |&s| file_offsets[s]);
        file_table.extend_from_slice(&parent.to_le_bytes());
        file_table.extend_from_slice(&sibling.to_le_bytes());
        file_table.extend_from_slice(&data_offsets[i].to_le_bytes());
        file_table.extend_from_slice(&(file.data.len() as u64).to_le_bytes());
        file_table.extend_from_slice(&file_heads[bucket].to_le_bytes());
        file_table.extend_from_slice(&((file.name.len() * 2) as u32).to_le_bytes());
        file_heads[bucket] = file_offsets[i];
        file.name
            .iter()
            .for_each(|u| file_table.extend_from_slice(&u.to_le_bytes()));
        file_table.resize(file_table.len().next_multiple_of(4), 0);
    }
    assert_eq!(
        (dir_table.len(), file_table.len()),
        (dir_table_len, file_table_len)
    );

    let dir_hash_off = 0x28;
    let dir_table_off = dir_hash_off + dir_buckets * 4;
    let file_hash_off = dir_table_off + dir_table_len;
    let file_table_off = file_hash_off + file_buckets * 4;
    let data_off = (file_table_off + file_table_len).next_multiple_of(0x10);
    let mut image = Vec::new();
    for value in [
        0x28,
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
        image.extend_from_slice(&(value as u32).to_le_bytes());
    }
    dir_heads
        .iter()
        .for_each(|v| image.extend_from_slice(&v.to_le_bytes()));
    image.extend_from_slice(&dir_table);
    file_heads
        .iter()
        .for_each(|v| image.extend_from_slice(&v.to_le_bytes()));
    image.extend_from_slice(&file_table);
    image.resize(data_off, 0);
    image.extend_from_slice(&data);
    image
}
