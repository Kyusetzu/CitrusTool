//! CRI CPK (Mario & Sonic) in ID mode, as a container kind.
//!
//! A CPK starts with `CPK `, a u32 0xFF and a u64 (little-endian) length of the `@UTF` table at
//! 0x10, the `CpkHeader` ([`crate::utf`]). Only ID mode is read: `ItocOffset` set and no
//! `TocOffset`, `EtocOffset` or `GtocOffset` ([`refused`] says "CPK mode not supported" otherwise,
//! and the file stays a file). At `ItocOffset` an `ITOC` chunk (the same 0x10-byte head) holds the
//! `CpkItocInfo` table, whose data cells `DataL` and `DataH` are sub-tables of {`ID`, `FileSize`,
//! `ExtractSize`}: 16-bit sizes in `DataL`, 32-bit in `DataH`. IDs are dense from 0; the members
//! lie in ID order from `ContentOffset`, each start aligned to `Align`, and the last ends within
//! one `Align` of the file's end (exactly at it in all the samples). There are no names: members
//! are numbered by ID ([`address::number`]).
//!
//! A member whose ExtractSize differs from its FileSize is stated as CRILAYLA
//! ([`Stated::Packed`]), else as stored ([`Stated::Plain`]). There is no CRILAYLA encoder: a
//! changed member goes back stored (ExtractSize = FileSize), unless the bytes written are a whole
//! CRILAYLA stream (a member written back as it was), whose ExtractSize is its header's.
//!
//! A rebuild streams untouched members from the source and lays the members out again in ID
//! order, each aligned; only the size cells and the header fields that follow the content
//! ([`FOLLOWS`]) are written, in place, so the tables never move. A member whose sizes would
//! outgrow a `DataL` cell is refused before anything is written: moving rows from `DataL` to
//! `DataH` is not built.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::container::{self, Member, Stated};
use crate::utf::{self, Table};
use crate::wrap::Wrap;
use crate::{ArchiveError, address, crilayla};

const WHAT: &str = "CPK";

/// The magic a CPK starts with.
pub const MAGIC: &[u8; 4] = b"CPK ";

/// The chunk head before each table: magic, u32, u64 length.
pub const HEADER: usize = 0x10;

/// The most bytes before the content a CPK may have (header and ITOC); the samples have 36 KiB.
pub const MAX_HEAD: usize = 16 << 20;

/// The largest alignment a CPK may state; the samples use 32 and 128.
pub const MAX_ALIGN: u64 = 1 << 16;

/// The most members a CPK may have; the samples have up to 4,303.
pub const MAX_MEMBERS: usize = 1 << 20;

/// The `CpkHeader` fields that follow the content, recomputed on a rebuild where the original
/// held them as the samples do: `ContentSize` (the content from `ContentOffset` to the last
/// member's end, aligned up to `Align`), `EnabledPackedSize` (the sum of ExtractSize; CRI's name
/// is the other way round) and `EnabledDataSize` (the sum of FileSize). The samples have no
/// `TotalSize` column; `FileSize` and `TotalDataSize` are zero-storage columns in all of them.
pub const FOLLOWS: [&str; 3] = ["ContentSize", "EnabledPackedSize", "EnabledDataSize"];

/// One member, in ID order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: u32,
    pub file_size: u64,
    pub extract_size: u64,
    /// Its stored bytes in the file.
    pub range: Range<u64>,
    /// In `DataH` (32-bit sizes in the samples), else in `DataL` (16-bit); a rebuild limits each
    /// size by its own cell's width.
    pub wide: bool,
    /// Where its FileSize and ExtractSize cells lie in the file.
    pub file_cell: Range<usize>,
    pub extract_cell: Range<usize>,
    /// Whether those cells are constants its table's other rows share (every member of the
    /// same size): a rebuild then keeps each size as it is or refuses.
    pub shared: bool,
}

/// A CPK's tables, read by [`read_head`].
#[derive(Debug, Clone)]
pub struct Cpk {
    pub align: u64,
    pub content_offset: u64,
    pub entries: Vec<Entry>,
    header: Table,
    /// Whether each of [`FOLLOWS`] held its value in the original.
    follows: [bool; 3],
    subs: Vec<(String, Table, usize)>,
    /// The file's length.
    pub len: u64,
}

impl Cpk {
    /// The size sub-table `name` (`DataL` or `DataH`) and where it starts in the file.
    pub fn sub_table(&self, name: &str) -> Option<(Table, usize)> {
        self.subs
            .iter()
            .find(|(n, ..)| n == name)
            .map(|(_, t, at)| (t.clone(), *at))
    }

    /// Where the last member ends (the content's start when there are none).
    fn content_end(&self) -> u64 {
        self.entries
            .last()
            .map_or(self.content_offset, |e| e.range.end)
    }
}

fn u64_le(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// The table of the chunk with `magic` at `at` in `head`, at most `room` bytes from `at`.
fn chunk(head: &[u8], at: usize, magic: &[u8; 4], room: usize) -> Result<Table, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why.to_string());
    let h = head.get(at..).ok_or_else(|| bad("a table past the head"))?;
    if !h.starts_with(magic) {
        return Err(bad("no table chunk"));
    }
    let n = u64_le(h, 8).ok_or_else(|| bad("a short chunk"))?;
    let end = (HEADER as u64)
        .checked_add(n)
        .filter(|&e| e <= room as u64 && e <= h.len() as u64)
        .ok_or_else(|| bad("a table past the head"))? as usize;
    let t = &h[HEADER..end];
    if utf::is_encrypted(t) {
        return Err(bad(
            "the @UTF table is encrypted (XOR); encrypted CPKs are not supported",
        ));
    }
    let table = utf::read(t)?;
    if table.len() > t.len() || table.rows == 0 {
        return Err(bad("a table without rows"));
    }
    Ok(table)
}

/// The `CpkHeader` of `head` and its value of `name` (0 where it has no such column).
fn field(t: &Table, head: &[u8], name: &str) -> u64 {
    t.uint(&head[HEADER..], 0, name).unwrap_or(0)
}

/// Whether the header `t` (of `head`) is in ID mode: an ITOC and no TOC, ETOC or GTOC.
fn id_mode(t: &Table, head: &[u8]) -> bool {
    field(t, head, "ItocOffset") != 0
        && ["TocOffset", "EtocOffset", "GtocOffset"]
            .iter()
            .all(|n| field(t, head, n) == 0)
}

/// How many first bytes of a CPK starting as `head` hold its tables: its header table's end
/// while `head` does not hold that table, then the ITOC's end. None for no CPK magic or tables
/// past [`MAX_HEAD`].
pub fn head_len(head: &[u8]) -> Option<usize> {
    if !head.starts_with(MAGIC) {
        return None;
    }
    let n = usize::try_from(u64_le(head, 8)?).ok()?;
    let t_end = HEADER.checked_add(n).filter(|&e| e <= MAX_HEAD)?;
    if head.len() < t_end {
        return Some(t_end);
    }
    let t = chunk(head, 0, MAGIC, MAX_HEAD).ok()?;
    let (io, is) = (field(&t, head, "ItocOffset"), field(&t, head, "ItocSize"));
    let end = io.checked_add(is).filter(|&e| e <= MAX_HEAD as u64)?;
    Some(t_end.max(end as usize))
}

