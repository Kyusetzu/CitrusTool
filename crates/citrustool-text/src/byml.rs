//! BYML, version 1: a tree of named parameters, as Super Mario 3D Land and Super Mario Maker keep
//! stages, objects and settings. It is shown and edited as plain YAML: lists, maps, `null`,
//! `true`, numbers (one with a point is a float) and text. What a file refers to from several
//! places is written once, marked `&1`, and named `*1` after that. A file is always rebuilt whole;
//! an unchanged tree gives the bytes it came from.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

use crate::TextError;

const WHAT: &str = "BYML";
/// How deep the groups lie in one another at most (the games' go to 88).
const MAX_DEPTH: usize = 160;
/// The most bytes of texts and names a file may unpack to: any number of values can name one
/// text. The largest file of the games is 235 KB.
const MAX_TEXT: usize = 64 << 20;
/// How often lists are looked at to find the names they go by.
const MAX_STEPS: usize = 1 << 22;
const HEADER: usize = 0x10;

const TEXT: u8 = 0xA0;
const LIST: u8 = 0xC0;
const MAP: u8 = 0xC1;
const TABLE: u8 = 0xC2;
const BOOL: u8 = 0xD0;
const INT: u8 = 0xD1;
const FLOAT: u8 = 0xD2;
const NULL: u8 = 0xFF;

fn bad(why: impl Into<String>) -> TextError {
    TextError::format(WHAT, why)
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Null,
    Bool(bool),
    Int(i32),
    Float(f32),
    Text(String),
    /// A group, by its place in [`Tree::groups`].
    Group(usize),
}

#[derive(Debug, Clone, PartialEq)]
enum Group {
    List(Vec<Value>),
    /// The plain values by name, then the groups in the order the file holds them.
    Map(Vec<(String, Value)>),
}

impl Group {
    fn values(&self) -> Box<dyn Iterator<Item = &Value> + '_> {
        match self {
            Group::List(l) => Box::new(l.iter()),
            Group::Map(m) => Box::new(m.iter().map(|(_, v)| v)),
        }
    }
    /// The groups in it, in the order they are written.
    fn inner(&self) -> impl Iterator<Item = usize> + '_ {
        self.values().filter_map(|v| match v {
            Value::Group(g) => Some(*g),
            _ => None,
        })
    }
    fn len(&self) -> usize {
        match self {
            Group::List(l) => l.len(),
            Group::Map(m) => m.len(),
        }
    }
    /// Its bytes in the file.
    fn size(&self) -> usize {
        match self {
            Group::List(l) => 4 + l.len().next_multiple_of(4) + 4 * l.len(),
            Group::Map(m) => 4 + 8 * m.len(),
        }
    }
}

/// The kinds of numbers a name has in a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Kinds {
    whole: bool,
    decimal: bool,
}

impl Kinds {
    const WHOLE: Kinds = Kinds {
        whole: true,
        decimal: false,
    };
    const DECIMAL: Kinds = Kinds {
        whole: false,
        decimal: true,
    };

    fn of<'a>(values: impl IntoIterator<Item = &'a Value>) -> Kinds {
        let mut out = Kinds::default();
        for v in values {
            out.whole |= matches!(v, Value::Int(_));
            out.decimal |= matches!(v, Value::Float(_));
        }
        out
    }

    fn add(&mut self, other: Kinds) {
        self.whole |= other.whole;
        self.decimal |= other.decimal;
    }
}

/// What a file holds: its groups, and which of them is the outermost.
#[derive(Debug, Clone, Default, PartialEq)]
struct Tree {
    groups: Vec<Group>,
    root: Option<usize>,
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    let word = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(word.try_into().ok()?) as usize)
}

/// Whether a file of `len` bytes that starts with `head` is a BYML this reads.
pub fn is_byml(head: &[u8], len: u64) -> bool {
    let places = [4, 8, 12].map(|at| u32_at(head, at));
    let [Some(keys), Some(texts), Some(root)] = places else {
        return false;
    };
    head.starts_with(b"YB\x01\x00")
        && (keys == 0 || keys == HEADER)
        && [texts, root]
            .iter()
            .all(|&p| p % 4 == 0 && (p == 0 || p >= HEADER) && p as u64 <= len)
        && len >= HEADER as u64
}

/// `raw` as text; only what gives the same bytes again.
fn decoded(raw: &[u8]) -> Result<String, TextError> {
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(raw)
        .map(std::borrow::Cow::into_owned)
        .filter(|t| encoded(t).is_ok_and(|b| b == raw))
        .ok_or_else(|| bad("a text that is not Shift_JIS"))
}

fn encoded(text: &str) -> Result<Vec<u8>, TextError> {
    if text.contains('\0') {
        return Err(bad("a text with a zero in it"));
    }
    crate::plain::encode(text, crate::plain::Encoding::ShiftJis)
}

/// The texts of the table at `at` (0: there is none).
fn table(b: &[u8], at: usize) -> Result<Vec<String>, TextError> {
    if at == 0 {
        return Ok(Vec::new());
    }
    let head = u32_at(b, at).ok_or_else(|| bad("a table past the end"))?;
    if head & 0xFF != usize::from(TABLE) {
        return Err(bad("a table of texts of another kind"));
    }
    let count = head >> 8;
    if count > b.len() / 4 {
        return Err(bad("a table of texts longer than the file"));
    }
    (0..count)
        .map(|i| {
            let place = |i: usize| u32_at(b, at + 4 + 4 * i).and_then(|o| at.checked_add(o));
            place(i)
                .zip(place(i + 1))
                .and_then(|(from, to)| b.get(from..to)?.strip_suffix(&[0]))
                .ok_or_else(|| bad("a text past the end"))
                .and_then(decoded)
        })
        .collect()
}

