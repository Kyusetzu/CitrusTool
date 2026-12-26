//! The RomFS level-3 tables: directories, files and their names.
//!
//! The tables are walked linearly in table order, like ctrtool does; the hash tables are not read
//! (their bytes stay in the raw metadata blob of a project). Every name must be safe to write on
//! Linux, Windows and macOS, or parsing fails: CitrusTool never renames an entry.

use std::collections::{HashMap, HashSet};

use super::{FormatError, header_bytes, read_u32_le, read_u64_le};

/// The size of the header.
pub const HEADER_LEN: usize = 0x28;
const DIR_ENTRY_LEN: usize = 0x18;
const FILE_ENTRY_LEN: usize = 0x20;
/// Largest RomFS metadata (`[0, data_offset)` of level 3) read into memory.
pub const MAX_ROMFS_META: u64 = 0x200_0000;

/// The RomFS level-3 header. Offsets are relative to the start of level 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomFsHeader {
    pub dir_hash_offset: u32,
    pub dir_hash_size: u32,
    pub dir_table_offset: u32,
    pub dir_table_size: u32,
    pub file_hash_offset: u32,
    pub file_hash_size: u32,
    pub file_table_offset: u32,
    pub file_table_size: u32,
    pub data_offset: u32,
}

impl RomFsHeader {
    pub fn parse(bytes: &[u8]) -> Result<RomFsHeader, FormatError> {
        let header = header_bytes(bytes, HEADER_LEN, "RomFS header")?;
        let field = |at| read_u32_le(header, at);
        let parsed = RomFsHeader {
            dir_hash_offset: field(0x04),
            dir_hash_size: field(0x08),
            dir_table_offset: field(0x0C),
            dir_table_size: field(0x10),
            file_hash_offset: field(0x14),
            file_hash_size: field(0x18),
            file_table_offset: field(0x1C),
            file_table_size: field(0x20),
            data_offset: field(0x24),
        };
        let expected_data = (u64::from(parsed.file_table_offset)
            + u64::from(parsed.file_table_size))
        .next_multiple_of(0x10);
        if field(0x00) as usize != HEADER_LEN
            || parsed.dir_hash_offset as usize != HEADER_LEN
            || u64::from(parsed.data_offset) != expected_data
        {
            return Err(FormatError::BadValue {
                what: "RomFS header",
            });
        }
        if u64::from(parsed.data_offset) > MAX_ROMFS_META {
            return Err(FormatError::BadValue {
                what: "RomFS metadata size",
            });
        }
        Ok(parsed)
    }
}

/// A directory; `path` lists the components from the root (empty for the root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomFsDir {
    pub path: Vec<String>,
    pub table_offset: u32,
}

/// A file; `data_offset` is relative to the header's `data_offset`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomFsFile {
    pub path: Vec<String>,
    pub data_offset: u64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomFsTree {
    pub header: RomFsHeader,
    pub dirs: Vec<RomFsDir>,
    pub files: Vec<RomFsFile>,
}

/// A path for messages: components joined with '/', every char outside printable ASCII escaped.
fn display_path(parent: &[String], name: &str) -> String {
    parent
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(name))
        .collect::<Vec<_>>()
        .join("/")
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) {
                c.to_string()
            } else {
                format!("\\u{{{:x}}}", c as u32)
            }
        })
        .collect()
}

const DEVICE_NAMES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Checks that `name` can be written as one path component on Linux, Windows and macOS.
pub fn check_entry_name(name: &str) -> Result<(), FormatError> {
    // Windows ignores the extension and trailing spaces when it matches device names.
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|rest| {
            let mut chars = rest.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        })
    });
    let unsafe_name = name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with('.')
        || name.ends_with(' ')
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
        })
        || DEVICE_NAMES.contains(&stem.as_str())
        || numbered_device;
    if unsafe_name {
        return Err(FormatError::UnsafeName {
            path: display_path(&[], name),
        });
    }
    Ok(())
}

fn table(meta: &[u8], offset: u32, size: u32) -> Result<&[u8], FormatError> {
    let start = offset as usize;
    start
        .checked_add(size as usize)
        .and_then(|end| meta.get(start..end))
        .ok_or(FormatError::OutOfBounds {
            what: "RomFS table",
        })
}

