//! Course layouts of Mario Kart 7 (KMP, `DMDC`): start positions, the routes of drivers, items and
//! gliders, checkpoints, objects, areas, cameras and respawn points, shown and changed as tables
//! in one text: a `[section]` line, the column names, then a row per entry.
//!
//! The file: its size, 18 sections (their places relative to the header's end) and a version; each
//! section states its letters in reverse, its number of entries and one more number, then holds the
//! entries. All little-endian. What follows from other parts is not shown but worked out: where a
//! group's points start, which checkpoints are neighbours, a respawn point's own number. A file in
//! which that does not fit is not shown.

use crate::TextError;
use crate::table::cells;

pub mod edit;

const WHAT: &str = "course layout";
const MAGIC: &[u8; 4] = b"DMDC";
const SECTIONS: usize = 18;
const HEAD: usize = 0x10 + 4 * SECTIONS;
/// No course is larger than this (the largest of the samples has 107 KB).
const MAX: usize = 4 << 20;

fn bad(why: impl Into<String>) -> TextError {
    TextError::format(WHAT, why)
}

/// What a field of an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Float,
    U32,
    U16,
    I16,
    U8,
    I8,
    /// A byte that names an entry of another section, 0xFF for none, which shows as -1.
    Entry,
    /// The entries of up to this many others, i8 or i16, -1 after the last.
    List8(usize),
    List16(usize),
    /// How many points a group has, after where they start; both of this many bytes. Only the
    /// number shows.
    Run(usize),
    /// The two neighbours of a checkpoint in its group; not shown.
    Neighbours,
    /// The entry's own number, u16; not shown.
    Own,
    /// Bytes that are all alike in every file; not shown.
    Fixed(u8, usize),
}

use Field::*;

impl Field {
    fn size(self) -> usize {
        match self {
            Float | U32 => 4,
            U16 | I16 | Own | Neighbours => 2,
            U8 | I8 | Entry => 1,
            List8(n) => n,
            List16(n) => 2 * n,
            Run(n) => 2 * n,
            Fixed(_, n) => n,
        }
    }

    fn shown(self) -> bool {
        !matches!(self, Neighbours | Own | Fixed(..))
    }
}

/// A section as the file and the text have it.
struct Section {
    /// The letters in the file.
    tag: &'static [u8; 4],
    title: &'static str,
    fields: &'static [(&'static str, Field)],
}

const fn section(
    tag: &'static [u8; 4],
    title: &'static str,
    fields: &'static [(&'static str, Field)],
) -> Section {
    Section { tag, title, fields }
}

/// The routes have their points between them; the text lists these in a section of their own.
const ROUTE: [(&str, Field); 3] = [("points", U16), ("value 2", U8), ("smooth", U8)];
const ROUTE_POINT: Section = section(
    b"ITOP",
    "route points",
    &[
        ("x", Float),
        ("y", Float),
        ("z", Float),
        ("setting", U16),
        ("value E", U16),
    ],
);
const OBJECTS: usize = 7;
const ROUTES: usize = 8;