struct Reader<'a> {
    b: &'a [u8],
    keys: Vec<String>,
    texts: Vec<String>,
    groups: Vec<Group>,
    /// The groups read so far by where they lie; `None` while one is being read.
    seen: HashMap<usize, Option<usize>>,
    /// The values the file has room for.
    room: usize,
    /// The bytes of texts and names it may still hand out.
    text: usize,
}

impl Reader<'_> {
    /// The entry `i` of a table of texts.
    fn text(&mut self, names: bool, i: usize) -> Result<String, TextError> {
        let table = if names { &self.keys } else { &self.texts };
        let lacks = || {
            bad(if names {
                "a name the table lacks"
            } else {
                "a text the table lacks"
            })
        };
        let text = table.get(i).ok_or_else(lacks)?;
        self.text = (self.text.checked_sub(text.len()))
            .ok_or_else(|| bad("its texts unpack to too much"))?;
        Ok(text.clone())
    }

    fn value(&mut self, kind: u8, word: usize, depth: usize) -> Result<Value, TextError> {
        Ok(match kind {
            TEXT => Value::Text(self.text(false, word)?),
            LIST | MAP => Value::Group(self.group(word, depth + 1)?),
            BOOL if word < 2 => Value::Bool(word == 1),
            INT => Value::Int(word as u32 as i32),
            FLOAT => {
                let v = f32::from_bits(word as u32);
                if !v.is_finite() {
                    return Err(bad("a number that is none"));
                }
                Value::Float(v)
            }
            NULL if word == 0 => Value::Null,
            _ => return Err(bad(format!("a value of kind {kind:#04x}"))),
        })
    }

    /// Reads the group at `at`, once however often it is referred to.
    fn group(&mut self, at: usize, depth: usize) -> Result<usize, TextError> {
        match self.seen.get(&at) {
            Some(Some(known)) => return Ok(*known),
            Some(None) => return Err(bad("a group inside itself")),
            None if depth > MAX_DEPTH => return Err(bad("groups too deep in one another")),
            None => {}
        }
        self.seen.insert(at, None);
        let past = || bad("a group past the end");
        let head = u32_at(self.b, at).ok_or_else(past)?;
        let count = head >> 8;
        self.room = self
            .room
            .checked_sub(count)
            .ok_or_else(|| bad("more values than the file has room for"))?;
        let group = match (head & 0xFF) as u8 {
            LIST => {
                let kinds = self
                    .b
                    .get(at + 4..at + 4 + count)
                    .ok_or_else(past)?
                    .to_vec();
                let words = at + 4 + count.next_multiple_of(4);
                let mut list = Vec::with_capacity(count);
                for (i, kind) in kinds.into_iter().enumerate() {
                    let word = u32_at(self.b, words + 4 * i).ok_or_else(past)?;
                    list.push(self.value(kind, word, depth)?);
                }
                Group::List(list)
            }
            MAP => {
                let mut plain = Vec::new();
                let mut groups = Vec::new();
                let mut last = None;
                for i in 0..count {
                    let name = u32_at(self.b, at + 4 + 8 * i).ok_or_else(past)?;
                    let word = u32_at(self.b, at + 8 + 8 * i).ok_or_else(past)?;
                    let (key, kind) = (name & 0xFF_FFFF, (name >> 24) as u8);
                    if last.is_some_and(|l| l >= key) {
                        return Err(bad("the names of a map out of order"));
                    }
                    last = Some(key);
                    let key = self.text(true, key)?;
                    match self.value(kind, word, depth)? {
                        Value::Group(g) => groups.push((word, key, Value::Group(g))),
                        v => plain.push((key, v)),
                    }
                }
                // the file does not follow the names there, so its own order is kept
                groups.sort_by_key(|g| g.0);
                plain.extend(groups.into_iter().map(|(_, k, v)| (k, v)));
                Group::Map(plain)
            }
            _ => return Err(bad("a group of another kind")),
        };
        self.groups.push(group);
        self.seen.insert(at, Some(self.groups.len() - 1));
        Ok(self.groups.len() - 1)
    }
}

fn read(b: &[u8]) -> Result<Tree, TextError> {
    if !is_byml(b, b.len() as u64) {
        return Err(bad("not a BYML of version 1"));
    }
    let place = |at| u32_at(b, at).unwrap_or_default();
    let mut r = Reader {
        b,
        keys: table(b, place(4))?,
        texts: table(b, place(8))?,
        groups: Vec::new(),
        seen: HashMap::new(),
        room: b.len() / 4,
        text: MAX_TEXT,
    };
    let root = match place(12) {
        0 => None,
        at => Some(r.group(at, 0)?),
    };
    let tree = Tree {
        groups: r.groups,
        root,
    };
    // the text nests them in another order than the file is read in
    if tree.walk().1 > MAX_DEPTH {
        return Err(bad("groups too deep in one another"));
    }
    Ok(tree)
}

impl Tree {
    /// The groups in the order the file holds them: each, then all it holds.
    fn order(&self) -> Vec<usize> {
        self.walk().0
    }

    /// [`Self::order`], and how deep the groups lie in one another where they are written.
    fn walk(&self) -> (Vec<usize>, usize) {
        let mut out = Vec::new();
        let mut deepest = 0;
        let mut seen = HashSet::new();
        let mut left: Vec<(usize, usize)> = self.root.map(|g| (g, 0)).into_iter().collect();
        while let Some((g, depth)) = left.pop() {
            if seen.insert(g) {
                out.push(g);
                deepest = deepest.max(depth);
                let from = left.len();
                left.extend(self.groups[g].inner().map(|g| (g, depth + 1)));
                left[from..].reverse();
            }
        }
        (out, deepest)
    }

