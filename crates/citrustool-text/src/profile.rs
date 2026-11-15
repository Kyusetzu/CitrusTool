//! Game profiles: what a game's text files are (labels, text boxes, tag names), built in as TOML.

use serde::Deserialize;

/// A text box the game draws lines into.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TextBox {
    /// Lines per page; `None` when pages are not counted (letters, the notice board).
    #[serde(default)]
    pub lines: Option<u32>,
    /// The widest line, in pixels at 100 %.
    pub width: u32,
    /// The font the widths come from, RomFS-relative.
    pub font: String,
    /// The widest answer of a choice menu, in pixels at 100 %; no profile states one yet.
    #[serde(default)]
    pub choice_width: Option<u32>,
    /// The tags that open a choice menu: the lines after one are its answers.
    #[serde(default)]
    pub choice_tags: Vec<(u16, u16)>,
}

/// A kind of file: its label and whether CitrusTool-Text edits it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileClass {
    pub id: String,
    pub label: String,
    pub globs: Vec<String>,
    #[serde(default = "yes")]
    pub editable: bool,
    #[serde(default, rename = "box")]
    pub text_box: Option<TextBox>,
    /// The bytes the game keeps for files of this class at once.
    #[serde(default)]
    pub heap_limit: Option<u64>,
}

fn yes() -> bool {
    true
}

/// How a named tag's parameter is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Value {
    #[default]
    Hex,
    U16,
    U32,
}

/// A tag the profile names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TagName {
    pub group: u16,
    pub kind: u16,
    pub name: String,
    #[serde(default)]
    pub value: Value,
    /// Where length-prefixed UTF-16 strings start in the parameter.
    #[serde(default)]
    pub strings_at: Option<usize>,
    /// What the tag does, for a tooltip.
    #[serde(default)]
    pub description: Option<String>,
    /// Earlier names that still parse.
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// The room the fit check keeps for a tag the game replaces with text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Variable {
    pub group: u16,
    pub kind: u16,
    /// Pixels at 100 %.
    pub width: u32,
}

/// One game's (or the generic) profile.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub title_ids: Vec<String>,
    /// RomFS files that mark a project as this game when its title ID is not listed.
    #[serde(default)]
    pub markers: Vec<String>,
    /// The names of a UMSBT's parts, in order.
    #[serde(default)]
    pub parts: Vec<String>,
    pub page_tag: (u16, u16),
    /// Tag groups that stand for text the game fills in (names, numbers).
    #[serde(default)]
    pub variable_groups: Vec<u16>,
    #[serde(default, rename = "class")]
    pub classes: Vec<FileClass>,
    #[serde(default, rename = "tag")]
    pub tags: Vec<TagName>,
    #[serde(default, rename = "variable")]
    pub variables: Vec<Variable>,
}

/// What a view says in place of the text box when the game has no profile.
pub const NO_PROFILE: &str =
    "This game has no profile yet, so CitrusTool cannot measure its text box.";

const GENERIC: &str = include_str!("../profiles/generic.toml");
const GAMES: [&str; 1] = [include_str!("../profiles/acnl-welcome-amiibo.toml")];

fn load(text: &str) -> Profile {
    toml::from_str(text).expect("the built-in profiles are valid TOML")
}

fn profiles() -> &'static (Profile, Vec<Profile>) {
    static PROFILES: std::sync::OnceLock<(Profile, Vec<Profile>)> = std::sync::OnceLock::new();
    PROFILES.get_or_init(|| (load(GENERIC), GAMES.iter().map(|t| load(t)).collect()))
}