/// The sections in the file's order. What the numbered values do is not known.
const LAYOUT: [Section; SECTIONS] = [
    section(
        b"TPTK",
        "start positions",
        &[
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("rotation x", Float),
            ("rotation y", Float),
            ("rotation z", Float),
            ("player", U32),
        ],
    ),
    section(
        b"TPNE",
        "driver points",
        &[
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("width", Float),
            ("value 10", U16),
            ("value 12", U8),
            ("value 13", U8),
            ("value 14", I16),
            ("value 16", I16),
        ],
    ),
    section(
        b"HPNE",
        "driver groups",
        &[
            ("points", Run(2)),
            ("previous", List16(16)),
            ("next", List16(16)),
            ("value 44", U16),
            ("value 46", U16),
        ],
    ),
    section(
        b"TPTI",
        "item points",
        &[
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("width", Float),
            ("value 10", U16),
            ("value 12", U16),
        ],
    ),
    section(
        b"HPTI",
        "item groups",
        &[
            ("points", Run(2)),
            ("previous", List16(6)),
            ("next", List16(6)),
        ],
    ),
    section(
        b"TPKC",
        "checkpoints",
        &[
            ("left x", Float),
            ("left z", Float),
            ("right x", Float),
            ("right z", Float),
            ("respawn point", U8),
            ("key", Entry),
            ("", Neighbours),
            ("clip group", Entry),
            ("value 15", Entry),
            ("", Fixed(0, 2)),
        ],
    ),
    section(
        b"HPKC",
        "checkpoint groups",
        &[
            ("points", Run(1)),
            ("previous", List8(6)),
            ("next", List8(6)),
            ("", Fixed(0, 2)),
        ],
    ),
    section(
        b"JBOG",
        "objects",
        &[
            ("object", U16),
            ("object row", U16),
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("rotation x", Float),
            ("rotation y", Float),
            ("rotation z", Float),
            ("scale x", Float),
            ("scale y", Float),
            ("scale z", Float),
            ("route", I16),
            ("setting 1", U16),
            ("setting 2", U16),
            ("setting 3", U16),
            ("setting 4", U16),
            ("setting 5", U16),
            ("setting 6", U16),
            ("setting 7", U16),
            ("setting 8", U16),
            ("shown for", U16),
            // the older version ends here
            ("value 3C", I16),
            ("", Fixed(0, 2)),
        ],
    ),
    section(b"ITOP", "routes", &ROUTE),
    section(
        b"AERA",
        "areas",
        &[
            ("shape", U8),
            ("type", U8),
            ("camera", I8),
            ("priority", U8),
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("rotation x", Float),
            ("rotation y", Float),
            ("rotation z", Float),
            ("scale x", Float),
            ("scale y", Float),
            ("scale z", Float),
            ("setting 1", U16),
            ("setting 2", U16),
            ("route", Entry),
            ("", Fixed(0xFF, 1)),
            ("", Fixed(0, 2)),
        ],
    ),
    section(
        b"EMAC",
        "cameras",
        &[
            ("type", U8),
            ("next camera", U8),
            ("value 2", U8),
            ("route", Entry),
            ("route speed", U16),
            ("zoom speed", U16),
            ("target speed", U16),
            ("", Fixed(0, 2)),
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("rotation x", Float),
            ("rotation y", Float),
            ("rotation z", Float),
            ("zoom from", Float),
            ("zoom to", Float),
            ("target from x", Float),
            ("target from y", Float),
            ("target from z", Float),
            ("target to x", Float),
            ("target to y", Float),
            ("target to z", Float),
            ("time", Float),
        ],
    ),
    section(
        b"TPGJ",
        "respawn points",
        &[
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("rotation x", Float),
            ("rotation y", Float),
            ("rotation z", Float),
            ("", Own),
            ("value 1A", I16),
        ],
    ),
    // no course has an entry of these
    section(b"TPNC", "", &[]),
    section(b"TPSM", "", &[]),
    section(
        b"IGTS",
        "stage settings",
        &[
            ("value 0", U8),
            ("value 1", U8),
            ("value 2", U8),
            ("value 3", U8),
            ("value 4", U8),
            ("value 5", U8),
            ("value 6", U8),
            ("value 7", U8),
            ("value 8", U8),
            ("value 9", U8),
            ("value A", U8),
            ("value B", U8),
        ],
    ),
    section(b"SROC", "", &[]),
    section(
        b"TPLG",
        "glider points",
        &[
            ("x", Float),
            ("y", Float),
            ("z", Float),
            ("width", Float),
            ("", Fixed(0, 8)),
        ],
    ),
    section(
        b"HPLG",
        "glider groups",
        &[
            ("points", Run(1)),
            ("previous", List8(6)),
            ("next", List8(6)),
            ("value E", U32),
            ("", Fixed(0, 4)),
        ],
    ),
];

/// The places in [`LAYOUT`] of the points and of the groups they are cut into.
const GROUPED: [(usize, usize); 4] = [(1, 2), (3, 4), (5, 6), (16, 17)];
const CHECKPOINTS: usize = 5;
const CHECKPOINT_GROUPS: usize = 6;
const AREAS: usize = 9;
const CAMERAS: usize = 10;
const RESPAWNS: usize = 11;

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?).into())
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    let word = u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?);
    usize::try_from(word).ok()
}

/// Whether a file of `len` bytes that starts with `head` is a course layout.
pub fn is_course(head: &[u8], len: u64) -> bool {
    head.starts_with(MAGIC)
        && u32_at(head, 4).is_some_and(|n| n as u64 == len)
        && u16_at(head, 8) == Some(SECTIONS)
        && u16_at(head, 10) == Some(HEAD)
}

/// A value of an entry.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Whole(i64),
    Float(f32),
    List(Vec<i16>),
}

impl Value {
    fn text(&self) -> String {
        match self {
            Value::Whole(v) => v.to_string(),
            Value::Float(v) => v.to_string(),
            Value::List(v) => {
                let v: Vec<String> = v.iter().map(i16::to_string).collect();
                v.join(" ")
            }
        }
    }
}

type Row = Vec<Value>;

/// A course: the shown values of each entry, by section; the points of the routes.
#[derive(Debug, Clone, PartialEq)]
struct Course {
    version: u32,
    /// Each section's other number, as the file has it (the routes' counts their points).
    extra: [u16; SECTIONS],
    rows: [Vec<Row>; SECTIONS],
    route_points: Vec<Row>,
}