    /// The names each list goes by: that of its entry, or of the list around it; the outermost
    /// list goes by "".
    fn list_names(&self) -> Result<HashMap<usize, BTreeSet<&str>>, TextError> {
        let is_list = |g: &usize| matches!(self.groups[*g], Group::List(_));
        let mut left: Vec<(usize, &str)> = Vec::new();
        left.extend(self.root.filter(is_list).map(|g| (g, "")));
        for g in &self.groups {
            if let Group::Map(m) = g {
                left.extend(m.iter().filter_map(|(name, v)| match v {
                    Value::Group(g) if is_list(g) => Some((*g, name.as_str())),
                    _ => None,
                }));
            }
        }
        let mut out: HashMap<usize, BTreeSet<&str>> = HashMap::new();
        let mut steps = 0;
        while let Some((g, name)) = left.pop() {
            if out.entry(g).or_default().insert(name) {
                let from = left.len();
                left.extend(self.groups[g].inner().filter(is_list).map(|g| (g, name)));
                steps += 1 + left.len() - from;
                if steps > MAX_STEPS {
                    return Err(bad("too many names share its lists"));
                }
            }
        }
        Ok(out)
    }

    /// The kinds of the numbers each name has. A list's numbers go by the names of the list.
    fn numbers(&self) -> Result<HashMap<String, Kinds>, TextError> {
        let mut out: HashMap<String, Kinds> = HashMap::new();
        for g in &self.groups {
            if let Group::Map(m) = g {
                for (name, v) in m {
                    let kinds = Kinds::of([v]);
                    if kinds != Kinds::default() {
                        out.entry(name.clone()).or_default().add(kinds);
                    }
                }
            }
        }
        for (g, names) in self.list_names()? {
            let kinds = Kinds::of(self.groups[g].values());
            if kinds != Kinds::default() {
                for name in names {
                    out.entry(name.to_string()).or_default().add(kinds);
                }
            }
        }
        Ok(out)
    }

    /// Gives the numbers the kind their names have in `before`: `2` typed for a decimal is 2.0.
    /// A decimal for a whole number is refused, naming it, where the file shows that its names
    /// decide: it holds a decimal without a fraction. In another file it is taken, and its name
    /// is among those returned.
    fn keep_kinds(&mut self, before: &Tree) -> Result<BTreeSet<String>, TextError> {
        let kinds = before.numbers()?;
        let by_name = (before.groups.iter().flat_map(Group::values))
            .any(|v| matches!(v, Value::Float(v) if v.fract() == 0.0));
        // whether a name has decimals only, and one that has whole numbers only
        let asked = |names: &[&str]| {
            let has = |name: &&&str, kind| kinds.get(**name) == Some(&kind);
            let decimal = names.iter().any(|n| has(&n, Kinds::DECIMAL));
            let whole = names.iter().find(|n| has(n, Kinds::WHOLE));
            (decimal, whole.map(|n| n.to_string()))
        };
        let lists: Vec<(usize, (bool, Option<String>))> = (self.list_names()?.into_iter())
            .map(|(g, names)| (g, asked(&names.into_iter().collect::<Vec<_>>())))
            .collect();
        let mut turned = BTreeSet::new();
        let mut keep = |v: &mut Value, (decimal, whole): &(bool, Option<String>)| {
            match (&*v, whole) {
                (Value::Int(n), None) if *decimal => *v = Value::Float(*n as f32),
                // no whole number has a sign at 0
                (Value::Float(0.0), Some(_)) => *v = Value::Int(0),
                (Value::Float(typed), Some(name)) if by_name => {
                    let place = match name.as_str() {
                        "" => "in the outermost list",
                        name => name,
                    };
                    return Err(bad(format!(
                        "{place}: {typed:?} is a decimal, and the file has whole numbers there"
                    )));
                }
                (Value::Float(_), Some(name)) if !turned.contains(name) => {
                    turned.insert(name.clone());
                }
                _ => {}
            }
            Ok(())
        };
        for (g, kind) in &lists {
            if let Group::List(l) = &mut self.groups[*g] {
                l.iter_mut().try_for_each(|v| keep(v, kind))?;
            }
        }
        for g in &mut self.groups {
            if let Group::Map(m) = g {
                for (name, v) in m {
                    let kind = asked(&[name]);
                    keep(v, &kind)?;
                }
            }
        }
        Ok(turned)
    }

