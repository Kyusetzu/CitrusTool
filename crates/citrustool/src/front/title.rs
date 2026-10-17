//! What a title is, in words: its kind from the title ID, its version as `v1.2.3`, and a clean name
//! and region from a No-Intro style file name.

/// What kind of title a title ID names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleKind {
    Game,
    Update,
    Dlc,
    Demo,
    System,
    Other,
}

impl TitleKind {
    /// The kind of the title `id`, from its high word (the title ID's category).
    pub fn from_title_id(id: u64) -> TitleKind {
        let high = (id >> 32) as u32;
        match high {
            0x0004_0000 => TitleKind::Game,
            0x0004_000E => TitleKind::Update,
            0x0004_008C => TitleKind::Dlc,
            0x0004_0002 => TitleKind::Demo,
            _ if high >> 16 == 0x0004 && high & 0x10 != 0 => TitleKind::System,
            _ => TitleKind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TitleKind::Game => "Game",
            TitleKind::Update => "Update",
            TitleKind::Dlc => "DLC",
            TitleKind::Demo => "Demo",
            TitleKind::System => "System title",
            TitleKind::Other => "Title",
        }
    }
}

/// A title version as people read it: `v<major>.<minor>.<micro>`.
pub fn version_text(v: u16) -> String {
    format!("v{}.{}.{}", v >> 10, (v >> 4) & 0x3F, v & 0xF)
}

/// What a No-Intro style file name says about its title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameParts {
    pub name: String,
    pub region: Option<String>,
    /// A `(v1.2.3)` tag, as written.
    pub version_tag: Option<String>,
}

/// Region codes of No-Intro names, and what they stand for.
const REGION_CODES: [(&str, &str); 7] = [
    ("E", "Europe"),
    ("U", "USA"),
    ("J", "Japan"),
    ("W", "World"),
    ("K", "Korea"),
    ("C", "China"),
    ("T", "Taiwan"),
];

/// Region words that pass through as they are.
const REGION_WORDS: [&str; 13] = [
    "Europe",
    "USA",
    "Japan",
    "World",
    "Korea",
    "China",
    "Taiwan",
    "Australia",
    "Germany",
    "France",
    "Spain",
    "Italy",
    "Netherlands",
];

/// The region a tag names, if every part of it is a region code or word.
fn region(tag: &str) -> Option<String> {
    let parts: Vec<String> = tag
        .split(", ")
        .map(|part| {
            REGION_CODES
                .iter()
                .find(|(code, _)| *code == part)
                .map(|(_, word)| (*word).to_string())
                .or_else(|| REGION_WORDS.contains(&part).then(|| part.to_string()))
        })
        .collect::<Option<_>>()?;
    Some(parts.join(", "))
}

/// Whether a tag is a version such as `v2.3.0`.
fn is_version(tag: &str) -> bool {
    tag.strip_prefix('v').is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
    })
}

/// The file name without its extension and a dump marker such as `.legit` before it.
fn stem(file_name: &str) -> &str {
    let stem = match file_name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => return file_name,
    };
    // a dump marker follows the No-Intro tags, or is one of the known words
    const MARKERS: [&str; 5] = ["legit", "piratelegit", "standard", "decrypted", "encrypted"];
    match stem.rsplit_once('.') {
        Some((rest, marker))
            if !rest.is_empty()
                && !marker.is_empty()
                && marker.chars().all(|c| c.is_ascii_alphabetic())
                && (rest.ends_with(')')
                    || MARKERS.contains(&marker.to_ascii_lowercase().as_str())) =>
        {
            rest
        }
        _ => stem,
    }
}

/// The parts of a No-Intro style `file_name`: the name before the first `(…)` tag, the region and
/// the version tag. A name without tags is its stem; the name is never empty.
pub fn parse_file_name(file_name: &str) -> NameParts {
    let stem = stem(file_name);
    // a leading title ID: 16 hex digits and a space
    let rest = match stem.get(..17) {
        Some(head) if head.ends_with(' ') && head[..16].chars().all(|c| c.is_ascii_hexdigit()) => {
            &stem[17..]
        }
        _ => stem,
    };
    let mut parts = NameParts {
        name: String::new(),
        region: None,
        version_tag: None,
    };
    let mut name_end = None;
    let mut from = 0;
    while let Some(open) = rest[from..].find('(').map(|i| from + i) {
        let Some(close) = rest[open + 1..].find(')').map(|i| open + 1 + i) else {
            break;
        };
        let tag = &rest[open + 1..close];
        if tag.contains('(') {
            break;
        }
        if name_end.is_none() && open > 0 && rest[..open].ends_with(' ') {
            name_end = Some(open);
        }
        if parts.version_tag.is_none() && is_version(tag) {
            parts.version_tag = Some(tag.to_string());
        } else if parts.region.is_none() {
            parts.region = region(tag);
        }
        from = close + 1;
    }
    let name = rest[..name_end.unwrap_or(rest.len())].trim();
    parts.name = if name.is_empty() { stem } else { name }.to_string();
    if parts.name.is_empty() {
        parts.name = file_name.to_string();
    }
    parts
}

