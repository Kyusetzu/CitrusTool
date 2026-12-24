//! The walk cache: what a walk ([`crate::members::walk`]) had to unpack of a top file (a packed
//! top file itself, a BG4's bit-31 members, an OBT's LZ11 ones, LZ, CX LH or BLZ members of any
//! container, at any depth) and what it found inside, kept per top file under [`WALKS`] and keyed
//! by the file's size and modified time. Per member: its plain length, its first and last bytes
//! ([`SHORT`] and [`SHORT_TAIL`]), whether it holds a container, and, once a walk went into it, the members
//! inside in walk order (each with a record of its own); for an LZ chain also where its streams
//! lie. With it, the next walk shows such
//! members without unpacking anything, and unpacks only when the visitor asks for more
//! ([`crate::members::Step`]). A cache made for another state of the file, or one that cannot be
//! read, is no cache: the walk then unpacks as without one and writes a new one.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::address::JOIN;

/// Where the walk cache lives, project-relative.
pub const WALKS: &str = ".citrus/archive-walk";

/// The first bytes of a cache file: its format and version. Version 7: a member whose plain
/// bytes are an LZ chain holds a container, and its members are kept. Version 8: a BCH's head
/// is kept to [`SHORT_BCH`]. Version 9: LCPKs and GF model packs are containers. Version 10: 2D
/// bundles are.
const MAGIC: &[u8; 8] = b"CTWALK\x00\x0A";

/// How many first and last plain bytes a record keeps of a member: its magic and the header
/// fields the tools tell kinds by; a tool that needs more asks the walk for the whole member.
pub(crate) const SHORT: usize = 0x40;

/// How many first plain bytes a record keeps of a BCH: its header and its content header
/// (0xF8 bytes at most, for 15 slots after the 0x44-byte header), whose item counts tell the
/// model and texture tools whether it holds models or textures without unpacking it again.
pub(crate) const SHORT_BCH: usize = 0x100;

/// How many first plain bytes a record keeps of a member whose plain bytes start as `head`.
pub(crate) fn short_len(head: &[u8]) -> usize {
    if head.starts_with(b"BCH\0") {
        SHORT_BCH
    } else {
        SHORT
    }
}

/// How many last plain bytes a record keeps of a member: a layout image's footer (0x28 bytes)
/// with the most zeros a pack puts after it (0x80), so a tool tells an image at the end of a
/// member, padding or not, from the record alone.
pub(crate) const SHORT_TAIL: usize = 0xA8;

/// The most a cache file may be: larger ones are not read, nor written. What a walk holds is
/// bounded by [`crate::members::MAX_MEMBER`] a level; the cache it reads is bounded by this cap
/// alone, apart from that budget, so a walk with the cache goes into the same members as one
/// without.
const MAX_FILE: u64 = crate::members::MAX_MEMBER;

/// The most members one record may list inside it (a BG4, OBT or NARC lists at most 65,536).
const MAX_CHILDREN: usize = 1 << 17;

/// The most members a replay of the whole cache may show: a cache whose lists, followed into
/// one another, would show more is no cache (a walk shows each member once).
const MAX_VISITS: u64 = 1 << 22;

/// The most records one cache file may hold: what it decodes to stays some hundred MiB at most
/// (a record is only for a packed member, or one whose members are listed).
const MAX_RECORDS: usize = 1 << 20;

/// What a walk unpacked of one packed member: what it shows of it without unpacking it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unpacked {
    /// The member's stored length: a record for other stored bytes is not taken.
    pub stored: u64,
    /// Its plain length.
    pub len: u64,
    /// Whether its plain bytes hold a container (as the walk tells one).
    pub holds: bool,
    /// Whether it could not be unpacked (then the walk leaves it out).
    pub failed: bool,
    /// Whether a walk without the cache shows it by its head and tail (a large plain member),
    /// not whole.
    pub peeked: bool,
    /// Its first plain bytes ([`SHORT`]), or all of them when it is that small.
    pub head: Vec<u8>,
    /// Its last plain bytes ([`SHORT_TAIL`]).
    pub tail: Vec<u8>,
    /// Whether the plain bytes it was made from (all of them, or the head a walk without the
    /// cache shows) start as a packed stream by [`crate::wrap::head`]: a probe of [`SHORT`]
    /// bytes may not tell (CX LH's trees can take more).
    pub probes: bool,
    /// The members inside (by address, in walk order), once a walk went into it.
    pub children: Option<Vec<String>>,
    /// For an LZ chain ([`crate::lzchain`]): where its streams lie (start and end of each), so a
    /// later walk takes them from here instead of decoding every stream to find them.
    pub streams: Option<Vec<(u64, u64)>>,
}

