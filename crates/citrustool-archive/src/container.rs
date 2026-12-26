//! One container model over GARC, Game Freak packs and model packs, DARC, SARC, NARC, OBT, BG4, RZPK,
//! LCPK, FARC, LZ chains and CPK: each lists its members, reads one and rebuilds itself with some of them replaced, keeping every other
//! member's bytes, order, gaps and padding. An unchanged container rebuilds byte-identical.
//!
//! Containers nest: a member, unpacked if it is packed ([`unwrap_member`]), may be a container
//! again. [`crate::nested`] walks and writes through the levels.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::wrap::{self, Wrap};
use crate::{
    ArchiveError, address, bg4, bundle2d, cpk, crilayla, darc, farc, garc, gfmodel, lcpk, lzchain,
    narc, obt, pack, rzpk, sarc, zlib,
};

const WHAT: &str = "container";

/// The containers this crate opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Garc,
    Pack,
    Sarc,
    Narc,
    Darc,
    Obt,
    Bg4,
    Rzpk,
    /// The language members of an RZPK, in a file beside it ([`lcpk`]).
    Lcpk,
    /// A model with its textures and shaders, of Pokémon Sun and Moon on ([`gfmodel`]).
    GfModel,
    /// 2D figures: animations and images ([`bundle2d`]).
    Bundle2d,
    Farc,
    /// LZ10 or LZ11 streams one after another ([`lzchain`]): found by its full check on the
    /// whole file, never by [`detect`].
    LzChain,
    /// CRI CPK in ID mode ([`cpk`]).
    Cpk,
}

impl Kind {
    /// Every kind.
    pub const ALL: [Kind; 14] = [
        Kind::Garc,
        Kind::Pack,
        Kind::Sarc,
        Kind::Narc,
        Kind::Darc,
        Kind::Obt,
        Kind::Bg4,
        Kind::Rzpk,
        Kind::Lcpk,
        Kind::GfModel,
        Kind::Bundle2d,
        Kind::Farc,
        Kind::LzChain,
        Kind::Cpk,
    ];

    /// The format's name, as the CLI and the GUI show it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Garc => "GARC",
            Kind::Pack => "pack",
            Kind::Sarc => "SARC",
            Kind::Narc => "NARC",
            Kind::Darc => "DARC",
            Kind::Obt => "OBT",
            Kind::Bg4 => "BG4",
            Kind::Rzpk => "RZPK",
            Kind::Lcpk => "LCPK",
            Kind::GfModel => "GF model pack",
            Kind::Bundle2d => "2D bundle",
            Kind::Farc => "FARC",
            Kind::LzChain => "LZ chain",
            Kind::Cpk => "CPK",
        }
    }
}

/// One member of a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The member as an address writes it: `0012`/`0012.1` (GARC), `3` (pack, nameless NARC),
    /// its path (DARC, SARC, named NARC; a nameless SARC member `#` and its hash in 8 hex digits).
    pub segment: String,
    /// Its stored bytes in the container (absolute offsets); a pack member's range carries its
    /// trailing padding.
    pub range: Range<u64>,
    /// Its name, for a named container.
    pub name: Option<String>,
    /// How its container says it is stored ([`Stated::Unsaid`] for every kind but BG4, RZPK and
    /// CPK).
    pub stated: Stated,
    /// The hash a hashed table keys it by in place of a name (a hashed FARC's CRC-32), shown in 8
    /// hex digits; its segment is then its number, and a name is shown only where a name set
    /// knows the hash ([`farc::show_names`]).
    pub hash: Option<u32>,
}

/// How a member's container says it is stored, where its table says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stated {
    /// The table says nothing: the member's bytes tell ([`member_wrap`]).
    #[default]
    Unsaid,
    /// Stored as it is (a BG4 member without bit 31): never seen through, whatever its bytes.
    Plain,
    /// Packed with this codec (a BG4 member with bit 31: BLZ; every RZPK and LCPK member: zlib; a CPK
    /// member whose ExtractSize differs from its FileSize: CRILAYLA): seen
    /// through when its bytes are a sound stream of it, else shown as stored.
    Packed(Wrap),
}

impl Member {
    /// The length of its stored bytes.
    pub fn len(&self) -> u64 {
        self.range.end - self.range.start
    }

    /// Whether it stores no bytes (an empty slot).
    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// Whether an address can name it: a name containing `::` cannot be told from two levels,
    /// so such a member opens only in its container's hex view.
    pub fn is_addressable(&self) -> bool {
        !self.segment.contains(address::JOIN)
    }
}

/// The most container levels an address goes through.
pub const MAX_DEPTH: usize = 8;

/// The largest LZ chain read: a chain is read whole to find its streams.
pub const MAX_CHAIN: u64 = crate::members::MAX_MEMBER;

/// The most first bytes [`detect`] needs to see of a file: a pack's largest offset table.
pub const HEAD: usize = 4 + 4 * 0x10000;

/// The container whose first bytes are `head` and whose whole length is `len`, if it is one: GARC
/// and DARC by their magic (DARC with its byte-order mark and header size, [`darc::is_darc`]), SARC by its magic, byte-order mark and
/// SFAT ([`sarc::is_sarc`]), NARC by its magic, byte-order mark and chunk chain
/// ([`narc::is_narc`]), a BG4 by its magic, version and a table whose members lie inside it
/// ([`bg4::is_bg4`]; `head` must hold its header, [`bg4::head_len`]), an RZPK by its magic,
/// version and a table whose members fill it exactly ([`rzpk::is_rzpk`]; `head` must hold its
/// table, [`rzpk::head_len`]), a FARC by its magic, version and a table whose members fit it
/// ([`farc::is_farc`]; `head` must hold its table, [`farc::head_len`]), an OBT by a table that
/// fits it exactly ([`obt::is_obt`]; never a one-member raw one, see [`detect_at`]), a pack by a table that fits it exactly
/// (`head` must hold the table: up to [`HEAD`] bytes, or the whole file).
pub fn detect(head: &[u8], len: u64) -> Option<Kind> {
    detect_at(head, len, None, None)
}