impl Profile {
    /// The profile for a title, or the generic one.
    pub fn for_title(title_id: Option<u64>) -> &'static Profile {
        let (generic, games) = profiles();
        title_id
            .and_then(|id| {
                games.iter().find(|p| {
                    p.title_ids
                        .iter()
                        .any(|t| u64::from_str_radix(t, 16) == Ok(id))
                })
            })
            .unwrap_or(generic)
    }

    /// The game profile one of whose marker files `has_file` (RomFS-relative) reports.
    pub fn by_marker(has_file: &dyn Fn(&str) -> bool) -> Option<&'static Profile> {
        profiles()
            .1
            .iter()
            .find(|p| p.markers.iter().any(|m| has_file(m)))
    }

    /// The generic profile.
    pub fn generic() -> &'static Profile {
        &profiles().0
    }

    /// Whether this is the generic profile: no game is known, so no text box either.
    pub fn is_generic(&self) -> bool {
        std::ptr::eq(self, Profile::generic())
    }

    /// The class of a RomFS-relative path ('/'-joined): the profile's own first, then the
    /// generic ones.
    pub fn class_of(&self, romfs_path: &str) -> Option<&FileClass> {
        let matches = |c: &&FileClass| c.globs.iter().any(|g| glob_match(g, romfs_path));
        self.classes.iter().find(matches).or_else(|| {
            if self.is_generic() {
                None
            } else {
                Profile::generic().classes.iter().find(matches)
            }
        })
    }

    /// The class with `id`, the profile's own first.
    pub fn class(&self, id: &str) -> Option<&FileClass> {
        self.classes
            .iter()
            .chain(Profile::generic().classes.iter())
            .find(|c| c.id == id)
    }

    /// The name of part `index` ("Part 3" without one).
    pub fn part_name(&self, index: usize) -> String {
        self.parts
            .get(index)
            .cloned()
            .unwrap_or_else(|| format!("Part {}", index + 1))
    }

    /// The index of the part named `name` (or "Part n", or the number itself).
    pub fn part_index(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        if let Some(i) = self.parts.iter().position(|p| p.eq_ignore_ascii_case(name)) {
            return Some(i);
        }
        let number = name
            .strip_prefix("Part ")
            .or_else(|| name.strip_prefix("part "))
            .unwrap_or(name);
        number.parse::<usize>().ok().and_then(|n| n.checked_sub(1))
    }

    /// The profile's tag names, then the generic ones (a game's own first where both name one).
    pub fn all_tags(&self) -> impl Iterator<Item = &TagName> {
        let generic = if self.is_generic() {
            None
        } else {
            Some(Profile::generic().tags.iter())
        };
        self.tags.iter().chain(generic.into_iter().flatten())
    }

    pub fn tag(&self, group: u16, kind: u16) -> Option<&TagName> {
        self.all_tags().find(|t| t.group == group && t.kind == kind)
    }

    pub fn tag_named(&self, name: &str) -> Option<&TagName> {
        self.all_tags().find(|t| t.name == name).or_else(|| {
            self.all_tags()
                .find(|t| t.aliases.iter().any(|a| a == name))
        })
    }

    /// What a tag does, for a tooltip: its description, found by name, old name or number
    /// ("5.8"); a closing tag ("/color") explains its opening one.
    pub fn describe(&self, name: &str) -> String {
        let name = name.trim_start_matches('/');
        let named = self.tag_named(name).or_else(|| {
            let (group, kind) = name.split_once('.')?;
            self.tag(group.parse().ok()?, kind.parse().ok()?)
        });
        match named.and_then(|t| t.description.clone()) {
            Some(description) => description,
            None => "Meaning unknown: inserted exactly as it appears in the file.".into(),
        }
    }

    /// The room kept for variable (`group`, `kind`), if the profile knows it.
    pub fn variable_width(&self, group: u16, kind: u16) -> Option<u32> {
        self.variables
            .iter()
            .find(|v| v.group == group && v.kind == kind)
            .map(|v| v.width)
    }

    /// Whether tag (`group`, `kind`) breaks the page.
    pub fn is_page(&self, group: u16, kind: u16) -> bool {
        self.page_tag == (group, kind)
    }
}

/// Whether `path` matches `glob`: `*` within one segment, `**` across any number of segments.
pub fn glob_match(glob: &str, path: &str) -> bool {
    let globs: Vec<&str> = glob.split('/').collect();
    let parts: Vec<&str> = path.split('/').collect();
    segments(&globs, &parts)
}