/// The fields of a section in a file of `version`: the objects of older ones are 4 bytes shorter.
fn fields(section: usize, version: u32) -> &'static [(&'static str, Field)] {
    let all = LAYOUT[section].fields;
    if section == OBJECTS && version < 3100 {
        &all[..all.len() - 2]
    } else {
        all
    }
}

fn entry_size(fields: &[(&str, Field)]) -> usize {
    fields.iter().map(|f| f.1.size()).sum()
}

/// Reads an entry. `own` is its number, `start` where a group's points have to start and
/// `neighbours` a checkpoint's.
fn entry(
    b: &[u8],
    fields: &[(&str, Field)],
    own: usize,
    start: &mut usize,
    neighbours: [u8; 2],
) -> Result<Row, String> {
    let mut at = 0;
    let mut row = Vec::new();
    for (name, field) in fields {
        let raw = b.get(at..at + field.size()).ok_or("an entry is cut off")?;
        at += raw.len();
        let short = |i: usize| i16::from_le_bytes([raw[2 * i], raw[2 * i + 1]]);
        let word = || u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let list = |v: Vec<i16>| {
            let used = v.iter().rposition(|&n| n != -1).map_or(0, |i| i + 1);
            if v[..used].iter().any(|&n| n < -1) {
                return Err(format!("{name} names no entry"));
            }
            Ok(Value::List(v[..used].to_vec()))
        };
        row.push(match *field {
            Float => {
                let v = f32::from_bits(word());
                if !v.is_finite() {
                    return Err(format!("{name} is no number"));
                }
                Value::Float(v)
            }
            U32 => Value::Whole(word().into()),
            U16 => Value::Whole((short(0) as u16).into()),
            I16 => Value::Whole(short(0).into()),
            U8 => Value::Whole(raw[0].into()),
            I8 => Value::Whole((raw[0] as i8).into()),
            Entry => Value::Whole(if raw[0] == 0xFF { -1 } else { raw[0].into() }),
            List8(_) => list(raw.iter().map(|&c| (c as i8).into()).collect())?,
            List16(n) => list((0..n).map(short).collect())?,
            Run(n) => {
                let (from, points) = match n {
                    1 => (raw[0].into(), raw[1].into()),
                    _ => (short(0) as u16 as usize, short(1) as u16 as usize),
                };
                if from != *start {
                    return Err("the groups do not follow each other".into());
                }
                *start += points;
                Value::Whole(points as i64)
            }
            Neighbours if raw != neighbours => {
                return Err("its neighbours are not the next to it".into());
            }
            Own if usize::from(short(0) as u16) != own => {
                return Err("it has another number".into());
            }
            Fixed(v, _) if raw.iter().any(|&c| c != v) => {
                return Err("a value that is not known".into());
            }
            Neighbours | Own | Fixed(..) => continue,
        });
    }
    Ok(row)
}

/// The number a row's field `at` (among the shown ones) holds.
fn whole(row: &Row, at: usize) -> i64 {
    match row.get(at) {
        Some(Value::Whole(v)) => *v,
        _ => 0,
    }
}

/// The neighbours of every checkpoint, from the points of the groups.
fn neighbours(groups: &[Row]) -> Vec<[u8; 2]> {
    let mut out = Vec::new();
    for g in groups {
        let (first, n) = (out.len(), whole(g, 0).max(0) as usize);
        for i in first..first + n {
            let back = if i > first { (i - 1) as u8 } else { 0xFF };
            let on = if i + 1 < first + n {
                (i + 1) as u8
            } else {
                0xFF
            };
            out.push([back, on]);
        }
    }
    out
}