    fn write(&self) -> Result<Vec<u8>, TextError> {
        let order = self.order();
        let (mut keys, mut texts) = (BTreeSet::new(), BTreeSet::new());
        for &g in &order {
            if self.groups[g].len() > 0xFF_FFFF {
                return Err(bad("too many values in one group"));
            }
            if let Group::Map(m) = &self.groups[g] {
                for (k, _) in m {
                    keys.insert(encoded(k)?);
                }
            }
            for v in self.groups[g].values() {
                if let Value::Text(t) = v {
                    texts.insert(encoded(t)?);
                }
            }
        }
        let mut out = b"YB\x01\x00".to_vec();
        out.resize(HEADER, 0);
        let mut index = Vec::new();
        for (field, set) in [(4, &keys), (8, &texts)] {
            let places: BTreeMap<&[u8], u32> =
                (0..).zip(set).map(|(i, t)| (t.as_slice(), i)).collect();
            index.push(places);
            if set.is_empty() {
                continue;
            }
            let at = out.len() as u32;
            out[field..field + 4].copy_from_slice(&at.to_le_bytes());
            out.extend_from_slice(&((set.len() as u32) << 8 | u32::from(TABLE)).to_le_bytes());
            let mut place = 4 * (set.len() as u32 + 2);
            for len in std::iter::once(0).chain(set.iter().map(|t| t.len() as u32 + 1)) {
                place += len;
                out.extend_from_slice(&place.to_le_bytes());
            }
            for t in set {
                out.extend_from_slice(t);
                out.push(0);
            }
            out.resize(out.len().next_multiple_of(4), 0);
        }
        if let Some(_root) = self.root {
            let at = out.len() as u32;
            out[12..16].copy_from_slice(&at.to_le_bytes());
        }
        let mut at = out.len();
        let mut places = HashMap::new();
        for &g in &order {
            places.insert(g, at as u32);
            at += self.groups[g].size();
        }
        if u32::try_from(at).is_err() {
            return Err(bad("more than 4 GiB"));
        }
        let word = |v: &Value| -> Result<(u8, u32), TextError> {
            Ok(match v {
                Value::Null => (NULL, 0),
                Value::Bool(b) => (BOOL, u32::from(*b)),
                Value::Int(i) => (INT, *i as u32),
                Value::Float(f) => (FLOAT, f.to_bits()),
                Value::Text(t) => (TEXT, index[1][encoded(t)?.as_slice()]),
                Value::Group(g) => match self.groups[*g] {
                    Group::List(_) => (LIST, places[g]),
                    Group::Map(_) => (MAP, places[g]),
                },
            })
        };
        for &g in &order {
            match &self.groups[g] {
                Group::List(l) => {
                    out.extend_from_slice(&((l.len() as u32) << 8 | u32::from(LIST)).to_le_bytes());
                    let words = l.iter().map(word).collect::<Result<Vec<_>, _>>()?;
                    out.extend(words.iter().map(|w| w.0));
                    out.resize(out.len().next_multiple_of(4), 0);
                    out.extend(words.iter().flat_map(|w| w.1.to_le_bytes()));
                }
                Group::Map(m) => {
                    out.extend_from_slice(&((m.len() as u32) << 8 | u32::from(MAP)).to_le_bytes());
                    let mut rows = Vec::with_capacity(m.len());
                    for (k, v) in m {
                        let (kind, v) = word(v)?;
                        rows.push((index[0][encoded(k)?.as_slice()], kind, v));
                    }
                    rows.sort_unstable();
                    for (key, kind, v) in rows {
                        out.extend_from_slice(&(key | u32::from(kind) << 24).to_le_bytes());
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
            }
        }
        Ok(out)
    }

    fn yaml(&self) -> String {
        let mut refs = vec![0usize; self.groups.len()];
        for g in &self.groups {
            for i in g.inner() {
                refs[i] += 1;
            }
        }
        let mut out = String::new();
        if let Some(root) = self.root {
            let mut w = Writer {
                tree: self,
                refs,
                names: HashMap::new(),
                out: &mut out,
            };
            w.group(root, 0, true);
        }
        out
    }
}

/// Whether `text` can stand without quotes: a word that no reader of YAML takes for a number,
/// a truth or nothing.
fn plain_word(text: &str) -> bool {
    const TAKEN: [&str; 11] = [
        "y", "n", "yes", "no", "on", "off", "true", "false", "null", "nan", "inf",
    ];
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
        && !TAKEN.contains(&text.to_ascii_lowercase().as_str())
}

fn quoted(text: &str) -> String {
    if plain_word(text) {
        return text.to_string();
    }
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // what a reader of YAML may not take as it is
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') => {
                write!(out, "\\u{:04x}", u32::from(c)).expect("a String takes all")
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A float with a point and the fewest digits that give it again.
fn float(v: f32) -> String {
    let text = format!("{v:?}");
    match text.split_once('e') {
        None => text,
        Some((digits, power)) => {
            let point = if digits.contains('.') { "" } else { ".0" };
            let sign = if power.starts_with('-') { "" } else { "+" };
            format!("{digits}{point}e{sign}{power}")
        }
    }
}

struct Writer<'a> {
    tree: &'a Tree,
    refs: Vec<usize>,
    /// The groups written with a mark, by their numbers.
    names: HashMap<usize, usize>,
    out: &'a mut String,
}

impl Writer<'_> {
    /// What stands behind a name or a dash at `depth`, its line end included.
    fn value(&mut self, v: &Value, depth: usize, dash: bool) {
        let text = match v {
            Value::Null => "null".to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => float(*f),
            Value::Text(t) => quoted(t),
            Value::Group(g) => {
                if let Some(name) = self.names.get(g) {
                    writeln!(self.out, " *{name}").expect("a String takes all");
                    return;
                }
                let marked = self.refs[*g] > 1;
                if marked {
                    let name = self.names.len() + 1;
                    self.names.insert(*g, name);
                    write!(self.out, " &{name}").expect("a String takes all");
                }
                let empty = self.tree.groups[*g].len() == 0;
                let map = matches!(self.tree.groups[*g], Group::Map(_));
                if empty {
                    self.out.push_str(if map { " {}\n" } else { " []\n" });
                } else if dash && map && !marked {
                    // the first name stands behind the dash
                    self.out.push(' ');
                    self.group(*g, depth + 1, false);
                } else {
                    self.out.push('\n');
                    self.group(*g, depth + 1, true);
                }
                return;
            }
        };
        self.out.push(' ');
        self.out.push_str(&text);
        self.out.push('\n');
    }

    /// The lines of the group `g` at `depth`; without `first`, its first line goes on where the
    /// text ends.
    fn group(&mut self, g: usize, depth: usize, first: bool) {
        let tree = self.tree;
        let indent = "  ".repeat(depth);
        if tree.groups[g].len() == 0 {
            let empty = matches!(tree.groups[g], Group::Map(_));
            self.out.push_str(if empty { "{}\n" } else { "[]\n" });
            return;
        }
        match &tree.groups[g] {
            Group::List(l) => {
                for v in l {
                    self.out.push_str(&indent);
                    self.out.push('-');
                    self.value(v, depth, true);
                }
            }
            Group::Map(m) => {
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 || first {
                        self.out.push_str(&indent);
                    }
                    self.out.push_str(&quoted(k));
                    self.out.push(':');
                    self.value(v, depth, false);
                }
            }
        }
    }
}