fn segments(globs: &[&str], parts: &[&str]) -> bool {
    match globs.split_first() {
        None => parts.is_empty(),
        Some((&"**", rest)) => (0..=parts.len()).any(|skip| segments(rest, &parts[skip..])),
        Some((glob, rest)) => match parts.split_first() {
            Some((part, tail)) => segment(glob.as_bytes(), part.as_bytes()) && segments(rest, tail),
            None => false,
        },
    }
}

fn segment(glob: &[u8], name: &[u8]) -> bool {
    match glob.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| segment(rest, &name[skip..])),
        Some((c, rest)) => name.first() == Some(c) && segment(rest, &name[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_within_and_across_segments() {
        assert!(glob_match("Script/Talk/*.umsbt", "Script/Talk/AN_3P.umsbt"));
        assert!(!glob_match("Script/Talk/*.umsbt", "Script/Talk/x/AN.umsbt"));
        assert!(glob_match("**/*.msbt", "a.msbt"));
        assert!(glob_match(
            "**/*.msbt",
            "Layout/Swkbd/message/EU_English/swkbd.msbt"
        ));
        assert!(glob_match(
            "Script/MailN/**/*.umsbt",
            "Script/MailN/To/Mail_x.umsbt"
        ));
        assert!(!glob_match("*.msbt", "a.msbf"));
        assert!(glob_match("a*b*c", "aXXbYc"));
        assert!(!glob_match("a*b*c", "aXXbY"));
    }

    #[test]
    fn acnl_classes_label_the_research_paths() {
        let p = Profile::for_title(Some(0x0004_0000_0019_8F00));
        assert_eq!(p.parts.len(), 5);
        assert_eq!(p.part_name(4), "German");
        let label = |path: &str| p.class_of(path).map(|c| c.label.clone());
        assert_eq!(
            label("Script/Talk/AN_3P_An.umsbt").as_deref(),
            Some("Dialogue")
        );
        assert_eq!(
            label("Script/Str/STR_Common.umsbt").as_deref(),
            Some("Strings")
        );
        assert_eq!(
            label("Script/MailN/Msg/Mail_AN_Move.umsbt").as_deref(),
            Some("Letter")
        );
        assert_eq!(
            label("Script/Bbs/BBS_Event.umsbt").as_deref(),
            Some("Notice board")
        );
        assert_eq!(
            label("Script/Flow/NPC_Station.msbf").as_deref(),
            Some("Conversation flow")
        );
        assert_eq!(
            label("Layout/Swkbd/message/EU_German/swkbd.msbt").as_deref(),
            Some("Keyboard text")
        );
        assert_eq!(label("Font/Garden_no.bcfnt").as_deref(), Some("Font"));
        assert_eq!(
            label("Script/CTR_GardenPlus.msbp").as_deref(),
            Some("Message project")
        );
        assert_eq!(label("Model/x.bcres"), None);
        let dialogue = p.class_of("Script/Talk/a.umsbt").unwrap();
        let text_box = dialogue.text_box.as_ref().unwrap();
        assert_eq!((text_box.lines, text_box.width), (Some(3), 320));
        assert_eq!(dialogue.heap_limit, Some(440_320));
        assert!(!p.class_of("Script/Flow/a.msbf").unwrap().editable);
        assert_eq!(p.tag(7, 0).unwrap().name, "wait_frames");
        assert_eq!(p.tag(0, 4).unwrap().name, "page", "generic names apply too");
        assert_eq!(p.tag_named("player_nickname").unwrap().kind, 8);
        // the old name still finds it
        assert_eq!(p.tag_named("player").unwrap().kind, 8);
        assert_eq!(p.variable_width(5, 8), Some(80));
        assert_eq!(p.variable_width(5, 30), None);
    }

    #[test]
    fn unknown_title_gets_the_generic_profile() {
        let p = Profile::for_title(Some(0x0004_0000_0008_C400));
        assert_eq!(p.name, "Generic");
        assert_eq!(Profile::for_title(None).name, "Generic");
        assert_eq!(p.part_name(2), "Part 3");
        assert_eq!(p.class_of("Script/Talk/a.umsbt").unwrap().label, "Messages");
        assert!(p.class_of("x.umsbt").unwrap().text_box.is_none());
    }
}