/// [`detect`] for a file named `name` (its path, if known) inside a container of kind `parent`
/// (if any): the one form a table alone cannot tell, a one-member raw OBT, counts under an
/// `.obt` name or inside an OBT.
pub fn detect_at(head: &[u8], len: u64, name: Option<&str>, parent: Option<Kind>) -> Option<Kind> {
    if head.starts_with(b"CRAG") {
        return Some(Kind::Garc);
    }
    if darc::is_darc(head) {
        return Some(Kind::Darc);
    }
    if sarc::is_sarc(head) {
        return Some(Kind::Sarc);
    }
    if narc::is_narc(head, len) {
        return Some(Kind::Narc);
    }
    if bg4::is_bg4(head, len) {
        return Some(Kind::Bg4);
    }
    if rzpk::is_rzpk(head, len) {
        return Some(Kind::Rzpk);
    }
    if lcpk::is_lcpk(head, len) {
        return Some(Kind::Lcpk);
    }
    if gfmodel::is_model_pack(head, len) {
        return Some(Kind::GfModel);
    }
    if bundle2d::is_bundle(head, len) {
        return Some(Kind::Bundle2d);
    }
    if farc::is_farc(head, len) {
        return Some(Kind::Farc);
    }
    if cpk::is_cpk(head, len) {
        return Some(Kind::Cpk);
    }
    let obt_named = name.is_some_and(|n| {
        let n = n.as_bytes();
        n.len() >= 4 && n[n.len() - 4..].eq_ignore_ascii_case(b".obt")
    });
    if obt::is_obt(head, len, obt_named || parent == Some(Kind::Obt)) {
        return Some(Kind::Obt);
    }
    let len = usize::try_from(len).ok()?;
    pack::pack_head(head, len).map(|_| Kind::Pack)
}

/// How many first bytes tell whether something that starts as `head` is a container, for the
/// kinds told by a table or a header that may run past [`HEAD`]: a BG4, RZPK, LCPK, GF model
/// pack, FARC or CPK (whose first answer may only reach the next part: ask again with that much). An OBT has no
/// magic ([`obt::head_len`]).
pub fn table_len(head: &[u8]) -> Option<usize> {
    farc::head_len(head)
        .or_else(|| cpk::head_len(head))
        .or_else(|| rzpk::head_len(head))
        .or_else(|| lcpk::head_len(head))
        .or_else(|| gfmodel::head_len(head))
        .or_else(|| bundle2d::head_len(head))
        .or_else(|| bg4::head_len(head))
}

/// The container the whole plain bytes `b` of a file or member are (named `name`, inside a
/// container of kind `parent`, as for [`detect_at`]): one [`detect_at`] tells, else an LZ chain by
/// its full check ([`lzchain::whole`]), which comes with its streams so they are not found again.
/// Only for bytes at hand in full: a chain cannot be told from a head.
pub fn detect_whole(
    b: &[u8],
    name: Option<&str>,
    parent: Option<Kind>,
) -> Option<(Kind, Option<lzchain::Chain>)> {
    if let Some(kind) = detect_at(b, b.len() as u64, name, parent) {
        return Some((kind, None));
    }
    lzchain::whole(b).map(|c| (Kind::LzChain, Some(c)))
}

