//! Names for the members of SARCs that keep only a hash of each name (Mario Kart 7, part of
//! Pokémon Rumble World), found in the project itself: its code, its layouts, its file names.
//! Nothing is shipped and nothing is written back: a name only shows what a hash stands for, the
//! address stays `#` and the hash.
//!
//! The games build the names they look up from parts (a layout, `_`, an animation tag, `.bclan`),
//! so the parts are put together as they do and each result is hashed. A name counts only when a
//! nameless member has its hash and holds what its extension says; a hash two such names share in
//! one step is left unnamed. With some million candidates and a 32-bit hash a very few names may
//! still be there by chance, which is why they are shown beside the hash and never used to choose
//! between members.
//!
//! The names found are cached at [`CACHE`] until a file of the project changes.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use citrus_core::output::Cancel;
use citrustool_archive::container::{self, Stated, Unpacked};
use citrustool_archive::sarc::{self, MULTIPLIER};
use citrustool_archive::wrap;

use super::farc_names::{Listed, decode_list, encode_list, file_list, key_of, read_cache_at};

/// Where in a project the names are cached.
pub const CACHE: &str = ".citrus/sarc-names.bin";
/// The cache's magic, and its version: one more whenever other names may be found.
const MAGIC: &[u8; 4] = b"CTSN";
const VERSION: u32 = 1;
/// The largest file or member looked into, packed or not.
const MAX_FILE: u64 = 64 << 20;
/// The most bytes looked into for one file, its members counted as often as its tables name them:
/// a table may name the same bytes for each of thousands of members, and SARCs in them again.
const MAX_LOOKED: u64 = 256 << 20;
/// How deep SARCs inside SARCs are looked into.
const MAX_DEPTH: usize = 3;
/// The most strings kept of the code and of the layouts each.
const MAX_STRINGS: usize = 1 << 18;
/// The most names tried in all. A name fits one of 3,000 hashes by chance once in about 1.4
/// million tries, before the check of what the member holds.
const MAX_TRIED: u64 = 16_000_000;
/// The most names one step tries; a step with more parts than that is left out.
const MAX_STEP: u64 = 4_000_000;
/// The most endings the patterns of the code give, those of the endings alone and of each pattern.
const MAX_ENDINGS: usize = 1 << 16;
/// The longest name whose neighbours are tried.
const MAX_NEAR: usize = 128;
/// How many projects' names are kept in memory.
const KEPT: usize = 8;

/// The names of one project's nameless SARC members, by hash.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SarcNames {
    by_hash: HashMap<u32, String>,
}

impl SarcNames {
    fn from_names(names: impl IntoIterator<Item = String>) -> SarcNames {
        let by_hash = names
            .into_iter()
            .map(|n| (sarc::hash(n.as_bytes(), MULTIPLIER), n))
            .collect();
        SarcNames { by_hash }
    }

    /// The name of `hash`, when one was found.
    pub fn name_of(&self, hash: u32) -> Option<&str> {
        self.by_hash.get(&hash).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.by_hash.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }

    /// Its names, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut all: Vec<String> = self.by_hash.values().cloned().collect();
        all.sort();
        all
    }
}

/// What a member holds, as far as a name's extension tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Holds {
    /// A kind with one extension.
    One(&'static str),
    /// A CGFX: any of the many extensions its parts have, all starting with `bc`.
    Cgfx,
    /// Nothing known: an extension of its own that none of the kinds above has.
    Other,
}

/// The magics whose files have one extension.
const MAGICS: [(&[u8], &str); 19] = [
    (b"CLYT", "bclyt"),
    (b"CLAN", "bclan"),
    (b"FLYT", "bflyt"),
    (b"FLAN", "bflan"),
    (b"BCTR", "bctr"),
    (b"BSEQ", "bseq"),
    (b"MsgStdBn", "msbt"),
    (b"MsgPrjBn", "msbp"),
    (b"MsgFlwBn", "msbf"),
    (b"CSTM", "bcstm"),
    (b"CWAV", "bcwav"),
    (b"CSAR", "bcsar"),
    (b"CTPK", "ctpk"),
    (b"CFNT", "bcfnt"),
    (b"CFNU", "bcfnt"),
    (b"SPBD", "ptcl"),
    (b"DVLB", "shbin"),
    (b"DMDC", "kmp"),
    (b"BCH\0", "bch"),
];

impl Holds {
    fn of(b: &[u8]) -> Holds {
        // a CLIM or FLIM is told by its last 0x28 bytes
        let foot = b.len().checked_sub(0x28).and_then(|at| b.get(at..at + 4));
        match foot {
            Some(b"CLIM") => return Holds::One("bclim"),
            Some(b"FLIM") => return Holds::One("bflim"),
            _ => {}
        }
        if b.starts_with(b"CGFX") {
            return Holds::Cgfx;
        }
        MAGICS
            .iter()
            .find(|(magic, _)| b.starts_with(magic))
            .map_or(Holds::Other, |(_, ext)| Holds::One(ext))
    }

    /// Whether a file named with the extension `ext` may hold this.
    fn fits(self, ext: &str) -> bool {
        let typed = matches!(ext, "bclim" | "bflim") || MAGICS.iter().any(|(_, e)| *e == ext);
        match self {
            Holds::One(e) => e == ext,
            Holds::Cgfx => !typed && ext.starts_with("bc"),
            Holds::Other => !typed && !ext.starts_with("bc") && !ext.is_empty(),
        }
    }
}

