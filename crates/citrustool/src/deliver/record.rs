//! `citrustool-mod.toml`: the record CitrusTool leaves in every title folder it mirrors a mod
//! into. It says which project wrote the folder, whether the last transfer finished, and what
//! each file was, so the next transfer only sends what changed and never replaces a mod it did
//! not write without asking.

use serde::{Deserialize, Serialize};

/// The record's file name, at the root of the title folder (never inside `romfs/`, where the game
/// would see it).
pub const RECORD: &str = "citrustool-mod.toml";

/// The version records are written in. From 2 on, the record of an unfinished transfer names every
/// file that may be there; one of version 1 names only those of the transfer before it.
pub const VERSION: u32 = 2;

/// Whether the transfer that wrote the folder finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecordState {
    Incomplete,
    Complete,
}

/// One file CitrusTool wrote into the title folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordFile {
    /// '/'-joined, relative to the title folder.
    pub path: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// The contents of `citrustool-mod.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRecord {
    pub version: u32,
    /// The absolute path of the project that wrote the folder.
    pub project: String,
    /// The project's title line, for messages.
    pub title: String,
    /// 16 uppercase hex digits.
    pub title_id: String,
    pub state: RecordState,
    #[serde(default)]
    pub files: Vec<RecordFile>,
}

impl ModRecord {
    /// The record in `text`; none when it does not parse or names a path outside the title
    /// folder (the record comes from the device, so it is checked before anything is deleted).
    pub fn parse(text: &str) -> Option<ModRecord> {
        let record: ModRecord = toml::from_str(text).ok()?;
        record
            .files
            .iter()
            .all(|file| safe_path(&file.path))
            .then_some(record)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("a record always serialises")
    }
}

/// Whether `path` is a plain '/'-joined path inside the title folder: no root, no `.` or `..`,
/// no empty segment, no backslash or control character.
pub fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.chars().any(|c| c == '\\' || c.is_control())
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

/// Who a title folder belongs to, from CitrusTool's point of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ownership {
    /// Nothing there yet.
    Empty,
    /// A finished transfer from this project.
    Ours,
    /// A finished transfer from another project.
    OtherProject { title: String },
    /// A transfer that did not finish.
    Incomplete,
    /// Files without a record: a mod CitrusTool did not write.
    Foreign { entries: usize },
}

/// The ownership of a title folder holding `entries` files besides `record`, for `project`.
pub fn ownership(record: Option<&ModRecord>, entries: usize, project: &str) -> Ownership {
    match record {
        None if entries == 0 => Ownership::Empty,
        None => Ownership::Foreign { entries },
        Some(record) if record.state == RecordState::Incomplete => Ownership::Incomplete,
        Some(record) if record.project != project => Ownership::OtherProject {
            title: record.title.clone(),
        },
        Some(_) => Ownership::Ours,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(project: &str, state: RecordState) -> ModRecord {
        ModRecord {
            version: 1,
            project: project.into(),
            title: "Game v1.0.0".into(),
            title_id: "0004000000ABC000".into(),
            state,
            files: vec![RecordFile {
                path: "romfs/a.txt".into(),
                size: 3,
                sha256: "ab".into(),
            }],
        }
    }

    #[test]
    fn records_roundtrip() {
        let r = record("/p", RecordState::Complete);
        assert_eq!(ModRecord::parse(&r.to_toml()), Some(r));
        assert_eq!(ModRecord::parse("not = [toml"), None);
    }

    #[test]
    fn ownership_cases() {
        let ours = record("/p", RecordState::Complete);
        assert_eq!(ownership(None, 0, "/p"), Ownership::Empty);
        assert_eq!(ownership(None, 4, "/p"), Ownership::Foreign { entries: 4 });
        assert_eq!(ownership(Some(&ours), 1, "/p"), Ownership::Ours);
        assert_eq!(
            ownership(Some(&ours), 1, "/other"),
            Ownership::OtherProject {
                title: "Game v1.0.0".into()
            }
        );
        let half = record("/p", RecordState::Incomplete);
        assert_eq!(ownership(Some(&half), 1, "/p"), Ownership::Incomplete);
    }

    #[test]
    fn records_with_paths_leaving_the_title_folder_are_not_records() {
        for bad in [
            "../../Nintendo 3DS/x",
            "/home/user/x",
            "romfs/../../x",
            "romfs/./a",
            "romfs//a",
            "romfs\\a",
            "romfs/a\r\nDELE x",
            "",
        ] {
            let mut r = record("/p", RecordState::Complete);
            r.files[0].path = bad.into();
            assert_eq!(ModRecord::parse(&r.to_toml()), None, "{bad:?}");
        }
    }
}