fn read(b: &[u8]) -> Result<Course, TextError> {
    if !is_course(b, b.len() as u64) || b.len() > MAX {
        return Err(bad("no course layout"));
    }
    let cut = || bad("a section is cut off");
    let place = |i: usize| -> Option<usize> {
        if i == SECTIONS {
            return Some(b.len());
        }
        HEAD.checked_add(u32_at(b, 0x10 + 4 * i)?)
    };
    let version = u32_at(b, 0xC).ok_or_else(cut)? as u32;
    let mut course = Course {
        version,
        extra: [0; SECTIONS],
        rows: Default::default(),
        route_points: Vec::new(),
    };
    let mut bodies = [(0usize, &b[..0]); SECTIONS];
    for (i, s) in LAYOUT.iter().enumerate() {
        let (from, to) = (place(i).ok_or_else(cut)?, place(i + 1).ok_or_else(cut)?);
        let all = b.get(from..to).filter(|s| s.len() >= 8).ok_or_else(cut)?;
        if i == 0 && from != HEAD || &all[..4] != s.tag {
            return Err(bad(format!("section {} is another one", i + 1)));
        }
        let count = u16_at(all, 4).ok_or_else(cut)?;
        course.extra[i] = u16_at(all, 6).ok_or_else(cut)? as u16;
        bodies[i] = (count, &all[8..]);
        let size = entry_size(fields(i, version));
        // a section no course uses has no known entries
        if i != ROUTES && (all.len() - 8 != count * size || size == 0 && count > 0) {
            return Err(bad(format!(
                "section {} holds {count} entries in {} bytes",
                i + 1,
                all.len() - 8
            )));
        }
    }
    // the groups first: a checkpoint's neighbours come from them
    let mut order: Vec<usize> = (0..SECTIONS).filter(|&i| i != CHECKPOINTS).collect();
    order.push(CHECKPOINTS);
    let mut near = Vec::new();
    for i in order {
        let (count, body) = bodies[i];
        if i == ROUTES {
            read_routes(&mut course, count, body)?;
            continue;
        }
        let fields = fields(i, version);
        let mut start = 0;
        for (n, raw) in body
            .chunks_exact(entry_size(fields).max(1))
            .take(count)
            .enumerate()
        {
            let around = near.get(n).copied().unwrap_or([0xFF; 2]);
            let row = entry(raw, fields, n, &mut start, around)
                .map_err(|why| bad(format!("{}, entry {n}: {why}", LAYOUT[i].title)))?;
            course.rows[i].push(row);
        }
        if i == CHECKPOINT_GROUPS {
            near = neighbours(&course.rows[i]);
        }
    }
    runs(&course)?;
    Ok(course)
}

fn read_routes(course: &mut Course, count: usize, body: &[u8]) -> Result<(), TextError> {
    let what = |n: usize, why: String| bad(format!("routes, entry {n}: {why}"));
    let (size, point) = (entry_size(&ROUTE), entry_size(ROUTE_POINT.fields));
    let mut at = 0;
    for n in 0..count {
        let raw = body.get(at..).unwrap_or_default();
        let row = entry(raw, &ROUTE, n, &mut 0, [0; 2]).map_err(|why| what(n, why))?;
        at += size;
        for _ in 0..whole(&row, 0) {
            let raw = body.get(at..).unwrap_or_default();
            let row = entry(raw, ROUTE_POINT.fields, 0, &mut 0, [0; 2]);
            course.route_points.push(row.map_err(|why| what(n, why))?);
            at += point;
        }
        course.rows[ROUTES].push(row);
    }
    if at != body.len() || course.route_points.len() != usize::from(course.extra[ROUTES]) {
        return Err(bad("the routes do not fill their section"));
    }
    Ok(())
}

/// Whether the groups and the routes count the points there are.
fn runs(course: &Course) -> Result<(), TextError> {
    let count = |rows: &[Row]| rows.iter().map(|r| whole(r, 0)).sum::<i64>();
    let check = |groups: usize, points: usize, title: &str| {
        let counted = count(&course.rows[groups]);
        if counted == points as i64 {
            return Ok(());
        }
        Err(bad(format!(
            "[{}] count {counted} points in all, but there are {points} [{title}]",
            LAYOUT[groups].title
        )))
    };
    for (points, groups) in GROUPED {
        check(groups, course.rows[points].len(), LAYOUT[points].title)?;
    }
    check(ROUTES, course.route_points.len(), ROUTE_POINT.title)
}

/// The first link that leads to no entry: the game would look past the end of a list.
fn dangling(course: &Course) -> Option<String> {
    // the section, its column, where that leads, and the numbers that stand for none
    let links: [(usize, usize, usize, &[i64]); 6] = [
        (CHECKPOINTS, 4, RESPAWNS, &[]),
        (OBJECTS, 11, ROUTES, &[-1]),
        (AREAS, 2, CAMERAS, &[-1]),
        (AREAS, 15, ROUTES, &[-1]),
        (CAMERAS, 1, CAMERAS, &[254, 255]),
        (CAMERAS, 3, ROUTES, &[-1]),
    ];
    for (section, column, to, none) in links {
        let there = course.rows[to].len() as i64;
        for (n, row) in course.rows[section].iter().enumerate() {
            let v = whole(row, column);
            if !((0..there).contains(&v) || none.contains(&v)) {
                let (title, name) = (
                    LAYOUT[section].title,
                    shown(section, course.version)[column],
                );
                return Some(format!(
                    "[{title}] {n}: {name} {v}, but there are {there} [{}], counted from 0",
                    LAYOUT[to].title
                ));
            }
        }
    }
    for (_, section) in GROUPED {
        let there = course.rows[section].len() as i64;
        for (n, row) in course.rows[section].iter().enumerate() {
            for v in row {
                if let Value::List(v) = v
                    && let Some(v) = v.iter().find(|&&v| i64::from(v) >= there)
                {
                    let title = LAYOUT[section].title;
                    return Some(format!("[{title}] {n} names group {v} of {there}"));
                }
            }
        }
    }
    None
}