/// A line of YAML: its number, how far it is indented, and what stands there.
struct Line {
    number: usize,
    indent: usize,
    text: String,
}

struct Parser {
    lines: Vec<Line>,
    at: usize,
    groups: Vec<Group>,
    names: HashMap<String, usize>,
}

/// `text` up to a comment, which starts at a `#` behind a space and outside quotes.
fn without_comment(text: &str) -> &str {
    let (mut quotes, mut escaped, mut space) = (false, false, true);
    for (i, c) in text.char_indices() {
        match c {
            '#' if space && !quotes => return text[..i].trim_end(),
            '"' if !escaped => quotes = !quotes,
            _ => {}
        }
        escaped = quotes && c == '\\' && !escaped;
        space = c == ' ';
    }
    text.trim_end()
}

/// The text in quotes at the start of `s`, and what follows it.
fn unquoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).map(|c| c.1).collect();
                    let code = (hex.len() == 4).then(|| u32::from_str_radix(&hex, 16).ok())??;
                    out.push(char::from_u32(code)?);
                }
                c @ ('"' | '\\' | '/') => out.push(c),
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

/// A plain value as typed.
fn scalar(s: &str) -> Result<Value, String> {
    let number = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c))
            && s.contains(|c: char| c.is_ascii_digit())
            && s.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
    };
    Ok(match s {
        "null" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ if s.starts_with('"') => match unquoted(s) {
            Some((text, "")) => Value::Text(text),
            _ => return Err(format!("{s} is not a text in quotes")),
        },
        _ if number(s) && !s.contains(['.', 'e', 'E']) => match s.parse() {
            // only a decimal has a sign there
            Ok(0) if s.starts_with('-') => Value::Float(-0.0),
            Ok(n) => Value::Int(n),
            Err(_) => return Err(format!("{s} is no whole number of 32 bits")),
        },
        _ if number(s) => match s.parse::<f32>() {
            Ok(v) if v.is_finite() => Value::Float(v),
            _ => return Err(format!("{s} is no number the file can hold")),
        },
        _ if plain_word(s) => Value::Text(s.to_string()),
        _ => return Err(format!("{s} needs quotes to be a text")),
    })
}

/// The name at the start of a line of a map, and what stands behind its colon.
fn name(s: &str) -> Option<(String, &str)> {
    let (name, rest) = if s.starts_with('"') {
        unquoted(s)?
    } else {
        let end = s.find(':')?;
        let name = &s[..end];
        plain_word(name).then(|| (name.to_string(), &s[end..]))?
    };
    let rest = rest.strip_prefix(':')?;
    (rest.is_empty() || rest.starts_with(' ')).then(|| (name, rest.trim_start()))
}

fn dash(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('-')?;
    (rest.is_empty() || rest.starts_with(' ')).then_some(rest)
}

impl Parser {
    fn wrong(&self, number: usize, why: impl std::fmt::Display) -> TextError {
        bad(format!("line {number}: {why}"))
    }

    /// What stands behind a name or a dash in line `number`, `indent` in: a plain value, a
    /// reference, or a group in the lines below. A list may stand as far in as its name.
    fn value(
        &mut self,
        rest: &str,
        number: usize,
        indent: usize,
        named: bool,
        depth: usize,
    ) -> Result<Value, TextError> {
        if let Some(name) = rest.strip_prefix('*') {
            return match self.names.get(name) {
                Some(g) => Ok(Value::Group(*g)),
                None => Err(self.wrong(number, format!("nothing above is marked &{name}"))),
            };
        }
        let (mark, rest) = match rest.strip_prefix('&') {
            None => (None, rest),
            Some(r) => {
                let (mark, rest) = r.split_once(' ').unwrap_or((r, ""));
                if mark.is_empty() || self.names.contains_key(mark) {
                    return Err(self.wrong(number, format!("&{mark} is empty or used twice")));
                }
                (Some(mark.to_string()), rest.trim_start())
            }
        };
        let group = match rest {
            "{}" => Group::Map(Vec::new()),
            "[]" => Group::List(Vec::new()),
            "" => {
                let below = self.lines.get(self.at).filter(|l| {
                    l.indent > indent || named && l.indent == indent && dash(&l.text).is_some()
                });
                match below.map(|l| l.indent) {
                    Some(indent) => self.group(indent, depth + 1)?,
                    None => return Err(self.wrong(number, "a value is missing (null is none)")),
                }
            }
            _ if mark.is_some() => {
                return Err(self.wrong(number, "only a list or a map can be marked with &"));
            }
            _ => return scalar(rest).map_err(|why| self.wrong(number, why)),
        };
        self.groups.push(group);
        let id = self.groups.len() - 1;
        if let Some(mark) = mark {
            self.names.insert(mark, id);
        }
        Ok(Value::Group(id))
    }