/// A folder entry named as a title: a clean name and what is known about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleLine {
    pub name: String,
    pub kind: Option<TitleKind>,
    pub title_id: Option<u64>,
    pub version: Option<u16>,
    pub region: Option<String>,
    /// A project folder rather than a title file.
    pub project: bool,
}

impl TitleLine {
    /// The muted second line: "Project", the kind, the version and the region, as far as known.
    pub fn detail(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.project {
            parts.push("Project".into());
        }
        if let Some(kind) = self.kind {
            parts.push(kind.label().into());
        }
        if let Some(version) = self.version {
            parts.push(version_text(version));
        }
        if let Some(region) = &self.region {
            parts.push(region.clone());
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_come_from_the_title_id() {
        assert_eq!(
            TitleKind::from_title_id(0x0004_0000_0008_C400),
            TitleKind::Game
        );
        assert_eq!(
            TitleKind::from_title_id(0x0004_000E_0008_C400),
            TitleKind::Update
        );
        assert_eq!(
            TitleKind::from_title_id(0x0004_008C_0008_C400),
            TitleKind::Dlc
        );
        assert_eq!(
            TitleKind::from_title_id(0x0004_0002_0008_C400),
            TitleKind::Demo
        );
        assert_eq!(
            TitleKind::from_title_id(0x0004_0010_0002_0000),
            TitleKind::System
        );
        assert_eq!(
            TitleKind::from_title_id(0x0123_4567_89AB_CDEF),
            TitleKind::Other
        );
        assert_eq!(
            [
                TitleKind::Game,
                TitleKind::Update,
                TitleKind::Dlc,
                TitleKind::Demo,
                TitleKind::System,
                TitleKind::Other
            ]
            .map(TitleKind::label),
            ["Game", "Update", "DLC", "Demo", "System title", "Title"]
        );
    }

    #[test]
    fn versions_read_like_the_cli() {
        assert_eq!(version_text(2096), "v2.3.0"); // info prints "2096 (2.3.0)"
        assert_eq!(version_text(0), "v0.0.0");
        assert_eq!(version_text(u16::MAX), "v63.63.15");
    }

    #[test]
    fn no_intro_names_lose_their_tags() {
        let p =
            parse_file_name("000400000008C400 Tomodachi Life (CTR-P-EC6P) (v2.3.0) (E).legit.cia");
        assert_eq!(p.name, "Tomodachi Life");
        assert_eq!(p.region.as_deref(), Some("Europe"));
        assert_eq!(p.version_tag.as_deref(), Some("v2.3.0"));
        let p = parse_file_name(
            "0004000000198F00 Animal Crossing - New Leaf - Welcome Amiibo (CTR-P-EAAP) (v5.0.0) (W).piratelegit.cia",
        );
        assert_eq!(p.name, "Animal Crossing - New Leaf - Welcome Amiibo");
        assert_eq!(p.region.as_deref(), Some("World"));
        let p = parse_file_name("Some Game (USA, Europe).3ds");
        assert_eq!(
            (p.name.as_str(), p.region.as_deref()),
            ("Some Game", Some("USA, Europe"))
        );
    }

    #[test]
    fn dots_in_names_survive() {
        assert_eq!(parse_file_name("Dr.Mario.cia").name, "Dr.Mario");
        assert_eq!(parse_file_name("Some Game (E).legit.cia").name, "Some Game");
        assert_eq!(parse_file_name("tool.decrypted.cia").name, "tool");
        assert_eq!(parse_file_name("v1.2.cxi").name, "v1.2");
    }

    #[test]
    fn plain_and_odd_names_fall_back_to_the_stem() {
        assert_eq!(parse_file_name("game.cia").name, "game");
        assert_eq!(parse_file_name("game.cia").region, None);
        assert_eq!(parse_file_name("noext").name, "noext");
        assert_eq!(parse_file_name("broken (tag.cci").name, "broken (tag");
        assert_eq!(parse_file_name("(E).cia").name, "(E)"); // never an empty name
        assert_eq!(
            parse_file_name("0004000000ABC000.cia").name,
            "0004000000ABC000"
        );
    }

    #[test]
    fn the_second_line_says_what_is_known() {
        let mut line = TitleLine {
            name: "Tomodachi Life".into(),
            kind: Some(TitleKind::Update),
            title_id: Some(0x0004_000E_0008_C400),
            version: Some(0x0C40), // 3.4.0
            region: Some("Europe".into()),
            project: false,
        };
        assert_eq!(line.detail(), "Update · v3.4.0 · Europe");
        line.project = true;
        assert_eq!(line.detail(), "Project · Update · v3.4.0 · Europe");
        line.kind = None;
        line.version = None;
        line.region = None;
        assert_eq!(line.detail(), "Project");
        line.project = false;
        assert_eq!(line.detail(), "");
    }
}
