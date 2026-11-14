//! MSBP, the LibMessageStudio project file: the catalogue the game's text is written against.
//!
//! Sections read (layouts after the public LibMessageStudio documentation; all offsets are
//! relative to the start of the section's data unless noted):
//! - `CLR1` colours: `u32` count, then RGBA bytes. `CLB1` names them (hash-table labels as LBL1).
//! - `ATI2` attributes: `u32` count, then 8 bytes each (`u8` type, `u8` padding, `u16` list index,
//!   `u32` offset into the message's attribute bytes). `ALB1` names them. `ALI2` holds the lists:
//!   `u32` count, `u32` offsets; each list is `u32` item count and `u32` offsets relative to the
//!   list's start, to zero-terminated names.
//! - `TGG2` tag groups, `TAG2` tags, `TGP2` tag parameters, `TGL2` list items: each `u16` count,
//!   2 bytes padding, `u32` offsets. A group is `u16` index, `u16` tag count, `u16` tag indices
//!   into TAG2, name (a group without the leading index, as older files write it, is read too and
//!   takes its position as index). A tag is `u16` parameter count, `u16` indices into TGP2, name.
//!   A parameter is `u8` type and name, or for type 9 (a list) `u8` type, `u8` padding, `u16` item
//!   count, `u16` indices into TGL2, name. A list item is its name.
//! - `SYL3` styles: `u32` count, then 16 bytes each (region width, line count, font, colour);
//!   `SLB1` names them.
//!
//! Names are zero-terminated (read as UTF-8, lossily). Every other section (`CTI1` included) is
//! listed in [`Catalogue::sections`] and skipped. A section that cannot be read leaves its part of
//! the catalogue empty and is reported in [`Catalogue::problems`]; only a broken header or section
//! table makes [`catalogue`] fail.

use crate::TextError;
pub use crate::section::SectionInfo;
use crate::section::sections;

/// One colour of the project's table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedColor {
    pub index: u16,
    pub name: Option<String>,
    pub rgba: [u8; 4],
}

/// The colour tag's value that ends a coloured run.
pub const DEFAULT_COLOR: u16 = 0xFFFF;

/// What an MSBP declares: colours, tag groups with their tags, attributes and styles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalogue {
    pub colors: Vec<NamedColor>,
    pub groups: Vec<TagGroup>,
    pub attributes: Vec<AttributeInfo>,
    pub styles: Vec<Style>,
    /// Every section of the file, in file order, known or not.
    pub sections: Vec<SectionInfo>,
    /// The sections that could not be read, and why; their part of the catalogue stays empty.
    pub problems: Vec<SectionProblem>,
}

/// A section [`catalogue`] could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionProblem {
    pub magic: [u8; 4],
    pub why: String,
}

/// A tag group; `index` is the group number a tag in a message carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagGroup {
    pub index: u16,
    pub name: String,
    pub tags: Vec<TagInfo>,
}

/// A tag; `index` is its number within its group, as a tag in a message carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagInfo {
    pub index: u16,
    pub name: String,
    pub params: Vec<ParamInfo>,
}

/// A tag parameter; `list` holds the item names of a [`ParamKind::List`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamInfo {
    pub name: String,
    pub kind: ParamKind,
    pub list: Option<Vec<String>>,
}

/// The type of a tag parameter or attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    U8,
    U16,
    U32,
    S8,
    S16,
    S32,
    F32,
    String,
    /// One of a list of names, stored as a `u8` index.
    List,
    Unknown(u8),
}

impl ParamKind {
    /// The kind of type id `id` (0–9; 7 is not used by the documented files).
    pub fn from_id(id: u8) -> ParamKind {
        match id {
            0 => ParamKind::U8,
            1 => ParamKind::U16,
            2 => ParamKind::U32,
            3 => ParamKind::S8,
            4 => ParamKind::S16,
            5 => ParamKind::S32,
            6 => ParamKind::F32,
            8 => ParamKind::String,
            9 => ParamKind::List,
            other => ParamKind::Unknown(other),
        }
    }
}