    /// The list or map whose lines stand `indent` in, from the line at hand on.
    fn group(&mut self, indent: usize, depth: usize) -> Result<Group, TextError> {
        let number = self.lines[self.at].number;
        if depth > MAX_DEPTH {
            return Err(self.wrong(number, "too deep"));
        }
        let list = dash(&self.lines[self.at].text).is_some();
        let (mut items, mut plain, mut groups) = (Vec::new(), Vec::new(), Vec::new());
        let mut names = HashSet::new();
        while let Some(line) = self.lines.get(self.at) {
            let number = line.number;
            if line.indent < indent || line.indent == indent && list != dash(&line.text).is_some() {
                break;
            }
            if line.indent > indent {
                return Err(self.wrong(number, "indented further than the lines above"));
            }
            let text = line.text.clone();
            if list {
                let rest = dash(&text).expect("asked above");
                let inner = rest.trim_start();
                if dash(inner).is_some() || name(inner).is_some() {
                    // a group that starts behind the dash
                    let at = indent + text.len() - inner.len();
                    self.lines[self.at] = Line {
                        number,
                        indent: at,
                        text: inner.to_string(),
                    };
                    let group = self.group(at, depth + 1)?;
                    self.groups.push(group);
                    items.push(Value::Group(self.groups.len() - 1));
                    continue;
                }
                self.at += 1;
                items.push(self.value(inner, number, indent, false, depth)?);
                continue;
            }
            let Some((key, rest)) = name(&text) else {
                return Err(self.wrong(number, "neither \"name: value\" nor \"- value\""));
            };
            if !names.insert(key.clone()) {
                return Err(self.wrong(number, format!("{key} is there twice")));
            }
            self.at += 1;
            match self.value(rest, number, indent, true, depth)? {
                v @ Value::Group(_) => groups.push((key, v)),
                v => plain.push((key, v)),
            }
        }
        if list {
            return Ok(Group::List(items));
        }
        plain.append(&mut groups);
        Ok(Group::Map(plain))
    }
}

fn parse(text: &str) -> Result<Tree, TextError> {
    let mut lines = Vec::new();
    let text = text.trim_start_matches('\u{FEFF}');
    for (i, line) in text.lines().enumerate() {
        let body = without_comment(line);
        let start = body.trim_start_matches(' ');
        if start.starts_with('\t') {
            return Err(bad(format!("line {}: a tab where spaces indent", i + 1)));
        }
        if !start.is_empty() && !(lines.is_empty() && start == "---") {
            lines.push(Line {
                number: i + 1,
                indent: body.len() - start.len(),
                text: start.to_string(),
            });
        }
    }
    let mut p = Parser {
        lines,
        at: 0,
        groups: Vec::new(),
        names: HashMap::new(),
    };
    let Some(first) = p.lines.first() else {
        return Ok(Tree::default());
    };
    let root = match first.text.as_str() {
        "{}" => {
            p.at = 1;
            Group::Map(Vec::new())
        }
        "[]" => {
            p.at = 1;
            Group::List(Vec::new())
        }
        _ => {
            let indent = first.indent;
            p.group(indent, 0)?
        }
    };
    if let Some(line) = p.lines.get(p.at) {
        return Err(p.wrong(line.number, "it belongs to nothing above"));
    }
    p.groups.push(root);
    Ok(Tree {
        root: Some(p.groups.len() - 1),
        groups: p.groups,
    })
}

/// The file `b` as YAML.
pub fn to_yaml(b: &[u8]) -> Result<String, TextError> {
    Ok(read(b)?.yaml())
}

/// `text` as a file in place of `old`. Refused when `old` is laid out in a way this would not
/// write again.
pub fn from_yaml(old: &[u8], text: &str) -> Result<Vec<u8>, TextError> {
    Ok(changed(old, text)?.0)
}

/// The names whose numbers `text` turns from whole ones into decimals ([`from_yaml`] takes them
/// where the file does not show that its names decide).
pub fn turned_decimal(old: &[u8], text: &str) -> Result<BTreeSet<String>, TextError> {
    Ok(changed(old, text)?.1)
}