/// The extensions tried on every stem besides those the code names: what the kinds above have,
/// the parts of a CGFX, and the plain ones.
const EXTENSIONS: [&str; 29] = [
    "bclim", "bflim", "bclyt", "bclan", "bflyt", "bflan", "bctr", "bseq", "msbt", "msbp", "bcstm",
    "bcwav", "bcsar", "ctpk", "bcfnt", "ptcl", "shbin", "kmp", "bch", "bcmdl", "bcres", "bctex",
    "bclgt", "bcfog", "bclts", "bcsdr", "kcl", "bin", "div",
];

/// What the files of a project give: the nameless members, and strings that may be parts of their
/// names.
#[derive(Default)]
struct Gathered {
    /// Each nameless member's hash with what members of that hash hold.
    want: HashMap<u32, HashSet<Holds>>,
    /// The names of named members, and loose files' paths below their RomFS.
    files: BTreeSet<String>,
    code: BTreeSet<String>,
    /// The strings of layouts and layout animations.
    layouts: BTreeSet<String>,
    /// The animation tags among them, and group names without their `G_`.
    tags: BTreeSet<String>,
    /// The strings of models.
    models: BTreeSet<String>,
}

/// What may still be looked into for one file.
struct Left<'a> {
    bytes: u64,
    cancel: &'a Cancel,
}

impl Left<'_> {
    /// Takes `n` bytes off, a little more for the member itself; false once that is too much or
    /// the work is stopped.
    fn take(&mut self, n: usize) -> bool {
        let after = self.bytes.checked_sub(n as u64 + 0x40);
        self.bytes = after.unwrap_or(0);
        after.is_some() && !self.cancel.is_cancelled()
    }
}

/// `stored` unpacked, None when it is not packed or larger than `max`.
fn unpacked(stored: &[u8], max: u64) -> Option<Vec<u8>> {
    match container::unpack_member(0, Stated::Unsaid, stored, max) {
        Ok(Unpacked::Packed(_, plain)) => Some(plain),
        _ => None,
    }
}

impl Gathered {
    fn add(&mut self, other: Gathered) {
        for (hash, holds) in other.want {
            self.want.entry(hash).or_default().extend(holds);
        }
        self.files.extend(other.files);
        self.code.extend(other.code);
        self.layouts.extend(other.layouts);
        self.tags.extend(other.tags);
        self.models.extend(other.models);
    }

    /// The members of the SARC `b`, and those of SARCs in it, as far as `left` goes.
    fn sarc(&mut self, b: &[u8], depth: usize, left: &mut Left) {
        let Ok(s) = sarc::read(b) else { return };
        for node in &s.nodes {
            let range = s.range(node);
            let (from, to) = (range.start as usize, range.end as usize);
            let Some(stored) = b.get(from..to) else {
                continue;
            };
            if !left.take(stored.len()) {
                return;
            }
            let plain = unpacked(stored, left.bytes.min(MAX_FILE));
            if !left.take(plain.as_ref().map_or(0, Vec::len)) {
                return;
            }
            let data = plain.as_deref().unwrap_or(stored);
            match node.shown_name() {
                Some(name) => {
                    self.files.insert(name);
                }
                None if s.multiplier == MULTIPLIER => {
                    let holds = self.want.entry(node.hash).or_default();
                    holds.insert(Holds::of(data));
                }
                None => {}
            }
            self.parts(data, depth, left);
        }
    }

    /// The strings of a member that names others.
    fn parts(&mut self, b: &[u8], depth: usize, left: &mut Left) {
        match b.get(..4) {
            Some(b"SARC") if depth < MAX_DEPTH => self.sarc(b, depth + 1, left),
            Some(b"CLYT" | b"FLYT" | b"BCTR" | b"BSEQ") => {
                strings(b, 2, |s, _| keep(&mut self.layouts, s));
            }
            Some(b"CLAN" | b"FLAN") => {
                strings(b, 2, |s, _| {
                    keep(&mut self.layouts, s);
                    if let Some(tag) = s.strip_prefix("G_") {
                        keep(&mut self.tags, tag);
                    }
                });
                if let Some(tag) = animation_tag(b) {
                    keep(&mut self.tags, tag);
                }
            }
            Some(b"CGFX") => {
                // the names lie in the data block, before the pixels
                let end = b.get(0x18..0x1C).map_or(0, |l| {
                    0x14 + u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize
                });
                strings(&b[..end.min(b.len())], 3, |s, _| {
                    if is_word(s) {
                        keep(&mut self.models, s);
                    }
                });
            }
            _ => {}
        }
    }
}

fn keep(set: &mut BTreeSet<String>, s: &str) {
    if set.len() < MAX_STRINGS && !set.contains(s) {
        set.insert(s.to_string());
    }
}

/// The NUL-terminated runs of at least `min` printable ASCII bytes in `b`, with their offsets.
fn strings(b: &[u8], min: usize, mut each: impl FnMut(&str, usize)) {
    let mut from = 0;
    for (at, &c) in b.iter().enumerate() {
        if (0x20..0x7F).contains(&c) {
            continue;
        }
        if c == 0
            && at - from >= min
            && at - from <= super::farc_names::MAX_NAME
            && let Ok(s) = std::str::from_utf8(&b[from..at])
        {
            each(s, from);
        }
        from = at + 1;
    }
}