/// A message attribute; `offset` is its place in the message's attribute bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeInfo {
    pub name: String,
    pub kind: ParamKind,
    pub offset: u32,
    pub list: Option<Vec<String>>,
}

/// A text style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    pub name: String,
    pub region_width: u32,
    pub line_count: u32,
    pub font: u32,
    pub color: u32,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The sections of an MSBP, with their data.
fn msbp_sections(bytes: &[u8]) -> Result<Vec<(SectionInfo, &[u8])>, TextError> {
    let what = "MSBP";
    if bytes.get(..8) != Some(b"MsgPrjBn".as_slice()) {
        return Err(TextError::format(what, "no MsgPrjBn header"));
    }
    let count = u16_at(bytes, 0x0E).map_or(0, usize::from);
    sections(bytes, count).map_err(|why| TextError::format(what, why))
}

fn find<'a>(all: &[(SectionInfo, &'a [u8])], magic: &[u8; 4]) -> Option<&'a [u8]> {
    all.iter().find(|(s, _)| &s.magic == magic).map(|(_, d)| *d)
}

fn parse_colors(clr: Option<&[u8]>, clb: Option<&[u8]>) -> Result<Vec<NamedColor>, TextError> {
    let what = "MSBP";
    let Some(clr) = clr else {
        return Ok(Vec::new());
    };
    let n = u32_at(clr, 0).unwrap_or(0) as usize;
    if n > clr.len() / 4 {
        return Err(TextError::format(what, "more colours than bytes"));
    }
    let names = match clb {
        Some(clb) => crate::lms::parse_labels(clb, n)?,
        None => vec![None; n],
    };
    (0..n)
        .map(|i| {
            let rgba = clr
                .get(4 + 4 * i..8 + 4 * i)
                .ok_or_else(|| TextError::format(what, "the colour table ends early"))?;
            Ok(NamedColor {
                index: i as u16,
                name: names[i].clone(),
                rgba: [rgba[0], rgba[1], rgba[2], rgba[3]],
            })
        })
        .collect()
}

/// The colours of an MSBP, named where CLB1 names them.
pub fn colors(bytes: &[u8]) -> Result<Vec<NamedColor>, TextError> {
    let all = msbp_sections(bytes)?;
    parse_colors(find(&all, b"CLR1"), find(&all, b"CLB1"))
}

type Read<T> = Result<T, String>;

/// The most parameters and list items the tag groups may hold once expanded.
const MAX_ENTRIES: usize = 1 << 20;

fn ends_early() -> String {
    "the section ends early".to_string()
}

/// The zero-terminated name at `at` and the offset just past its terminator.
fn cstr(data: &[u8], at: usize) -> Read<(String, usize)> {
    let rest = data.get(at..).ok_or_else(ends_early)?;
    let len = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| "a name has no terminator".to_string())?;
    Ok((
        String::from_utf8_lossy(&rest[..len]).into_owned(),
        at + len + 1,
    ))
}

/// The entry offsets of a table: a count (`u32`, or with `narrow` a `u16` plus padding), then
/// `u32` offsets relative to `data`'s start.
fn offsets(data: &[u8], narrow: bool) -> Read<Vec<usize>> {
    let (count, head) = if narrow {
        (usize::from(u16_at(data, 0).ok_or_else(ends_early)?), 4)
    } else {
        (u32_at(data, 0).ok_or_else(ends_early)? as usize, 4)
    };
    if count > data.len().saturating_sub(head) / 4 {
        return Err(format!("{count} entries do not fit"));
    }
    (0..count)
        .map(|i| {
            let at = u32_at(data, head + 4 * i).ok_or_else(ends_early)? as usize;
            if at >= data.len() {
                return Err(format!("entry {i} lies outside the section"));
            }
            Ok(at)
        })
        .collect()
}