impl Unpacked {
    /// Whether [`Unpacked::head`] is the whole member.
    pub fn whole(&self) -> bool {
        self.head.len() as u64 == self.len
    }

    /// The record with the last [`SHORT_TAIL`] bytes of `tail` (the member's last bytes) as its
    /// tail.
    pub fn with_tail(mut self, tail: &[u8]) -> Unpacked {
        self.tail = tail[tail.len().saturating_sub(SHORT_TAIL)..].to_vec();
        self
    }
}

/// The walk cache of one top file, as read at the start of a walk and grown by it.
#[derive(Debug, Default)]
pub(crate) struct WalkCache {
    /// Where it is kept; `None` for a walk that keeps no cache.
    path: Option<PathBuf>,
    /// The top file's state the records are for.
    key: Option<(u64, u64, u32)>,
    known: HashMap<String, Unpacked>,
    /// Whether the walk added records.
    grown: bool,
}

impl WalkCache {
    /// No cache: every packed member is unpacked.
    pub fn none() -> WalkCache {
        WalkCache::default()
    }

    /// The cache of the top file `file` under `root`, in the state `key`: its records when they
    /// were made for that state, else none (to be written anew).
    pub fn open(root: &Path, file: &str, key: Option<(u64, u64, u32)>) -> WalkCache {
        let Some(key) = key else {
            return WalkCache::none();
        };
        let Ok(path) = crate::members::safe_under(root, WALKS, &format!("{file}.walk")) else {
            return WalkCache::none();
        };
        let read = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file() && m.len() <= MAX_FILE)
            .and_then(|_| std::fs::read(&path).ok());
        let known = read
            .and_then(|b| decode(&b, key))
            .filter(|known| sound(file, known));
        WalkCache {
            path: Some(path),
            key: Some(key),
            known: known.unwrap_or_default(),
            grown: false,
        }
    }

    /// The record of the member at `address` stored as `stored` bytes, if there is one.
    pub fn get(&self, address: &str, stored: u64) -> Option<&Unpacked> {
        self.known.get(address).filter(|u| u.stored == stored)
    }

    /// The record of the member at `address`, whatever its stored length (a member inside
    /// another, whose record a replay asks for).
    pub fn get_any(&self, address: &str) -> Option<&Unpacked> {
        self.known.get(address)
    }

    /// Keeps what a walk found of the member at `address`, unless a record for the same stored
    /// bytes is kept already (which may know the members inside).
    pub fn put(&mut self, address: &str, record: Unpacked) {
        if self.path.is_some() && self.get(address, record.stored).is_none() {
            self.known.insert(address.to_string(), record);
            self.grown = true;
        }
    }

    /// Keeps the members a walk found inside the member at `address` (whose record is kept).
    pub fn set_children(&mut self, address: &str, children: Vec<String>) {
        if let Some(u) = self.known.get_mut(address)
            && u.children.as_ref() != Some(&children)
        {
            u.children = Some(children);
            self.grown = true;
        }
    }

    /// Writes the cache when the walk added to it (atomically: a cache another walk writes at
    /// the same time is replaced whole, never mixed). A cache that cannot be written is none.
    pub fn save(self) {
        let (Some(path), Some(key), true) = (self.path, self.key, self.grown) else {
            return;
        };
        let _ = store(&path, key, &self.known);
    }
}