/// Why a file starting as `head` (holding its tables, [`head_len`]) with a CPK magic is no CPK
/// this crate opens: an encrypted table, or a mode other than ID ("CPK mode not supported").
/// None for any other file, and for a CPK it opens.
pub fn refused(head: &[u8]) -> Option<String> {
    if !head.starts_with(MAGIC) {
        return None;
    }
    let encrypted = |at: usize| {
        at.checked_add(HEADER)
            .and_then(|from| head.get(from..))
            .is_some_and(utf::is_encrypted)
    };
    if encrypted(0) {
        return Some("the @UTF table is encrypted (XOR); encrypted CPKs are not supported".into());
    }
    let t = chunk(head, 0, MAGIC, MAX_HEAD).ok()?;
    if !id_mode(&t, head) {
        return Some("CPK mode not supported".into());
    }
    let io = usize::try_from(field(&t, head, "ItocOffset")).ok()?;
    encrypted(io)
        .then(|| "the @UTF table is encrypted (XOR); encrypted CPKs are not supported".into())
}

/// The CPK whose first bytes are `head` (its tables, [`head_len`]) and whose length is `len`,
/// checked: ID mode, dense IDs, members that fit the file in ID order from `ContentOffset`.
pub fn read_head(head: &[u8], len: u64) -> Result<Cpk, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why.to_string());
    let header = chunk(head, 0, MAGIC, MAX_HEAD)?;
    if header.name != "CpkHeader" {
        return Err(bad("no CpkHeader"));
    }
    if !id_mode(&header, head) {
        return Err(bad("CPK mode not supported"));
    }
    let f = |n: &str| field(&header, head, n);
    let align = f("Align");
    if align == 0 || !align.is_power_of_two() || align > MAX_ALIGN {
        return Err(bad("an alignment that is no power of two up to 64 KiB"));
    }
    let (io, is, co) = (f("ItocOffset"), f("ItocSize"), f("ContentOffset"));
    let t_end = HEADER as u64 + header.len() as u64;
    let itoc_end = io
        .checked_add(is)
        .ok_or_else(|| bad("an ITOC past the head"))?;
    if io < t_end || itoc_end > co || co > MAX_HEAD as u64 || co > len {
        return Err(bad("the tables do not lie before the content"));
    }
    let (io, is) = (io as usize, is as usize);
    let itoc = chunk(head, io, b"ITOC", is)?;
    let itoc_at = io + HEADER;
    let mut subs = Vec::new();
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for name in ["DataL", "DataH"] {
        let Some(range) = itoc.data(&head[itoc_at..], 0, name) else {
            continue;
        };
        if range.is_empty() {
            continue;
        }
        let at = itoc_at + range.start;
        let sub = &head[at..itoc_at + range.end];
        let t = utf::read(sub)?;
        // columns found once. Past one row the ID is stored per row (each member its own), so
        // rows are of at least its width and no more rows than the table's bytes hold; the sizes
        // may be constants all rows share (members of one size), which a rebuild keeps
        let rows = t.rows as usize;
        let integer = |n: &str| t.integer(n).ok_or_else(|| bad("a size cell not stored"));
        let idc = if rows > 1 {
            t.per_row("ID")
                .ok_or_else(|| bad("an ID not stored per row"))?
        } else {
            integer("ID")?
        };
        let (fcc, ecc) = (integer("FileSize")?, integer("ExtractSize")?);
        let shared = rows > 1 && [fcc, ecc].iter().any(|c| c.storage != utf::Storage::PerRow);
        if rows > sub.len() || entries.len() + rows > MAX_MEMBERS {
            return Err(bad("too many members"));
        }
        for r in 0..rows {
            let get = |c: &utf::Column| {
                t.row_uint(sub, c, r)
                    .ok_or_else(|| bad("a size row without its cells"))
            };
            let cell = |c: &utf::Column| {
                t.row_cell(c, r)
                    .ok_or_else(|| bad("a size cell not stored"))
            };
            let (fc, ec) = (cell(fcc)?, cell(ecc)?);
            let id = u32::try_from(get(idc)?).map_err(|_| bad("an ID past 32 bits"))?;
            // IDs are 0 to n-1: one past the members a CPK may have, or seen before, stops here
            if id as usize >= MAX_MEMBERS || !seen.insert(id) {
                return Err(bad("the IDs are not 0 to n-1"));
            }
            entries.push(Entry {
                id,
                file_size: get(fcc)?,
                extract_size: get(ecc)?,
                range: 0..0,
                wide: name == "DataH",
                file_cell: at + fc.start..at + fc.end,
                extract_cell: at + ec.start..at + ec.end,
                shared,
            });
        }
        subs.push((name.to_string(), t, at));
    }
    entries.sort_by_key(|e| e.id);
    if entries.iter().enumerate().any(|(i, e)| e.id as usize != i) {
        return Err(bad("the IDs are not 0 to n-1"));
    }
    if header.column("Files").is_some() && f("Files") != entries.len() as u64 {
        return Err(bad("Files does not count the members"));
    }
    let mut at = co;
    for e in &mut entries {
        let start = at.next_multiple_of(align);
        let end = start
            .checked_add(e.file_size)
            .filter(|&end| end <= len)
            .ok_or_else(|| bad("a member runs past the end"))?;
        e.range = start..end;
        at = end;
    }
    if len - at >= align && !entries.is_empty() {
        return Err(bad(
            "more than one alignment of bytes after the last member",
        ));
    }
    let held = FOLLOWS.map(|n| header.cell(0, n).is_some().then(|| f(n)));
    let mut c = Cpk {
        align,
        content_offset: co,
        entries,
        header,
        follows: [false; 3],
        subs,
        len,
    };
    let sizes = c.entries.iter().map(|e| (e.file_size, e.extract_size));
    let want = values(&c, c.content_end(), sizes);
    c.follows = std::array::from_fn(|i| held[i] == Some(want[i]));
    Ok(c)
}

/// The values of [`FOLLOWS`] for members of `sizes` (FileSize, ExtractSize) ending at `end`.
fn values(c: &Cpk, end: u64, sizes: impl Iterator<Item = (u64, u64)>) -> [u64; 3] {
    let (mut files, mut extracts) = (0u64, 0u64);
    for (f, e) in sizes {
        files = files.saturating_add(f);
        extracts = extracts.saturating_add(e);
    }
    let content = (end - c.content_offset).next_multiple_of(c.align);
    [content, extracts, files]
}

/// Whether `head`, the first bytes of a file of `len` bytes, is a CPK this crate opens
/// ([`read_head`]; `head` must hold its tables, [`head_len`]).
pub fn is_cpk(head: &[u8], len: u64) -> bool {
    head.starts_with(MAGIC) && read_head(head, len).is_ok()
}