/// The file size the header `head` of a `kind` container states, for the kinds that state one:
/// DARC at 0x0C, SARC at 0x08 (in its byte order), BG4 by where its data ends
/// ([`bg4::stated_len`]; `head` must hold its table).
pub fn stated_len(kind: Kind, head: &[u8]) -> Option<u64> {
    let le = |at: usize| {
        head.get(at..at + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    match kind {
        Kind::Darc => le(0x0C).map(u64::from),
        Kind::Sarc => {
            let s = head.get(8..12)?;
            let v = match head.get(6..8)? {
                [0xFE, 0xFF] => u32::from_be_bytes([s[0], s[1], s[2], s[3]]),
                _ => u32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            };
            Some(u64::from(v))
        }
        Kind::Bg4 => bg4::stated_len(head),
        _ => None,
    }
}

/// Whether a `kind` container starting as `head` is one of `len` bytes by its own header: its
/// stated file size ([`stated_len`]) is `len`, or it states none. A BLZ-packed container whose
/// raw start keeps its header states its plain size instead.
pub fn states_len(kind: Kind, head: &[u8], len: u64) -> bool {
    stated_len(kind, head).is_none_or(|n| n == len)
}

/// [`detect_at`] for a whole file of `len` bytes whose last bytes are `tail` (at least
/// [`crate::blz::TAIL`]): when they are a BLZ footer, a container counts only when its header
/// states `len` ([`states_len`]); one that states another size is the BLZ-packed form of it.
pub fn detect_file(
    head: &[u8],
    len: u64,
    name: Option<&str>,
    parent: Option<Kind>,
    tail: &[u8],
) -> Option<Kind> {
    let kind = detect_at(head, len, name, parent)?;
    (wrap::by_footer(tail, len).is_none() || states_len(kind, head, len)).then_some(kind)
}

/// What a file or member that holds no container says: `at` names it.
pub fn none_found(at: &str) -> ArchiveError {
    ArchiveError::Missing(format!(
        "{at}: no container found (GARC, pack, SARC, NARC, DARC, OBT, BG4, RZPK, LCPK, GF model pack, 2D bundle, FARC, LZ chain or CPK)"
    ))
}

/// [`none_found`] for a file or member whose first bytes are `head`, with the reason when it is a
/// CPK this crate does not open (an encrypted table, a mode other than ID: [`cpk::refused`]).
pub fn none_found_in(at: &str, head: &[u8]) -> ArchiveError {
    match cpk::refused(head) {
        Some(why) => ArchiveError::format("CPK", format!("{at}: {why}")),
        None => none_found(at),
    }
}

pub(crate) fn no_member(at: &str) -> ArchiveError {
    ArchiveError::Missing(format!("{at} is no member"))
}

/// `n` bytes as MiB, for messages.
pub(crate) fn mib(n: u64) -> String {
    format!("{} MiB", n.div_ceil(1 << 20))
}

/// The data of `b` laid out again after what `out` holds: the members at `ranges` (absolute, in
/// `b`, none before `from`) in their order, each with the original gap before it (its tail, zeros
/// in front when the gap grows) and the bytes in `new` swapped in. A member pushed past its place
/// moves it and all after it by a multiple of `step`, so each keeps its alignment up to `step`;
/// what follows the last member is kept. Gives each member's new absolute range.
pub(crate) fn lay_out(
    out: &mut Vec<u8>,
    b: &[u8],
    from: u64,
    ranges: &[Range<u64>],
    new: &[Option<&[u8]>],
    step: u64,
    what: &'static str,
) -> Result<Vec<(u64, u64)>, ArchiveError> {
    let mut shift = out.len() as u64 - from;
    let mut order_of: Vec<usize> = (0..ranges.len()).collect();
    order_of.sort_by_key(|&i| (ranges[i].start, ranges[i].end, i));
    let mut placed = vec![(0u64, 0u64); ranges.len()];
    let mut prev_end = from;
    for &i in &order_of {
        let r = &ranges[i];
        if r.start < prev_end {
            return Err(ArchiveError::format(
                what,
                "members overlap; it cannot be rebuilt",
            ));
        }
        let mut start = r.start + shift;
        if out.len() as u64 > start {
            let extra = (out.len() as u64 - start).next_multiple_of(step);
            shift += extra;
            start += extra;
        }
        // up to `start` with the tail of the original gap, zeros before it
        let want = start - out.len() as u64;
        let had = r.start - prev_end;
        if want > had {
            out.resize(out.len() + (want - had) as usize, 0);
            out.extend(&b[prev_end as usize..r.start as usize]);
        } else {
            out.extend(&b[(r.start - want) as usize..r.start as usize]);
        }
        match new[i] {
            Some(bytes) => out.extend(bytes),
            None => out.extend(&b[r.start as usize..r.end as usize]),
        }
        placed[i] = (start, out.len() as u64);
        prev_end = r.end;
    }
    out.extend(&b[prev_end as usize..]);
    Ok(placed)
}

/// The bytes of `range` in `r`, refused when they run past its end (nothing allocated then).
fn read_range(r: &mut (impl Read + Seek), range: Range<u64>) -> Result<Vec<u8>, ArchiveError> {
    let len = r.seek(SeekFrom::End(0))?;
    if range.start > range.end || range.end > len {
        return Err(ArchiveError::format(WHAT, "a member runs past the end"));
    }
    let n = usize::try_from(range.end - range.start)
        .map_err(|_| ArchiveError::format(WHAT, "a member too large"))?;
    r.seek(SeekFrom::Start(range.start))?;
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// All of `r`, refused when it is longer than `max`.
fn read_all(kind: Kind, r: &mut (impl Read + Seek), max: u64) -> Result<Vec<u8>, ArchiveError> {
    let len = r.seek(SeekFrom::End(0))?;
    if len > max {
        return Err(ArchiveError::format(
            WHAT,
            format!("the {} is larger than {}", kind.name(), mib(max)),
        ));
    }
    read_range(r, 0..len)
}

/// The members of the container `kind` read from `r` (`len` bytes long). Only the header and
/// tables are read; GARC sub-files come in entry order, pack members in index order, DARC files
/// in table order, SARC files in SFAT (hash) order, NARC files in BTAF order, OBT and BG4
/// members in table order (a BG4 without its empty slots; an index-only BG4 has none, its data
/// being in another file), RZPK and FARC members in table order (an empty one too, with an empty
/// range; a hashed FARC member with its hash and no name, [`farc::show_names`]), an LZ chain's
/// streams in file order (the chain read whole and checked in full, [`lzchain::scan`]).
pub fn list(kind: Kind, r: &mut (impl Read + Seek), len: u64) -> Result<Vec<Member>, ArchiveError> {
    let first = |r: &mut _, n: u64| read_range(r, 0..n.min(len));
    match kind {
        Kind::Garc => {
            let g = garc::read_tables(r)?;
            let base = g.data_offset();
            Ok(g.entries
                .iter()
                .enumerate()
                .flat_map(|(e, entry)| {
                    entry.subs.iter().enumerate().map(move |(k, s)| Member {
                        segment: address::garc_segment(e, k),
                        range: base + s.start..base + s.start + s.length,
                        name: None,
                        stated: Stated::Unsaid,
                        hash: None,
                    })
                })
                .collect())
        }
        Kind::Pack => {
            let bad = || ArchiveError::format("pack", "no pack table");
            let n = pack::head_len(&first(r, 4)?).ok_or_else(bad)?;
            let head = first(r, n as u64)?;
            let whole = usize::try_from(len).map_err(|_| bad())?;
            let p = pack::pack_head(&head, whole).ok_or_else(bad)?;
            Ok(p.members
                .iter()
                .enumerate()
                .map(|(i, m)| Member {
                    segment: i.to_string(),
                    range: m.start as u64..m.end as u64,
                    name: None,
                    stated: Stated::Unsaid,
                    hash: None,
                })
                .collect())
        }
        Kind::Darc => {
            let bad = || ArchiveError::format("DARC", "no darc header");
            let n = darc::head_len(&first(r, 0x1C)?, len).ok_or_else(bad)?;
            let head = first(r, n as u64)?;
            let whole = usize::try_from(len).map_err(|_| bad())?;
            Ok(darc::files_head(&head, whole)?
                .into_iter()
                .map(|f| Member {
                    segment: f.path.clone(),
                    range: f.offset as u64..(f.offset + f.size) as u64,
                    name: Some(f.path),
                    stated: Stated::Unsaid,
                    hash: None,
                })
                .collect())
        }
        Kind::Sarc => {
            let bad = || ArchiveError::format("SARC", "no SARC header");
            let n = sarc::head_len(&first(r, sarc::HEADER as u64)?).ok_or_else(bad)?;
            let head = first(r, n.min(sarc::MAX_HEAD) as u64)?;
            let whole = usize::try_from(len).map_err(|_| bad())?;
            let s = sarc::read_head(&head, whole)?;
            Ok(s.nodes
                .iter()
                .map(|n| Member {
                    segment: n.segment(),
                    range: s.range(n),
                    name: n.shown_name(),
                    stated: Stated::Unsaid,
                    hash: None,
                })
                .collect())
        }
        Kind::Narc => {
            let bad = || ArchiveError::format("NARC", "no NARC header");
            // the chain shows how far the tables run, a chunk at a time
            let mut head = first(r, 0x400)?;
            loop {
                let n = narc::head_len(&head, len).ok_or_else(bad)?;
                if n > narc::MAX_TABLES {
                    return Err(ArchiveError::format("NARC", "tables larger than 16 MiB"));
                }
                if n <= head.len() || head.len() as u64 >= len {
                    break;
                }
                head = first(r, n as u64)?;
            }
            let n = narc::read_head(&head, len)?;
            Ok((0..n.files.len())
                .map(|i| Member {
                    segment: n.segment(i),
                    range: n.range(&n.files[i]),
                    name: n.files[i].shown_name(),
                    stated: Stated::Unsaid,
                    hash: None,
                })
                .collect())
        }
        Kind::Obt => {
            let bad = || ArchiveError::format("OBT", "no OBT table");
            let n = obt::head_len(&first(r, 4)?).ok_or_else(bad)?;
            let head = first(r, n as u64)?;
            Ok(obt::read_head(&head, len)?
                .iter()
                .enumerate()
                .map(|(i, e)| Member {
                    segment: i.to_string(),
                    range: e.range(),
                    name: None,
                    stated: Stated::Unsaid,
                    hash: None,
                })
                .collect())
        }
        Kind::Bg4 => {
            let bad = || ArchiveError::format("BG4", "no BG4 header");
            let n = bg4::head_len(&first(r, bg4::HEADER as u64)?).ok_or_else(bad)?;
            let g = bg4::read_head(&first(r, n as u64)?, len)?;
            if g.index_only {
                return Ok(Vec::new());
            }
            Ok(g.members()
                .map(|(_, e, name)| Member {
                    segment: name.to_string(),
                    range: e.range(),
                    name: Some(name.to_string()),
                    stated: if e.packed() {
                        Stated::Packed(Wrap::Blz)
                    } else {
                        Stated::Plain
                    },
                    hash: None,
                })
                .collect())
        }
        Kind::Rzpk => {
            let bad = || ArchiveError::format("RZPK", "no RZPK header");
            let n = rzpk::head_len(&first(r, rzpk::HEADER as u64)?).ok_or_else(bad)?;
            Ok(rzpk::members(
                &rzpk::read_head(&first(r, n as u64)?, len)?.entries,
            ))
        }
        Kind::Lcpk => {
            let bad = || ArchiveError::format("LCPK", "no LCPK header");
            let n = lcpk::head_len(&first(r, lcpk::HEADER as u64)?).ok_or_else(bad)?;
            Ok(rzpk::members(&lcpk::read_head(&first(r, n as u64)?, len)?))
        }
        Kind::GfModel => {
            let bad = || ArchiveError::format("GF model pack", "no GF model pack header");
            let mut n = gfmodel::HEADER;
            // the counts, the table of names, the names
            for _ in 0..3 {
                n = gfmodel::head_len(&first(r, n as u64)?).ok_or_else(bad)?;
            }
            let head = first(r, n as u64)?;
            Ok(gfmodel::members(&gfmodel::read_head(&head, len)?))
        }
        Kind::Bundle2d => {
            let bad = || ArchiveError::format("2D bundle", "no 2D bundle header");
            let n = bundle2d::head_len(&first(r, bundle2d::HEADER as u64)?).ok_or_else(bad)?;
            let head = first(r, n as u64)?;
            Ok(bundle2d::members(&bundle2d::read_head(&head, len)?))
        }
        Kind::Farc => {
            let bad = || ArchiveError::format("FARC", "no FARC header");
            let n = farc::head_len(&first(r, farc::HEADER as u64)?).ok_or_else(bad)?;
            Ok(farc::members(&farc::read_head(&first(r, n as u64)?, len)?))
        }
        Kind::LzChain => {
            let b = read_all(kind, r, MAX_CHAIN)?;
            let c =
                lzchain::find(&b).ok_or_else(|| ArchiveError::format("LZ chain", "no LZ chain"))?;
            Ok(lzchain::members(&c))
        }
        Kind::Cpk => Ok(cpk::members(&cpk::read(r)?)),
    }
}

/// The member of `members` (as [`list`] gave them for `kind`) that `segment` names: a GARC
/// segment by its entry and sub-file (`12`, `0012` and `0012.0` name the same), a pack's, an
/// OBT's or an LZ chain's by its index, a DARC's by its exact path, a SARC's by its exact name or a `#` hash in any
/// case, a NARC's by its exact path or (nameless) its index (none when two members share the
/// segment; [`lookup`] says so), a BG4's by its exact name (none when two share it), an RZPK's by
/// its name or, numbered, its index ([`rzpk::index_of`]), a FARC's likewise ([`farc::index_of`]; a
/// hashed one's always by its index).
pub fn find<'a>(kind: Kind, members: &'a [Member], segment: &str) -> Option<&'a Member> {
    match kind {
        Kind::Garc => {
            let want = address::garc_entry(segment)?;
            let at = members
                .binary_search_by_key(&want, |m| {
                    address::garc_entry(&m.segment).unwrap_or_default()
                })
                .ok()?;
            members.get(at)
        }
        Kind::Pack | Kind::Obt | Kind::LzChain | Kind::Cpk => {
            members.get(address::number(segment)?)
        }
        // a NARC whose members show no name is numbered like a pack
        Kind::Narc => {
            let numbered = members.iter().all(|m| m.name.is_none());
            let segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
            let i = narc::pick(&segments, numbered, segment).ok()??;
            members.get(i)
        }
        Kind::Sarc => {
            let segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
            match sarc::named_by(&segments, segment)[..] {
                [i] => members.get(i),
                _ => None,
            }
        }
        Kind::Darc => members.iter().find(|m| m.segment == segment),
        Kind::Rzpk | Kind::Lcpk | Kind::GfModel | Kind::Bundle2d => {
            rzpk::index_of(members, segment).and_then(|i| members.get(i))
        }
        Kind::Farc => farc::index_of(members, segment).and_then(|i| members.get(i)),
        Kind::Bg4 => {
            let mut named = members.iter().filter(|m| m.segment == segment);
            named.next().filter(|_| named.next().is_none())
        }
    }
}

/// The stored bytes of `m` (a member [`list`] gave) from `r`: every kind reads a member by its
/// range, so `kind` is not used.
pub fn read(_kind: Kind, r: &mut (impl Read + Seek), m: &Member) -> Result<Vec<u8>, ArchiveError> {
    read_range(r, m.range.clone())
}

/// The container `kind` read from `src` written to `out` with the members in `replace` (keyed by
/// segment, as stored bytes) swapped in; see [`rebuild_within`].
pub fn rebuild(
    kind: Kind,
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    out: &mut impl Write,
) -> Result<(), ArchiveError> {
    rebuild_within(kind, src, replace, out, u64::MAX)
}

/// A writer that refuses to take more than `left` bytes.
struct Limited<'a, W: Write> {
    out: &'a mut W,
    left: u64,
    hit: bool,
}