/// The `u16` indices (count `n`) at `at`, each below `limit`, and the offset after them.
fn indices(data: &[u8], at: usize, n: usize, limit: usize, of: &str) -> Read<(Vec<usize>, usize)> {
    let end = at
        .checked_add(2 * n)
        .filter(|&e| e <= data.len())
        .ok_or_else(ends_early)?;
    let list = (0..n)
        .map(|i| {
            let v = usize::from(u16_at(data, at + 2 * i).ok_or_else(ends_early)?);
            if v >= limit {
                return Err(format!("{of} {v} does not exist"));
            }
            Ok(v)
        })
        .collect::<Read<Vec<usize>>>()?;
    Ok((list, end))
}

fn names_table(data: &[u8]) -> Read<Vec<String>> {
    offsets(data, true)?
        .into_iter()
        .map(|at| cstr(data, at).map(|(name, _)| name))
        .collect()
}

fn params_table(tgp: &[u8], items: &[String]) -> Read<Vec<ParamInfo>> {
    offsets(tgp, true)?
        .into_iter()
        .map(|at| {
            let id = *tgp.get(at).ok_or_else(ends_early)?;
            let kind = ParamKind::from_id(id);
            if kind != ParamKind::List {
                let (name, _) = cstr(tgp, at + 1)?;
                return Ok(ParamInfo {
                    name,
                    kind,
                    list: None,
                });
            }
            let n = usize::from(u16_at(tgp, at + 2).ok_or_else(ends_early)?);
            let (list, after) = indices(tgp, at + 4, n, items.len(), "list item")?;
            let (name, _) = cstr(tgp, after)?;
            Ok(ParamInfo {
                name,
                kind,
                list: Some(list.into_iter().map(|i| items[i].clone()).collect()),
            })
        })
        .collect()
}

/// A tag: its parameter indices and name.
type RawTag = (Vec<usize>, String);

fn tags_table(tag: &[u8], params: usize) -> Read<Vec<RawTag>> {
    offsets(tag, true)?
        .into_iter()
        .map(|at| {
            let n = usize::from(u16_at(tag, at).ok_or_else(ends_early)?);
            let (list, after) = indices(tag, at + 2, n, params, "parameter")?;
            let (name, _) = cstr(tag, after)?;
            Ok((list, name))
        })
        .collect()
}

/// The groups of TGG2: (index, tag indices, name), read with (`with_index`) or without the
/// leading group index. Without packed entries matching the offsets exactly, `exact` fails.
fn groups_table(
    tgg: &[u8],
    tags: usize,
    with_index: bool,
    exact: bool,
) -> Read<Vec<(u16, Vec<usize>, String)>> {
    let offs = offsets(tgg, true)?;
    let mut out = Vec::with_capacity(offs.len());
    for (i, &at) in offs.iter().enumerate() {
        let (index, at) = if with_index {
            (u16_at(tgg, at).ok_or_else(ends_early)?, at + 2)
        } else {
            (i as u16, at)
        };
        let n = usize::from(u16_at(tgg, at).ok_or_else(ends_early)?);
        let (list, after) = indices(tgg, at + 2, n, tags, "tag")?;
        let (name, end) = cstr(tgg, after)?;
        if exact && offs.get(i + 1).is_some_and(|&next| next != end) {
            return Err("group entries do not line up".to_string());
        }
        out.push((index, list, name));
    }
    Ok(out)
}

/// The labels of a hash-table block, `count` long, empty strings where unnamed.
fn labels(block: Option<&[u8]>, count: usize) -> Read<Vec<String>> {
    match block {
        Some(b) => Ok(crate::lms::parse_labels(b, count)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect()),
        None => Ok(vec![String::new(); count]),
    }
}