/// The names of the shown columns of a section.
fn shown(section: usize, version: u32) -> Vec<&'static str> {
    let fields = fields(section, version).iter();
    fields.filter(|f| f.1.shown()).map(|f| f.0).collect()
}

/// The sections of the text: their titles and columns, and where their rows are (None: the points
/// of the routes).
fn tables(version: u32) -> Vec<(&'static str, Vec<&'static str>, Option<usize>)> {
    let mut out = Vec::new();
    for (i, s) in LAYOUT.iter().enumerate() {
        if !s.fields.is_empty() {
            out.push((s.title, shown(i, version), Some(i)));
        }
        if i == ROUTES {
            let columns = ROUTE_POINT.fields.iter().map(|f| f.0).collect();
            out.push((ROUTE_POINT.title, columns, None));
        }
    }
    out
}

/// The first column: a row's number, counted from 0. It is only for reading.
const NUMBER: &str = "no";

/// The course layout `b` as tables.
pub fn to_text(b: &[u8]) -> Result<String, TextError> {
    let course = read(b)?;
    let mut out = String::from(
        "# Rows can be changed, added and removed. The numbers in the first column are only for \
         reading.\n# Rotations are in radians; -1 stands for none (255 for a next \
         camera).\n",
    );
    for (title, columns, at) in tables(course.version) {
        let rows = at.map_or(&course.route_points, |i| &course.rows[i]);
        out.push_str(&format!("\n[{title}]\n{NUMBER},{}\n", columns.join(",")));
        for (n, row) in rows.iter().enumerate() {
            out.push_str(&n.to_string());
            for v in row {
                out.push(',');
                out.push_str(&v.text());
            }
            out.push('\n');
        }
    }
    Ok(out)
}

/// The value of a cell, or what it should be.
fn value(field: Field, text: &str) -> Result<Value, String> {
    let ranged = |low: i64, high: i64| {
        let v = text.parse::<i64>().ok();
        v.filter(|v| (low..=high).contains(v))
            .map(Value::Whole)
            .ok_or_else(|| format!("a whole number from {low} to {high}"))
    };
    match field {
        Float => (text.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .map(Value::Float)
            .ok_or_else(|| "a number (with a point, like 1.5)".into()),
        U32 => ranged(0, u32::MAX.into()),
        U16 => ranged(0, u16::MAX.into()),
        I16 => ranged(i16::MIN.into(), i16::MAX.into()),
        U8 => ranged(0, u8::MAX.into()),
        I8 => ranged(i8::MIN.into(), i8::MAX.into()),
        Entry => ranged(-1, 254),
        Run(n) => ranged(0, if n == 1 { 0xFF } else { 0xFFFF }),
        List8(n) | List16(n) => {
            let high = if matches!(field, List8(_)) {
                127
            } else {
                32767
            };
            let all: Option<Vec<i16>> = text
                .split_whitespace()
                .map(|v| v.parse().ok().filter(|v| (-1..=high).contains(v)))
                .collect();
            all.filter(|v| v.len() <= n)
                .map(Value::List)
                .ok_or_else(|| format!("up to {n} group numbers with spaces between"))
        }
        Neighbours | Own | Fixed(..) => Err("nothing".into()),
    }
}

/// The rows of the table `title` that starts at `lines` (its columns first), up to the next one.
fn rows(
    lines: &[(usize, &str)],
    title: &str,
    fields: &[(&str, Field)],
) -> Result<Vec<Row>, TextError> {
    let names: Vec<&str> = std::iter::once(NUMBER)
        .chain(fields.iter().filter(|f| f.1.shown()).map(|f| f.0))
        .collect();
    let kinds: Vec<Field> = fields.iter().map(|f| f.1).filter(|f| f.shown()).collect();
    let missing = || {
        bad(format!(
            "[{title}] has to go on with its column names: {}",
            names.join(",")
        ))
    };
    let (_, first) = lines.first().ok_or_else(missing)?;
    // as spreadsheets write it: other separators, and as many cells in every line
    let fit = |line: &str, comma: char| {
        let mut row = cells(line, comma);
        while row.len() > names.len() && row.last().is_some_and(String::is_empty) {
            row.pop();
        }
        row
    };
    let comma = [',', ';', '\t']
        .into_iter()
        .find(|&c| fit(first, c) == names)
        .ok_or_else(missing)?;
    let mut out = Vec::new();
    for (number, line) in &lines[1..] {
        let wrong = |why: String| bad(format!("line {number}, [{title}]: {why}"));
        let row = fit(line, comma);
        if row.len() != names.len() {
            let (has, wants) = (row.len(), names.len());
            return Err(wrong(format!("{has} cells, not {wants}")));
        }
        let row: Result<Row, TextError> = (kinds.iter().zip(&row[1..]).enumerate())
            .map(|(i, (&kind, text))| {
                let name = names[i + 1];
                value(kind, text).map_err(|want| wrong(format!("{name}: “{text}” is not {want}")))
            })
            .collect();
        out.push(row?);
        if out.len() > usize::from(u16::MAX) {
            return Err(wrong("more rows than the file can count".into()));
        }
    }
    Ok(out)
}

/// A [section] of a text: the number of its line, its title, and its lines with their numbers.
type Part<'a> = (usize, String, Vec<(usize, &'a str)>);