impl<W: Write> Write for Limited<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() as u64 > self.left {
            self.hit = true;
            return Err(std::io::Error::other("the limit is reached"));
        }
        self.left -= buf.len() as u64;
        self.out.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// [`rebuild`], refused when the result would be larger than `max`. A GARC, a BG4 and a FARC stream their
/// untouched data from `src`; a pack, DARC, SARC, NARC, OBT or RZPK (at most `max` bytes) is read
/// whole. A pack's size is
/// checked before it is built. A key naming no member is an error (a new SARC member is added by
/// [`sarc::rebuild`]).
pub fn rebuild_within(
    kind: Kind,
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    out: &mut impl Write,
    max: u64,
) -> Result<(), ArchiveError> {
    rebuild_stated(kind, src, replace, &BTreeMap::new(), out, max)
}

/// [`rebuild_within`] with how some of the new members are stored (by segment), for a table that
/// says so (a BG4's bit 31: [`Stated::Packed`] sets it, [`Stated::Plain`] clears it); for a member
/// left out the table's own rule applies ([`bg4::rewrite`]). Other kinds do not use it.
pub fn rebuild_stated(
    kind: Kind,
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    stated: &BTreeMap<String, Stated>,
    out: &mut impl Write,
    max: u64,
) -> Result<(), ArchiveError> {
    let too_large = |limit: u64| {
        ArchiveError::format(
            WHAT,
            format!("the {} would be larger than {}", kind.name(), mib(limit)),
        )
    };
    match kind {
        Kind::Garc => {
            src.seek(SeekFrom::Start(0))?;
            let g = garc::read_tables(src)?;
            let mut keyed = BTreeMap::new();
            for (segment, bytes) in replace {
                let key = address::garc_entry(segment)
                    .filter(|&(e, s)| g.sub(e, s).is_some())
                    .ok_or_else(|| no_member(segment))?;
                keyed.insert(key, bytes.clone());
            }
            let mut w = Limited {
                out,
                left: max,
                hit: false,
            };
            match garc::rewrite(src, &g, &keyed, &mut w) {
                Err(ArchiveError::Io(_)) if w.hit => Err(too_large(max)),
                done => done,
            }
        }
        Kind::Pack => {
            let b = read_all(kind, src, max)?;
            let p = pack::pack(&b).ok_or_else(|| ArchiveError::format("pack", "no pack table"))?;
            let mut keyed = BTreeMap::new();
            for (segment, bytes) in replace {
                let i = address::number(segment)
                    .filter(|&i| i < p.members.len())
                    .ok_or_else(|| no_member(segment))?;
                keyed.insert(i, bytes.clone());
            }
            let lens = keyed.iter().map(|(i, b)| (*i, b.len() as u64)).collect();
            let limit = max.min(u64::from(u32::MAX));
            if pack::rebuilt_len(&p, &lens) > limit {
                return Err(too_large(limit));
            }
            out.write_all(&pack::rebuild_pack(&b, &p, &keyed))?;
            Ok(())
        }
        Kind::Darc => {
            let mut b = read_all(kind, src, max)?;
            for (segment, bytes) in replace {
                let f = darc::files(&b)?
                    .into_iter()
                    .find(|f| f.path == *segment)
                    .ok_or_else(|| no_member(segment))?;
                b = darc::resized(&b, &f, bytes)?;
                if b.len() as u64 > max {
                    return Err(too_large(max));
                }
            }
            out.write_all(&b)?;
            Ok(())
        }
        Kind::Sarc => {
            let b = read_all(kind, src, max)?;
            let new = sarc::rebuild(&b, replace, &BTreeMap::new())?;
            if new.len() as u64 > max {
                return Err(too_large(max));
            }
            out.write_all(&new)?;
            Ok(())
        }
        Kind::Narc => {
            let b = read_all(kind, src, max)?;
            let new = narc::rebuild(&b, replace)?;
            if new.len() as u64 > max {
                return Err(too_large(max));
            }
            out.write_all(&new)?;
            Ok(())
        }
        Kind::Obt => {
            let b = read_all(kind, src, max)?;
            out.write_all(&obt::rebuild(&b, replace, max)?)?;
            Ok(())
        }
        Kind::Bg4 => bg4::rewrite(src, replace, stated, out, max),
        Kind::Farc => farc::rewrite(src, replace, out, max),
        Kind::Cpk => cpk::rewrite(src, replace, stated, out, max),
        Kind::LzChain => {
            let b = read_all(kind, src, MAX_CHAIN)?;
            out.write_all(&lzchain::rebuild(&b, replace, max)?)?;
            Ok(())
        }
        Kind::Rzpk => {
            let b = read_all(kind, src, max)?;
            out.write_all(&rzpk::rebuild(&b, replace, max)?)?;
            Ok(())
        }
        Kind::Lcpk => {
            let b = read_all(kind, src, max)?;
            out.write_all(&lcpk::rebuild(&b, replace, max)?)?;
            Ok(())
        }
        Kind::GfModel => {
            let b = read_all(kind, src, max)?;
            out.write_all(&gfmodel::rebuild(&b, replace, max)?)?;
            Ok(())
        }
        Kind::Bundle2d => {
            let b = read_all(kind, src, max)?;
            out.write_all(&bundle2d::rebuild(&b, replace, max)?)?;
            Ok(())
        }
    }
}