/// The CPK in `src`, its tables read (never its content).
pub fn read(src: &mut (impl Read + Seek)) -> Result<Cpk, ArchiveError> {
    let len = src.seek(SeekFrom::End(0))?;
    let mut head = Vec::new();
    let mut want = HEADER as u64;
    for _ in 0..3 {
        src.seek(SeekFrom::Start(head.len() as u64))?;
        let more = want.min(len).saturating_sub(head.len() as u64);
        (&mut *src).take(more).read_to_end(&mut head)?;
        match head_len(&head) {
            Some(n) if n > head.len() && (n as u64) <= len => want = n as u64,
            _ => break,
        }
    }
    read_head(&head, len)
}

/// The members of `c`, numbered by ID.
pub(crate) fn members(c: &Cpk) -> Vec<Member> {
    c.entries
        .iter()
        .map(|e| Member {
            segment: e.id.to_string(),
            range: e.range.clone(),
            name: None,
            stated: if e.file_size == e.extract_size {
                Stated::Plain
            } else {
                Stated::Packed(Wrap::Crilayla)
            },
            hash: None,
        })
        .collect()
}

/// The ExtractSize new stored bytes `b` of a member get: a whole CRILAYLA stream's plain size
/// when `stated` says so (refused when it is none) or, said nothing of, when the member is
/// packed now (`packed`) and `b` is one; else `b`'s own length (stored). A stored member said
/// nothing of stays stored, whatever its new bytes look like, so it reads back as written.
fn extract_of(
    segment: &str,
    b: &[u8],
    stated: Option<&Stated>,
    packed: bool,
) -> Result<u64, ArchiveError> {
    let stream = || {
        crilayla::is_crilayla(b, b.len() as u64)
            .then(|| crilayla::validate(b).ok())
            .flatten()
            .and_then(|_| crilayla::plain_len(b))
    };
    match stated {
        Some(Stated::Packed(Wrap::Crilayla)) => stream().ok_or_else(|| {
            ArchiveError::format(
                WHAT,
                format!("{segment} is stated CRILAYLA but holds no whole CRILAYLA stream"),
            )
        }),
        Some(Stated::Plain) => Ok(b.len() as u64),
        _ if packed => Ok(stream().unwrap_or(b.len() as u64)),
        _ => Ok(b.len() as u64),
    }
}

/// The CPK in `src` written to `out` with the members in `replace` (keyed by ID) swapped in
/// (`stated` says how each is stored, [`extract_of`]), refused when it would be larger than
/// `max`. Untouched members are streamed from `src`; the members are laid out in ID order, each
/// aligned, zeros in the gaps that change; the size cells and [`FOLLOWS`] are written in place.
/// Every check runs before the first byte is written.
pub fn rewrite(
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    stated: &BTreeMap<String, Stated>,
    out: &mut impl Write,
    max: u64,
) -> Result<(), ArchiveError> {
    let c = read(src)?;
    let len = c.len;
    let too_large = |limit: u64| {
        ArchiveError::format(
            WHAT,
            format!("the CPK would be larger than {}", container::mib(limit)),
        )
    };
    let mut new: BTreeMap<usize, (&[u8], u64)> = BTreeMap::new();
    for (segment, bytes) in replace {
        let i = address::number(segment)
            .filter(|&i| i < c.entries.len())
            .ok_or_else(|| container::no_member(segment))?;
        let e = &c.entries[i];
        let packed = e.file_size != e.extract_size;
        let extract = extract_of(segment, bytes, stated.get(segment), packed)?;
        if new.insert(i, (bytes, extract)).is_some() {
            return Err(ArchiveError::format(
                WHAT,
                format!("{segment} and another key name the same member"),
            ));
        }
    }
    if new.is_empty() {
        if len > max {
            return Err(too_large(max));
        }
        return copy(src, 0..len, out);
    }
    let mut head = vec![0u8; c.content_offset as usize];
    src.seek(SeekFrom::Start(0))?;
    src.read_exact(&mut head)?;
    // the layout and the sizes, every check before anything is written
    let mut placed = Vec::with_capacity(c.entries.len());
    let mut at = c.content_offset;
    for (i, e) in c.entries.iter().enumerate() {
        let (size, extract) = match new.get(&i) {
            Some(&(b, x)) => (b.len() as u64, x),
            None => (e.file_size, e.extract_size),
        };
        // a size every member of its table shares stays: one member cannot change it alone
        if e.shared && (size, extract) != (e.file_size, e.extract_size) {
            return Err(ArchiveError::format(
                WHAT,
                format!(
                    "member {} would change a size its table keeps as one constant for all its members",
                    e.id
                ),
            ));
        }
        // each cell by its own width, FileSize and ExtractSize apart
        for (what, v, cell) in [
            ("FileSize", size, &e.file_cell),
            ("ExtractSize", extract, &e.extract_cell),
        ] {
            let bits = 8 * cell.len() as u32;
            if bits < 64 && v >> bits != 0 {
                let table = if e.wide { "DataH" } else { "DataL" };
                let more = if e.wide {
                    ""
                } else {
                    "; moving it to DataH is not built"
                };
                return Err(ArchiveError::format(
                    WHAT,
                    format!(
                        "member {} would outgrow its {table} {what} ({bits} bits){more}",
                        e.id
                    ),
                ));
            }
        }
        let start = at.next_multiple_of(c.align);
        at = start + size;
        if at > max {
            return Err(too_large(max));
        }
        placed.push((start, size, extract));
    }
    // the bytes after the last member: kept as they are while the content ends where it did;
    // a file padded after it is padded again, with zeros to the alignment, so it ends where
    // ContentSize says (one that ended at its last member still does)
    let old_tail = len - c.content_end();
    let moved = at != c.content_end();
    let tail = match (moved, old_tail) {
        (false, _) => old_tail,
        (true, 0) => 0,
        (true, _) => at.next_multiple_of(c.align) - at,
    };
    if at + tail > max {
        return Err(too_large(max));
    }
    for (e, &(_, size, extract)) in c.entries.iter().zip(&placed) {
        put(&mut head, &e.file_cell, size);
        put(&mut head, &e.extract_cell, extract);
    }
    let want = values(&c, at, placed.iter().map(|&(_, s, x)| (s, x)));
    for (i, name) in FOLLOWS.iter().enumerate() {
        if c.follows[i] {
            c.header.set_uint(&mut head[HEADER..], 0, name, want[i])?;
        }
    }
    out.write_all(&head)?;
    let mut prev_old = c.content_offset;
    let mut prev_new = c.content_offset;
    for (i, (e, &(start, ..))) in c.entries.iter().zip(&placed).enumerate() {
        let (old_gap, new_gap) = (e.range.start - prev_old, start - prev_new);
        if old_gap == new_gap {
            copy(src, prev_old..e.range.start, out)?;
        } else {
            fill(new_gap, out)?;
        }
        match new.get(&i) {
            Some(&(b, _)) => out.write_all(b)?,
            None => copy(src, e.range.clone(), out)?,
        }
        prev_old = e.range.end;
        prev_new = start + placed[i].1;
    }
    if moved {
        fill(tail, out)
    } else {
        copy(src, prev_old..len, out)
    }
}