pub(crate) fn encode(key: (u64, u64, u32), known: &HashMap<String, Unpacked>) -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    b.extend(key.0.to_le_bytes());
    b.extend(key.1.to_le_bytes());
    b.extend(key.2.to_le_bytes());
    b.extend((known.len() as u32).to_le_bytes());
    let mut sorted: Vec<_> = known.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    for (address, u) in sorted {
        b.extend((address.len() as u32).to_le_bytes());
        b.extend(address.as_bytes());
        b.extend(u.stored.to_le_bytes());
        b.extend(u.len.to_le_bytes());
        b.push(
            u8::from(u.holds)
                | u8::from(u.failed) << 1
                | u8::from(u.children.is_some()) << 2
                | u8::from(u.peeked) << 3
                | u8::from(u.probes) << 4
                | u8::from(u.streams.is_some()) << 5,
        );
        b.extend((u.head.len() as u32).to_le_bytes());
        b.extend(&u.head);
        b.extend((u.tail.len() as u32).to_le_bytes());
        b.extend(&u.tail);
        if let Some(children) = &u.children {
            b.extend((children.len() as u32).to_le_bytes());
            for c in children {
                b.extend((c.len() as u32).to_le_bytes());
                b.extend(c.as_bytes());
            }
        }
        if let Some(streams) = &u.streams {
            b.extend((streams.len() as u32).to_le_bytes());
            for &(start, end) in streams {
                b.extend(start.to_le_bytes());
                b.extend(end.to_le_bytes());
            }
        }
    }
    b
}

/// The records of a cache file `b` when it was made for the state `key`.
pub(crate) fn decode(b: &[u8], key: (u64, u64, u32)) -> Option<HashMap<String, Unpacked>> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = b.get(at..at.checked_add(n)?)?;
        at += n;
        Some(s)
    };
    if take(MAGIC.len())? != MAGIC {
        return None;
    }
    let u64_at = |s: &[u8]| u64::from_le_bytes(s.try_into().unwrap_or([0; 8]));
    let u32_at = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap_or([0; 4]));
    let made = (u64_at(take(8)?), u64_at(take(8)?), u32_at(take(4)?));
    if made != key {
        return None;
    }
    let n = u32_at(take(4)?) as usize;
    if n > MAX_RECORDS {
        return None;
    }
    let mut known = HashMap::with_capacity(n.min(1 << 16));
    for _ in 0..n {
        let a = u32_at(take(4)?) as usize;
        let address = String::from_utf8(take(a)?.to_vec()).ok()?;
        let stored = u64_at(take(8)?);
        let len = u64_at(take(8)?);
        let flags = take(1)?[0];
        // a record keeps at most what a walk keeps: a longer head or tail is no walk's
        let h = u32_at(take(4)?) as usize;
        if h > SHORT_BCH {
            return None;
        }
        let head = take(h)?.to_vec();
        if h > short_len(&head) {
            return None;
        }
        let t = u32_at(take(4)?) as usize;
        if t > SHORT_TAIL {
            return None;
        }
        let tail = take(t)?.to_vec();
        let children = if flags & 4 != 0 {
            let k = u32_at(take(4)?) as usize;
            let mut children = Vec::with_capacity(k.min(1 << 16));
            for _ in 0..k {
                let c = u32_at(take(4)?) as usize;
                children.push(String::from_utf8(take(c)?.to_vec()).ok()?);
            }
            Some(children)
        } else {
            None
        };
        let streams = if flags & 32 != 0 {
            let k = u32_at(take(4)?) as usize;
            if !(2..=crate::lzchain::MAX_STREAMS).contains(&k) {
                return None;
            }
            let mut streams = Vec::with_capacity(k);
            let mut next = 0u64;
            for _ in 0..k {
                let (start, end) = (u64_at(take(8)?), u64_at(take(8)?));
                // a chain's layout: each stream on the step after the one before, inside the file
                if start != next || end <= start || end > stored {
                    return None;
                }
                next = end.div_ceil(4) * 4;
                streams.push((start, end));
            }
            Some(streams)
        } else {
            None
        };
        // a walk keeps one record a member: a cache naming one twice is no walk's
        let twice = known.insert(
            address,
            Unpacked {
                stored,
                len,
                holds: flags & 1 != 0,
                failed: flags & 2 != 0,
                peeked: flags & 8 != 0,
                probes: flags & 16 != 0,
                head,
                tail,
                children,
                streams,
            },
        );
        if twice.is_some() {
            return None;
        }
    }
    (at == b.len()).then_some(known)
}