/// How the stored bytes `stored` that packing `plain_len` plain bytes with `w` gave
/// ([`wrap::pack`]) are stored: [`Stated::Plain`] when BLZ or CRILAYLA could not shrink them and
/// kept them as they are (their streams are always shorter than their plain bytes), else packed
/// with `w`. Nothing
/// packs to nothing ([`wrap::pack`]), and zero bytes are no BLZ stream: an empty member is plain,
/// so a BG4's bit 31 never sits over bytes the game cannot unpack.
pub fn stored_as(w: Wrap, plain_len: usize, stored: &[u8]) -> Stated {
    if matches!(w, Wrap::Crilayla | Wrap::Blz) && stored.len() >= plain_len {
        Stated::Plain
    } else {
        Stated::Packed(w)
    }
}

/// How far past its stream a packed member of a `kind` container (listed as `members`) may carry
/// zero padding: a pack member runs to the next one, so up to the pack's alignment (real packs
/// use 4 or 0x80); 0 where [`wrap::detect`]'s own slack of three bytes applies.
pub fn padding(kind: Kind, members: &[Member]) -> usize {
    match kind {
        Kind::Pack => padding_of(members.iter().map(|m| m.range.start)),
        _ => 0,
    }
}

/// The padding the members of a pack starting at `starts` may carry: the largest power of two
/// (up to 0x1000) every start is a multiple of; 0 for no members.
pub fn padding_of(starts: impl IntoIterator<Item = u64>) -> usize {
    starts
        .into_iter()
        .map(|s| 1usize << s.trailing_zeros().min(12))
        .min()
        .unwrap_or(0)
}

