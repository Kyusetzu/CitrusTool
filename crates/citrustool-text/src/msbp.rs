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
//!   2 bytes padding, `u32` offsets. A group is `u16` tag count, `u16` tag indices into TAG2,
//!   name; from MSBP version 4 on (the header byte at 0x0D; the 3DS writes 3) it starts with its
//!   `u16` group index, before that a group's index is its position. An entry that does not fit
//!   the layout of its version is a problem, never a guess. A tag is `u16` parameter count,
//!   `u16` indices into TGP2, name. A parameter is `u8` type and name, or for type 9 (a list)
//!   `u8` type, `u8` padding, `u16` item count, `u16` indices into TGL2, name. A list item is its
//!   name.
//! - `SYL3` styles: `u32` count, then 16 bytes each (region width, line count, font, colour);
//!   `SLB1` names them.
//!
//! Names are zero-terminated (read as UTF-8, lossily); an attribute or style without a label has
//! an empty name. Tags, parameters and list items are stored once and named by index; their copies
//! in the catalogue are limited to 64 MiB, beyond that the section is a problem. Every other
//! section (`CTI1` included) is listed in [`Catalogue::sections`] and skipped. A section that
//! cannot be read leaves its part of the catalogue empty and is reported in
//! [`Catalogue::problems`]; only a broken header or section table makes [`catalogue`] fail.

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
    /// Per section of [`Catalogue::sections`]: the entries it says it holds (the count its data
    /// starts with; for a label table, its labels), `None` for a section not known to start with
    /// a count or too short for one.
    pub counts: Vec<Option<u32>>,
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
    /// The kind of type id `id` (0–9; 7 is undocumented and stays [`ParamKind::Unknown`]).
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

/// The entries section `magic` says it holds: the label count of a label table (`…LB1`), the
/// `u16` count of the tag tables, the leading `u32` of the sections known to start with one
/// (CTI1 only when its offset table holds to that); `None` for any other section.
fn entry_count(magic: &[u8; 4], data: &[u8]) -> Option<u32> {
    if &magic[1..] == b"LB1" {
        let slots = u32_at(data, 0)? as usize;
        if slots > data.len() / 8 {
            return None;
        }
        return (0..slots).try_fold(0u32, |n, slot| n.checked_add(u32_at(data, 4 + 8 * slot)?));
    }
    match magic {
        b"TGG2" | b"TAG2" | b"TGP2" | b"TGL2" => u16_at(data, 0).map(u32::from),
        b"CLR1" | b"ATI2" | b"ALI2" | b"SYL3" => u32_at(data, 0),
        // a u32 count and that many u32 offsets, the first just past them (as the 3DS writes
        // it); data that does not hold to that has no known count
        b"CTI1" => {
            let n = u32_at(data, 0)?;
            let table = (n as usize).checked_mul(4)?.checked_add(4)?;
            let fits = table <= data.len() && (n == 0 || u32_at(data, 4)? as usize == table);
            fits.then_some(n)
        }
        _ => None,
    }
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

/// How many bytes the names and entries of one catalogue may take. Tags, parameters and list
/// items are stored once and named by index, so a small file could ask for many copies.
const MAX_BYTES: usize = 64 << 20;

/// What is left of the byte budget.
struct Budget(usize);

impl Budget {
    /// Takes `bytes` from the budget, or fails without taking anything.
    fn take(&mut self, bytes: usize) -> Read<()> {
        match self.0.checked_sub(bytes) {
            Some(rest) => {
                self.0 = rest;
                Ok(())
            }
            None => Err("the names repeat too often".to_string()),
        }
    }
}

/// The bytes one copy of `name` takes.
fn cost_of(name: &str) -> usize {
    std::mem::size_of::<String>() + name.len()
}

fn list_cost(list: &Option<Vec<String>>) -> usize {
    list.iter()
        .flatten()
        .fold(0, |sum: usize, item| sum.saturating_add(cost_of(item)))
}

fn ends_early() -> String {
    "the section ends early".to_string()
}

/// The zero-terminated name at `at`, charged to `budget` (offsets may share one name), and the
/// offset just past its terminator.
fn cstr(data: &[u8], at: usize, budget: &mut Budget) -> Read<(String, usize)> {
    let rest = data.get(at..).ok_or_else(ends_early)?;
    let len = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| "a name has no terminator".to_string())?;
    budget.take(std::mem::size_of::<String>() + len)?;
    Ok((
        String::from_utf8_lossy(&rest[..len]).into_owned(),
        at + len + 1,
    ))
}