/// The tag a layout animation carries in its `pat1` section: what its file name has after the
/// layout's.
fn animation_tag(b: &[u8]) -> Option<&str> {
    let at = b.windows(4).position(|w| w == b"pat1")?;
    let s = b.get(at + 12..at + 16)?;
    let name = b.get(at.checked_add(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)?..)?;
    let end = name.iter().position(|&c| c == 0)?;
    (std::str::from_utf8(&name[..end]).ok()).filter(|t| is_word(t))
}

/// A name's part: letters, digits, `_` and `-`.
fn is_word(s: &str) -> bool {
    (2..=48).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// The last part of a path, without its extension.
fn stem(s: &str) -> &str {
    let base = s.rsplit_once('/').map_or(s, |(_, b)| b);
    base.split_once('.').map_or(base, |(stem, _)| stem)
}

/// The extension of a path, empty for none.
fn ext(s: &str) -> &str {
    let base = s.rsplit_once('/').map_or(s, |(_, b)| b);
    base.rsplit_once('.').map_or("", |(_, e)| e)
}

/// The names tried and found.
struct Finder<'a> {
    want: &'a HashMap<u32, HashSet<Holds>>,
    /// One bit for the upper 20 bits of each hash wanted: most tries end here.
    sieve: Vec<u64>,
    found: HashMap<u32, String>,
    /// The hashes this step named, None where two of its names fit.
    step: HashMap<u32, Option<String>>,
    tried: u64,
    cancel: &'a Cancel,
}

impl<'a> Finder<'a> {
    fn new(want: &'a HashMap<u32, HashSet<Holds>>, cancel: &'a Cancel) -> Finder<'a> {
        let mut sieve = vec![0u64; 1 << 14];
        for h in want.keys() {
            sieve[(h >> 18) as usize] |= 1 << ((h >> 12) & 63);
        }
        Finder {
            want,
            sieve,
            found: HashMap::new(),
            step: HashMap::new(),
            tried: 0,
            cancel,
        }
    }

    /// Tries the name made of `parts`, whose hash is `hash`.
    fn try_hash(&mut self, hash: u32, parts: &[&str]) {
        self.tried += 1;
        if self.sieve[(hash >> 18) as usize] & (1 << ((hash >> 12) & 63)) == 0
            || self.found.contains_key(&hash)
        {
            return;
        }
        let Some(holds) = self.want.get(&hash) else {
            return;
        };
        let name = parts.concat();
        if !holds.iter().all(|h| h.fits(ext(&name))) {
            return;
        }
        self.step
            .entry(hash)
            .and_modify(|had| {
                if had.as_deref() != Some(&name) {
                    *had = None;
                }
            })
            .or_insert(Some(name));
    }

    /// Tries every name of `names` as it stands.
    fn names<'s>(&mut self, names: impl IntoIterator<Item = &'s str>) {
        for n in names {
            self.try_hash(sarc::hash(n.as_bytes(), MULTIPLIER), &[n]);
        }
        self.settle();
    }

    /// Tries `before`, a stem and an ending, each with each, unless they are too many.
    fn join(&mut self, before: &[&str], stems: &[&str], after: &[String]) {
        if !self.may_try(before.len() as u64 * stems.len() as u64 * after.len() as u64) {
            return;
        }
        for b in before {
            let b_hash = sarc::hash(b.as_bytes(), MULTIPLIER);
            for s in stems {
                let s_hash = more(b_hash, s);
                for a in after {
                    self.try_hash(more(s_hash, a), &[b, s, a]);
                }
            }
        }
        self.settle();
    }

    /// Whether a step of `n` names keeps to the bounds, and nothing stopped the search.
    fn may_try(&self, n: u64) -> bool {
        n <= MAX_STEP && self.tried + n <= MAX_TRIED && !self.cancel.is_cancelled()
    }

    /// Tries the neighbours of the names found, until none is new.
    fn neighbours(&mut self, codes: &BTreeSet<String>) {
        for _ in 0..6 {
            let before = self.found.len();
            // no game's names are near that long
            let known = self.found.values().filter(|n| n.len() <= MAX_NEAR);
            let known: Vec<String> = known.cloned().collect();
            for name in &known {
                if self.tried > MAX_TRIED || self.cancel.is_cancelled() {
                    break;
                }
                numbered(name, |n| {
                    self.try_hash(sarc::hash(n.as_bytes(), MULTIPLIER), &[n]);
                });
                for other in beside(name, codes) {
                    self.try_hash(sarc::hash(other.as_bytes(), MULTIPLIER), &[&other]);
                }
            }
            self.settle();
            if self.found.len() == before {
                break;
            }
        }
    }

    /// Ends a step: its names count, where only one fits.
    fn settle(&mut self) {
        let step = std::mem::take(&mut self.step);
        self.found
            .extend(step.into_iter().filter_map(|(h, n)| Some((h, n?))));
    }
}

/// The hash of a name whose first part has the hash `hash`, with `s` after it.
fn more(hash: u32, s: &str) -> u32 {
    s.bytes().fold(hash, |h, c| {
        h.wrapping_mul(MULTIPLIER).wrapping_add(c as i8 as u32)
    })
}