/// A member's stored bytes as plain ones and how they were packed, by [`member_wrap`]'s rule
/// (`padding` as [`padding`] gives it, `stated` the member's [`Member::stated`]): its claimed size
/// checked against `max` before anything is unpacked, so a header claiming 4 GiB allocates nothing.
pub fn plain_member(
    padding: usize,
    stated: Stated,
    stored: Vec<u8>,
    max: u64,
) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    match unpack_member(padding, stated, &stored, max)? {
        Unpacked::Packed(w, plain) => Ok((Some(w), plain)),
        Unpacked::Plain => Ok((None, stored)),
        Unpacked::TooLarge(..) => Err(too_large(max)),
    }
}

/// What [`unpack_member`] found of a member's stored bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unpacked {
    /// Not packed: its plain bytes are its stored ones.
    Plain,
    /// Packed with the codec, and its plain bytes.
    Packed(Wrap, Vec<u8>),
    /// A sound stream of the codec whose header claims more plain bytes than the bound, nothing
    /// unpacked.
    TooLarge(Wrap, u64),
}

/// [`member_wrap`]'s rule and the unpack in one, its claimed size checked against `max` before
/// anything is unpacked (as it is only for a sound stream). A BLZ stream is walked once, decoded
/// as it is checked: its plain length, bounded by `max`, is allocated first. Any other codec is
/// checked by its start and unpacked.
pub fn unpack_member(
    padding: usize,
    stated: Stated,
    stored: &[u8],
    max: u64,
) -> Result<Unpacked, ArchiveError> {
    unpacked(padding, stated, stored, Some(max))
}

/// [`unpack_member`]; with no `max`, a BLZ stream is walked before its output is made
/// ([`wrap::unpack_blz`]), so a broken one allocates nothing.
fn unpacked(
    padding: usize,
    stated: Stated,
    stored: &[u8],
    max: Option<u64>,
) -> Result<Unpacked, ArchiveError> {
    let blz = match stated {
        Stated::Plain => return Ok(Unpacked::Plain),
        Stated::Packed(Wrap::Blz) => true,
        Stated::Packed(Wrap::Zlib) => return Ok(unpack_zlib(stored, max)),
        Stated::Packed(Wrap::Crilayla) => return Ok(unpack_crilayla(stored, max)),
        // `detect` past the start says BLZ or nothing, neither of which is `w`
        Stated::Packed(w) => {
            return unpack_within(
                (wrap::by_start(stored) == Some(w)).then_some(w),
                stored,
                max,
            );
        }
        Stated::Unsaid => match wrap::by_start(stored) {
            Some(w) => return unpack_within(Some(w), stored, max),
            None => wrap::may_be_blz(stored),
        },
    };
    if blz && let Some(f) = crate::blz::footer_of(stored) {
        let n = f.plain_len as u64;
        match max {
            Some(max) if n > max => {
                if crate::blz::is_blz(stored) {
                    return Ok(Unpacked::TooLarge(Wrap::Blz, n));
                }
            }
            Some(_) => {
                if let Some(plain) = wrap::unpack_blz_checked(stored) {
                    return Ok(Unpacked::Packed(Wrap::Blz, plain));
                }
            }
            None => {
                if let Some(plain) = wrap::unpack_blz(stored) {
                    return Ok(Unpacked::Packed(Wrap::Blz, plain));
                }
            }
        }
    }
    match stated {
        Stated::Unsaid if padding > 4 => unpack_within(wrap::padded(stored, padding), stored, max),
        _ => Ok(Unpacked::Plain),
    }
}

/// `stored` as a stated zlib member: a bare stream states no size, so it is unpacked up to `max`
/// (at most [`zlib::MAX_MEMBER`]) and is too large past it; bytes that are no whole stream are
/// shown as stored.
fn unpack_zlib(stored: &[u8], max: Option<u64>) -> Unpacked {
    let limit = max.map_or(zlib::MAX_MEMBER, |m| {
        usize::try_from(m)
            .unwrap_or(usize::MAX)
            .min(zlib::MAX_MEMBER)
    });
    match zlib::decompress_within(stored, limit) {
        Ok(Some(plain)) => {
            wrap::note_unpack(plain.len());
            Unpacked::Packed(Wrap::Zlib, plain)
        }
        Ok(None) => Unpacked::TooLarge(Wrap::Zlib, limit as u64 + 1),
        Err(_) => Unpacked::Plain,
    }
}