fn read_groups(all: &[(SectionInfo, &[u8])], problems: &mut Vec<SectionProblem>) -> Vec<TagGroup> {
    let Some(tgg) = find(all, b"TGG2") else {
        return Vec::new();
    };
    let mut fail = |magic: &[u8; 4], why: String| {
        problems.push(SectionProblem { magic: *magic, why });
        Vec::new()
    };
    let items = match find(all, b"TGL2").map(names_table).transpose() {
        Ok(items) => items.unwrap_or_default(),
        Err(why) => return fail(b"TGL2", why),
    };
    let params = match find(all, b"TGP2")
        .map(|d| params_table(d, &items))
        .transpose()
    {
        Ok(params) => params.unwrap_or_default(),
        Err(why) => return fail(b"TGP2", why),
    };
    let tags = match find(all, b"TAG2")
        .map(|d| tags_table(d, params.len()))
        .transpose()
    {
        Ok(tags) => tags.unwrap_or_default(),
        Err(why) => return fail(b"TAG2", why),
    };
    let groups = groups_table(tgg, tags.len(), true, true)
        .or_else(|_| groups_table(tgg, tags.len(), false, true))
        .or_else(|_| groups_table(tgg, tags.len(), true, false));
    // tags and parameters are shared by reference; copying them must stay bounded
    let groups = groups.and_then(|groups| {
        let cost: usize = groups
            .iter()
            .flat_map(|(_, list, _)| list)
            .flat_map(|&t| &tags[t].0)
            .map(|&p| 1 + params[p].list.as_ref().map_or(0, Vec::len))
            .take(MAX_ENTRIES + 1)
            .sum();
        if cost > MAX_ENTRIES {
            return Err("the tags repeat too often".to_string());
        }
        Ok(groups)
    });
    match groups {
        Ok(groups) => groups
            .into_iter()
            .map(|(index, list, name)| TagGroup {
                index,
                name,
                tags: list
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| TagInfo {
                        index: i as u16,
                        name: tags[t].1.clone(),
                        params: tags[t].0.iter().map(|&p| params[p].clone()).collect(),
                    })
                    .collect(),
            })
            .collect(),
        Err(why) => fail(b"TGG2", why),
    }
}

fn read_lists(ali: &[u8]) -> Read<Vec<Vec<String>>> {
    let lists = offsets(ali, false)?;
    lists
        .into_iter()
        .map(|base| {
            let list = &ali[base..];
            offsets(list, false)?
                .into_iter()
                .map(|at| cstr(list, at).map(|(name, _)| name))
                .collect()
        })
        .collect()
}

fn read_attributes(all: &[(SectionInfo, &[u8])]) -> Result<Vec<AttributeInfo>, ([u8; 4], String)> {
    let Some(ati) = find(all, b"ATI2") else {
        return Ok(Vec::new());
    };
    let lists = find(all, b"ALI2")
        .map(read_lists)
        .transpose()
        .map_err(|why| (*b"ALI2", why))?
        .unwrap_or_default();
    let n = u32_at(ati, 0).ok_or_else(|| (*b"ATI2", ends_early()))? as usize;
    if n > ati.len().saturating_sub(4) / 8 {
        return Err((*b"ATI2", format!("{n} attributes do not fit")));
    }
    let names = labels(find(all, b"ALB1"), n).map_err(|why| (*b"ALB1", why))?;
    names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let at = 4 + 8 * i;
            let kind = ParamKind::from_id(ati[at]);
            let list_index = usize::from(u16::from_le_bytes([ati[at + 2], ati[at + 3]]));
            let offset = u32::from_le_bytes([ati[at + 4], ati[at + 5], ati[at + 6], ati[at + 7]]);
            let list = if kind == ParamKind::List {
                Some(
                    lists
                        .get(list_index)
                        .cloned()
                        .ok_or_else(|| (*b"ATI2", format!("list {list_index} does not exist")))?,
                )
            } else {
                None
            };
            Ok(AttributeInfo {
                name,
                kind,
                offset,
                list,
            })
        })
        .collect()
}