/// `v` written big-endian into the cell `at` of `head` (its width checked by [`rewrite`] before
/// anything is written).
fn put(head: &mut [u8], at: &Range<usize>, v: u64) {
    let w = at.len();
    head[at.clone()].copy_from_slice(&v.to_be_bytes()[8 - w..]);
}

/// How many bytes [`rewrite`] copies at a time: it holds no more of an untouched member.
const PIECE: usize = 64 << 10;

/// The bytes of `r` in `src` to `out`, in pieces of at most [`PIECE`].
fn copy(
    src: &mut (impl Read + Seek),
    r: Range<u64>,
    out: &mut impl Write,
) -> Result<(), ArchiveError> {
    src.seek(SeekFrom::Start(r.start))?;
    let mut buf = vec![0u8; PIECE.min((r.end - r.start) as usize)];
    let mut left = r.end - r.start;
    while left > 0 {
        let k = left.min(PIECE as u64) as usize;
        src.read_exact(&mut buf[..k]).map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => {
                ArchiveError::format(WHAT, "the source ended early")
            }
            _ => e.into(),
        })?;
        out.write_all(&buf[..k])?;
        left -= k as u64;
    }
    Ok(())
}

fn fill(mut n: u64, out: &mut impl Write) -> Result<(), ArchiveError> {
    let zeros = [0u8; 4096];
    while n > 0 {
        let k = n.min(zeros.len() as u64);
        out.write_all(&zeros[..k as usize])?;
        n -= k;
    }
    Ok(())
}

/// Whether a CPK member starting as `head` is CRI audio: an ACB cue sheet (an `@UTF` table,
/// [`utf::looks_utf`]) or an AWB wave bank (`AFS2`). They open in hex for now.
pub fn is_cri_audio(head: &[u8]) -> bool {
    head.starts_with(b"AFS2") || utf::looks_utf(head)
}

/// One member for [`build`]: its stored bytes, its ExtractSize, and whether it goes in `DataH`.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    pub stored: &'a [u8],
    pub extract: u64,
    pub wide: bool,
}