/// Whether the records `known` of the top file `file` could be a walk's: every address is the
/// file's or one inside it, and every member listed inside a record is one of its own (its
/// address, then the separator, then one segment). A cache made otherwise is no cache.
fn sound(file: &str, known: &HashMap<String, Unpacked>) -> bool {
    let inside = |a: &str| {
        a == file
            || a.strip_prefix(file)
                .is_some_and(|rest| rest.starts_with(JOIN) && rest.len() > JOIN.len())
    };
    let listed = known.iter().all(|(at, u)| {
        inside(at)
            && u.children.as_ref().is_none_or(|kids| {
                kids.len() <= MAX_CHILDREN
                    && kids.iter().all(|c| {
                        c.strip_prefix(at.as_str())
                            .and_then(|rest| rest.strip_prefix(JOIN))
                            .is_some_and(|segment| !segment.is_empty() && !segment.contains(JOIN))
                    })
            })
    });
    if !listed {
        return false;
    }
    // what a replay from each record shows, longest addresses first: a member's members have
    // longer addresses than its own, so every list is counted before the lists naming it
    let mut order: Vec<&String> = known.keys().collect();
    order.sort_by_key(|a| std::cmp::Reverse(a.len()));
    let mut shows: HashMap<&str, u64> = HashMap::with_capacity(order.len());
    for at in order {
        let inner = known[at].children.as_ref().map_or(0, |kids| {
            kids.iter().fold(0u64, |n, c| {
                n.saturating_add(shows.get(c.as_str()).copied().unwrap_or(1))
            })
        });
        let n = inner.saturating_add(1);
        if n > MAX_VISITS {
            return false;
        }
        shows.insert(at, n);
    }
    true
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Writes the records to `path` through a file of its own beside it, renamed into place.
fn store(
    path: &Path,
    key: (u64, u64, u32),
    known: &HashMap<String, Unpacked>,
) -> std::io::Result<()> {
    if known.len() > MAX_RECORDS {
        // too many to be read again
        let _ = std::fs::remove_file(path);
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    write_whole(path, &encode(key, known), MAX_FILE)
}

/// Writes `bytes` to `path` through a file of its own beside it, renamed into place: a cache
/// another listing writes at the same time is replaced whole, never mixed. Bytes past `max` (too
/// large to be read again) are not written, and an older file there goes.
pub(crate) fn write_whole(path: &Path, bytes: &[u8], max: u64) -> std::io::Result<()> {
    let dir = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(dir)?;
    if is_link(path) {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let unique = format!(
        ".{name}.{}-{:?}.tmp",
        std::process::id(),
        std::thread::current().id()
    )
    .replace(['(', ')'], "");
    let tmp = dir.join(unique);
    if bytes.len() as u64 > max {
        // too large to be read again
        let _ = std::fs::remove_file(path);
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    let written = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_go_out_and_back_for_their_state_only() {
        let mut known = HashMap::new();
        known.insert(
            "t.dat::a".to_string(),
            Unpacked {
                stored: 9,
                len: 300,
                holds: true,
                failed: false,
                peeked: true,
                probes: true,
                head: b"head".to_vec(),
                tail: b"tail".to_vec(),
                children: Some(vec!["t.dat::a::x".to_string(), "t.dat::a::y".to_string()]),
                streams: Some(vec![(0, 3), (4, 9)]),
            },
        );
        known.insert(
            "t.dat::b".to_string(),
            Unpacked {
                stored: 1,
                len: 0,
                holds: false,
                failed: true,
                peeked: false,
                probes: false,
                head: Vec::new(),
                tail: Vec::new(),
                children: None,
                streams: None,
            },
        );
        let b = encode((1, 2, 3), &known);
        assert_eq!(decode(&b, (1, 2, 3)), Some(known));
        assert_eq!(decode(&b, (1, 2, 4)), None);
        for cut in 0..b.len() {
            assert_eq!(decode(&b[..cut], (1, 2, 3)), None, "{cut}");
        }
    }

    /// A cache file of `addresses`, each a plain record of nothing.
    fn raw_cache(addresses: impl ExactSizeIterator<Item = String>) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend(1u64.to_le_bytes());
        b.extend(2u64.to_le_bytes());
        b.extend(3u32.to_le_bytes());
        b.extend((addresses.len() as u32).to_le_bytes());
        for a in addresses {
            b.extend((a.len() as u32).to_le_bytes());
            b.extend(a.as_bytes());
            b.extend([0; 8 + 8 + 1 + 4 + 4]);
        }
        b
    }

    #[test]
    fn a_cache_naming_an_address_twice_is_none() {
        let once = raw_cache(["t.dat::a".to_string(), "t.dat::b".to_string()].into_iter());
        assert!(decode(&once, (1, 2, 3)).is_some());
        let twice = raw_cache(["t.dat::a".to_string(), "t.dat::a".to_string()].into_iter());
        assert_eq!(decode(&twice, (1, 2, 3)), None);
    }

    #[test]
    fn a_cache_of_more_records_than_kept_is_none_and_not_written() {
        let names = |n: usize| (0..n).map(|i| format!("t.dat::{i}"));
        assert!(decode(&raw_cache(names(MAX_RECORDS)), (1, 2, 3)).is_some());
        assert_eq!(decode(&raw_cache(names(MAX_RECORDS + 1)), (1, 2, 3)), None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.walk");
        std::fs::write(&path, b"older").unwrap();
        let known: HashMap<_, _> = names(MAX_RECORDS + 1)
            .map(|a| {
                let u = Unpacked {
                    stored: 0,
                    len: 0,
                    holds: false,
                    failed: false,
                    peeked: false,
                    probes: false,
                    head: Vec::new(),
                    tail: Vec::new(),
                    children: None,
                    streams: None,
                };
                (a, u)
            })
            .collect();
        assert!(store(&path, (1, 2, 3), &known).is_err());
        assert!(!path.exists(), "a cache no walk would read again");
    }

    #[test]
    fn a_record_with_a_head_or_tail_longer_than_kept_is_no_cache() {
        let record_of = |first: &[u8], head: usize, tail: usize| {
            let mut head_bytes = first.to_vec();
            head_bytes.resize(head, 1);
            let mut known = HashMap::new();
            known.insert(
                "t.dat::a".to_string(),
                Unpacked {
                    stored: 9,
                    len: 0x1000,
                    holds: false,
                    failed: false,
                    peeked: false,
                    probes: false,
                    head: head_bytes,
                    tail: vec![2; tail],
                    children: None,
                    streams: None,
                },
            );
            encode((1, 2, 3), &known)
        };
        let record = |head: usize, tail: usize| record_of(&[], head, tail);
        assert!(decode(&record(SHORT, SHORT_TAIL), (1, 2, 3)).is_some());
        // a BCH keeps its content header; nothing else keeps as much
        assert!(decode(&record_of(b"BCH\0", SHORT_BCH, SHORT_TAIL), (1, 2, 3)).is_some());
        assert_eq!(
            decode(&record_of(b"BCH\0", SHORT_BCH + 1, SHORT_TAIL), (1, 2, 3)),
            None
        );
        assert_eq!(
            decode(&record_of(b"CGFX", SHORT_BCH, SHORT_TAIL), (1, 2, 3)),
            None
        );
        assert_eq!(decode(&record(SHORT + 1, SHORT_TAIL), (1, 2, 3)), None);
        assert_eq!(decode(&record(SHORT, SHORT_TAIL + 1), (1, 2, 3)), None);
    }

    #[test]
    fn a_record_with_unsound_streams_is_no_cache() {
        let record = |streams: Vec<(u64, u64)>| {
            let mut known = HashMap::new();
            known.insert(
                "t.dat".to_string(),
                Unpacked {
                    stored: 40,
                    len: 40,
                    holds: true,
                    failed: false,
                    peeked: false,
                    probes: false,
                    head: Vec::new(),
                    tail: Vec::new(),
                    children: Some(vec!["t.dat::0".to_string()]),
                    streams: Some(streams),
                },
            );
            encode((1, 2, 3), &known)
        };
        assert!(decode(&record(vec![(0, 9), (12, 40)]), (1, 2, 3)).is_some());
        for bad in [
            vec![(0, 9)],
            vec![(0, 9), (13, 40)],
            vec![(4, 9), (12, 40)],
            vec![(0, 9), (12, 41)],
            vec![(0, 0), (0, 40)],
            vec![(0, 12), (8, 40)],
        ] {
            assert_eq!(decode(&record(bad.clone()), (1, 2, 3)), None, "{bad:?}");
        }
        // a count past the most streams a chain holds, with no streams behind it
        let mut b = record(vec![(0, 9), (12, 40)]);
        let at = b.len() - 4 - 2 * 16;
        b.truncate(at);
        b.extend(u32::MAX.to_le_bytes());
        assert_eq!(decode(&b, (1, 2, 3)), None);
    }
}