fn parse(text: &str, old: &Course) -> Result<Course, TextError> {
    let mut parts: Vec<Part> = Vec::new();
    for (i, line) in text.trim_start_matches('\u{FEFF}').lines().enumerate() {
        // tabs separate cells: an empty one at an end stays
        let line = line.trim_matches([' ', '\r']);
        // a spreadsheet fills every line up with separators
        let bare = line.trim_matches([',', ';', '\t', ' ', '"']);
        if bare.is_empty() || bare.starts_with('#') {
            continue;
        }
        if let Some(title) = bare.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            parts.push((i + 1, title.trim().to_string(), Vec::new()));
        } else if let Some(part) = parts.last_mut() {
            part.2.push((i + 1, line));
        } else {
            return Err(bad(format!(
                "line {}: a [section] has to come first",
                i + 1
            )));
        }
    }
    let mut course = Course {
        rows: Default::default(),
        route_points: Vec::new(),
        ..old.clone()
    };
    for (title, _, at) in tables(old.version) {
        let mut found = parts.iter().filter(|p| p.1 == title);
        let part = found
            .next()
            .ok_or_else(|| bad(format!("[{title}] is missing")))?;
        if let Some(again) = found.next() {
            return Err(bad(format!("line {}: [{title}] stands twice", again.0)));
        }
        let fields = at.map_or(ROUTE_POINT.fields, |i| fields(i, old.version));
        let rows = rows(&part.2, title, fields)?;
        match at {
            Some(i) => course.rows[i] = rows,
            None => course.route_points = rows,
        }
    }
    if let Some(p) = parts
        .iter()
        .find(|p| tables(old.version).iter().all(|t| t.0 != p.1))
    {
        return Err(bad(format!("line {}: there is no [{}]", p.0, p.1)));
    }
    Ok(course)
}

/// Writes an entry; see [`entry`].
fn put(
    out: &mut Vec<u8>,
    row: &Row,
    fields: &[(&str, Field)],
    own: usize,
    start: &mut usize,
    neighbours: [u8; 2],
) {
    let mut values = row.iter();
    for (_, field) in fields {
        let v = if field.shown() { values.next() } else { None };
        let n = match v {
            Some(Value::Whole(v)) => *v,
            _ => 0,
        };
        // every value was checked for its field when it was read
        match *field {
            Float => {
                let v = if let Some(Value::Float(v)) = v {
                    *v
                } else {
                    0.0
                };
                out.extend(v.to_le_bytes());
            }
            U32 => out.extend((n as u32).to_le_bytes()),
            U16 | I16 => out.extend((n as u16).to_le_bytes()),
            U8 | I8 | Entry => out.push(n as u8),
            List8(size) | List16(size) => {
                let list: &[i16] = if let Some(Value::List(v)) = v { v } else { &[] };
                for i in 0..size {
                    let v = list.get(i).copied().unwrap_or(-1);
                    match field {
                        List8(_) => out.push(v as u8),
                        _ => out.extend(v.to_le_bytes()),
                    }
                }
            }
            Run(1) => out.extend([*start as u8, n as u8]),
            Run(_) => {
                out.extend((*start as u16).to_le_bytes());
                out.extend((n as u16).to_le_bytes());
            }
            Neighbours => out.extend(neighbours),
            Own => out.extend((own as u16).to_le_bytes()),
            Fixed(v, size) => out.resize(out.len() + size, v),
        }
        if matches!(field, Run(_)) {
            *start += n as usize;
        }
    }
}