fn read_styles(all: &[(SectionInfo, &[u8])]) -> Result<Vec<Style>, ([u8; 4], String)> {
    let Some(syl) = find(all, b"SYL3") else {
        return Ok(Vec::new());
    };
    let n = u32_at(syl, 0).ok_or_else(|| (*b"SYL3", ends_early()))? as usize;
    if n > syl.len().saturating_sub(4) / 16 {
        return Err((*b"SYL3", format!("{n} styles do not fit")));
    }
    let names = labels(find(all, b"SLB1"), n).map_err(|why| (*b"SLB1", why))?;
    Ok(names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let v = |k: usize| u32_at(syl, 4 + 16 * i + 4 * k).unwrap_or(0);
            Style {
                name,
                region_width: v(0),
                line_count: v(1),
                font: v(2),
                color: v(3),
            }
        })
        .collect())
}

fn or_problem<T>(
    r: Result<Vec<T>, ([u8; 4], String)>,
    problems: &mut Vec<SectionProblem>,
) -> Vec<T> {
    r.unwrap_or_else(|(magic, why)| {
        problems.push(SectionProblem { magic, why });
        Vec::new()
    })
}

/// The catalogue of an MSBP. Fails only when the header or the section table is broken; a
/// section that cannot be read is listed in [`Catalogue::problems`] instead.
pub fn catalogue(bytes: &[u8]) -> Result<Catalogue, TextError> {
    let all = msbp_sections(bytes)?;
    let mut problems = Vec::new();
    let colors = parse_colors(find(&all, b"CLR1"), find(&all, b"CLB1")).unwrap_or_else(|e| {
        problems.push(SectionProblem {
            magic: *b"CLR1",
            why: e.to_string(),
        });
        Vec::new()
    });
    let groups = read_groups(&all, &mut problems);
    let attributes = or_problem(read_attributes(&all), &mut problems);
    let styles = or_problem(read_styles(&all), &mut problems);
    Ok(Catalogue {
        colors,
        groups,
        attributes,
        styles,
        sections: all.iter().map(|(s, _)| *s).collect(),
        problems,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::msbp_bytes;

    #[test]
    fn colours_come_with_their_names() {
        let bytes = msbp_bytes(
            &[("Red", [255, 0, 0, 255]), ("Blue", [0, 0, 255, 255])],
            true,
        );
        let colors = colors(&bytes).unwrap();
        assert_eq!(colors.len(), 2);
        assert_eq!(colors[1].name.as_deref(), Some("Blue"));
        assert_eq!(colors[1].rgba, [0, 0, 255, 255]);
        assert_eq!(colors[0].index, 0);
    }

    #[test]
    fn without_names_the_colours_stay() {
        let bytes = msbp_bytes(&[("Red", [255, 0, 0, 255])], false);
        let colors = colors(&bytes).unwrap();
        assert_eq!((colors.len(), colors[0].name.clone()), (1, None));
    }

    #[test]
    fn not_an_msbp_or_cut_short() {
        assert!(colors(b"MsgStdBn").is_err());
        let mut bytes = msbp_bytes(&[("Red", [255, 0, 0, 255])], true);
        bytes.truncate(0x30);
        assert!(colors(&bytes).is_err());
        // no CLR1: no colours
        let mut empty = b"MsgPrjBn\xff\xfe\0\0\0\x03\0\0".to_vec();
        empty.resize(0x20, 0);
        assert_eq!(colors(&empty).unwrap(), Vec::new());
    }

    use crate::testing::{MsbpSpec, msbp_catalogue_bytes, offset_table};

    const KINDS: [(u8, ParamKind); 11] = [
        (0, ParamKind::U8),
        (1, ParamKind::U16),
        (2, ParamKind::U32),
        (3, ParamKind::S8),
        (4, ParamKind::S16),
        (5, ParamKind::S32),
        (6, ParamKind::F32),
        (7, ParamKind::Unknown(7)),
        (8, ParamKind::String),
        (9, ParamKind::List),
        (12, ParamKind::Unknown(12)),
    ];

    fn full() -> Vec<u8> {
        msbp_catalogue_bytes(&MsbpSpec {
            colors: &[("Red", [255, 0, 0, 255]), ("Blue", [0, 0, 255, 255])],
            groups: &[
                ("System", &[("Ruby", &[]), ("Font", &[("face", 1, None)])]),
                (
                    "Fancy",
                    &[
                        (
                            "Every",
                            &[
                                ("a", 0, None),
                                ("b", 1, None),
                                ("c", 2, None),
                                ("d", 3, None),
                                ("e", 4, None),
                                ("f", 5, None),
                                ("g", 6, None),
                                ("h", 7, None),
                                ("i", 8, None),
                                ("j", 9, Some(&["Up", "Down", "Left"])),
                                ("k", 12, None),
                            ],
                        ),
                        ("Mood", &[("how", 9, Some(&["Glad", "Sad"]))]),
                    ],
                ),
            ],
            attributes: &[
                ("Speaker", 9, 0, Some(&["Nobody", "Somebody"])),
                ("Volume", 1, 4, None),
            ],
            styles: &[("Box", [320, 3, 0, 0]), ("Sign", [200, 2, 1, 5])],
            extra: &[(*b"ZZZ1", vec![1, 2, 3])],
        })
    }

    #[test]
    fn reads_groups_tags_and_params() {
        let cat = catalogue(&full()).unwrap();
        assert!(cat.problems.is_empty(), "{:?}", cat.problems);
        let names: Vec<_> = cat
            .groups
            .iter()
            .map(|g| (g.index, g.name.as_str()))
            .collect();
        assert_eq!(names, [(0, "System"), (1, "Fancy")]);
        let font = &cat.groups[0].tags[1];
        assert_eq!((font.index, font.name.as_str()), (1, "Font"));
        assert_eq!(font.params.len(), 1);
        assert_eq!(
            (font.params[0].name.as_str(), font.params[0].kind),
            ("face", ParamKind::U16)
        );
        assert!(cat.groups[0].tags[0].params.is_empty());
        let every = &cat.groups[1].tags[0];
        let kinds: Vec<_> = every.params.iter().map(|p| p.kind).collect();
        assert_eq!(kinds, KINDS.map(|(_, k)| k));
        assert_eq!(every.params[7].name, "h");
        assert!(
            every
                .params
                .iter()
                .filter(|p| p.kind != ParamKind::List)
                .all(|p| p.list.is_none())
        );
        assert_eq!(ParamKind::from_id(9), ParamKind::List);
        for (id, kind) in KINDS {
            assert_eq!(ParamKind::from_id(id), kind);
        }
    }

    #[test]
    fn list_params_carry_their_items() {
        let cat = catalogue(&full()).unwrap();
        let every = &cat.groups[1].tags[0];
        assert_eq!(
            every.params[9].list.as_deref(),
            Some(["Up", "Down", "Left"].map(String::from).as_slice())
        );
        let mood = &cat.groups[1].tags[1];
        assert_eq!((mood.index, mood.name.as_str()), (1, "Mood"));
        assert_eq!(
            mood.params[0].list.as_deref(),
            Some(["Glad", "Sad"].map(String::from).as_slice())
        );
    }

    #[test]
    fn reads_attributes_and_styles() {
        let cat = catalogue(&full()).unwrap();
        assert_eq!(cat.attributes.len(), 2);
        let speaker = &cat.attributes[0];
        assert_eq!(
            (speaker.name.as_str(), speaker.kind, speaker.offset),
            ("Speaker", ParamKind::List, 0)
        );
        assert_eq!(
            speaker.list.as_deref(),
            Some(["Nobody", "Somebody"].map(String::from).as_slice())
        );
        let volume = &cat.attributes[1];
        assert_eq!(
            (
                volume.name.as_str(),
                volume.kind,
                volume.offset,
                volume.list.is_none()
            ),
            ("Volume", ParamKind::U16, 4, true)
        );
        assert_eq!(
            cat.styles,
            [
                Style {
                    name: "Box".into(),
                    region_width: 320,
                    line_count: 3,
                    font: 0,
                    color: 0
                },
                Style {
                    name: "Sign".into(),
                    region_width: 200,
                    line_count: 2,
                    font: 1,
                    color: 5
                },
            ]
        );
        assert_eq!(cat.colors, colors(&full()).unwrap());
        assert_eq!(cat.colors[1].name.as_deref(), Some("Blue"));
    }

    #[test]
    fn unknown_sections_are_listed() {
        let bytes = full();
        let cat = catalogue(&bytes).unwrap();
        let magics: Vec<String> = cat.sections.iter().map(|s| s.name()).collect();
        assert_eq!(
            magics,
            [
                "CLR1", "CLB1", "ATI2", "ALB1", "ALI2", "TGG2", "TAG2", "TGP2", "TGL2", "SYL3",
                "SLB1", "ZZZ1"
            ]
        );
        let zzz = cat.sections.last().unwrap();
        assert_eq!(zzz.size, 3);
        assert_eq!(
            &bytes[zzz.offset as usize..zzz.offset as usize + 4],
            b"ZZZ1"
        );
        assert_eq!(cat.sections[0].offset, 0x20);
    }

    #[test]
    fn truncated_sections_are_errors_not_panics() {
        let bytes = full();
        for len in 0..bytes.len() {
            let _ = catalogue(&bytes[..len]);
        }
        assert!(catalogue(&bytes[..4]).is_err());
        // cut inside the first section's data
        assert!(catalogue(&bytes[..0x31]).is_err());
        // a huge count in one section is that section's problem; the others still read
        let mut broken = bytes.clone();
        let tag2 = catalogue(&bytes).unwrap().sections[6];
        let at = tag2.offset as usize + 16;
        broken[at..at + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        let cat = catalogue(&broken).unwrap();
        assert_eq!(cat.problems.len(), 1, "{:?}", cat.problems);
        assert_eq!(&cat.problems[0].magic, b"TAG2");
        assert!(cat.groups.is_empty());
        assert_eq!(
            (cat.colors.len(), cat.styles.len(), cat.attributes.len()),
            (2, 2, 2)
        );
        // a tag shared too often is refused, not copied without bound
        let table = |entries: Vec<Vec<u8>>| offset_table(&entries, false);
        let refs = |head: &[u8], n: u16| {
            let mut e = head.to_vec();
            e.extend_from_slice(&n.to_le_bytes());
            e.extend(std::iter::repeat_n([0u8, 0], usize::from(n)).flatten());
            e.extend_from_slice(b"x\0");
            e
        };
        let tgl = table((0..1000).map(|_| b"x\0".to_vec()).collect());
        let tgp = table(vec![refs(&[9, 0], 1000)]);
        let tag = table(vec![refs(&[], 1000)]);
        let tgg = table(vec![refs(&[0, 0], 1100)]);
        let extra = [
            (*b"TGG2", tgg),
            (*b"TAG2", tag),
            (*b"TGP2", tgp),
            (*b"TGL2", tgl),
        ];
        let big = msbp_catalogue_bytes(&MsbpSpec {
            extra: &extra,
            ..MsbpSpec::default()
        });
        let cat = catalogue(&big).unwrap();
        assert_eq!(&cat.problems[0].magic, b"TGG2");
        assert!(cat.problems[0].why.contains("repeat"), "{:?}", cat.problems);
        // every byte flipped in turn: still no panic
        for i in 0x20..bytes.len() {
            let mut b = bytes.clone();
            b[i] ^= 0xFF;
            let _ = catalogue(&b);
        }
    }
}