fn changed(old: &[u8], text: &str) -> Result<(Vec<u8>, BTreeSet<String>), TextError> {
    let before = read(old)?;
    if before.write()? != old {
        return Err(TextError::Unsupported(
            "writing a BYML that is laid out in another way".into(),
        ));
    }
    let mut new = parse(text)?;
    if new.root.is_none() && before.root.is_some() {
        return Err(bad("the text is empty; the game needs its parameters"));
    }
    let turned = new.keep_kinds(&before)?;
    Ok((new.write()?, turned))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
Name: Goomba
Scale: 1.5
\"Y\": -0.0
Zero: 0
Again: &1
  - 90.0
  - -45
  - \"a b\"
Angles: *1
Objects:
  - Id: 7
    Note: \"\u{30af}\u{30ea}\u{30dc}\u{30fc} \\\"x\\\"\"
    Link: *1
  - null
  - {}
  -
    - true
    - false
";

    fn sample() -> Vec<u8> {
        parse(SAMPLE).unwrap().write().unwrap()
    }

    #[test]
    fn an_empty_text_does_not_empty_a_file() {
        let b = sample();
        for text in ["", "\n\n", "# only a note\n", "---\n"] {
            let why = from_yaml(&b, text).unwrap_err().to_string();
            assert!(why.contains("the text is empty"), "{why}");
        }
        let empty = Tree::default().write().unwrap();
        assert_eq!(from_yaml(&empty, "").unwrap(), empty);
    }

    #[test]
    fn yaml_and_bytes_give_each_other() {
        let b = sample();
        assert!(is_byml(&b[..HEADER], b.len() as u64));
        assert_eq!(to_yaml(&b).unwrap(), SAMPLE);
        assert_eq!(from_yaml(&b, SAMPLE).unwrap(), b);
        // the tables hold each text once, sorted
        assert_eq!(&b[..12], b"YB\x01\x00\x10\x00\x00\x00\x74\x00\x00\x00");
        // the marked list is held once: both references lead there
        let tree = read(&b).unwrap();
        assert_eq!(tree.order().len(), 6);
        let empty = b"YB\x01\x00\0\0\0\0\0\0\0\0\0\0\0\0";
        assert_eq!(to_yaml(empty).unwrap(), "");
        assert_eq!(from_yaml(empty, "").unwrap(), empty);
        for root in ["{}\n", "[]\n"] {
            let b = from_yaml(empty, root).unwrap();
            assert_eq!(to_yaml(&b).unwrap(), root);
        }
    }

    #[test]
    fn an_edit_as_people_type_it() {
        let b = sample();
        let typed = "---\n# a comment\nNew: [] # and one here\nScale: 2.\nList:\n- 1\n-   Name: \"a # b\"\n    Deep: 1e3\n- - 3\n  - 4\n";
        let new = from_yaml(&b, typed).unwrap();
        let shown = "Scale: 2.0\nNew: []\nList:\n  - 1\n  - Deep: 1000.0\n    Name: \"a # b\"\n  -\n    - 3\n    - 4\n";
        assert_eq!(to_yaml(&new).unwrap(), shown);
        assert_eq!(from_yaml(&b, shown).unwrap(), new);
        for (text, line, why) in [
            ("A: 1\nA: 2", 2, "there twice"),
            ("A: 1\n  B: 2", 2, "indented further"),
            ("A:\nB: 2", 1, "missing"),
            ("A: *9", 1, "marked &9"),
            ("A: &1 5", 1, "only a list or a map"),
            ("A: 99999999999", 1, "32 bits"),
            ("A: 1e99", 1, "hold"),
            ("A: two words", 1, "needs quotes"),
            ("A: Yes", 1, "needs quotes"),
            ("A: \"open", 1, "in quotes"),
            ("A: 1\n- 2", 2, "belongs to nothing"),
            ("Just text", 1, "neither"),
            ("A:\n\t- 1", 2, "tab"),
            ("A: {B: 1}", 1, "needs quotes"),
        ] {
            let err = from_yaml(&b, text).unwrap_err().to_string();
            assert!(err.contains(&format!("line {line}: ")), "{text}: {err}");
            assert!(err.contains(why), "{text}: {err}");
        }
        let err = from_yaml(&b, "A: \"\u{1F600}\"").unwrap_err().to_string();
        assert!(err.contains("Shift_JIS"), "{err}");
        let deep: String = (0..500).map(|i| format!("{}A:\n", " ".repeat(i))).collect();
        assert!(
            from_yaml(&b, &deep)
                .unwrap_err()
                .to_string()
                .contains("deep")
        );
    }

    #[test]
    fn a_number_keeps_the_kind_its_name_has() {
        let b = from_yaml(
            &sample(),
            "Scale: 1.5\nCount: 3\nMixed:\n  - 1\n  - 2.0\nAngles:\n  - 90.0\n  -\n    - 45.0\n",
        )
        .unwrap();
        let typed = "\u{FEFF}Scale: 2\nCount: 4\nMixed:\n  - 3\n  - 4.0\nAngles:\n  - 90\n  -\n    - 45\nNew: 7\n";
        let shown = "Count: 4\nNew: 7\nScale: 2.0\nMixed:\n  - 3\n  - 4.0\nAngles:\n  - 90.0\n  -\n    - 45.0\n";
        assert_eq!(to_yaml(&from_yaml(&b, typed).unwrap()).unwrap(), shown);
        let err = from_yaml(&b, "Count: 4.5\n").unwrap_err().to_string();
        assert!(err.contains("Count: 4.5 is a decimal"), "{err}");
        assert!(to_yaml(&from_yaml(&b, "Count: -0\n").unwrap()).unwrap() == "Count: 0\n");
        let zero = from_yaml(&b, "Scale: -0\nNew: -1\n").unwrap();
        assert_eq!(to_yaml(&zero).unwrap(), "New: -1\nScale: -0.0\n");
    }

    #[test]
    fn a_number_in_a_list_keeps_the_kind_of_every_name_of_the_list() {
        let written = |old: &[u8], text: &str| to_yaml(&from_yaml(old, text)?);
        // the outermost list, and one in it
        let b = from_yaml(&sample(), "- 1.0\n-\n  - 2.5\n").unwrap();
        let back = written(&b, "- 2\n-\n  - 3\n").unwrap();
        assert_eq!(back, "- 2.0\n-\n  - 3.0\n");
        let b = from_yaml(&sample(), "- 1\n-\n  Size: 2.0\n").unwrap();
        let err = written(&b, "- 1.5\n").unwrap_err().to_string();
        assert!(
            err.contains("in the outermost list: 1.5 is a decimal"),
            "{err}"
        );
        // one list under two names, then under each on its own, and the other way round
        let shared = "Again: &1\n  - 90.0\n  - 45.0\nAngles: *1\n";
        let b = from_yaml(&sample(), shared).unwrap();
        for name in ["Again", "Angles"] {
            let back = written(&b, &format!("{name}:\n  - 91\n")).unwrap();
            assert_eq!(back, format!("{name}:\n  - 91.0\n"));
        }
        let b = from_yaml(&sample(), "M:\n  - 90.0\n").unwrap();
        for text in ["M: &1\n  - 90\nQ: *1\n", "B: &1\n  - 90\nM: *1\n"] {
            assert_eq!(written(&b, text).unwrap(), text.replace("90", "90.0"));
        }
    }

    #[test]
    fn a_file_that_writes_whole_numbers_as_such_takes_decimals() {
        // no decimal without a fraction: 2 may stand where its neighbour has 2.5
        let b = from_yaml(&sample(), "H: 1.5\nV: 10\n").unwrap();
        let text = "H: 1.5\nV: 10.5\n";
        assert_eq!(to_yaml(&from_yaml(&b, text).unwrap()).unwrap(), text);
        let turned = |text| turned_decimal(&b, text).unwrap();
        assert_eq!(turned(text), BTreeSet::from(["V".to_string()]));
        assert!(turned("H: 2.5\nV: 11\n").is_empty());
    }

    #[test]
    fn lists_shared_by_very_many_names_are_refused() {
        // 3,000 names of one list that holds 3,000 lists
        let mut text = String::from("\"0000\": &1\n");
        (0..3000).for_each(|_| text += "  -\n    - 1\n");
        (1..3000).for_each(|n| text += &format!("\"{n:04}\": *1\n"));
        let err = from_yaml(&sample(), &text).unwrap_err().to_string();
        assert!(err.contains("too many names"), "{err}");
    }

    /// A file with the names 000, 001 and so on, `text` unless it is empty, and `groups` behind
    /// them, given where they start.
    fn laid_out(names: usize, text: &[u8], groups: impl Fn(u32) -> Vec<u32>) -> Vec<u8> {
        let mut out = b"YB\x01\x00".to_vec();
        out.resize(HEADER, 0);
        let names = (0..names).map(|n| format!("{n:03}\0").into_bytes());
        for (field, entries) in [(4, names.collect()), (8, vec![[text, &[0]].concat()])] {
            if entries.concat().len() < 2 {
                continue;
            }
            let at = out.len() as u32;
            out[field..field + 4].copy_from_slice(&at.to_le_bytes());
            out.extend((u32::from(TABLE) | (entries.len() as u32) << 8).to_le_bytes());
            let mut from = 4 + 4 * (entries.len() + 1);
            for len in entries.iter().map(Vec::len).chain([0]) {
                out.extend((from as u32).to_le_bytes());
                from += len;
            }
            out.extend(entries.concat());
            out.resize(out.len().next_multiple_of(4), 0);
        }
        let root = out.len() as u32;
        out[12..16].copy_from_slice(&root.to_le_bytes());
        out.extend(groups(root).into_iter().flat_map(u32::to_le_bytes));
        out
    }

    #[test]
    fn groups_that_only_the_text_nests_too_deep_are_refused() {
        // the root names every group, the innermost first: reading never goes deep, writing does
        let nested = |n: u32| {
            laid_out(n as usize, b"", |root| {
                let place = |i: u32| root + 4 + 8 * n + 12 * i;
                let map = u32::from(MAP) << 24;
                let mut words = vec![u32::from(MAP) | n << 8];
                words.extend((0..n).flat_map(|j| [j | map, place(n - 1 - j)]));
                for i in 0..n - 1 {
                    words.extend([u32::from(MAP) | 1 << 8, map, place(i + 1)]);
                }
                words.push(u32::from(MAP));
                words
            })
        };
        let b = nested(MAX_DEPTH as u32);
        let text = to_yaml(&b).unwrap();
        assert_eq!(from_yaml(&b, &text).unwrap(), b);
        for n in [MAX_DEPTH as u32 + 1, 999] {
            let err = to_yaml(&nested(n)).unwrap_err().to_string();
            assert!(err.contains("too deep"), "{err}");
        }
    }

    #[test]
    fn one_long_text_named_by_many_values_does_not_fill_the_memory() {
        let named = |n: u32| {
            laid_out(0, &vec![b'a'; 1 << 20], |_| {
                let mut words = vec![u32::from(LIST) | n << 8];
                words.resize(1 + n as usize / 4, u32::from_le_bytes([TEXT; 4]));
                words.resize(words.len() + n as usize, 0);
                words
            })
        };
        assert!(to_yaml(&named(8)).unwrap().len() > 8 << 20);
        let err = to_yaml(&named(80)).unwrap_err().to_string();
        assert!(err.contains("too much"), "{err}");
    }

    #[test]
    fn floats_come_back_to_the_bit() {
        for bits in (0..=u32::MAX).step_by(65_537 * 7) {
            let v = f32::from_bits(bits);
            if v.is_finite() {
                let text = float(v);
                assert!(text.contains('.'), "{text}");
                let Ok(Value::Float(back)) = scalar(&text) else {
                    panic!("{text}")
                };
                assert_eq!(back.to_bits(), bits, "{text}");
            }
        }
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let b = sample();
        for cut in 0..b.len() {
            let _ = to_yaml(&b[..cut]);
        }
        for at in 0..b.len() {
            for v in [0, 1, 0x10, 0x7F, 0x80, LIST, MAP, TABLE, 0xFF] {
                let mut m = b.clone();
                m[at] = v;
                if let Ok(text) = to_yaml(&m) {
                    // what reads is written again or refused, never lost
                    if let Ok(back) = from_yaml(&m, &text) {
                        assert_eq!(back, m);
                    }
                }
            }
        }
        // a group that holds itself
        let mut own = b"YB\x01\x00\0\0\0\0\0\0\0\0\x10\0\0\0".to_vec();
        own.extend_from_slice(&[LIST, 1, 0, 0, LIST, 0, 0, 0, 0x10, 0, 0, 0]);
        let err = to_yaml(&own).unwrap_err().to_string();
        assert!(err.contains("inside itself"), "{err}");
    }
}