/// `stored` as a stated CRILAYLA member: its header's plain size checked against `max` (at most
/// 64 MiB) before anything is unpacked; bytes that are no whole stream are shown as stored.
fn unpack_crilayla(stored: &[u8], max: Option<u64>) -> Unpacked {
    if !crilayla::is_crilayla(stored, stored.len() as u64) {
        return Unpacked::Plain;
    }
    let n = crilayla::plain_len(stored).unwrap_or(0);
    let max = max.unwrap_or(crate::members::MAX_MEMBER);
    if n > max {
        return Unpacked::TooLarge(Wrap::Crilayla, n);
    }
    match crilayla::decompress_within(stored, max) {
        Ok(plain) => {
            wrap::note_unpack(plain.len());
            Unpacked::Packed(Wrap::Crilayla, plain)
        }
        Err(_) => Unpacked::Plain,
    }
}

/// `stored` unpacked as `w`, when it is packed, its claimed size checked against `max` first.
fn unpack_within(
    w: Option<Wrap>,
    stored: &[u8],
    max: Option<u64>,
) -> Result<Unpacked, ArchiveError> {
    let Some(w) = w else {
        return Ok(Unpacked::Plain);
    };
    let n = wrap::unpacked_len(w, stored).unwrap_or(0);
    if max.is_some_and(|max| n > max) {
        return Ok(Unpacked::TooLarge(w, n));
    }
    Ok(Unpacked::Packed(w, wrap::unpack(w, stored)?))
}

fn too_large(max: u64) -> ArchiveError {
    ArchiveError::format(
        WHAT,
        format!("the member unpacks to more than {}", mib(max)),
    )
}

/// How a member stored as `stored` in a container whose members carry `padding` bytes
/// ([`padding`]) and whose table says `stated` of it ([`Member::stated`]) is packed: the one rule
/// the walk and the kind pass share. Where the table says, it decides: a plain member is never
/// seen through, a packed one only when its bytes are a sound stream of the codec stated.
pub fn member_wrap(padding: usize, stated: Stated, stored: &[u8]) -> Option<Wrap> {
    match stated {
        Stated::Plain => None,
        Stated::Packed(Wrap::Blz) => crate::blz::is_blz(stored).then_some(Wrap::Blz),
        Stated::Packed(Wrap::Zlib) => zlib::validate(stored).is_ok().then_some(Wrap::Zlib),
        Stated::Packed(Wrap::Crilayla) => {
            crilayla::validate(stored).is_ok().then_some(Wrap::Crilayla)
        }
        Stated::Packed(w) => (wrap::detect(stored) == Some(w)).then_some(w),
        Stated::Unsaid if padding > 4 => wrap::detect_padded(stored, padding),
        Stated::Unsaid => wrap::detect(stored),
    }
}

/// A member's stored bytes unpacked by [`member_wrap`]'s rule: `None` when it is not packed (its
/// plain bytes are `stored` itself, nothing copied).
pub fn unwrap_member(
    padding: usize,
    stated: Stated,
    stored: &[u8],
) -> Result<Option<(Wrap, Vec<u8>)>, ArchiveError> {
    Ok(match unpacked(padding, stated, stored, None)? {
        Unpacked::Packed(w, plain) => Some((w, plain)),
        // no bound, nothing is too large
        Unpacked::Plain | Unpacked::TooLarge(..) => None,
    })
}