impl<'a> Spec<'a> {
    /// A stored member in `DataL`.
    pub fn stored(stored: &'a [u8]) -> Spec<'a> {
        Spec {
            stored,
            extract: stored.len() as u64,
            wide: false,
        }
    }
}

/// A synthetic CPK in ID mode of `members` (in ID order) aligned to `align`, laid out as the
/// samples are: header table at 0x10, ITOC at 0x800 (or after the header), content aligned
/// after it, the last member ending the file. Each size table lists its rows in reverse ID
/// order. A `toc` offset other than 0 makes a CPK in another mode (for tests).
pub fn build(align: u16, toc: u64, members: &[Spec]) -> Vec<u8> {
    use utf::Type::{U16, U32};
    build_with(align, toc, members, [(U16, U16), (U32, U32)])
}

/// [`build`] with the types of the FileSize and ExtractSize cells of `DataL` and `DataH`
/// (`types[0]`, `types[1]`), for tests of other widths.
pub fn build_with(
    align: u16,
    toc: u64,
    members: &[Spec],
    types: [(utf::Type, utf::Type); 2],
) -> Vec<u8> {
    build_parts(align, toc, members, types, None)
}

/// A CPK of `members` (aligned to 0x20) whose `DataL` is the table `data_l` as it is: for tests
/// of hostile or unusual size tables.
pub fn build_with_data_l(members: &[Spec], data_l: Vec<u8>) -> Vec<u8> {
    use utf::Type::{U16, U32};
    build_parts(0x20, 0, members, [(U16, U16), (U32, U32)], Some(data_l))
}

fn build_parts(
    align: u16,
    toc: u64,
    members: &[Spec],
    types: [(utf::Type, utf::Type); 2],
    data_l: Option<Vec<u8>>,
) -> Vec<u8> {
    use utf::{Cell, Col, Storage::*, Type::*};
    let sub = |name: &str, wide: bool| -> Vec<u8> {
        let rows: Vec<(usize, &Spec)> = members
            .iter()
            .enumerate()
            .filter(|(_, m)| m.wide == wide)
            .rev()
            .collect();
        let (file_ty, extract_ty) = types[usize::from(wide)];
        let col = |n: &str, ty, f: &dyn Fn(usize, &Spec) -> u64| {
            Col::new(
                n,
                PerRow,
                ty,
                rows.iter().map(|&(i, m)| Cell::Int(f(i, m))).collect(),
            )
        };
        let cols = [
            col("ID", U16, &|i, _| i as u64),
            col("FileSize", file_ty, &|_, m| m.stored.len() as u64),
            col("ExtractSize", extract_ty, &|_, m| m.extract),
        ];
        if rows.is_empty() {
            Vec::new()
        } else {
            utf::build(name, &cols, rows.len())
        }
    };
    let (l, h) = (
        data_l.unwrap_or_else(|| sub("CpkItocL", false)),
        sub("CpkItocH", true),
    );
    let count = |wide: bool| members.iter().filter(|m| m.wide == wide).count() as u64;
    let info = utf::build(
        "CpkItocInfo",
        &[
            Col::new("FilesL", PerRow, U32, vec![Cell::Int(count(false))]),
            Col::new("FilesH", PerRow, U32, vec![Cell::Int(count(true))]),
            Col::new("DataL", PerRow, Data, vec![Cell::Data(l)]),
            Col::new("DataH", PerRow, Data, vec![Cell::Data(h)]),
        ],
        1,
    );
    let chunk = |magic: &[u8; 4], t: &[u8]| {
        let mut c = magic.to_vec();
        c.extend(0xFFu32.to_le_bytes());
        c.extend((t.len() as u64).to_le_bytes());
        c.extend(t);
        c
    };
    let itoc = chunk(b"ITOC", &info);
    let a = u64::from(align);
    let header = |itoc_at: u64, co: u64, end: u64| {
        let one = |n: &str, ty, v: u64| Col::new(n, PerRow, ty, vec![Cell::Int(v)]);
        let zero = |n: &str, ty| Col::new(n, Zero, ty, vec![]);
        let files: u64 = members.iter().map(|m| m.stored.len() as u64).sum();
        let extracts: u64 = members.iter().map(|m| m.extract).sum();
        let toc_col = if toc == 0 {
            zero("TocOffset", U64)
        } else {
            one("TocOffset", U64, toc)
        };
        utf::build(
            "CpkHeader",
            &[
                one("UpdateDateTime", U64, 1),
                zero("FileSize", U64),
                one("ContentOffset", U64, co),
                one("ContentSize", U64, (end - co).next_multiple_of(a)),
                toc_col,
                zero("EtocOffset", U64),
                one("ItocOffset", U64, itoc_at),
                one("ItocSize", U64, itoc.len() as u64),
                zero("GtocOffset", U64),
                one("EnabledPackedSize", U64, extracts),
                one("EnabledDataSize", U64, files),
                zero("TotalDataSize", U64),
                one("Files", U32, members.len() as u64),
                one("Version", U16, 7),
                one("Revision", U16, 0),
                one("Align", U16, a),
                one("CpkMode", U32, 0),
                zero("Comment", Str),
            ],
            1,
        )
    };
    let h_len = header(0, 0, 0).len() as u64;
    let itoc_at = (HEADER as u64 + h_len).next_multiple_of(16).max(0x800);
    let co = (itoc_at + itoc.len() as u64).next_multiple_of(a);
    let mut end = co;
    for m in members {
        end = end.next_multiple_of(a) + m.stored.len() as u64;
    }
    let mut out = chunk(MAGIC, &header(itoc_at, co, end));
    out.resize(itoc_at as usize, 0);
    out.extend(&itoc);
    out.resize(co as usize, 0);
    for m in members {
        out.resize((out.len() as u64).next_multiple_of(a) as usize, 0);
        out.extend(m.stored);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Cursor, Read, Seek, SeekFrom};

    use super::*;
    use crate::container::{self, Kind, Member, Stated};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{cpk_bytes, crilayla_literals};
    use crate::wrap::{self, Wrap};
    use crate::{crilayla, utf};

    fn text(n: usize, seed: u8) -> Vec<u8> {
        (0..n)
            .map(|i| b"citrus cpk members "[i % 19] ^ seed ^ (i / 89) as u8)
            .collect()
    }

    fn detect(b: &[u8]) -> Option<Kind> {
        container::detect(b, b.len() as u64)
    }

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Cpk, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn stored<'a>(b: &'a [u8], m: &Member) -> &'a [u8] {
        &b[m.range.start as usize..m.range.end as usize]
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, crate::ArchiveError> {
        let replace = replace
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Cpk, &mut Cursor::new(b), &replace, &mut out)?;
        Ok(out)
    }

    #[test]
    fn a_grown_last_member_ends_on_the_alignment_not_on_the_old_tail() {
        let mut b = cpk_bytes(0x20, &[(b"first", 5), (b"abcde", 5)]);
        // the file padded to its alignment after the last member, as CRI's tools write it
        b.resize(b.len().next_multiple_of(0x20), 0);
        let c = read_head(&b, b.len() as u64).unwrap();
        assert!(b.len() as u64 > c.content_end());
        // unchanged: byte for byte
        assert_eq!(rebuilt(&b, &[]).unwrap(), b);
        let out = rebuilt(&b, &[("1", b"abcdefghi")]).unwrap();
        assert_eq!(out.len() % 0x20, 0, "{} bytes", out.len());
        let again = read_head(&out, out.len() as u64).unwrap();
        assert_eq!(again.entries[1].file_size, 9);
        assert_eq!(
            &out[again.entries[1].range.start as usize..][..9],
            b"abcdefghi"
        );
        assert!(out[again.content_end() as usize..].iter().all(|&x| x == 0));
    }

    fn bounds(budget: &Budget) -> Bounds<'_> {
        Bounds {
            max: 1 << 26,
            budget,
            progress: &wrap::no_progress,
        }
    }

    fn segs(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    /// The three-member CPK most tests use: a small stored member (DataL), a CRILAYLA member
    /// (DataL) and a stored member past 64 KiB (DataH).
    fn three(align: u16) -> (Vec<u8>, Vec<Vec<u8>>) {
        let a = text(300, 1);
        let plain = text(900, 2);
        let c = text(70_000, 3);
        let packed = crilayla_literals(&plain);
        let b = cpk_bytes(
            align,
            &[
                (&a, a.len() as u64),
                (&packed, plain.len() as u64),
                (&c, c.len() as u64),
            ],
        );
        (b, vec![a, packed, c, plain])
    }

    fn header_uint(b: &[u8], name: &str) -> Option<u64> {
        let t = utf::read(&b[0x10..]).unwrap();
        t.uint(&b[0x10..], 0, name)
    }

    #[test]
    fn cpk_datal_datah_round_trip() {
        let (b, parts) = three(128);
        assert_eq!(detect(&b), Some(Kind::Cpk));
        assert_eq!(Kind::Cpk.name(), "CPK");
        let c = read_head(&b, b.len() as u64).unwrap();
        assert_eq!(
            c.entries.iter().map(|e| e.wide).collect::<Vec<_>>(),
            [false, false, true],
            "DataL, DataL, DataH"
        );
        let m = listed(&b);
        assert_eq!(
            m.iter().map(|m| m.segment.as_str()).collect::<Vec<_>>(),
            ["0", "1", "2"]
        );
        assert_eq!(
            m.iter().map(|m| m.stated).collect::<Vec<_>>(),
            [Stated::Plain, Stated::Packed(Wrap::Crilayla), Stated::Plain]
        );
        for (mem, want) in m.iter().zip(&parts) {
            assert_eq!(stored(&b, mem), &want[..]);
            assert_eq!(container::find(Kind::Cpk, &m, &mem.segment), Some(mem));
        }
        let (w, p) = container::plain_member(0, m[1].stated, parts[1].clone(), 1 << 20).unwrap();
        assert_eq!((w, p), (Some(Wrap::Crilayla), parts[3].clone()));
        // the same bytes where no table says CRILAYLA stay as they are
        assert_eq!(wrap::detect(&parts[1]), None);
        assert_eq!(container::member_wrap(0, Stated::Unsaid, &parts[1]), None);
        assert_eq!(rebuilt(&b, &[]).unwrap(), b, "unchanged");
        for (k, part) in ["0", "1", "2"].iter().zip(&parts) {
            assert_eq!(rebuilt(&b, &[(k, part)]).unwrap(), b, "member {k} as it is");
        }
        assert!(rebuilt(&b, &[("3", b"x")]).is_err());
        assert!(rebuilt(&b, &[("name", b"x")]).is_err());
    }

    #[test]
    fn cpk_members_in_id_order_aligned() {
        for align in [1u16, 32, 128, 2048] {
            let (b, _) = three(align);
            let c = read_head(&b, b.len() as u64).unwrap();
            assert_eq!(c.align, u64::from(align));
            let mut at = c.content_offset;
            for (i, (mem, e)) in listed(&b).iter().zip(&c.entries).enumerate() {
                assert_eq!(e.id as usize, i, "in ID order");
                at = at.next_multiple_of(u64::from(align));
                assert_eq!(mem.range.start, at, "aligned from ContentOffset");
                at = mem.range.end;
            }
            assert_eq!(at, b.len() as u64, "the last member ends the file");
        }
        // the builder writes each size table's rows in reverse: the reader sorts by ID
        let (b, _) = three(32);
        let c = read_head(&b, b.len() as u64).unwrap();
        let rows = |name: &str| -> Vec<u64> {
            let (t, at) = c.sub_table(name).unwrap();
            (0..t.rows as usize)
                .map(|r| t.uint(&b[at..], r, "ID").unwrap())
                .collect()
        };
        assert_eq!(rows("DataL"), [1, 0]);
        assert_eq!(rows("DataH"), [2]);
        // IDs not dense, a member past the end, bytes left past one alignment: no CPK
        let mut bad = b.clone();
        let (t, at) = c.sub_table("DataL").unwrap();
        let cell = t.cell(0, "ID").unwrap();
        bad[at + cell.start..at + cell.end].copy_from_slice(&7u16.to_be_bytes());
        assert_eq!(detect(&bad), None);
        let short = &b[..b.len() - 1];
        assert_eq!(detect(short), None);
        let mut long = b.clone();
        long.extend([0u8; 32]);
        assert_eq!(detect(&long), None);
        let mut slack = b.clone();
        slack.extend([0u8; 31]);
        assert_eq!(
            detect(&slack),
            Some(Kind::Cpk),
            "less than one alignment after"
        );
        // every prefix stays a file, none panics
        for n in 0..b.len() {
            let _ = detect(&b[..n]);
            let _ = read_head(&b[..n], n as u64);
            let _ = head_len(&b[..n]);
            let _ = refused(&b[..n]);
        }
    }

    #[test]
    fn cpk_nested_one_level() {
        let (inner, parts) = three(32);
        let other = text(500, 9);
        let top = cpk_bytes(
            128,
            &[(&other, other.len() as u64), (&inner, inner.len() as u64)],
        );
        let len = top.len() as u64;
        let budget = Budget::new(1 << 26);
        let b = bounds(&budget);
        let path = segs(&["1", "1"]);
        let levels = nested::open(Kind::Cpk, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[1].kind, Kind::Cpk);
        assert_eq!(levels[1].wrap, Some(Wrap::Crilayla));
        assert_eq!(levels[1].plain(), parts[3]);
        drop(levels);
        // a write one level down: the inner member goes back stored, the inner CPK grows, the
        // outer member 0 keeps its bytes
        let new = text(1500, 4);
        let mut edit = Edit::default();
        edit.set(&path, new.clone());
        let replace = nested::apply_members(
            Kind::Cpk,
            &mut Cursor::new(&top),
            len,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        let mut out = Vec::new();
        replace
            .rebuild(Kind::Cpk, &mut Cursor::new(&top), &mut out, u64::MAX)
            .unwrap();
        let after = listed(&out);
        assert_eq!(stored(&out, &after[0]), &other[..], "member 0 kept");
        let inner_now = stored(&out, &after[1]);
        let im = listed(inner_now);
        assert_eq!(im[1].stated, Stated::Packed(Wrap::Crilayla), "packed again");
        assert_eq!(
            crilayla::decompress(stored(inner_now, &im[1])).unwrap(),
            new
        );
        assert_eq!(stored(inner_now, &im[0]), &parts[0][..]);
        assert_eq!(stored(inner_now, &im[2]), &parts[2][..]);
        // the header fields follow the content at both levels
        for (b, align) in [(inner_now, 32u64), (&out[..], 128)] {
            let c = read_head(b, b.len() as u64).unwrap();
            let end = c.entries.last().unwrap().range.end;
            let files: u64 = c.entries.iter().map(|e| e.file_size).sum();
            let extracts: u64 = c.entries.iter().map(|e| e.extract_size).sum();
            assert_eq!(
                header_uint(b, "ContentSize"),
                Some((end - c.content_offset).next_multiple_of(align))
            );
            assert_eq!(header_uint(b, "EnabledDataSize"), Some(files));
            assert_eq!(header_uint(b, "EnabledPackedSize"), Some(extracts));
        }
        let inner_c = read_head(inner_now, inner_now.len() as u64).unwrap();
        assert!(inner_c.entries[1].file_size < new.len() as u64);
        assert_eq!(inner_c.entries[1].extract_size, new.len() as u64);
        let outer = read_head(&out, out.len() as u64).unwrap();
        assert_eq!(outer.entries[1].file_size, inner_now.len() as u64);
        assert_eq!(
            outer.entries[1].extract_size,
            inner_now.len() as u64,
            "stored"
        );
    }

    #[test]
    fn cpk_changed_crilayla_member_goes_back_packed() {
        let (b, parts) = three(128);
        let len = b.len() as u64;
        // packing makes a CRILAYLA stream that reads back as the new bytes
        let new = text(1200, 6);
        let packed = wrap::pack(Wrap::Crilayla, new.clone()).unwrap();
        assert!(crilayla::is_crilayla(&packed, packed.len() as u64));
        assert!(packed.len() < new.len());
        assert_eq!(crilayla::decompress(&packed).unwrap(), new);
        assert!(!wrap::stored_unpacked(Some(Wrap::Crilayla), &packed));
        assert!(!wrap::stored_unpacked(Some(Wrap::Crilayla), &parts[1]));
        // bytes that do not shrink stay plain
        let mut x = 0x2545_F491_u32;
        let noise: Vec<u8> = (0..600)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let kept = wrap::pack(Wrap::Crilayla, noise.clone()).unwrap();
        assert_eq!(kept, noise);
        assert_eq!(
            container::stored_as(Wrap::Crilayla, noise.len(), &noise),
            Stated::Plain
        );
        assert!(wrap::stored_unpacked(Some(Wrap::Crilayla), &noise));
        // unchanged plain bytes keep the original stream
        assert_eq!(
            wrap::rewrap(Some(Wrap::Crilayla), &parts[1], parts[3].clone()).unwrap(),
            parts[1]
        );
        let budget = Budget::new(1 << 26);
        let bo = bounds(&budget);
        let mut edit = Edit::default();
        edit.set(&segs(&["1"]), new.clone());
        let replace = nested::apply_members(
            Kind::Cpk,
            &mut Cursor::new(&b),
            len,
            &edit.members,
            0,
            &bo,
            "f",
        )
        .unwrap();
        let mut out = Vec::new();
        replace
            .rebuild(Kind::Cpk, &mut Cursor::new(&b), &mut out, u64::MAX)
            .unwrap();
        let m = listed(&out);
        assert_eq!(stored(&out, &m[1]), &packed[..]);
        assert_eq!(m[1].stated, Stated::Packed(Wrap::Crilayla));
        let c = read_head(&out, out.len() as u64).unwrap();
        assert_eq!(c.entries[1].file_size, packed.len() as u64);
        assert_eq!(c.entries[1].extract_size, new.len() as u64);
        assert_eq!(stored(&out, &m[0]), &parts[0][..]);
        assert_eq!(stored(&out, &m[2]), &parts[2][..]);
        // the stream written back as it was: ExtractSize from its header, the file as it was
        let mut stated = BTreeMap::new();
        stated.insert("1".to_string(), Stated::Packed(Wrap::Crilayla));
        let mut back = Vec::new();
        let replace = BTreeMap::from([("1".to_string(), parts[1].clone())]);
        container::rebuild_stated(
            Kind::Cpk,
            &mut Cursor::new(&out),
            &replace,
            &stated,
            &mut back,
            u64::MAX,
        )
        .unwrap();
        assert_eq!(back, b);
        // stated packed but no CRILAYLA stream: refused
        let replace = BTreeMap::from([("1".to_string(), new.clone())]);
        let mut x = Vec::new();
        assert!(
            container::rebuild_stated(
                Kind::Cpk,
                &mut Cursor::new(&b),
                &replace,
                &stated,
                &mut x,
                u64::MAX
            )
            .is_err()
        );
        assert!(x.is_empty());
    }

    #[test]
    fn cpk_datal_overflow_refused_before_write() {
        let (b, _) = three(128);
        let big = text(0x1_0000, 5);
        let replace = BTreeMap::from([("0".to_string(), big.clone())]);
        let mut out = Vec::new();
        let err = container::rebuild(Kind::Cpk, &mut Cursor::new(&b), &replace, &mut out)
            .unwrap_err()
            .to_string();
        assert!(err.contains("DataL"), "{err}");
        assert!(out.is_empty(), "nothing written");
        // one byte less fits
        assert!(rebuilt(&b, &[("0", &big[1..])]).is_ok());
        // a DataH member takes it
        assert!(rebuilt(&b, &[("2", &big)]).is_ok());
        // too large for `max`: refused before anything is written
        let replace = BTreeMap::from([("2".to_string(), big)]);
        let mut out = Vec::new();
        let err =
            container::rebuild_within(Kind::Cpk, &mut Cursor::new(&b), &replace, &mut out, 1000)
                .unwrap_err()
                .to_string();
        assert!(err.contains("larger than"), "{err}");
        assert!(out.is_empty());
    }

    #[test]
    fn cpk_header_size_fields_follow_content() {
        let (b, parts) = three(128);
        let grown = text(5000, 8);
        let new = rebuilt(&b, &[("0", &grown)]).unwrap();
        let c = read_head(&new, new.len() as u64).unwrap();
        let co = c.content_offset;
        assert_eq!(co, read_head(&b, b.len() as u64).unwrap().content_offset);
        let end = new.len() as u64;
        assert_eq!(
            header_uint(&new, "ContentSize"),
            Some((end - co).next_multiple_of(128))
        );
        let files: u64 = c.entries.iter().map(|e| e.file_size).sum();
        let extracts: u64 = c.entries.iter().map(|e| e.extract_size).sum();
        assert_eq!(header_uint(&new, "EnabledDataSize"), Some(files));
        assert_eq!(header_uint(&new, "EnabledPackedSize"), Some(extracts));
        assert_eq!(
            files,
            (grown.len() + parts[1].len() + parts[2].len()) as u64
        );
        // only those cells and the member's size cells differ before the content
        let t = utf::read(&b[0x10..]).unwrap();
        let mut moved: Vec<std::ops::Range<usize>> = FOLLOWS
            .iter()
            .filter_map(|n| t.cell(0, n))
            .map(|r| r.start + 0x10..r.end + 0x10)
            .collect();
        let old = read_head(&b, b.len() as u64).unwrap();
        moved.push(old.entries[0].file_cell.clone());
        moved.push(old.entries[0].extract_cell.clone());
        for i in 0..co as usize {
            if !moved.iter().any(|r| r.contains(&i)) {
                assert_eq!(new[i], b[i], "byte {i:#x} kept");
            }
        }
        assert_eq!(c.entries[0].file_size, grown.len() as u64);
        assert_eq!(c.entries[0].extract_size, grown.len() as u64);
    }

    #[test]
    fn cpk_non_id_mode_and_encrypted_table_stay_files() {
        let a = text(100, 1);
        let toc = build(32, 0x800, &[Spec::stored(&a)]);
        assert_eq!(detect(&toc), None);
        assert_eq!(refused(&toc).as_deref(), Some("CPK mode not supported"));
        let (mut b, _) = three(32);
        assert_eq!(refused(&b), None);
        let n = utf::read(&b[0x10..]).unwrap().len();
        let enc = utf::xor(&b[0x10..0x10 + n]);
        b[0x10..0x10 + n].copy_from_slice(&enc);
        assert_eq!(detect(&b), None);
        let why = refused(&b).unwrap();
        assert!(why.contains("encrypted"), "{why}");
        assert!(read_head(&b, b.len() as u64).is_err());
        assert_eq!(refused(b"not a cpk at all, a file"), None);
    }

    /// A reader that counts what it gives and the largest single read.
    struct Counted<R> {
        r: R,
        total: u64,
        largest: usize,
    }

    impl<R: Read> Read for Counted<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.r.read(buf)?;
            self.total += n as u64;
            self.largest = self.largest.max(n);
            Ok(n)
        }
    }

    impl<R: Seek> Seek for Counted<R> {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.r.seek(to)
        }
    }

    #[test]
    fn cpk_rebuild_streams_from_disk() {
        let big: Vec<Vec<u8>> = (0..4).map(|i| text(300_000, i)).collect();
        let members: Vec<(&[u8], u64)> = big.iter().map(|m| (&m[..], m.len() as u64)).collect();
        let b = cpk_bytes(128, &members);
        let new = text(1000, 9);
        let replace = BTreeMap::from([("2".to_string(), new.clone())]);
        let mut src = Counted {
            r: Cursor::new(&b),
            total: 0,
            largest: 0,
        };
        let mut out = Vec::new();
        container::rebuild(Kind::Cpk, &mut src, &replace, &mut out).unwrap();
        assert!(src.largest <= 64 << 10, "copied in pieces: {}", src.largest);
        assert!(
            src.total < b.len() as u64,
            "the replaced member is not read"
        );
        let m = listed(&out);
        assert_eq!(stored(&out, &m[2]), &new[..]);
        for i in [0, 1, 3] {
            assert_eq!(stored(&out, &m[i]), &big[i][..]);
        }
        assert!(
            crate::members::streams(Kind::Cpk),
            "a top CPK writes back streamed"
        );
    }

    #[test]
    fn cpk_through_members_in_a_project() {
        let (b, parts) = three(128);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("d.cpk"), &b).unwrap();
        let (kind, m) = crate::members::list(root, "d.cpk").unwrap();
        assert_eq!(kind, Kind::Cpk);
        assert_eq!(m.len(), 3);
        assert_eq!(crate::members::read(root, "d.cpk::1").unwrap(), parts[3]);
        let new = text(800, 7);
        assert!(crate::members::write(root, "d.cpk::1", &new).unwrap());
        let now = std::fs::read(root.join("d.cpk")).unwrap();
        let c = read_head(&now, now.len() as u64).unwrap();
        assert_eq!(c.entries[1].extract_size, new.len() as u64, "packed again");
        assert!(c.entries[1].file_size < new.len() as u64);
        assert_eq!(crate::members::read(root, "d.cpk::1").unwrap(), new);
        assert_eq!(crate::members::read(root, "d.cpk::2").unwrap(), parts[2]);
        // a restore puts the stream back with its ExtractSize: the file as it was
        assert!(crate::members::restore(root, "d.cpk::1").unwrap());
        assert_eq!(std::fs::read(root.join("d.cpk")).unwrap(), b);
        // a CPK in another mode says why it is no container
        std::fs::write(root.join("t.cpk"), build(32, 0x800, &[Spec::stored(b"x")])).unwrap();
        let err = crate::members::list(root, "t.cpk").unwrap_err().to_string();
        assert!(err.contains("CPK mode not supported"), "{err}");
    }

    #[test]
    fn cpk_hostile_cells_stay_files() {
        let (b, parts) = three(128);
        let t = utf::read(&b[0x10..]).unwrap();
        let c = read_head(&b, b.len() as u64).unwrap();
        let mut cases: Vec<Vec<u8>> = Vec::new();
        for (name, v) in [
            ("ItocOffset", u64::MAX),
            ("ItocOffset", u64::MAX - 0x0F),
            ("ItocSize", u64::MAX),
            ("ContentOffset", u64::MAX),
            ("Align", 0x8000),
            ("Align", 3),
            ("Files", 0xFFFF_FFFF),
        ] {
            let mut x = b.clone();
            t.set_uint(&mut x[0x10..], 0, name, v).unwrap();
            cases.push(x);
        }
        let mut x = b.clone();
        x[c.entries[2].file_cell.clone()].copy_from_slice(&u32::MAX.to_be_bytes());
        cases.push(x);
        let dir = tempfile::tempdir().unwrap();
        for (i, x) in cases.iter().enumerate() {
            let len = x.len() as u64;
            assert_eq!(detect(x), None, "case {i}");
            assert!(read_head(x, len).is_err(), "case {i}");
            let _ = head_len(x);
            let _ = refused(x);
            std::fs::write(dir.path().join("h.cpk"), x).unwrap();
            assert!(
                crate::members::list(dir.path(), "h.cpk").is_err(),
                "case {i}"
            );
        }
        // a huge alignment the header states as a power of two is no CPK either
        let mut x = b.clone();
        let wide = utf::build(
            "CpkHeader",
            &[utf::Col::new(
                "Align",
                utf::Storage::PerRow,
                utf::Type::U64,
                vec![utf::Cell::Int(1 << 62)],
            )],
            1,
        );
        assert!(read_head(&wide, wide.len() as u64).is_err());
        x.truncate(0x10);
        let _ = refused(&x);
        // a stored member written with bytes that are a whole CRILAYLA stream, nothing stated:
        // it stays stored, read back as written
        let stream = crilayla_literals(&text(400, 3));
        let new = rebuilt(&b, &[("0", &stream)]).unwrap();
        let m = listed(&new);
        assert_eq!(m[0].stated, Stated::Plain);
        assert_eq!(stored(&new, &m[0]), &stream[..]);
        let c = read_head(&new, new.len() as u64).unwrap();
        assert_eq!(c.entries[0].extract_size, stream.len() as u64);
        // a packed member written back as its stream, nothing stated, keeps its ExtractSize
        assert_eq!(rebuilt(&b, &[("1", &parts[1])]).unwrap(), b);
    }

    #[test]
    fn cpk_size_cells_limited_by_their_own_width() {
        use utf::Type::{U8, U16, U32};
        let a = text(200, 1);
        let plain = text(300, 2);
        let packed = crilayla_literals(&plain);
        let specs = [
            Spec::stored(&a),
            Spec {
                stored: &packed,
                extract: plain.len() as u64,
                wide: true,
            },
        ];
        // U8 cells in DataL: 255 fits, 256 is refused before anything is written
        let b = build_with(32, 0, &specs[..1], [(U8, U8), (U32, U32)]);
        assert_eq!(detect(&b), Some(Kind::Cpk));
        assert!(rebuilt(&b, &[("0", &text(255, 3))]).is_ok());
        let replace = BTreeMap::from([("0".to_string(), text(256, 3))]);
        let mut out = Vec::new();
        let err = container::rebuild(Kind::Cpk, &mut Cursor::new(&b), &replace, &mut out)
            .unwrap_err()
            .to_string();
        assert!(err.contains("FileSize") && err.contains("8 bits"), "{err}");
        assert!(out.is_empty(), "nothing written");
        // DataH with a U32 FileSize and a U16 ExtractSize: a stored member of 70,000 bytes fits
        // FileSize but not ExtractSize
        let b = build_with(32, 0, &specs, [(U16, U16), (U32, U16)]);
        assert_eq!(detect(&b), Some(Kind::Cpk));
        assert!(rebuilt(&b, &[("1", &text(0xFFFF, 4))]).is_ok());
        let replace = BTreeMap::from([("1".to_string(), text(70_000, 4))]);
        let mut out = Vec::new();
        let err = container::rebuild(Kind::Cpk, &mut Cursor::new(&b), &replace, &mut out)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("ExtractSize") && err.contains("16 bits"),
            "{err}"
        );
        assert!(out.is_empty(), "nothing written");
    }

    #[test]
    fn cpk_unchanged_rebuild_copies_in_pieces() {
        let big: Vec<Vec<u8>> = (0..2).map(|i| text(300_000, i)).collect();
        let members: Vec<(&[u8], u64)> = big.iter().map(|m| (&m[..], m.len() as u64)).collect();
        let b = cpk_bytes(128, &members);
        let mut src = Counted {
            r: Cursor::new(&b),
            total: 0,
            largest: 0,
        };
        let mut out = Vec::new();
        container::rebuild(Kind::Cpk, &mut src, &BTreeMap::new(), &mut out).unwrap();
        assert_eq!(out, b);
        assert!(src.largest <= 64 << 10, "copied in pieces: {}", src.largest);
    }

    #[test]
    fn acb_awb_tagged_cri_audio() {
        let acb = utf::build(
            "Header",
            &[utf::Col::new(
                "Name",
                utf::Storage::PerRow,
                utf::Type::Str,
                vec![utf::Cell::Str("cue".into())],
            )],
            1,
        );
        assert!(is_cri_audio(&acb));
        assert!(is_cri_audio(&acb[..0x20]), "from its head");
        assert!(is_cri_audio(b"AFS2\x01\x04\x02\0\x10\0\0\0"));
        assert!(!is_cri_audio(b"CGFX\xFF\xFE\x14\0"));
        assert!(!is_cri_audio(b"@UTF junk"));
        let (b, _) = three(32);
        assert!(!is_cri_audio(&b), "a CPK is a container");
        assert!(!is_cri_audio(&crilayla_literals(&text(300, 1))));
        assert_eq!(crilayla::MAGIC, b"CRILAYLA");
    }
}