/// The UTF-16LE name of `len` bytes at `at` in `table`.
fn entry_name(table: &[u8], at: usize, len: usize) -> Result<String, FormatError> {
    let bytes = table.get(at..at + len).ok_or(FormatError::OutOfBounds {
        what: "RomFS table",
    })?;
    let encoding = FormatError::BadValue {
        what: "RomFS name encoding",
    };
    if len % 2 != 0 {
        return Err(encoding);
    }
    let units = bytes
        .chunks_exact(2)
        .map(|u| u16::from_le_bytes([u[0], u[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| encoding)
}

/// Rejects a sibling that equals an earlier one under Unicode case folding (upper, then lower
/// case: stricter than any of the case-insensitive filesystems the project may land on).
/// The deepest RomFS path accepted, in components (folders and the file).
pub const MAX_PATH_DEPTH: usize = 64;
/// The longest RomFS path accepted, in bytes with its '/' separators. Both caps keep a crafted
/// RomFS (a chain of thousands of nested folders) from taking memory quadratic in its size; real
/// titles stay far below them.
pub const MAX_PATH_BYTES: usize = 1024;

/// Refuses an entry `name` below `parent_path` whose path would exceed the caps.
fn check_path_size(parent_path: &[String], name: &str) -> Result<(), FormatError> {
    let bytes = parent_path.iter().map(|part| part.len() + 1).sum::<usize>() + name.len();
    if parent_path.len() + 1 > MAX_PATH_DEPTH || bytes > MAX_PATH_BYTES {
        return Err(FormatError::BadValue {
            what: "RomFS path (deeper than 64 levels or longer than 1024 bytes)",
        });
    }
    Ok(())
}

fn check_collision(
    seen: &mut HashSet<(usize, String)>,
    parent: usize,
    parent_path: &[String],
    name: &str,
) -> Result<(), FormatError> {
    if !seen.insert((parent, name.to_uppercase().to_lowercase())) {
        return Err(FormatError::CaseCollision {
            path: display_path(parent_path, name),
        });
    }
    Ok(())
}

impl RomFsTree {
    /// Parses the tables in `meta`, which is level 3 from its start up to at least the end of the
    /// file table.
    pub fn parse(meta: &[u8]) -> Result<RomFsTree, FormatError> {
        let header = RomFsHeader::parse(meta)?;
        let dir_table = table(meta, header.dir_table_offset, header.dir_table_size)?;
        let file_table = table(meta, header.file_table_offset, header.file_table_size)?;
        let out_of_bounds = || FormatError::OutOfBounds {
            what: "RomFS table",
        };
        let mut dirs: Vec<RomFsDir> = Vec::new();
        let mut index_of: HashMap<u32, usize> = HashMap::new();
        let mut seen = HashSet::new();
        let mut at = 0usize;
        while at < dir_table.len() {
            if at + DIR_ENTRY_LEN > dir_table.len() {
                return Err(out_of_bounds());
            }
            let parent = read_u32_le(dir_table, at);
            let name_len = read_u32_le(dir_table, at + 0x14) as usize;
            let path = if at == 0 {
                if parent != 0 || name_len != 0 {
                    return Err(FormatError::BadValue {
                        what: "RomFS directory table",
                    });
                }
                Vec::new()
            } else {
                let parent_index = *index_of.get(&parent).ok_or(FormatError::BadValue {
                    what: "RomFS directory table",
                })?;
                let name = entry_name(dir_table, at + DIR_ENTRY_LEN, name_len)?;
                let parent_path = &dirs[parent_index].path;
                check_entry_name(&name).map_err(|_| FormatError::UnsafeName {
                    path: display_path(parent_path, &name),
                })?;
                check_path_size(parent_path, &name)?;
                check_collision(&mut seen, parent_index, parent_path, &name)?;
                let mut path = parent_path.clone();
                path.push(name);
                path
            };
            index_of.insert(at as u32, dirs.len());
            dirs.push(RomFsDir {
                path,
                table_offset: at as u32,
            });
            at += DIR_ENTRY_LEN + name_len.next_multiple_of(4);
        }
        if dirs.is_empty() {
            return Err(FormatError::BadValue {
                what: "RomFS directory table",
            });
        }
        let mut files = Vec::new();
        at = 0;
        while at < file_table.len() {
            if at + FILE_ENTRY_LEN > file_table.len() {
                return Err(out_of_bounds());
            }
            let parent = read_u32_le(file_table, at);
            let parent_index = *index_of.get(&parent).ok_or(FormatError::BadValue {
                what: "RomFS file table",
            })?;
            let name_len = read_u32_le(file_table, at + 0x1C) as usize;
            let name = entry_name(file_table, at + FILE_ENTRY_LEN, name_len)?;
            let parent_path = &dirs[parent_index].path;
            check_entry_name(&name).map_err(|_| FormatError::UnsafeName {
                path: display_path(parent_path, &name),
            })?;
            check_path_size(parent_path, &name)?;
            check_collision(&mut seen, parent_index, parent_path, &name)?;
            let mut path = parent_path.clone();
            path.push(name);
            files.push(RomFsFile {
                path,
                data_offset: read_u64_le(file_table, at + 0x08),
                size: read_u64_le(file_table, at + 0x10),
            });
            at += FILE_ENTRY_LEN + name_len.next_multiple_of(4);
        }
        Ok(RomFsTree {
            header,
            dirs,
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{FormatError, read_u32_le};
    use crate::test_support::romfs::{build_romfs, sample_romfs_files};

    fn meta(image: &[u8]) -> &[u8] {
        &image[..read_u32_le(image, 0x24) as usize]
    }

    fn tree_of(files: &[(&str, &[u8])]) -> Result<RomFsTree, FormatError> {
        RomFsTree::parse(meta(&build_romfs(files)))
    }

    #[test]
    fn parses_a_built_tree_in_table_order() {
        let sample = sample_romfs_files();
        let files: Vec<(&str, &[u8])> = sample.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        let image = build_romfs(&files);
        let tree = RomFsTree::parse(meta(&image)).unwrap();
        let paths: Vec<String> = tree.files.iter().map(|f| f.path.join("/")).collect();
        assert_eq!(
            paths,
            [
                "a.txt",
                "Z.bin",
                "Dir/b.bin",
                "Dir/Sub/c.bin",
                "dir2/empty.bin"
            ]
        );
        let dirs: Vec<String> = tree.dirs.iter().map(|d| d.path.join("/")).collect();
        assert_eq!(dirs, ["", "Dir", "dir2", "Dir/Sub"]);
        let data_offset = tree.header.data_offset as usize;
        for file in &tree.files {
            let expected = &sample
                .iter()
                .find(|(p, _)| *p == file.path.join("/"))
                .unwrap()
                .1;
            let start = data_offset + file.data_offset as usize;
            assert_eq!(
                &image[start..start + file.size as usize],
                expected.as_slice(),
                "{}",
                file.path.join("/")
            );
        }
    }

    #[test]
    fn unsafe_names_are_rejected() {
        for name in ["..", "a\\b", "CON.txt", "x.", "\u{1}", "a:b", "lpt9"] {
            match tree_of(&[(name, b"x")]) {
                Err(FormatError::UnsafeName { path }) => {
                    assert!(
                        path.bytes().all(|b| (0x20..0x7F).contains(&b)),
                        "unescaped path for {name:?}"
                    )
                }
                other => panic!("{name:?} gave {other:?}"),
            }
        }
        assert!(check_entry_name("Manual.bcma").is_ok() && check_entry_name("CONSOLE.bin").is_ok());
    }

    #[test]
    fn case_twins_are_rejected() {
        assert!(matches!(
            tree_of(&[("Dir/A.bin", b"x"), ("Dir/a.bin", b"y")]),
            Err(FormatError::CaseCollision { .. })
        ));
    }

    #[test]
    fn unicode_case_twins_are_rejected() {
        assert!(matches!(
            tree_of(&[("Ärger.bin", b"x"), ("ärger.bin", b"y")]),
            Err(FormatError::CaseCollision { .. })
        ));
    }

    #[test]
    fn all_windows_device_names_are_rejected() {
        for name in [
            "COM0",
            "COM\u{b9}",
            "com\u{b2}.txt",
            "LPT\u{b3}",
            "LPT0.bin",
            "CONIN$",
            "conout$.x",
            "NUL .txt",
        ] {
            assert!(
                matches!(check_entry_name(name), Err(FormatError::UnsafeName { .. })),
                "{name:?} was accepted"
            );
        }
        assert!(check_entry_name("COM10").is_ok() && check_entry_name("LPT\u{b9}0").is_ok());
    }

    #[test]
    fn bad_tables_are_errors() {
        let image = build_romfs(&[("a/b.bin", b"x")]);
        let dir_table = read_u32_le(&image, 0x0C) as usize;
        let file_table = read_u32_le(&image, 0x1C) as usize;
        let mut root = meta(&image).to_vec();
        root[dir_table + 0x14] = 2;
        assert_eq!(
            RomFsTree::parse(&root).unwrap_err(),
            FormatError::BadValue {
                what: "RomFS directory table"
            }
        );
        let mut orphan = meta(&image).to_vec();
        orphan[file_table..file_table + 4].copy_from_slice(&0x1234u32.to_le_bytes());
        assert_eq!(
            RomFsTree::parse(&orphan).unwrap_err(),
            FormatError::BadValue {
                what: "RomFS file table"
            }
        );
        let short = &meta(&image)[..file_table + 4];
        assert_eq!(
            RomFsTree::parse(short).unwrap_err(),
            FormatError::OutOfBounds {
                what: "RomFS table"
            }
        );
    }

    #[test]
    fn deep_or_long_paths_are_refused() {
        let deep = format!("{}f.bin", "d/".repeat(MAX_PATH_DEPTH));
        assert!(tree_of(&[(deep.as_str(), b"x")]).is_err());
        let ok = format!("{}f.bin", "d/".repeat(MAX_PATH_DEPTH - 1));
        assert!(tree_of(&[(ok.as_str(), b"x")]).is_ok());
        let name = "n".repeat(250);
        let long = format!("{name}/{name}/{name}/{name}/{name}/f.bin");
        assert!(tree_of(&[(long.as_str(), b"x")]).is_err());
    }
}