/// The members `segments` name in the container `kind` read from `src` (`len` bytes), each as
/// [`list`] gives it (so with its own spelling of the segment), and the container's
/// [`padding`]. A GARC's sub-files come straight from its tables, never listed one by one. `at`
/// names the container in errors; a segment naming nothing is [`ArchiveError::Missing`].
pub fn lookup(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segments: &[&str],
    at: &str,
) -> Result<(Vec<Member>, usize), ArchiveError> {
    let missing = |segment: &str| no_member(&format!("{at}{}{segment}", address::JOIN));
    if kind == Kind::Garc {
        let g = garc::read_tables(src)?;
        let mut out = Vec::with_capacity(segments.len());
        for &segment in segments {
            let (e, k) = address::garc_entry(segment).ok_or_else(|| missing(segment))?;
            let s = g.sub(e, k).ok_or_else(|| missing(segment))?;
            let start = g.data_offset() + s.start;
            out.push(Member {
                segment: address::garc_segment(e, k),
                range: start..start + s.length,
                name: None,
                stated: Stated::Unsaid,
                hash: None,
            });
        }
        return Ok((out, 0));
    }
    let members = list(kind, src, len)?;
    let found = segments
        .iter()
        .map(|&segment| {
            let n = match kind {
                Kind::Sarc => {
                    let segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
                    sarc::named_by(&segments, segment).len()
                }
                Kind::Narc | Kind::Bg4 => members.iter().filter(|m| m.segment == segment).count(),
                _ => 0,
            };
            if n > 1 {
                return Err(sarc::ambiguous(
                    kind.name(),
                    &format!("{at}{}{segment}", address::JOIN),
                    n,
                ));
            }
            find(kind, &members, segment)
                .cloned()
                .ok_or_else(|| missing(segment))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((found, padding(kind, &members)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{darc_bytes, garc_bytes, pack_bytes, sarc_bytes};
    use std::io::Cursor;

    fn listed(kind: Kind, b: &[u8]) -> Vec<Member> {
        list(kind, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(kind: Kind, b: &[u8], replace: &[(&str, &[u8])]) -> Vec<u8> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        rebuild(kind, &mut Cursor::new(b), &replace, &mut out).unwrap();
        out
    }

    fn samples() -> Vec<(Kind, Vec<u8>)> {
        vec![
            (
                Kind::Garc,
                garc_bytes(
                    0x0400,
                    4,
                    &[
                        vec![(0, b"zero".to_vec(), 0)],
                        vec![(0, b"one".to_vec(), 0), (2, b"one.1".to_vec(), 0)],
                    ],
                ),
            ),
            (Kind::Pack, pack_bytes(b"PK", 4, &[b"a", b"bb", b"ccc"])),
            (
                Kind::Darc,
                darc_bytes(&[("x/0012", vec![1; 5]), ("12", vec![2; 7])]),
            ),
            (
                Kind::Sarc,
                sarc_bytes(true, 4, &[("x/0012", &[1; 5]), ("12", &[2; 7])]),
            ),
        ]
    }

    #[test]
    fn each_kind_is_detected_listed_and_rebuilt_unchanged() {
        for (kind, b) in samples() {
            assert_eq!(detect(&b, b.len() as u64), Some(kind));
            let members = listed(kind, &b);
            assert!(!members.is_empty());
            for m in &members {
                assert!(m.is_addressable());
                assert_eq!(find(kind, &members, &m.segment), Some(m));
                let bytes = read(kind, &mut Cursor::new(&b), m).unwrap();
                assert_eq!(bytes.len() as u64, m.len());
            }
            assert_eq!(rebuilt(kind, &b, &[]), b, "{kind:?} unchanged");
        }
        assert_eq!(detect(b"CGFX\xff\xfe", 6), None);
        assert_eq!(detect(b"darc\xfe\xff", 6), None, "no 3DS DARC");
        // a BLZ-packed DARC keeps its first bytes plain, but not its header size
        let mut blz = crate::testing::darc_bytes(&[("a.bin", b"x".to_vec())]);
        blz[6..8].copy_from_slice(&0x111Cu16.to_le_bytes());
        assert_eq!(
            detect(&blz, blz.len() as u64),
            None,
            "header size other than 0x1C"
        );
        assert_eq!(detect(&[], 0), None);
    }

    #[test]
    fn segments_name_members_by_their_container() {
        let (_, garc) = samples().remove(0);
        let m = listed(Kind::Garc, &garc);
        let seg: Vec<&str> = m.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(seg, ["0000", "0001", "0001.1"]);
        assert_eq!(find(Kind::Garc, &m, "1.1"), Some(&m[2]));
        assert_eq!(find(Kind::Garc, &m, "0001.0"), Some(&m[1]));
        assert_eq!(find(Kind::Garc, &m, "0002"), None);
        let new = rebuilt(Kind::Garc, &garc, &[("0001.1", b"changed")]);
        let n = listed(Kind::Garc, &new);
        assert_eq!(
            read(Kind::Garc, &mut Cursor::new(&new), &n[2]).unwrap(),
            b"changed"
        );
        assert_eq!(
            read(Kind::Garc, &mut Cursor::new(&new), &n[0]).unwrap(),
            b"zero"
        );
        let darc = darc_bytes(&[("0012", vec![1; 5]), ("12", vec![2; 7])]);
        let m = listed(Kind::Darc, &darc);
        assert_eq!(find(Kind::Darc, &m, "0012").unwrap().len(), 5);
        assert_eq!(find(Kind::Darc, &m, "12").unwrap().len(), 7);
        assert_eq!(m[0].name.as_deref(), Some("0012"));
        let mut out = Vec::new();
        let bad = BTreeMap::from([("9".to_string(), Vec::new())]);
        for (kind, b) in samples() {
            assert!(rebuild(kind, &mut Cursor::new(&b), &bad, &mut out).is_err());
        }
    }

    #[test]
    fn a_rebuild_too_large_is_refused() {
        let b = pack_bytes(b"PK", 4, &[b"a", b"bb"]);
        let big = BTreeMap::from([("0".to_string(), vec![0u8; 100])]);
        let mut out = Vec::new();
        let err = rebuild_within(Kind::Pack, &mut Cursor::new(&b), &big, &mut out, 64).unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err}");
        assert!(out.is_empty(), "refused before it is built");
        let garc = garc_bytes(0x0400, 4, &[vec![(0, b"zero".to_vec(), 0)]]);
        let big = BTreeMap::from([("0000".to_string(), vec![0u8; 100])]);
        let err = rebuild_within(Kind::Garc, &mut Cursor::new(&garc), &big, &mut out, 64);
        assert!(err.unwrap_err().to_string().contains("larger than"));
    }

    #[test]
    fn a_packed_blz_member_is_walked_once() {
        let plain = b"some member text, some more member text ".repeat(50);
        let stored = crate::testing::blz_bytes(&plain);
        for stated in [Stated::Packed(Wrap::Blz), Stated::Unsaid] {
            let (walks, _) = wrap::decoded_so_far();
            let (unpacks, _) = wrap::unpacked_so_far();
            let got = plain_member(0, stated, stored.clone(), 1 << 20).unwrap();
            assert_eq!(got, (Some(Wrap::Blz), plain.clone()), "{stated:?}");
            assert_eq!(wrap::decoded_so_far().0 - walks, 1, "{stated:?}: one walk");
            assert_eq!(
                wrap::unpacked_so_far().0 - unpacks,
                1,
                "{stated:?}: one unpack"
            );
        }
        // a stream that is no sound BLZ stays plain, and one too large is refused, as before
        let mut broken = stored.clone();
        broken[plain.len().min(stored.len()) / 2] ^= 0xFF;
        let mut bad = stored.clone();
        let n = bad.len();
        bad[n - 9] ^= 0x40;
        for b in [broken, bad] {
            let want = match member_wrap(0, Stated::Packed(Wrap::Blz), &b) {
                Some(w) => (Some(w), wrap::unpack(w, &b).unwrap()),
                None => (None, b.clone()),
            };
            assert_eq!(
                plain_member(0, Stated::Packed(Wrap::Blz), b, 1 << 20).unwrap(),
                want
            );
        }
        assert!(plain_member(0, Stated::Packed(Wrap::Blz), stored.clone(), 16).is_err());
        // an unsound stream claiming more than the limit is plain, not refused
        let mut unsound = stored.clone();
        unsound[0..4].copy_from_slice(b"\xFF\xFF\xFF\xFF");
        let n = unsound.len();
        unsound[n - 12] ^= 0x55;
        assert!(!crate::blz::is_blz(&unsound) && crate::blz::footer_of(&unsound).is_some());
        assert_eq!(
            plain_member(0, Stated::Packed(Wrap::Blz), unsound.clone(), 16).unwrap(),
            (None, unsound)
        );
        assert_eq!(
            plain_member(0, Stated::Plain, stored.clone(), 1 << 20).unwrap(),
            (None, stored)
        );
    }
}