/// The entry offsets of a table: a count (`u32`, or with `narrow` a `u16` plus padding), then
/// `u32` offsets relative to `data`'s start.
fn offsets(data: &[u8], narrow: bool) -> Read<Vec<usize>> {
    let count = if narrow {
        usize::from(u16_at(data, 0).ok_or_else(ends_early)?)
    } else {
        u32_at(data, 0).ok_or_else(ends_early)? as usize
    };
    if count > data.len().saturating_sub(4) / 4 {
        return Err(format!("{count} entries do not fit"));
    }
    (0..count)
        .map(|i| {
            let at = u32_at(data, 4 + 4 * i).ok_or_else(ends_early)? as usize;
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

fn names_table(data: &[u8], budget: &mut Budget) -> Read<Vec<String>> {
    offsets(data, true)?
        .into_iter()
        .map(|at| cstr(data, at, budget).map(|(name, _)| name))
        .collect()
}

fn params_table(tgp: &[u8], items: &[String], budget: &mut Budget) -> Read<Vec<ParamInfo>> {
    offsets(tgp, true)?
        .into_iter()
        .map(|at| {
            let id = *tgp.get(at).ok_or_else(ends_early)?;
            let kind = ParamKind::from_id(id);
            if kind != ParamKind::List {
                let (name, _) = cstr(tgp, at + 1, budget)?;
                return Ok(ParamInfo {
                    name,
                    kind,
                    list: None,
                });
            }
            let n = usize::from(u16_at(tgp, at + 2).ok_or_else(ends_early)?);
            let (list, after) = indices(tgp, at + 4, n, items.len(), "list item")?;
            let (name, _) = cstr(tgp, after, budget)?;
            let cost = list
                .iter()
                .fold(0, |sum: usize, &i| sum.saturating_add(cost_of(&items[i])));
            budget.take(cost)?;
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

fn tags_table(tag: &[u8], params: usize, budget: &mut Budget) -> Read<Vec<RawTag>> {
    offsets(tag, true)?
        .into_iter()
        .map(|at| {
            let n = usize::from(u16_at(tag, at).ok_or_else(ends_early)?);
            let (list, after) = indices(tag, at + 2, n, params, "parameter")?;
            let (name, _) = cstr(tag, after, budget)?;
            Ok((list, name))
        })
        .collect()
}

/// The groups of TGG2: (index, tag indices, name). From version 4 on, an entry starts with its
/// group index; before, a group's index is its position. Each entry must end where the next one
/// (or the section) begins, give or take fewer than 4 bytes of padding, so offsets ascend.
fn groups_table(
    tgg: &[u8],
    tags: usize,
    version: u8,
    budget: &mut Budget,
) -> Read<Vec<(u16, Vec<usize>, String)>> {
    let offs = offsets(tgg, true)?;
    let mut out = Vec::with_capacity(offs.len());
    for (i, &start) in offs.iter().enumerate() {
        let (index, at) = if version >= 4 {
            (u16_at(tgg, start).ok_or_else(ends_early)?, start + 2)
        } else {
            (i as u16, start)
        };
        let n = usize::from(u16_at(tgg, at).ok_or_else(ends_early)?);
        let (list, after) = indices(tgg, at + 2, n, tags, "tag")?;
        let (name, end) = cstr(tgg, after, budget)?;
        let next = offs.get(i + 1).copied().unwrap_or(tgg.len());
        if !(end <= next && next - end < 4) {
            return Err(format!(
                "group {i} does not fit the version {version} layout"
            ));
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

type Part<T> = Result<Vec<T>, ([u8; 4], String)>;

fn read_groups(all: &[(SectionInfo, &[u8])], version: u8, budget: &mut Budget) -> Part<TagGroup> {
    let Some(tgg) = find(all, b"TGG2") else {
        return Ok(Vec::new());
    };
    let items = find(all, b"TGL2")
        .map(|d| names_table(d, budget))
        .transpose()
        .map_err(|why| (*b"TGL2", why))?
        .unwrap_or_default();
    let params = find(all, b"TGP2")
        .map(|d| params_table(d, &items, budget))
        .transpose()
        .map_err(|why| (*b"TGP2", why))?
        .unwrap_or_default();
    let tags = find(all, b"TAG2")
        .map(|d| tags_table(d, params.len(), budget))
        .transpose()
        .map_err(|why| (*b"TAG2", why))?
        .unwrap_or_default();
    let groups = groups_table(tgg, tags.len(), version, budget).map_err(|why| (*b"TGG2", why))?;
    // what the copies take, before anything is copied
    let param_cost: Vec<usize> = params
        .iter()
        .map(|p| {
            (std::mem::size_of::<ParamInfo>() + p.name.len()).saturating_add(list_cost(&p.list))
        })
        .collect();
    let tag_cost: Vec<usize> = tags
        .iter()
        .map(|(list, name)| {
            list.iter().fold(
                std::mem::size_of::<TagInfo>() + name.len(),
                |sum: usize, &p| sum.saturating_add(param_cost[p]),
            )
        })
        .collect();
    let cost = groups.iter().fold(0, |sum: usize, (_, list, name)| {
        list.iter().fold(
            sum.saturating_add(std::mem::size_of::<TagGroup>() + name.len()),
            |sum, &t| sum.saturating_add(tag_cost[t]),
        )
    });
    budget.take(cost).map_err(|why| (*b"TGG2", why))?;
    Ok(groups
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
        .collect())
}

fn read_lists(ali: &[u8], budget: &mut Budget) -> Read<Vec<Vec<String>>> {
    let lists = offsets(ali, false)?;
    lists
        .into_iter()
        .map(|base| {
            let list = &ali[base..];
            offsets(list, false)?
                .into_iter()
                .map(|at| cstr(list, at, budget).map(|(name, _)| name))
                .collect()
        })
        .collect()
}

fn read_attributes(all: &[(SectionInfo, &[u8])], budget: &mut Budget) -> Part<AttributeInfo> {
    let Some(ati) = find(all, b"ATI2") else {
        return Ok(Vec::new());
    };
    let lists = find(all, b"ALI2")
        .map(|d| read_lists(d, budget))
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
                let list = lists
                    .get(list_index)
                    .ok_or_else(|| (*b"ATI2", format!("list {list_index} does not exist")))?;
                let cost = list
                    .iter()
                    .fold(0, |sum: usize, item| sum.saturating_add(cost_of(item)));
                budget.take(cost).map_err(|why| (*b"ATI2", why))?;
                Some(list.clone())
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

fn read_styles(all: &[(SectionInfo, &[u8])]) -> Part<Style> {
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
            let at = 4 + 16 * i;
            let v = |k: usize| {
                let b = &syl[at + 4 * k..at + 4 * k + 4];
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            };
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

fn or_problem<T>(r: Part<T>, problems: &mut Vec<SectionProblem>) -> Vec<T> {
    r.unwrap_or_else(|(magic, why)| {
        problems.push(SectionProblem { magic, why });
        Vec::new()
    })
}

/// The catalogue of an MSBP. Fails only when the header or the section table is broken; a
/// section that cannot be read is listed in [`Catalogue::problems`] instead.
pub fn catalogue(bytes: &[u8]) -> Result<Catalogue, TextError> {
    catalogue_within(bytes, MAX_BYTES)
}

/// [`catalogue`] with the copies of shared names limited to `budget` bytes.
fn catalogue_within(bytes: &[u8], budget: usize) -> Result<Catalogue, TextError> {
    let all = msbp_sections(bytes)?;
    let version = bytes.get(0x0D).copied().unwrap_or(0);
    let mut budget = Budget(budget);
    let mut problems = Vec::new();
    let colors = parse_colors(find(&all, b"CLR1"), find(&all, b"CLB1")).unwrap_or_else(|e| {
        problems.push(SectionProblem {
            magic: *b"CLR1",
            why: e.to_string(),
        });
        Vec::new()
    });
    let groups = or_problem(read_groups(&all, version, &mut budget), &mut problems);
    let attributes = or_problem(read_attributes(&all, &mut budget), &mut problems);
    let styles = or_problem(read_styles(&all), &mut problems);
    Ok(Catalogue {
        colors,
        groups,
        attributes,
        styles,
        sections: all.iter().map(|(s, _)| *s).collect(),
        counts: all
            .iter()
            .map(|(s, data)| entry_count(&s.magic, data))
            .collect(),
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

    use crate::testing::{MsbpSpec, label_block, msbp_catalogue_bytes, offset_table};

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
            ..MsbpSpec::default()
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
    fn each_section_says_how_many_entries_it_holds() {
        let cat = catalogue(&full()).unwrap();
        let count = |magic: &[u8; 4]| {
            let at = cat.sections.iter().position(|s| &s.magic == magic).unwrap();
            cat.counts[at]
        };
        assert_eq!(cat.counts.len(), cat.sections.len());
        assert_eq!(count(b"CLR1"), Some(2));
        assert_eq!(count(b"CLB1"), Some(2), "labels, not slots");
        assert_eq!(count(b"TGG2"), Some(2), "a u16 count");
        assert_eq!(count(b"TAG2"), Some(4));
        assert_eq!(count(b"SYL3"), Some(2));
        assert_eq!(count(b"SLB1"), Some(2));
        assert_eq!(count(b"ZZZ1"), None, "3 bytes hold no count");
        // CTI1 as the 3DS writes it: a u32 count, then that many u32 offsets, the first just
        // past the table; anything else is not known to be a count
        let cti1 = |data: Vec<u8>| {
            let bytes = msbp_catalogue_bytes(&MsbpSpec {
                extra: &[(*b"CTI1", data)],
                ..Default::default()
            });
            let cat = catalogue(&bytes).unwrap();
            let at = cat
                .sections
                .iter()
                .position(|s| &s.magic == b"CTI1")
                .unwrap();
            cat.counts[at]
        };
        let table: Vec<u8> = [2u32, 12, 14, 0x0061, 0x0062]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(cti1(table), Some(2));
        assert_eq!(
            cti1([5u32.to_le_bytes(), [0; 4]].concat()),
            None,
            "not a table"
        );
        assert_eq!(
            cti1([1u32.to_le_bytes(), 9u32.to_le_bytes()].concat()),
            None,
            "bad offset"
        );
        // an unknown section's leading bytes are no count
        let bytes = msbp_catalogue_bytes(&MsbpSpec {
            extra: &[(*b"QQQ1", 7u32.to_le_bytes().to_vec())],
            ..Default::default()
        });
        let cat = catalogue(&bytes).unwrap();
        assert_eq!(cat.counts.last(), Some(&None));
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
        // every byte flipped in turn: still no panic
        for i in 0x20..bytes.len() {
            let mut b = bytes.clone();
            b[i] ^= 0xFF;
            let _ = catalogue(&b);
        }
    }

    /// The bytes of every name the catalogue holds.
    fn heap(cat: &Catalogue) -> usize {
        let list =
            |l: &Option<Vec<String>>| l.iter().flatten().map(String::capacity).sum::<usize>();
        let groups: usize = cat
            .groups
            .iter()
            .map(|g| {
                g.name.capacity()
                    + g.tags
                        .iter()
                        .map(|t| {
                            t.name.capacity()
                                + t.params
                                    .iter()
                                    .map(|p| p.name.capacity() + list(&p.list))
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            })
            .sum();
        let attributes: usize = cat
            .attributes
            .iter()
            .map(|a| a.name.capacity() + list(&a.list))
            .sum();
        groups + attributes
    }

    /// A table entry: `head`, a `u16` count `n`, `n` copies of index 0, then `name`.
    fn refs(head: &[u8], n: u16, name: &[u8]) -> Vec<u8> {
        let mut e = head.to_vec();
        e.extend_from_slice(&n.to_le_bytes());
        e.extend(std::iter::repeat_n([0u8, 0], usize::from(n)).flatten());
        e.extend_from_slice(name);
        e.push(0);
        e
    }

    fn with_extra(extra: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        msbp_catalogue_bytes(&MsbpSpec {
            extra,
            ..MsbpSpec::default()
        })
    }

    #[test]
    fn long_names_referenced_often_stay_bounded() {
        let table = |entries: Vec<Vec<u8>>| offset_table(&entries, false);
        let long = vec![b'x'; 50_000];
        const BUDGET: usize = 1 << 20;
        // one long list item, one list parameter naming it 1000 times
        let bytes = with_extra(&[
            (*b"TGG2", table(vec![refs(&[], 1, b"g")])),
            (*b"TAG2", table(vec![refs(&[], 1, b"t")])),
            (*b"TGP2", table(vec![refs(&[9, 0], 1000, b"p")])),
            (*b"TGL2", table(vec![[long.as_slice(), &[0]].concat()])),
        ]);
        let cat = catalogue_within(&bytes, BUDGET).unwrap();
        assert!(heap(&cat) <= BUDGET, "{}", heap(&cat));
        assert_eq!(&cat.problems[0].magic, b"TGP2", "{:?}", cat.problems);
        // one tag with a long name, one group naming it 3000 times
        let bytes = with_extra(&[
            (*b"TGG2", table(vec![refs(&[], 3000, b"g")])),
            (*b"TAG2", table(vec![refs(&[], 0, &long)])),
        ]);
        let cat = catalogue_within(&bytes, BUDGET).unwrap();
        assert!(heap(&cat) <= BUDGET, "{}", heap(&cat));
        assert_eq!(&cat.problems[0].magic, b"TGG2", "{:?}", cat.problems);
        // one long attribute list, 2000 attributes naming it
        let mut list = 1u32.to_le_bytes().to_vec();
        list.extend_from_slice(&8u32.to_le_bytes());
        list.extend_from_slice(&long);
        list.push(0);
        let mut ati = 2000u32.to_le_bytes().to_vec();
        ati.extend(std::iter::repeat_n([9u8, 0, 0, 0, 0, 0, 0, 0], 2000).flatten());
        let bytes = with_extra(&[
            (*b"ATI2", ati),
            (*b"ALB1", label_block(&[])),
            (*b"ALI2", offset_table(&[list], true)),
        ]);
        let cat = catalogue_within(&bytes, BUDGET).unwrap();
        assert!(heap(&cat) <= BUDGET, "{}", heap(&cat));
        assert_eq!(&cat.problems[0].magic, b"ATI2", "{:?}", cat.problems);
        // the real budget lets a normal file through
        assert!(catalogue(&full()).unwrap().problems.is_empty());
    }

    fn group_spec(version: u8, groups: &[(&str, &[crate::testing::TestTag])]) -> Vec<u8> {
        msbp_catalogue_bytes(&MsbpSpec {
            version,
            first_group: 5,
            groups,
            ..MsbpSpec::default()
        })
    }

    #[test]
    fn version_3_groups_have_no_index() {
        let tags: &[crate::testing::TestTag] = &[("A", &[]), ("B", &[]), ("C", &[])];
        let one = catalogue(&group_spec(3, &[("Only", tags)])).unwrap();
        assert!(one.problems.is_empty(), "{:?}", one.problems);
        assert_eq!(
            (
                one.groups.len(),
                one.groups[0].index,
                one.groups[0].name.as_str()
            ),
            (1, 0, "Only")
        );
        assert_eq!(one.groups[0].tags.len(), 3);
        let two = catalogue(&group_spec(3, &[("First", tags), ("Second", &tags[..1])])).unwrap();
        let read: Vec<_> = two
            .groups
            .iter()
            .map(|g| (g.index, g.name.as_str(), g.tags.len()))
            .collect();
        assert_eq!(read, [(0, "First", 3), (1, "Second", 1)]);
    }

    #[test]
    fn version_4_groups_carry_their_index() {
        let tags: &[crate::testing::TestTag] = &[("A", &[]), ("B", &[])];
        let cat = catalogue(&group_spec(4, &[("First", tags), ("Second", tags)])).unwrap();
        assert!(cat.problems.is_empty(), "{:?}", cat.problems);
        let read: Vec<_> = cat
            .groups
            .iter()
            .map(|g| (g.index, g.name.as_str(), g.tags.len()))
            .collect();
        assert_eq!(read, [(5, "First", 2), (6, "Second", 2)]);
    }

    #[test]
    fn misfit_group_entries_are_problems() {
        let tags: &[crate::testing::TestTag] = &[("A", &[]), ("B", &[]), ("C", &[])];
        for (written, read) in [(4u8, 3u8), (3, 4)] {
            for groups in [&[("Only", tags)][..], &[("First", tags), ("Second", tags)]] {
                let mut bytes = group_spec(written, groups);
                bytes[0x0D] = read;
                let cat = catalogue(&bytes).unwrap();
                assert!(
                    cat.groups.is_empty(),
                    "v{written} read as v{read}: {:?}",
                    cat.groups
                );
                assert_eq!(&cat.problems[0].magic, b"TGG2");
            }
        }
    }

    /// A narrow table of `n` offsets all pointing at one long name.
    fn shared(n: usize, entry: &[u8]) -> Vec<u8> {
        let mut t = (n as u16).to_le_bytes().to_vec();
        t.extend_from_slice(&[0, 0]);
        let at = (4 + 4 * n) as u32;
        t.extend(std::iter::repeat_n(at.to_le_bytes(), n).flatten());
        t.extend_from_slice(entry);
        t
    }

    #[test]
    fn many_offsets_to_one_long_name_stay_bounded() {
        const BUDGET: usize = 1 << 20;
        let mut name = vec![b'x'; 50_000];
        name.push(0);
        let no_groups = (*b"TGG2", 0u32.to_le_bytes().to_vec());
        let tag = [&[0u8, 0][..], &name].concat();
        let param = [&[1u8][..], &name].concat();
        for (magic, table) in [
            (*b"TGL2", shared(1000, &name)),
            (*b"TAG2", shared(1000, &tag)),
            (*b"TGP2", shared(1000, &param)),
        ] {
            let cat = catalogue_within(&with_extra(&[no_groups.clone(), (magic, table)]), BUDGET)
                .unwrap();
            assert_eq!(
                cat.problems.first().map(|p| p.magic),
                Some(magic),
                "{:?}",
                cat.problems
            );
        }
        // ALI2: 1000 lists sharing one list of one long item
        let mut list = 1u32.to_le_bytes().to_vec();
        list.extend_from_slice(&8u32.to_le_bytes());
        list.extend_from_slice(&name);
        let mut ali = 1000u32.to_le_bytes().to_vec();
        ali.extend(std::iter::repeat_n(4004u32.to_le_bytes(), 1000).flatten());
        ali.extend_from_slice(&list);
        let bytes = with_extra(&[
            (*b"ATI2", 0u32.to_le_bytes().to_vec()),
            (*b"ALB1", label_block(&[])),
            (*b"ALI2", ali),
        ]);
        let cat = catalogue_within(&bytes, BUDGET).unwrap();
        assert_eq!(
            cat.problems.first().map(|p| p.magic),
            Some(*b"ALI2"),
            "{:?}",
            cat.problems
        );
    }

    #[test]
    fn groups_out_of_order_are_problems() {
        // two offsets to the same group entry
        let mut entry = 0u16.to_le_bytes().to_vec();
        entry.extend_from_slice(b"g\0");
        let bytes = with_extra(&[(*b"TGG2", shared(2, &entry))]);
        let cat = catalogue(&bytes).unwrap();
        assert!(cat.groups.is_empty(), "{:?}", cat.groups);
        assert_eq!(cat.problems.first().map(|p| p.magic), Some(*b"TGG2"));
    }
}