fn write(course: &Course) -> Result<Vec<u8>, TextError> {
    runs(course)?;
    // a checkpoint names others by a byte, 0xFF for none
    if course.rows[CHECKPOINTS].len() > 0xFF {
        return Err(bad("more than 255 checkpoints cannot be numbered"));
    }
    // where a group of gliders starts is a byte too
    if course.rows[16].len() > 0xFF {
        return Err(bad("more than 255 glider points cannot be numbered"));
    }
    let mut out = MAGIC.to_vec();
    out.resize(HEAD, 0);
    out[8..10].copy_from_slice(&(SECTIONS as u16).to_le_bytes());
    out[10..12].copy_from_slice(&(HEAD as u16).to_le_bytes());
    out[12..16].copy_from_slice(&course.version.to_le_bytes());
    let near = neighbours(&course.rows[CHECKPOINT_GROUPS]);
    for (i, s) in LAYOUT.iter().enumerate() {
        let place = (out.len() - HEAD) as u32;
        out[0x10 + 4 * i..0x14 + 4 * i].copy_from_slice(&place.to_le_bytes());
        out.extend(s.tag);
        out.extend((course.rows[i].len() as u16).to_le_bytes());
        let extra = match i {
            ROUTES => course.route_points.len() as u16,
            _ => course.extra[i],
        };
        out.extend(extra.to_le_bytes());
        let fields = fields(i, course.version);
        let (mut start, mut points) = (0, course.route_points.iter());
        for (n, row) in course.rows[i].iter().enumerate() {
            let around = match i {
                CHECKPOINTS => near.get(n).copied().unwrap_or([0xFF; 2]),
                _ => [0xFF; 2],
            };
            put(&mut out, row, fields, n, &mut start, around);
            if i == ROUTES {
                for point in points.by_ref().take(whole(row, 0).max(0) as usize) {
                    put(&mut out, point, ROUTE_POINT.fields, 0, &mut 0, [0; 2]);
                }
            }
        }
    }
    let size = out.len() as u32;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    if out.len() > MAX {
        return Err(bad("the course is larger than any can be"));
    }
    Ok(out)
}