/// The names `format` gives for its one `%d` (or `%02d` and the like): counted from 0, as far as
/// two digits go. Itself when it has none, nothing for any other `%`.
fn counted(format: &str) -> Vec<String> {
    let Some((before, rest)) = format.split_once('%') else {
        return vec![format.to_string()];
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (width, after) = rest.split_at(digits);
    let Some(after) = after.strip_prefix('d').filter(|a| !a.contains('%')) else {
        return Vec::new();
    };
    let width: usize = width.parse().unwrap_or(1).min(4);
    (0..if width == 1 { 33 } else { 100 })
        .map(|i| format!("{before}{i:0width$}{after}"))
        .collect()
}

/// `name` with each run of digits counted through, alone and with every equal run beside it.
fn numbered(name: &str, mut each: impl FnMut(&str)) {
    let b = name.as_bytes();
    let mut at = 0;
    while at < b.len() {
        if !b[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let from = at;
        while at < b.len() && b[at].is_ascii_digit() {
            at += 1;
        }
        let run = &name[from..at];
        let width = run.len();
        let top = [33, 100, 1000][width.min(3) - 1];
        for i in 0..top {
            let n = format!("{i:0width$}");
            each(&format!("{}{n}{}", &name[..from], &name[at..]));
            each(&name.replace(run, &n));
        }
    }
}

/// The two-letter codes the loose files' names carry (`common-de.szs`): languages, regions.
fn codes(files: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for f in files {
        let s = stem(f);
        for part in s.split(['-', '_']).skip(1) {
            if part.len() == 2 && part.bytes().all(|c| c.is_ascii_lowercase()) {
                out.insert(part.to_string());
            }
        }
    }
    out
}

/// The words of the strings in `sets`: their folders, and their file names' stems.
fn words(sets: &[&BTreeSet<String>]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in sets.iter().flat_map(|s| s.iter()) {
        let folders = s.split('/').filter(|p| !p.contains('.'));
        let all = folders.chain([stem(s)]).filter(|w| is_word(w));
        out.extend(all.map(str::to_string));
    }
    out
}

/// The names the parts in `g` give the hashes wanted, and how many were tried. The steps go from
/// what is most surely a name to what is most tried at random, as the first name found stays.
fn find(g: &Gathered, cancel: &Cancel) -> (Vec<String>, u64) {
    let mut f = Finder::new(&g.want, cancel);
    let kinds: HashSet<Holds> = g.want.values().flatten().copied().collect();
    let wanted = |name: &str| kinds.iter().any(|k| k.fits(ext(name)));

    // names that stand somewhere as they are
    let whole = [&g.layouts, &g.code, &g.files, &g.models];
    f.names(whole.iter().flat_map(|s| s.iter().map(String::as_str)));
    f.names(g.files.iter().filter_map(|s| Some(s.rsplit_once('/')?.1)));

    // a word and an extension a member here may have
    let mut exts: BTreeSet<&str> = EXTENSIONS.into();
    exts.extend(g.code.iter().map(|s| ext(s)).filter(|e| {
        (2..=6).contains(&e.len())
            && e.starts_with(|c: char| c.is_ascii_lowercase())
            && e.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    }));
    let endings: Vec<String> = (exts.iter())
        .map(|e| format!(".{e}"))
        .filter(|e| wanted(e))
        .collect();
    let near = words(&[&g.layouts, &g.code, &g.files]);
    let near: Vec<&str> = near.iter().map(String::as_str).collect();
    f.join(&[""], &near, &endings);

    // the endings and patterns the code itself puts names together with: those with an extension
    // of their own first
    let shapes: Vec<&String> = (g.code.iter())
        .filter(|s| s.len() <= 64 && !s.contains(' '))
        .collect();
    let tails: BTreeSet<String> = (shapes.iter())
        .filter(|s| s.starts_with(['_', '-']) && !ext(s).is_empty())
        .flat_map(|s| counted(s))
        .filter(|t| wanted(t))
        .take(MAX_ENDINGS)
        .collect();
    let tails: Vec<String> = tails.into_iter().collect();
    f.join(&[""], &near, &tails);
    // each beginning with the endings its patterns have
    let mut patterns: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for shape in shapes.iter().take(MAX_ENDINGS) {
        let Some((before, after)) = shape.split_once("%s") else {
            continue;
        };
        if before.contains('%') {
            continue;
        }
        let ends = counted(after)
            .into_iter()
            .filter(|a| !ext(a).is_empty() && wanted(a));
        patterns.entry(before).or_default().extend(ends);
    }
    for (before, after) in patterns {
        let after: Vec<String> = after.into_iter().collect();
        f.join(&[before], &near, &after);
    }

    // a folder of the model's own name
    let models = words(&[&g.models]);
    let models: Vec<&str> = models.iter().map(String::as_str).collect();
    let solid: Vec<&String> = (endings.iter().chain(&tails))
        .filter(|e| Holds::Cgfx.fits(ext(e)) || Holds::Other.fits(ext(e)))
        .collect();
    for stems in [&near, &models] {
        if !f.may_try((stems.len() * solid.len()) as u64) {
            continue;
        }
        for s in stems {
            let twice = format!("{s}/{s}");
            let hash = sarc::hash(twice.as_bytes(), MULTIPLIER);
            for e in &solid {
                f.try_hash(more(hash, e), &[&twice, e]);
            }
        }
        f.settle();
    }

    // a layout, `_` and an animation's tag
    let tagged: Vec<String> = (g.tags.iter())
        .flat_map(|t| [format!("_{t}.bclan"), format!("_{t}.bflan")])
        .filter(|t| wanted(t))
        .collect();
    let layouts = |f: &Finder| -> BTreeSet<String> {
        (f.found.values().chain(&g.files))
            .filter(|n| matches!(ext(n), "bclyt" | "bflyt" | "bctr" | "bclan" | "bflan"))
            .map(|n| stem(n).to_string())
            .collect()
    };
    let bodies = layouts(&f);
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    f.join(&[""], &bodies, &tagged);

    // an image in each language, and turned a quarter
    let codes = codes(&g.files);
    let mut turned = vec!["_r90.bclim".to_string()];
    for c in &codes {
        turned.extend([".bclim", ".bflim", "_r90.bclim"].map(|e| format!("_{c}{e}")));
    }
    turned.retain(|t| wanted(t));
    f.join(&[""], &near, &turned);
    f.neighbours(&codes);
    f.join(&[""], &models, &endings);
    // the folders names lie in, each with the extensions seen there; the three folders of a
    // layout archive lie beside each other
    let mut folders: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for s in f.found.values().chain(&g.files).chain(&g.code) {
        let Some((folder, file)) = s.rsplit_once('/') else {
            continue;
        };
        if ext(file).is_empty()
            || !folder.split('/').all(is_word)
            || folder.rsplit('/').next() == Some(stem(file))
        {
            continue;
        }
        let mut add = |folder: String, e: &str| {
            let e = format!(".{e}");
            if wanted(&e) {
                folders.entry(folder).or_default().insert(e);
            }
        };
        add(format!("{folder}/"), ext(file));
        if let Some(up) = folder.strip_suffix("timg") {
            for (beside, e) in [
                ("blyt", "bclyt"),
                ("blyt", "bflyt"),
                ("anim", "bclan"),
                ("anim", "bflan"),
            ] {
                add(format!("{up}{beside}/"), e);
            }
        }
    }
    for (folder, exts) in &folders {
        let exts: Vec<String> = exts.iter().cloned().collect();
        f.join(&[folder], &near, &exts);
    }
    let bodies = layouts(&f);
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    for folder in folders.keys().filter(|f| f.ends_with("anim/")) {
        f.join(&[folder], &bodies, &tagged);
    }
    f.neighbours(&codes);

    let mut names: Vec<String> = f.found.into_values().collect();
    names.sort();
    (names, f.tried)
}

/// `name` in the other languages, and with or without the endings a picture or model has beside
/// its plain form.
fn beside(name: &str, codes: &BTreeSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    let Some((body, ext)) = name.rsplit_once('.') else {
        return out;
    };
    let parts: Vec<&str> = body.split('_').collect();
    for (i, part) in parts.iter().enumerate().skip(1) {
        if codes.contains(*part) {
            for c in codes {
                let mut other = parts.clone();
                other[i] = c;
                out.push(format!("{}.{ext}", other.join("_")));
            }
        }
    }
    for tail in [
        "_r90", "_00", "_01", "_map", "_sh", "_lod", "_lod2", "_shadow", "_detail", "_ch0",
    ] {
        out.push(match body.strip_suffix(tail) {
            Some(plain) => format!("{plain}.{ext}"),
            None => format!("{body}{tail}.{ext}"),
        });
        // a model in the folder of its own name keeps to it
        if let Some((folder, file)) = body.rsplit_once('/') {
            out.push(format!("{folder}{tail}/{file}{tail}.{ext}"));
        }
    }
    out
}

thread_local! {
    /// How often this thread collected names from the files (for the tests).
    static COLLECTED: Cell<usize> = const { Cell::new(0) };
}

/// What the file `f` of `root` gives.
fn gather(root: &Path, f: &Listed, g: &mut Gathered, cancel: &Cancel) {
    let rel = f.path.to_string_lossy().replace('\\', "/");
    if let Some((_, path)) = rel.split_once("romfs/") {
        g.files.insert(path.to_string());
    }
    if f.len > MAX_FILE || f.len < sarc::HEADER as u64 {
        return;
    }
    let path = root.join(&f.path);
    if rel.ends_with("exefs/code.bin") {
        if let Ok(b) = std::fs::read(&path) {
            strings(&b, 3, |s, at| {
                keep(&mut g.code, s);
                // a string starts at a multiple of 4; what stands before it may look like text
                let first = at.next_multiple_of(4) - at;
                for k in (first..s.len().min(first + 16)).step_by(4) {
                    if k > 0 && s.len() - k >= 3 {
                        keep(&mut g.code, &s[k..]);
                    }
                }
            });
        }
        return;
    }
    let Ok(mut file) = std::fs::File::open(&path) else {
        return;
    };
    let len = f.len as usize;
    let Ok(head) = wrap::read_head(&mut file, 0x100, len, Some(&rel)) else {
        return;
    };
    let packed = wrap::head(&head, len, 0x40).is_some_and(|(_, plain)| sarc::is_sarc(&plain));
    if !packed && !sarc::is_sarc(&head) {
        return;
    }
    if let Ok(b) = std::fs::read(&path) {
        let left = &mut Left {
            bytes: MAX_LOOKED,
            cancel,
        };
        match packed.then(|| unpacked(&b, MAX_FILE)) {
            Some(Some(plain)) => g.sarc(&plain, 0, left),
            Some(None) => {}
            None => g.sarc(&b, 0, left),
        }
    }
}

/// The names of the files `files` under `root`, read on several threads.
fn names_of(root: &Path, files: &[Listed], cancel: &Cancel) -> SarcNames {
    COLLECTED.with(|c| c.set(c.get() + 1));
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let mut all = Gathered::default();
    std::thread::scope(|scope| {
        let work = || {
            let mut g = Gathered::default();
            while let Some(f) = files.get(next.fetch_add(1, Ordering::Relaxed))
                && !cancel.is_cancelled()
            {
                gather(root, f, &mut g, cancel);
            }
            g
        };
        let threads: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        for t in threads {
            if let Ok(g) = t.join() {
                all.add(g);
            }
        }
    });
    if all.want.is_empty() {
        return SarcNames::default();
    }
    SarcNames::from_names(find(&all, cancel).0)
}

/// The names of the project `root`, collected from its files; nothing is written.
pub fn collect(root: &Path) -> SarcNames {
    names_of(root, &file_list(root), &Cancel::default())
}

type Kept = BTreeMap<PathBuf, ([u8; 32], Arc<SarcNames>)>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT_SETS: Mutex<Kept> = Mutex::new(BTreeMap::new());
    &KEPT_SETS
}

fn place(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

/// The names of the project `root`: kept in memory while its files stay as they are, else read
/// from [`CACHE`], else collected and cached (a cache that cannot be written is only not cached).
/// Once `cancel` is set, those found so far, kept nowhere.
pub fn project_names(root: &Path, cancel: &Cancel) -> Arc<SarcNames> {
    let files = file_list(root);
    let key = key_of(&files);
    let at = place(root);
    if let Ok(k) = kept().lock()
        && let Some((was, names)) = k.get(&at)
        && *was == key
    {
        return names.clone();
    }
    let cached = read_cache_at(root, CACHE).and_then(|b| decode_list(MAGIC, VERSION, &b, &key));
    let names = match cached {
        Some(names) => SarcNames::from_names(names),
        None => {
            let names = names_of(root, &files, cancel);
            // stopped, or a file changed while it was read: the next call collects again
            if cancel.is_cancelled() || key_of(&file_list(root)) != key {
                return Arc::new(names);
            }
            let _ = super::archives::write_inside(
                root,
                &root.join(CACHE),
                &encode_list(MAGIC, VERSION, &key, &names.names()),
            );
            names
        }
    };
    let names = Arc::new(names);
    if let Ok(mut k) = kept().lock() {
        if k.len() >= KEPT && !k.contains_key(&at) {
            k.clear();
        }
        k.insert(at, (key, names.clone()));
    }
    names
}

/// The hash of a nameless SARC member's node.
fn hash_of(node: &super::files::FileNode) -> Option<u32> {
    let (_, segment) = node.path.rsplit_once(citrustool_archive::address::JOIN)?;
    sarc::segment_hash(segment)
}

/// Shows the names found for the nameless SARC members among `nodes`, at any depth
/// ("race.bclyt #1a2b3c4d"): taken once ([`project_names`]), and only when such a member is there.
pub fn show_in(root: &Path, nodes: &mut [super::files::FileNode], cancel: &Cancel) {
    show_with(nodes, || project_names(root, cancel));
}

/// [`show_in`] for a listing right after another of the same project: the names kept in memory
/// are taken as they are, the project's files not listed again.
pub fn show_in_kept(root: &Path, nodes: &mut [super::files::FileNode], cancel: &Cancel) {
    show_with(nodes, || {
        let at = place(root);
        let kept = (kept().lock().ok()).and_then(|k| k.get(&at).map(|(_, n)| n.clone()));
        kept.unwrap_or_else(|| project_names(root, cancel))
    });
}

fn show_with(nodes: &mut [super::files::FileNode], names: impl FnOnce() -> Arc<SarcNames>) {
    use super::files::FileNode;
    fn any(nodes: &[FileNode]) -> bool {
        nodes
            .iter()
            .any(|n| hash_of(n).is_some() || any(&n.children))
    }
    fn set(nodes: &mut [FileNode], names: &SarcNames) {
        for n in nodes {
            if let Some(h) = hash_of(n)
                && let Some(name) = names.name_of(h)
            {
                n.name = format!("{name} {}", sarc::hash_segment(h));
            }
            set(&mut n.children, names);
        }
    }
    if any(nodes) {
        set(nodes, &names());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::files::{FileNode, FileState};
    use citrustool_archive::testing::sarc_bytes;
    use citrustool_archive::yaz0;

    fn h(name: &str) -> u32 {
        sarc::hash(name.as_bytes(), MULTIPLIER)
    }

    /// A layout with `names` among its bytes, a layout animation with its tag, an image.
    fn layout(names: &[&str]) -> Vec<u8> {
        let mut b = b"CLYT\xFF\xFE\x14\0".to_vec();
        for n in names {
            b.extend(n.bytes().chain([0]));
        }
        b
    }

    fn animation(tag: &str) -> Vec<u8> {
        let mut b = b"CLAN\xFF\xFE\x14\0pat1".to_vec();
        b.extend([0x20, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0]);
        b.extend(tag.bytes().chain([0]));
        b
    }

    fn image() -> Vec<u8> {
        let mut b = vec![0u8; 0x40];
        b.extend(b"CLIM");
        b.resize(0x40 + 0x28, 0);
        b
    }

    fn node(path: &str) -> FileNode {
        FileNode {
            path: path.into(),
            name: path.rsplit("::").next().unwrap().into(),
            dir: false,
            state: FileState::Unchanged,
            size: None,
            kind: None,
            children: Vec::new(),
            hash: None,
        }
    }

    /// A project with one packed SARC whose members have no names, and code that names some.
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("0000/romfs/ui")).unwrap();
        std::fs::create_dir_all(root.join("0000/exefs")).unwrap();
        let members = [
            ("race.bclyt", layout(&["cup_00.bclim", "pane"])),
            ("race_loop.bclan", animation("loop")),
            ("cup_00.bclim", image()),
            ("cup_07.bclim", image()),
            ("title_de.bclim", image()),
            ("Boo/Boo.kcl", b"collision data".to_vec()),
            ("Item/Slots.bin", b"table of slots".to_vec()),
            ("never seen anywhere.bin", b"stays without".to_vec()),
        ];
        let hashed: Vec<String> = members.iter().map(|(n, _)| format!("#{n}")).collect();
        let members: Vec<(&str, &[u8])> = (hashed.iter().zip(&members))
            .map(|(n, (_, b))| (n.as_str(), &b[..]))
            .collect();
        std::fs::write(
            root.join("0000/romfs/ui/race-de.szs"),
            yaz0::compress(&sarc_bytes(false, 4, &members)),
        )
        .unwrap();
        std::fs::write(root.join("0000/romfs/Boo.szs"), b"another file of a course").unwrap();
        std::fs::write(
            root.join("0000/exefs/code.bin"),
            b"\x01\x02\x03race\0title\0\0Item/Slots.bin\0Slots\0\0\0",
        )
        .unwrap();
        dir
    }

    #[test]
    fn nameless_members_take_the_names_the_project_puts_together() {
        let dir = project();
        let names = collect(dir.path());
        for n in [
            "race.bclyt",
            "race_loop.bclan",
            "cup_00.bclim",
            "cup_07.bclim",
            "title_de.bclim",
            "Boo/Boo.kcl",
            "Item/Slots.bin",
        ] {
            assert_eq!(names.name_of(h(n)), Some(n));
        }
        assert_eq!(names.len(), 7, "{:?}", names.names());
    }

    #[test]
    fn a_name_of_another_kind_than_the_member_is_no_name() {
        assert!(Holds::of(&image()).fits("bclim"));
        assert!(!Holds::of(&image()).fits("bclyt"));
        assert!(!Holds::of(b"plain bytes").fits("bclim"));
        assert!(!Holds::of(b"plain bytes").fits("bcmdl"));
        assert!(Holds::of(b"plain bytes").fits("kcl"));
        assert!(Holds::of(b"CGFX....").fits("bcmdl"));
        assert!(!Holds::of(b"CGFX....").fits("bclim"));
        // the member holds an image, the only name for its hash is a layout's
        let want = HashMap::from([(h("x.bclyt"), HashSet::from([Holds::One("bclim")]))]);
        let go = Cancel::default();
        let mut f = Finder::new(&want, &go);
        f.names(["x.bclyt"]);
        assert!(f.found.is_empty());
    }

    #[test]
    fn two_names_of_one_step_with_one_hash_name_nothing() {
        let (a, b) = ("xbA.bin", "another.bin");
        assert_eq!(h(a), more(more(0, "xb"), "A.bin"));
        let want = HashMap::from([(h(a), HashSet::from([Holds::Other]))]);
        let go = Cancel::default();
        let mut f = Finder::new(&want, &go);
        f.try_hash(h(a), &[a]);
        f.try_hash(h(a), &[b]);
        f.settle();
        assert!(f.found.is_empty());
        // a later step does not take a name away
        f.names([a]);
        f.try_hash(h(a), &[b]);
        f.settle();
        assert_eq!(f.found[&h(a)], a);
    }

    #[test]
    fn counted_names_follow_their_format() {
        assert_eq!(counted("_map.bclim"), ["_map.bclim"]);
        assert_eq!(counted("_%d.bclgt").len(), 33);
        assert_eq!(counted("_%02d.x")[7], "_07.x");
        assert!(counted("_%s.x").is_empty());
        assert!(counted("_%d_%d.x").is_empty());
        assert!(counted("50%").is_empty());
        let mut all = Vec::new();
        numbered("a1_1.x", |n| all.push(n.to_string()));
        assert!(all.contains(&"a5_1.x".into()) && all.contains(&"a5_5.x".into()));
    }

    #[test]
    fn names_are_shown_beside_the_hash_and_kept() {
        let dir = project();
        let root = dir.path();
        let at = |n: &str| format!("0000/romfs/ui/race-de.szs::{}", sarc::hash_segment(h(n)));
        let mut nodes = vec![node(&at("race.bclyt")), node(&at("open")), node("a.bin")];
        let before = COLLECTED.with(Cell::get);
        let go = &Cancel::default();
        show_in(root, &mut nodes, go);
        let race = format!("race.bclyt {}", sarc::hash_segment(h("race.bclyt")));
        assert_eq!(nodes[0].name, race);
        assert_eq!(nodes[0].path, at("race.bclyt"), "the address stays");
        assert_eq!(nodes[1].name, sarc::hash_segment(h("open")));
        assert_eq!(nodes[2].name, "a.bin");
        assert!(root.join(CACHE).is_file());
        // another listing collects nothing again, neither does another run, from the cache
        show_in(root, &mut nodes, go);
        kept().lock().unwrap().remove(&place(root));
        let again = project_names(root, go);
        assert_eq!(COLLECTED.with(Cell::get), before + 1);
        assert_eq!(again.len(), 7);
        // a changed file does: here the code, which now names another member
        let mut code = std::fs::read(root.join("0000/exefs/code.bin")).unwrap();
        code.extend(b"never seen anywhere.bin\0");
        std::fs::write(root.join("0000/exefs/code.bin"), code).unwrap();
        assert_eq!(project_names(root, go).len(), 8);
        assert_eq!(COLLECTED.with(Cell::get), before + 2);
        // a listing without nameless members reads nothing
        let plain = tempfile::tempdir().unwrap();
        show_in(plain.path(), &mut [node("a.sarc::b.bin")], go);
        assert!(!plain.path().join(CACHE).exists());
        assert_eq!(COLLECTED.with(Cell::get), before + 2);
    }

    /// Hundreds of members with the same bytes, which are such a SARC again: looked into as far as
    /// one file may ask for, not each of them.
    #[test]
    fn a_sarc_of_shared_members_ends_soon() {
        let mut b = layout(&["cup.bclim"]);
        b.resize(0x4000, 0);
        for _ in 0..4 {
            let names: Vec<String> = (0..400).map(|i| format!("#{i}")).collect();
            let first = [(names[0].as_str(), &b[..])];
            let empty = names[1..].iter().map(|n| (n.as_str(), &b[..0]));
            let members: Vec<(&str, &[u8])> = first.into_iter().chain(empty).collect();
            let mut s = sarc_bytes(false, 4, &members);
            // every node takes the range of the one with bytes
            let node = |i: usize| 0x14 + 12 + 16 * i;
            let range = (0..400)
                .map(|i| s[node(i) + 8..node(i) + 16].to_vec())
                .find(|r| r[..4] != r[4..])
                .unwrap();
            for i in 0..400 {
                s[node(i) + 8..node(i) + 16].copy_from_slice(&range);
            }
            b = s;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
        std::fs::write(dir.path().join("0000/romfs/x.sarc"), &b).unwrap();
        let go = Cancel::default();
        let mut g = Gathered::default();
        let mut left = Left {
            bytes: 4 << 20,
            cancel: &go,
        };
        g.sarc(&b, 0, &mut left);
        assert_eq!(left.bytes, 0);
        // stopped: at once, and nothing is kept
        go.cancel();
        assert!(project_names(dir.path(), &go).is_empty());
        assert!(!dir.path().join(CACHE).exists());
    }

    /// A stopped collection leaves nothing for the next one to take for the whole.
    #[test]
    fn a_stopped_collection_is_done_again() {
        let dir = project();
        let root = dir.path();
        let race = sarc::hash_segment(h("race.bclyt"));
        let mut nodes = vec![node(&format!("0000/romfs/ui/race-de.szs::{race}"))];
        let stop = Cancel::default();
        stop.cancel();
        let before = COLLECTED.with(Cell::get);
        show_in(root, &mut nodes, &stop);
        show_in_kept(root, &mut nodes, &stop);
        assert_eq!(nodes[0].name, race, "nothing found");
        assert!(!root.join(CACHE).exists());
        show_in_kept(root, &mut nodes, &Cancel::default());
        assert_eq!(nodes[0].name, format!("race.bclyt {race}"));
        assert_eq!(project_names(root, &stop).len(), 7, "kept: nothing to stop");
        assert_eq!(COLLECTED.with(Cell::get), before + 3);
    }

    /// Opt-in: how many nameless members the projects in `CITRUSTOOL_PROJECTS_DIR` name. Prints
    /// counts only.
    #[test]
    #[ignore = "needs CITRUSTOOL_PROJECTS_DIR"]
    fn real_sarc_names() {
        let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
            return;
        };
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let root = e.path();
            let clock = std::time::Instant::now();
            let files = file_list(&root);
            let mut g = Gathered::default();
            for f in &files {
                gather(&root, f, &mut g, &Cancel::default());
            }
            let read = clock.elapsed();
            let (names, tried) = find(&g, &Cancel::default());
            let mut by: BTreeMap<&str, usize> = BTreeMap::new();
            for n in &names {
                *by.entry(ext(n)).or_default() += 1;
            }
            eprintln!(
                "{}: {} of {} named, {tried} tried, {:.1} by chance, read {read:?}, all {:?}\n  {by:?}",
                root.file_name().unwrap().to_string_lossy(),
                names.len(),
                g.want.len(),
                tried as f64 * g.want.len() as f64 / 4_294_967_296.0,
                clock.elapsed()
            );
        }
    }
}