/// The course layout `old` with the tables of `text` ([`to_text`]; with commas, semicolons or tabs
/// between, as spreadsheets write it).
pub fn from_text(old: &[u8], text: &str) -> Result<Vec<u8>, TextError> {
    let before = read(old)?;
    if write(&before)? != old {
        return Err(bad("this file would not come back as it is"));
    }
    let course = parse(text, &before)?;
    if dangling(&before).is_none()
        && let Some(why) = dangling(&course)
    {
        return Err(bad(why));
    }
    write(&course)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::course_bytes;

    #[test]
    fn a_course_shows_as_tables_and_goes_back_byte_for_byte() {
        for version in [3000, 3100] {
            let b = course_bytes(version);
            assert!(is_course(&b[..0x40], b.len() as u64));
            let text = to_text(&b).unwrap();
            assert_eq!(from_text(&b, &text).unwrap(), b);
            assert!(text.contains(
                "\n[driver groups]\nno,points,previous,next,value 44,value 46\n0,2,0,0,0,0\n"
            ));
            assert!(text.contains(
                "\n[route points]\nno,x,y,z,setting,value E\n0,1,2,3,7,0\n1,1,2,3,8,0\n"
            ));
            assert!(text.contains("\n[checkpoint groups]\nno,points,previous,next\n0,2,1,1\n"));
            assert_eq!(text.contains("value 3C"), version == 3100);
        }
    }

    #[test]
    fn rows_can_be_added_and_removed() {
        let b = course_bytes(3100);
        let text = to_text(&b).unwrap();
        // one more object, a checkpoint less, one more point on the route
        let last = text.split("\n[routes]").next().unwrap().lines();
        let object = last.rev().find(|l| l.starts_with("1,")).unwrap();
        let more = text
            .replace(object, &format!("{object}\n9,{}", &object[2..]))
            .replace(
                "\n[route points]\nno,x,y,z,setting,value E",
                "$&\n5,-1,0.5,1e3,1,0",
            )
            .replace("$&", "\n[route points]\nno,x,y,z,setting,value E")
            .replace(
                "[routes]\nno,points,value 2,smooth\n0,2",
                "[routes]\nno,points,value 2,smooth\n0,3",
            );
        let new = from_text(&b, &more).unwrap();
        assert_eq!(new.len(), b.len() + 64 + 16);
        let shown = to_text(&new).unwrap();
        assert!(
            shown.contains("\n0,-1,0.5,1000,1,0\n1,1,2,3,7,0\n"),
            "{shown}"
        );
        assert_eq!(from_text(&new, &text).unwrap(), b);

        // the neighbours follow the groups
        let split = text.replace(
            "previous,next\n0,2,1,1\n1,1,0,0\n",
            "previous,next\n0,1,1,1\n1,2,0,0\n",
        );
        assert_ne!(split, text);
        let new = from_text(&b, &split).unwrap();
        assert_eq!(new.len(), b.len());
        assert_eq!(to_text(&new).unwrap(), split);
    }

    #[test]
    fn a_spreadsheet_may_write_it_its_way() {
        let b = course_bytes(3100);
        let text = to_text(&b).unwrap();
        // every line filled up to the widest one, other separators, CRLF
        let wide = text.lines().map(|l| l.matches(',').count()).max().unwrap();
        for comma in [";", "\t"] {
            let sheet: String = text
                .lines()
                .map(|l| {
                    let fill = comma.repeat(wide - l.matches(',').count());
                    format!("{}{fill}\r\n", l.replace(',', comma))
                })
                .collect();
            assert_eq!(from_text(&b, &format!("\u{FEFF}{sheet}")).unwrap(), b);
        }
        // an empty number, and an empty last cell: a group without a next one
        let groups = text.split("[checkpoint groups]").nth(1).unwrap();
        let row = groups.lines().nth(2).unwrap();
        let (_, cells) = row.split_once(',').unwrap();
        let (kept, _) = cells.rsplit_once(',').unwrap();
        let new = text.replace(row, &format!(",{kept},"));
        let want = from_text(&b, &new).unwrap();
        assert_ne!(want, b);
        assert_eq!(from_text(&b, &new.replace(',', "\t")).unwrap(), want);
    }

    #[test]
    fn what_the_game_could_not_follow_is_refused() {
        let b = course_bytes(3100);
        let text = to_text(&b).unwrap();
        let why = |text: &str| from_text(&b, text).unwrap_err().to_string();
        // a group that counts a point more than there are
        let more = text.replace("value 46\n0,2,", "value 46\n0,3,");
        assert!(why(&more).contains("[driver groups] count 3 points in all, but there are 2"));
        // a link to a route that is not there
        let object = text.split("[objects]").nth(1).unwrap();
        let object = object.lines().nth(2).unwrap();
        let mut cells: Vec<&str> = object.split(',').collect();
        assert_eq!(cells[12], "0");
        cells[12] = "1";
        let why_route = why(&text.replace(object, &cells.join(",")));
        assert!(
            why_route.contains("[objects] 0: route 1, but there are 1"),
            "{why_route}"
        );
        cells[12] = "-1";
        assert!(from_text(&b, &text.replace(object, &cells.join(","))).is_ok());
        cells[12] = "x";
        assert!(why(&text.replace(object, &cells.join(","))).contains("route: “x” is not"));
        // a next camera that is not there; 255 is none
        let camera = text.split("[cameras]").nth(1).unwrap();
        let camera = camera.lines().nth(2).unwrap();
        let mut cells: Vec<&str> = camera.split(',').collect();
        cells[2] = "1";
        let why_next = why(&text.replace(camera, &cells.join(",")));
        assert!(
            why_next.contains("[cameras] 0: next camera 1, but there are 1"),
            "{why_next}"
        );
        cells[2] = "255";
        assert!(from_text(&b, &text.replace(camera, &cells.join(","))).is_ok());
        // a group that leads nowhere
        let lost = text.replace("previous,next\n0,2,1,1\n", "previous,next\n0,2,1,2\n");
        assert!(why(&lost).contains("names group 2 of 2"));
        assert!(why(&text.replace("[areas]", "[places]")).contains("[areas] is missing"));
        assert!(why(&format!("{text}\n[areas]\n")).contains("stands twice"));
        assert!(why(&format!("{text}\n[more]\n")).contains("there is no [more]"));
        assert!(why(&format!("1,2\n{text}")).contains("has to come first"));
        assert!(why(&text.replace("no,x,y,z,width,value 10", "no,x")).contains("column names"));
        assert!(why("").contains("is missing"));
    }

    #[test]
    fn a_damaged_course_is_refused() {
        let b = course_bytes(3100);
        for cut in 0..b.len() {
            assert!(to_text(&b[..cut]).is_err());
            let mut c = b[..cut].to_vec();
            if cut >= 8 {
                c[4..8].copy_from_slice(&(cut as u32).to_le_bytes());
            }
            assert!(to_text(&c).is_err(), "{cut}");
        }
        for at in 0..b.len() {
            for v in [0xFF, 0x7F, b[at] ^ 1] {
                let mut c = b.clone();
                c[at] = v;
                // what still shows comes back as it is
                if let Ok(text) = to_text(&c) {
                    assert_eq!(from_text(&c, &text).unwrap(), c, "{at:#x}: {v:#x}");
                }
            }
        }
    }
}
