//! The packing around a file or member: LZ10, LZ11, Yaz0, CX LH, BLZ or NDCF. A wrapper is seen
//! by a strict check, never by a trial decode while listing: LZ11 by [`lz11::is_lz11`], LZ10 by
//! [`lz10::is_lz10`] and a stream that takes the whole file, Yaz0 by [`yaz0::is_yaz0`] (its magic
//! and a size above 0), CX LH by [`lh::is_lh`] (a type byte of 0x40 alone is no stream: "@" starts
//! text), BLZ by [`blz::is_blz`] (its footer at the end and a stream that ends exactly; it has no
//! start of its own), NDCF by its header ([`ndcf::is_ndcf`]). A bare zlib stream is never a
//! wrapper: zlib is only what a container's table says ([`Wrap::Zlib`]), and so is CRILAYLA
//! ([`Wrap::Crilayla`], a CPK member whose sizes differ). Camelot 0x60 has one type byte and no
//! magic: a whole file or member is one only by [`camelot::validate`] (its end token, exactly its
//! stated size, nothing after it); a listing sees it by a bounded prefix decode ([`head`]). A
//! changed file is packed again with the codec it had; an unchanged one keeps its bytes.

use std::io::{Read, Seek, SeekFrom};

use crate::{ArchiveError, blz, camelot, container, crilayla, lh, lz10, lz11, ndcf, yaz0, zlib};

/// How a file is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wrap {
    Lz10,
    Lz11,
    Yaz0,
    /// CX LH: LZ77 with two Huffman trees, type byte 0x40.
    Lh,
    /// BLZ: the 3DS backward LZ, told by its footer at the end.
    Blz,
    /// zlib (RFC 1950): inside the tables of RZPK and NDCF, never told by a start or an end.
    Zlib,
    /// NDCF: one zlib stream behind a 16-byte header with its magic and sizes.
    Ndcf,
    /// CRILAYLA: CRI's backward LZ inside CPK members, only ever what a CPK's table says
    /// ([`crate::crilayla`]); decoded only, a changed member goes back stored.
    Crilayla,
    /// Camelot 0x60: Camelot's LZ77, type byte 0x60 and a 24-bit size ([`crate::camelot`]),
    /// told only by its full check.
    Camelot,
}

impl Wrap {
    /// The codec's name, as the CLI and the GUI show it.
    pub fn name(self) -> &'static str {
        match self {
            Wrap::Lz10 => "LZ10",
            Wrap::Lz11 => "LZ11",
            Wrap::Yaz0 => "Yaz0",
            Wrap::Lh => "CX LH",
            Wrap::Blz => "BLZ",
            Wrap::Zlib => "zlib",
            Wrap::Ndcf => "NDCF",
            Wrap::Crilayla => "CRILAYLA",
            Wrap::Camelot => "Camelot 0x60",
        }
    }
}

/// How the whole of `b` is packed, if it is. The codecs with a start come first; BLZ, whose start
/// is the plain file's own, only when [`may_be_blz`] and its stream is sound.
pub fn detect(b: &[u8]) -> Option<Wrap> {
    by_start(b).or_else(|| (may_be_blz(b) && blz::is_blz(b)).then_some(Wrap::Blz))
}

/// The codecs with a start of their own that take the whole of `b`.
pub(crate) fn by_start(b: &[u8]) -> Option<Wrap> {
    match b.first() {
        Some(0x11) if lz11::is_lz11(b) => Some(Wrap::Lz11),
        Some(0x10) if lz10::is_whole(b) => Some(Wrap::Lz10),
        Some(b'Y') if yaz0::is_yaz0(b) => Some(Wrap::Yaz0),
        Some(0x40) if lh::is_lh(b) => Some(Wrap::Lh),
        Some(b'N') if ndcf::is_ndcf(b, b.len() as u64) => Some(Wrap::Ndcf),
        Some(&camelot::TYPE) if camelot::is_camelot(b) => Some(Wrap::Camelot),
        _ => None,
    }
}

/// Whether the whole of `b` may be BLZ before its stream is walked: a sound footer, and no start
/// as a container. A container that ends in a BLZ member is itself a sound BLZ file with a long
/// raw prefix; the check counts every OBT as hinted (a one-member raw one too, which alone is an
/// OBT only under an `.obt` name or an OBT parent), so such data stays a file wherever it is.
pub(crate) fn may_be_blz(b: &[u8]) -> bool {
    let len = b.len() as u64;
    blz::footer_of(b).is_some()
        && !container::detect_at(b, len, None, Some(container::Kind::Obt))
            .is_some_and(|k| container::states_len(k, b, len))
}

/// Whether `plain`, the first unpacked bytes (at least 16) of a file of `len` plain bytes packed
/// with `codec`, may be the kind its magic names: a CGFX or CFNT header must state `len` as its
/// file size (at 0x0C), a CTPK's data (its start at 0x08, its length at 0x0C) must end there or a
/// padding before. BLZ leaves the start of a file raw, so a magic alone shows through data of any
/// kind, and a padding could be a plain file's own: there a CTPK must end at `len`.
/// Other magics are not checked here.
pub fn inner_sound(codec: Wrap, plain: &[u8], len: u64) -> bool {
    let padding = if codec == Wrap::Blz { 0 } else { 0x7F };
    match plain.get(..4) {
        Some(b"CTPK") => {
            stated(plain).is_some_and(|n| len.checked_sub(n).is_some_and(|rest| rest <= padding))
        }
        Some(b"CGFX" | b"CFNT" | b"CFNU") => stated(plain) == Some(len),
        _ => true,
    }
}

/// Where a CGFX, CFNT or CTPK of the first bytes `b` ends by its own header.
fn stated(b: &[u8]) -> Option<u64> {
    let word = |at: usize| {
        let s = b.get(at..at + 4)?;
        Some(u64::from(u32::from_le_bytes([s[0], s[1], s[2], s[3]])))
    };
    match b.get(..4)? {
        b"CGFX" | b"CFNT" | b"CFNU" => word(12),
        b"CTPK" => Some(word(8)? + word(12)?),
        _ => None,
    }
}

/// Whether `b`, a file of `len` bytes, is a plain CGFX, CFNT or CTPK by its own header: its magic
/// and `len` as its file size. Such a file is no BLZ, whatever its last bytes look like.
pub fn plain_sound(b: &[u8], len: u64) -> bool {
    stated(b) == Some(len)
}

/// The codec of `b`, a whole file already judged packed (by its unpacked start): what [`detect`]
/// says, else what its type byte names ([`by_type`], for a stream with bytes after it).
pub fn codec_of(b: &[u8]) -> Option<Wrap> {
    detect(b).or_else(|| by_type(b))
}

/// Whether the file of `len` bytes whose last bytes are `tail` (at least [`blz::TAIL`]) may be
/// BLZ, from its footer alone: what the start-based [`by_type`] cannot see. Nothing is decoded;
/// [`detect`] on the whole file tells.
pub fn by_footer(tail: &[u8], len: u64) -> Option<Wrap> {
    blz::footer(tail, len).map(|_| Wrap::Blz)
}

/// Whether a probe that has read `head`, the first bytes of a file of `len` bytes (named `name`,
/// if known), may read the whole file when its last bytes look like a BLZ footer: at most
/// [`BLZ_HEAD_MAX`] bytes, and not when `head` already tells what the file is as [`detect`]
/// would (a container, a Yaz0 header, a plain CGFX or CFNT by its header). A container whose last
/// member is BLZ ends as a sound BLZ file, so the footer alone must not decide.
///
/// An LZ10, LZ11 or CX LH start does not tell: BLZ leaves the plain file's start raw, and only
/// the whole stream shows whether such a start takes the whole file ([`detect`] checks it before
/// BLZ). A head that merely starts as one is read whole, so listing and opening agree.
///
/// This is BLZ's one exception to "listing reads headers and tables only": BLZ is read from the
/// end, so its first plain bytes need the whole file.
pub fn may_read_whole(head: &[u8], len: u64, name: Option<&str>) -> bool {
    len <= BLZ_HEAD_MAX
        && !(head.first() == Some(&b'Y') && yaz0::is_yaz0(head))
        && !ndcf::is_ndcf(head, len)
        && !plain_sound(head, len)
        && !container::detect_at(head, len, name, None)
            .is_some_and(|k| container::states_len(k, head, len))
}

/// The most bytes a probe ([`read_head`]) reads of a file whose footer says BLZ: BLZ is read from
/// the end, so its first plain bytes need the whole file. As much as an open reads (64 MiB).
pub const BLZ_HEAD_MAX: u64 = blz::MAX as u64;

/// The most streams [`chain_len`] follows.
const MAX_CHAIN: usize = 256;

/// Whether `b` is a chain of LZ10 or LZ11 streams rather than one packed file: two or more whole
/// streams of one codec, each starting on a 4-byte step (0x00 or 0xFF between), the last ending the file
/// but for up to three bytes of padding (as [`detect`] allows). Gives the codec and how many
/// streams. Some games keep several packed archives in one file this way. Costs a walk over `b`,
/// no output.
pub fn chain_len(b: &[u8]) -> Option<(Wrap, usize)> {
    let wrap = match b.first() {
        Some(0x10) => Wrap::Lz10,
        Some(0x11) => Wrap::Lz11,
        _ => return None,
    };
    let used = |s: &[u8]| match wrap {
        Wrap::Lz10 if lz10::is_lz10(s) => lz10::validate(s).ok(),
        Wrap::Lz11 => lz11::validate(s).ok(),
        // an LZ10 start that is no stream; no Yaz0, CX LH or BLZ chain is in the samples
        Wrap::Lz10
        | Wrap::Yaz0
        | Wrap::Lh
        | Wrap::Blz
        | Wrap::Zlib
        | Wrap::Ndcf
        | Wrap::Crilayla
        | Wrap::Camelot => None,
    };
    let mut at = 0;
    let mut n = 0;
    loop {
        let rest = &b[at..];
        if rest.first() != b.first() || n == MAX_CHAIN {
            return None;
        }
        let end = at + used(rest)?;
        n += 1;
        let next = end.div_ceil(4) * 4;
        let tail = &b[end..];
        if tail.len() <= 3 && (tail.iter().all(|&c| c == 0) || tail.iter().all(|&c| c == 0xFF)) {
            return (n >= 2).then_some((wrap, n));
        }
        let gap = &b[end..next.min(b.len())];
        if next >= b.len() || !(gap.iter().all(|&c| c == 0) || gap.iter().all(|&c| c == 0xFF)) {
            return None;
        }
        at = next;
    }
}

/// Whether files packed with `w` may hold a chain of streams ([`chain_len`], [`ends_early`]):
/// LZ10 and LZ11 only. A listing need not probe a file of another codec for a second stream.
pub fn may_chain(w: Wrap) -> bool {
    matches!(w, Wrap::Lz10 | Wrap::Lz11)
}

/// Where the first LZ10 or LZ11 stream of `head` (a file's first bytes) ends, when it ends inside
/// them: its codec and the bytes it takes. Costs a walk over `head`, no output.
fn first_end(head: &[u8]) -> Option<(Wrap, usize)> {
    match by_type(head).filter(|&w| may_chain(w))? {
        Wrap::Lz10 => lz10::validate(head).ok().map(|n| (Wrap::Lz10, n)),
        _ => lz11::validate(head).ok().map(|n| (Wrap::Lz11, n)),
    }
}

/// How many first bytes of a packed file a listing reads, at most, to tell one whole stream from a
/// chain ([`ends_early`], [`chain_by_head`]): the first streams of the chains in the samples end
/// within 0.75 MiB.
pub const CHAIN_PROBE: u64 = 1 << 20;

/// From the first bytes `head` of a file of `len` bytes alone: whether its first LZ10 or LZ11
/// stream ends inside them with more than padding after it, so the file is no one whole stream
/// (a chain, or data after it). False when `head` cannot tell (the stream runs past it). For a
/// listing that reads heads only; opening a file checks the whole of it ([`detect`]).
pub fn ends_early(head: &[u8], len: u64) -> bool {
    first_end(head).is_some_and(|(_, used)| len.saturating_sub(used as u64) > 3)
}

/// From the first bytes `head` of a file of `len` bytes alone: the codec when its first stream
/// ends inside them ([`ends_early`]) and a second stream of that codec starts on the next 4-byte
/// step, 0x00 or 0xFF between, as in a chain ([`chain_len`] tells a whole file).
pub fn chain_by_head(head: &[u8], len: u64) -> Option<Wrap> {
    // one walk over the first stream: [`ends_early`] on what it found
    let (wrap, used) = first_end(head).filter(|&(_, used)| len.saturating_sub(used as u64) > 3)?;
    let next = used.div_ceil(4) * 4;
    let gap = head.get(used..next)?;
    let filled = gap.iter().all(|&c| c == 0) || gap.iter().all(|&c| c == 0xFF);
    (filled && head.get(next) == head.first()).then_some(wrap)
}

/// The codec the type byte of `b` names (0x10 LZ10, 0x11 LZ11, 0x40 CX LH, 0x60 Camelot, the
/// magics `Yaz0` and `NDCF`),
/// for content already judged packed (by [`head`] and the magic inside), or to ask whether it may
/// be packed at all: no check of the stream. BLZ has no type byte: [`by_footer`] asks for it.
pub fn by_type(b: &[u8]) -> Option<Wrap> {
    match b.first() {
        Some(0x10) => Some(Wrap::Lz10),
        Some(0x11) => Some(Wrap::Lz11),
        Some(0x40) => Some(Wrap::Lh),
        Some(&camelot::TYPE) => Some(Wrap::Camelot),
        _ if b.starts_with(b"Yaz0") => Some(Wrap::Yaz0),
        _ if b.starts_with(b"NDCF") => Some(Wrap::Ndcf),
        _ => None,
    }
}

/// How the file whose first bytes are `head` and whose length is `len` seems packed, and its
/// first `limit` unpacked bytes: for a classifier that has only the start of a file. While
/// listing this is a bounded prefix decode of `head` alone (at most `limit` bytes out), as the
/// LZ11 checks did before; a file that passes is packed or not by what the unpacked bytes are,
/// and the caller checks their magic.
///
/// LZ10 must first pass [`lz10::looks_lz10`]. LZ11 has no size bound worth checking: one
/// reference of 4 bytes makes up to 0x10110, so any size fits any length, and a claimed size of
/// 0 or a broken start unpacks to no magic. The inner magic is its plausibility check.
///
/// CX LH must first pass [`lh::looks_lh`]: its trees come before any data, so a head too short
/// to hold them (about 1.2 KiB for a full length tree) tells nothing and gives `None`.
///
/// Camelot 0x60 has nothing to check before its items: its prefix decode fails at the first item
/// that reaches before the start or past the stated size, and the inner magic does the rest. Its
/// full check ([`camelot::validate`]) is for open and write.
///
/// BLZ is read from the end: only a `head` that is the whole file ([`read_head`] reads one whose
/// footer says BLZ whole, up to [`BLZ_HEAD_MAX`]) and that [`detect`] calls BLZ gives a prefix.
pub fn head(head: &[u8], len: usize, limit: usize) -> Option<(Wrap, Vec<u8>)> {
    // one walk: the prefix decode checks the stream
    if head.len() == len
        && may_be_blz(head)
        && by_start(head).is_none()
        && let Ok(p) = blz::decompress_prefix(head, limit)
    {
        return Some((Wrap::Blz, p));
    }
    match head.first() {
        Some(0x11) => lz11::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Lz11, p)),
        Some(0x10) if lz10::looks_lz10(head, len) => lz10::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Lz10, p)),
        Some(b'Y') if yaz0::is_yaz0(head) => yaz0::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Yaz0, p)),
        Some(0x40) if lh::looks_lh(head, len) => lh::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Lh, p)),
        Some(b'N') if ndcf::is_ndcf(head, len as u64) => ndcf::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Ndcf, p)),
        Some(&camelot::TYPE) => camelot::decompress_prefix(head, limit)
            .ok()
            .map(|p| (Wrap::Camelot, p)),
        _ => None,
    }
}

/// [`head`] of the whole file `b` (`len` bytes) in rounds, each asking for more of it, every round
/// giving what [`head`] gives: a CX LH stream keeps its decoder ([`lh::Prefix`]), so its trees
/// are parsed once and each round decodes on from the last. Other codecs decode anew each round.
pub struct Rounds<'a> {
    b: &'a [u8],
    len: usize,
    lh: Option<Option<lh::Prefix<'a>>>,
}

/// [`Rounds`] over `b`, a file of `len` bytes; nothing is decoded yet.
pub fn rounds(b: &[u8], len: usize) -> Rounds<'_> {
    Rounds { b, len, lh: None }
}

impl Rounds<'_> {
    /// [`head`] of the file for `limit` bytes.
    pub fn head(&mut self, limit: usize) -> Option<(Wrap, Vec<u8>)> {
        let (b, len) = (self.b, self.len);
        // the codec [`head`] takes is LH alone when the BLZ try does not come first
        let lh = self.lh.get_or_insert_with(|| {
            let blz_first = b.len() == len && may_be_blz(b) && by_start(b).is_none();
            (!blz_first && b.first() == Some(&0x40) && lh::looks_lh(b, len))
                .then(|| lh::Prefix::new(b).ok())
                .flatten()
        });
        // a stream whose trees are broken has no head: [`head`] says so each round
        match lh {
            Some(p) => p.extend_to(limit).ok().map(|p| (Wrap::Lh, p.to_vec())),
            None => head(b, len, limit),
        }
    }
}

/// The first `base` bytes of `r`, a file of `len` bytes (`usize::MAX` when not known), for a
/// probe by [`head`], more when they start as a plausible CX LH stream: then as many as
/// [`lh::head_need`] asks for its trees (at most [`crate::container::HEAD`]), which come before
/// any data and may take more than `base`; as many as an NDCF stream's first `base` plain bytes
/// may take ([`stored_for`]), its deflate code tables coming first. A file of at most [`BLZ_HEAD_MAX`] bytes whose footer
/// says BLZ ([`by_footer`], its last bytes read first) is read whole, unless its first
/// [`container::HEAD`] bytes tell what it is ([`may_read_whole`], with `name`, the file's name or
/// path when known); those are then given. `r` starts at the file's start and is left after the
/// bytes given.
pub fn read_head(
    r: &mut (impl Read + Seek),
    base: usize,
    len: usize,
    name: Option<&str>,
) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    r.take(base as u64).read_to_end(&mut head)?;
    let whole = len as u64;
    if head.len() < len && may_read_whole(&head, whole, name) {
        let mut tail = Vec::new();
        r.seek(SeekFrom::Start(len.saturating_sub(blz::TAIL) as u64))?;
        r.take(blz::TAIL as u64).read_to_end(&mut tail)?;
        r.seek(SeekFrom::Start(head.len() as u64))?;
        if by_footer(&tail, whole).is_some() {
            // a container's table may take more than the base: decide on its head
            let more = container::HEAD.min(len).saturating_sub(head.len());
            r.take(more as u64).read_to_end(&mut head)?;
            if may_read_whole(&head, whole, name) {
                r.take((len - head.len()) as u64).read_to_end(&mut head)?;
            }
            return Ok(head);
        }
    }
    // deflate's code tables come before any data: an NDCF head is read on as far as
    // [`stored_for`] says the first `base` plain bytes may take
    if head.len() == base && ndcf::is_ndcf(&head, whole) {
        let need = stored_for(&head, len, base).min(len);
        r.take(need.saturating_sub(head.len()) as u64)
            .read_to_end(&mut head)?;
        return Ok(head);
    }
    // the header tells the offset tree's field, that field the rest
    for _ in 0..2 {
        let Some(need) = lh::head_need(&head, len).filter(|_| head.first() == Some(&0x40)) else {
            break;
        };
        let need = need.min(lh::HEAD_MAX).min(crate::container::HEAD);
        if need <= head.len() {
            break;
        }
        let had = head.len();
        r.take((need - had) as u64).read_to_end(&mut head)?;
        if head.len() < need {
            break;
        }
    }
    Ok(head)
}

/// How many stored bytes, at most, make the first `limit` unpacked bytes of a stream starting
/// as `head`, a file of `len` bytes: LZ10, LZ11 and Yaz0 store at most 9 bytes per 8, plus a
/// header; CX LH its trees ([`lh::trees_end`]) and
/// up to 21 bits a byte (the longest code its encoder writes and the samples have). A 0x40 start
/// whose size and trees [`lh::looks_lh`] does not find sound ("@" text) gets the LZ bound. A stream with longer
/// codes needs more: a caller that gets no prefix from [`head`] may read on. BLZ is only read
/// whole ([`read_head`]).
pub fn stored_for(head: &[u8], len: usize, limit: usize) -> usize {
    match by_type(head) {
        Some(Wrap::Lh) if lh::looks_lh(head, len) => lh::trees_end(head)
            .unwrap_or(lh::HEAD_MAX)
            .saturating_add(limit.saturating_mul(lh::MAX_CODE as usize) / 8)
            .saturating_add(16),
        // deflate stores at most a few bytes more than it makes, plus a block's code tables
        Some(Wrap::Ndcf) => limit.saturating_add(limit / 8 + ndcf::HEADER + 1024),
        _ => limit.saturating_add(limit / 8 + 16),
    }
}

/// How the whole of `b` is packed when it carries its own zero padding up to `align` (a pack
/// member: the stream may be followed by fewer than `align` zero bytes), if it is.
pub fn detect_padded(b: &[u8], align: usize) -> Option<Wrap> {
    detect(b).or_else(|| padded(b, align))
}

/// What [`detect_padded`] says of `b` past [`detect`]: a stream with a start of its own followed
/// by fewer than `align` zero bytes.
pub(crate) fn padded(b: &[u8], align: usize) -> Option<Wrap> {
    let padding = |used: usize| {
        let rest = &b[used..];
        rest.len() < align && rest.iter().all(|&c| c == 0)
    };
    match b.first() {
        Some(0x11) => lz11::validate(b).is_ok_and(padding).then_some(Wrap::Lz11),
        Some(0x10) if lz10::is_lz10(b) => {
            lz10::validate(b).is_ok_and(padding).then_some(Wrap::Lz10)
        }
        Some(0x40) => lh::validate(b).is_ok_and(padding).then_some(Wrap::Lh),
        _ => None,
    }
}

/// The plain bytes of `b` and how it was packed (None and `b` itself when it is not packed).
/// BLZ, which [`detect`] can only tell by walking its stream, is told and unpacked in the same
/// two walks ([`blz::decompress`]), not three.
pub fn unwrap(b: &[u8]) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    unwrap_with(b, None)
}

/// [`unwrap`] as [`detect_padded`] sees `b`.
pub fn unwrap_padded(b: &[u8], align: usize) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    unwrap_with(b, Some(align))
}

fn unwrap_with(b: &[u8], align: Option<usize>) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    let wrap = match by_start(b) {
        Some(w) => Some(w),
        None => {
            if may_be_blz(b)
                && let Some(plain) = unpack_blz(b)
            {
                return Ok((Some(Wrap::Blz), plain));
            }
            align.and_then(|a| padded(b, a))
        }
    };
    Ok(match wrap {
        Some(w) => (Some(w), unpack(w, b)?),
        None => (None, b.to_vec()),
    })
}

/// The plain bytes of `b` when the whole of it is BLZ, counted as one unpack
/// ([`unpacked_so_far`]); None when it is no sound BLZ. Its stream is walked before the output
/// is made ([`blz::decompress`]), so a broken one allocates nothing for the size it claims.
pub(crate) fn unpack_blz(b: &[u8]) -> Option<Vec<u8>> {
    let plain = blz::decompress(b).ok()?;
    note_unpack(plain.len());
    Some(plain)
}

/// [`unpack_blz`] in one walk ([`blz::decompress_checked`]), for a caller that bounded the
/// footer's plain length first.
pub(crate) fn unpack_blz_checked(b: &[u8]) -> Option<Vec<u8>> {
    let plain = blz::decompress_checked(b).ok()?;
    note_unpack(plain.len());
    Some(plain)
}

pub(crate) fn note_unpack(n: usize) {
    UNPACKED.with(|u| {
        let (count, bytes) = u.get();
        u.set((count + 1, bytes + n as u64));
    });
}

/// `b` unpacked as `wrap` (what [`detect`] or [`detect_padded`] said of it).
pub fn unpack(wrap: Wrap, b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let refuse = |e: String| ArchiveError::format("packed file", e);
    let plain = match wrap {
        Wrap::Lz11 => lz11::decompress(b).map_err(|e| refuse(e.to_string())),
        Wrap::Lz10 => lz10::decompress(b).map_err(|e| refuse(e.to_string())),
        Wrap::Yaz0 => yaz0::decompress(b).map_err(|e| refuse(e.to_string())),
        Wrap::Lh => lh::decompress(b).map_err(|e| refuse(e.to_string())),
        Wrap::Blz => blz::decompress(b).map_err(|e| refuse(e.to_string())),
        Wrap::Zlib => zlib::decompress_all(b),
        Wrap::Ndcf => ndcf::decompress(b),
        Wrap::Crilayla => crilayla::decompress(b),
        Wrap::Camelot => camelot::decompress(b),
    }?;
    note_unpack(plain.len());
    Ok(plain)
}

thread_local! {
    static UNPACKED: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
    static DECODED: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Notes one walk of a codec's stream of `b` bytes that goes through at most `bound` of them
/// ([`decoded_so_far`]): all of it for a whole decode or a check, a prefix decode about as many
/// as its plain bytes take at most.
pub(crate) fn note_decode(b: usize, bound: usize) {
    let walked = b.min(bound);
    DECODED.with(|d| {
        let (n, bytes) = d.get();
        d.set((n + 1, bytes + walked as u64));
    });
}

/// How many walks of a codec's stream (a whole decode, a prefix decode or a soundness check of
/// LZ10, LZ11, Yaz0, CX LH or BLZ) this thread has made so far, and about how many stored bytes
/// they went through: the counting hook for listing costs that are no whole unpack (a check of a
/// whole CX LH stream is one).
pub fn decoded_so_far() -> (u64, u64) {
    DECODED.with(std::cell::Cell::get)
}

/// How many whole unpacks [`unpack`] has made on this thread so far, and the plain bytes they
/// gave: the counting hook by which tests check that a listing, a walk or a write unpacks only
/// what it must (a count, not a time).
pub fn unpacked_so_far() -> (u64, u64) {
    UNPACKED.with(std::cell::Cell::get)
}

/// The plain length the header of `b` states (LZ10, LZ11 and CX LH: a 24-bit size, or 32 bits
/// after a zero one; Yaz0: 32 bits big-endian; NDCF: 32 bits at 0x08; Camelot 0x60: 24 bits, no
/// longer form), read before anything is unpacked.
pub fn plain_len(b: &[u8]) -> Option<u64> {
    if b.first() == Some(&camelot::TYPE) {
        return camelot::plain_len(b);
    }
    if let Some(n) = yaz0::size(b) {
        return Some(u64::from(n));
    }
    if let Some(n) = ndcf::plain_len(b) {
        return Some(u64::from(n));
    }
    if !matches!(b.first(), Some(0x10 | 0x11 | 0x40)) {
        return None;
    }
    let short = u32::from_le_bytes([*b.get(1)?, *b.get(2)?, *b.get(3)?, 0]);
    if short != 0 {
        return Some(u64::from(short));
    }
    Some(u64::from(u32::from_le_bytes(b.get(4..8)?.try_into().ok()?)))
}

/// The plain length `b`, packed with `wrap`, states before anything is unpacked: [`plain_len`]
/// from the header (NDCF's too), for BLZ from the footer of `b`, which must then be the whole
/// file. A bare zlib stream states none.
pub fn unpacked_len(wrap: Wrap, b: &[u8]) -> Option<u64> {
    match wrap {
        Wrap::Blz => blz::footer_of(b).map(|f| f.plain_len as u64),
        Wrap::Zlib => None,
        // only a CPK's table says CRILAYLA: never from a bare start ([`plain_len`])
        Wrap::Crilayla => crilayla::plain_len(b),
        _ => plain_len(b),
    }
}

/// `plain` packed the way `original` was (`wrap` is what [`detect`] said of it): `original`
/// itself when `plain` is what it unpacks to, so untouched packed data keeps its bytes. A Yaz0
/// file packed anew keeps the 8 header bytes after its size. BLZ data that BLZ cannot shrink is
/// stored as it is ([`pack`]): the result then reads back as not packed, which a caller should
/// tell the user ([`stored_unpacked`]).
/// Refused where the codec has no form for `plain` (NDCF past 64 MiB).
pub fn rewrap(
    wrap: Option<Wrap>,
    original: &[u8],
    plain: Vec<u8>,
) -> Result<Vec<u8>, ArchiveError> {
    rewrap_with(wrap, original, plain, &no_progress)
}

/// `packed` with the header bytes of `original` that the codec keeps (Yaz0: the 8 after the
/// size), or its padding (CX LH: zeros to 32 bytes when `original` is a multiple of 32 long, as
/// some titles pad every file; [`lh::compress`] pads to 4).
pub fn keep_header(wrap: Wrap, original: &[u8], mut packed: Vec<u8>) -> Vec<u8> {
    match wrap {
        Wrap::Yaz0 if packed.len() >= yaz0::HEADER && yaz0::is_yaz0(original) => {
            packed[8..16].copy_from_slice(&original[8..16]);
        }
        Wrap::Lh
            if !packed.is_empty()
                && original.first() == Some(&0x40)
                && original.len() % 32 == 0 =>
        {
            packed.resize(packed.len().div_ceil(32) * 32, 0);
        }
        _ => {}
    }
    packed
}

/// `plain` packed with `wrap`. Nothing stays nothing: a packed empty stream would read back as
/// raw bytes (a size of 0 is no stream), so an empty file or entry is stored as zero bytes. BLZ
/// that cannot make `plain` smaller has no form (its delta is unsigned), so `plain` is stored as
/// it is, as the reference tools do; it then reads back as not packed.
/// NDCF refuses more than 64 MiB ([`ndcf::compress`]), which it could not read back, and Camelot
/// 0x60 more than its 24-bit size states ([`camelot::compress`]). CRILAYLA that cannot make
/// `plain` smaller gives it back as it is, and its CPK stores it so (ExtractSize = FileSize).
pub fn pack(wrap: Wrap, plain: Vec<u8>) -> Result<Vec<u8>, ArchiveError> {
    if plain.is_empty() {
        return Ok(plain);
    }
    Ok(match wrap {
        Wrap::Lz11 => lz11::compress(&plain),
        Wrap::Lz10 => lz10::compress(&plain),
        Wrap::Yaz0 => yaz0::compress(&plain),
        Wrap::Lh => lh::compress(&plain),
        Wrap::Blz => blz::compress(&plain).unwrap_or(plain),
        Wrap::Zlib => zlib::compress(&plain)?,
        Wrap::Ndcf => ndcf::compress(&plain)?,
        // plain when packing does not shrink it: the container stores it so ([`container::stored_as`])
        Wrap::Crilayla => crilayla::compress(&plain),
        Wrap::Camelot => camelot::compress(&plain)?,
    })
}

/// What reports a long job's progress: called with the bytes done and the total, it says
/// whether to go on (false stops the job with [`ArchiveError::Cancelled`]).
pub type Progress<'a> = &'a dyn Fn(u64, u64) -> bool;

/// A [`Progress`] that never stops.
pub fn no_progress(_done: u64, _total: u64) -> bool {
    true
}

/// [`pack`] reporting to `progress` before and after; Yaz0, CX LH, BLZ, zlib, NDCF and Camelot 0x60
/// also report as they go, at least every MiB of input.
pub fn pack_with(wrap: Wrap, plain: Vec<u8>, progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    let total = plain.len() as u64;
    let packed = match wrap {
        // the encoder reports from 0 on itself
        Wrap::Yaz0 if !plain.is_empty() => yaz0::compress_with(&plain, progress)?,
        Wrap::Lh if !plain.is_empty() => lh::compress_with(&plain, progress)?,
        Wrap::Blz if !plain.is_empty() => blz::compress_with(&plain, progress)?.unwrap_or(plain),
        Wrap::Zlib if !plain.is_empty() => zlib::compress_with(&plain, progress)?,
        Wrap::Ndcf if !plain.is_empty() => ndcf::compress_with(&plain, progress)?,
        Wrap::Camelot if !plain.is_empty() => camelot::compress_with(&plain, progress)?,
        _ => {
            if !progress(0, total) {
                return Err(ArchiveError::Cancelled);
            }
            pack(wrap, plain)?
        }
    };
    if !progress(total, total) {
        return Err(ArchiveError::Cancelled);
    }
    Ok(packed)
}

/// [`rewrap`] packing with [`pack_with`].
pub fn rewrap_with(
    wrap: Option<Wrap>,
    original: &[u8],
    plain: Vec<u8>,
    progress: Progress,
) -> Result<Vec<u8>, ArchiveError> {
    let unchanged = |unpacked: Option<Vec<u8>>| unpacked.is_some_and(|u| u == plain);
    match wrap {
        None => Ok(plain),
        Some(w) if unchanged(unpack(w, original).ok()) => Ok(original.to_vec()),
        Some(w) => Ok(keep_header(w, original, pack_with(w, plain, progress)?)),
    }
}

/// Whether `stored`, what [`rewrap`] made of a file packed with `wrap`, came out not packed: BLZ
/// that could not shrink the new data stores it plain, and so does CRILAYLA.
pub fn stored_unpacked(wrap: Option<Wrap>, stored: &[u8]) -> bool {
    match wrap {
        Some(Wrap::Blz) => !stored.is_empty() && detect(stored) != Some(Wrap::Blz),
        Some(Wrap::Crilayla) => !crilayla::is_crilayla(stored, stored.len() as u64),
        _ => false,
    }
}

/// [`rewrap`] with the codec [`detect`] sees in `original`.
pub fn again(original: &[u8], plain: Vec<u8>) -> Result<Vec<u8>, ArchiveError> {
    rewrap(detect(original), original, plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ctpk_whose_data_ends_with_the_file_is_plain() {
        let mut b = b"CTPK\x01\x00\x01\x00".to_vec();
        b.extend(0x80u32.to_le_bytes());
        b.extend(0x40u32.to_le_bytes());
        for w in [Wrap::Lz11, Wrap::Blz] {
            assert!(plain_sound(&b, 0xC0) && inner_sound(w, &b, 0xC0));
            assert!(!inner_sound(w, &b, 0x140) && !inner_sound(w, &b, 0xBF));
        }
        // padded: as what a packed file holds, but not where the start may be a plain file's
        assert!(!plain_sound(&b, 0xC8) && inner_sound(Wrap::Lz11, &b, 0xC8));
        assert!(!inner_sound(Wrap::Blz, &b, 0xC8));
        assert!(!plain_sound(&b[..12], 0xC0), "too short to say");
    }

    #[test]
    fn rounds_give_what_head_gives_and_parse_lh_trees_once() {
        let data: Vec<u8> = (0..9000u32)
            .map(|i| (i * 7 % 251) as u8 ^ (i / 89) as u8)
            .collect();
        let packed = [
            lh::compress(&data),
            lz11::compress(&data),
            blz::compress(&data).unwrap(),
            camelot::compress(&data).unwrap(),
        ];
        for b in &packed {
            let ns = [64, 700, 3000, 2000, 8000];
            let one: Vec<_> = ns.iter().map(|&n| head(b, b.len(), n)).collect();
            let (trees, _) = lh::work_so_far();
            let mut r = rounds(b, b.len());
            let resumed: Vec<_> = ns.iter().map(|&n| r.head(n)).collect();
            assert_eq!(resumed, one);
            if b[0] == 0x40 {
                // the trees parsed once by the plausibility check, once by the decoder: not
                // twice per round
                assert_eq!(lh::work_so_far().0 - trees, 4);
            }
        }
        // a cut-off stream: rounds fail where `head` fails
        let lh = &packed[0];
        let cut = &lh[..lh.len() / 3];
        let mut r = rounds(cut, lh.len());
        for n in [64, 1000, 6000, 9000] {
            assert_eq!(r.head(n), head(cut, lh.len(), n), "{n}");
        }
    }

    /// A BLZ file whose raw start, the plain file's own, also starts as a stream of `lead`'s
    /// codec: `lead` then 2000 noise bytes (left raw) and text BLZ shrinks.
    fn blz_starting_as(lead: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut x = 7u32;
        let mut plain = lead.to_vec();
        plain.extend((0..2000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        }));
        plain.extend(b"repeat me, repeat me. ".repeat(40));
        let stored = blz::compress(&plain).unwrap();
        assert!(stored.starts_with(&lead[..4]), "the raw start shows");
        assert_eq!(detect(&stored), Some(Wrap::Blz));
        (plain, stored)
    }

    #[test]
    fn a_blz_file_starting_as_another_codec_is_probed_as_blz() {
        let lz11 = [&[0x11, 0, 0x10, 0, 0][..], b"abcdefgh", &[0], b"ijklmnop"].concat();
        let lz10 = [&[0x10, 0x10, 0, 0, 0][..], b"abcdefgh", &[0], b"ijklmnop"].concat();
        for lead in [lz11, lz10] {
            let (plain, stored) = blz_starting_as(&lead);
            let len = stored.len();
            let h = read_head(&mut std::io::Cursor::new(&stored), 0x40, len, None).unwrap();
            assert_eq!(h.len(), len, "read whole, as detect reads it");
            let (w, p) = head(&h, len, 16).unwrap();
            assert_eq!((w, &p[..]), (Wrap::Blz, &plain[..16]));
        }
    }

    /// `streams` packed one after another, each on a 4-byte step (zeros between).
    pub(crate) fn chained(streams: &[Vec<u8>]) -> Vec<u8> {
        let mut b = Vec::new();
        for s in streams {
            b.resize(b.len().div_ceil(4) * 4, 0);
            b.extend(s);
        }
        b
    }

    #[test]
    fn a_chain_of_streams_is_no_packed_file() {
        let one = lz11::compress(b"darc and a first archive, and more");
        let two = lz11::compress(b"darc and a second one");
        let chain = chained(&[one.clone(), two.clone()]);
        assert_eq!(
            detect(&chain),
            None,
            "the first stream does not end the file"
        );
        assert_eq!(chain_len(&chain), Some((Wrap::Lz11, 2)));
        let three = chained(&[one.clone(), two.clone(), lz10::compress(b"darc third")]);
        assert_eq!(chain_len(&three), None, "one codec throughout");
        let three = chained(&[one.clone(), two, one.clone()]);
        assert_eq!(chain_len(&three), Some((Wrap::Lz11, 3)));
        assert_eq!(chain_len(&one), None, "one stream is a packed file");
        let mut junk = one.clone();
        junk.extend(b"\0\0\0not a stream");
        assert_eq!(chain_len(&junk), None);
        // 0xFF between streams, as some games pad them
        assert_ne!(one.len() % 4, 0, "the test needs a gap");
        let mut ff = one.clone();
        ff.resize(ff.len().div_ceil(4) * 4, 0xFF);
        ff.extend(&one);
        assert_eq!(chain_len(&ff), Some((Wrap::Lz11, 2)), "0xFF between");
        let lz10s = chained(&[lz10::compress(b"darc a"), lz10::compress(b"darc b")]);
        assert_eq!(chain_len(&lz10s), Some((Wrap::Lz10, 2)));
    }

    #[test]
    fn a_head_tells_a_stream_that_ends_early() {
        let one = lz11::compress(b"darc and a first archive, and more");
        let chain = chained(&[one.clone(), lz11::compress(b"darc and a second one")]);
        let len = chain.len() as u64;
        // the head holds the first stream and the start of the second
        let head = &chain[..one.len().div_ceil(4) * 4 + 2];
        assert!(ends_early(head, len));
        assert_eq!(chain_by_head(head, len), Some(Wrap::Lz11));
        // a head cut inside the first stream tells nothing
        assert!(!ends_early(&chain[..one.len() - 2], len));
        assert_eq!(chain_by_head(&chain[..one.len() - 2], len), None);
        // one stream with its padding is whole
        assert!(!ends_early(&one, one.len() as u64 + 3));
        // data after it that is no stream: ends early, but no chain
        let mut junk = one.clone();
        junk.extend(b"\0\0\0not a stream");
        assert!(ends_early(&junk, junk.len() as u64));
        assert_eq!(chain_by_head(&junk, junk.len() as u64), None);
        let lz10s = chained(&[lz10::compress(b"darc a"), lz10::compress(b"darc b")]);
        assert_eq!(chain_by_head(&lz10s, lz10s.len() as u64), Some(Wrap::Lz10));
    }

    #[test]
    fn both_codecs_are_seen_and_kept() {
        let plain = b"CGFX and more, and more, and more".to_vec();
        for (wrap, packed) in [
            (Wrap::Lz10, lz10::compress(&plain)),
            (Wrap::Lz11, lz11::compress(&plain)),
        ] {
            assert_eq!(detect(&packed), Some(wrap));
            assert_eq!(unwrap(&packed).unwrap(), (Some(wrap), plain.clone()));
            let (w, p) = head(&packed[..16], packed.len(), 4).unwrap();
            assert_eq!((w, p.as_slice()), (wrap, b"CGFX".as_slice()));
            // unchanged: the very bytes; changed: the same codec
            assert_eq!(rewrap(Some(wrap), &packed, plain.clone()).unwrap(), packed);
            let new = again(&packed, b"new new new new".to_vec()).unwrap();
            assert_eq!(detect(&new), Some(wrap));
            assert_eq!(unwrap(&new).unwrap().1, b"new new new new");
        }
        assert_eq!(unwrap(b"CGFX").unwrap(), (None, b"CGFX".to_vec()));
        assert_eq!(again(b"raw", b"new".to_vec()).unwrap(), b"new");
        assert_eq!(Wrap::Lz10.name(), "LZ10");
    }

    #[test]
    fn nothing_is_stored_as_nothing() {
        for wrap in [Wrap::Lz10, Wrap::Lz11] {
            assert!(pack(wrap, Vec::new()).unwrap().is_empty());
            let packed = pack(wrap, b"some some some".to_vec()).unwrap();
            assert!(rewrap(Some(wrap), &packed, Vec::new()).unwrap().is_empty());
        }
        assert_eq!(unwrap(&[]).unwrap(), (None, Vec::new()));
    }

    #[test]
    fn a_raw_file_starting_like_lz10_stays_raw() {
        let mut raw = vec![0x10, 4, 0, 0, 0, b'a', b'b', b'c', b'd'];
        raw.extend(b"and the raw file goes on with its own data");
        assert_eq!(detect(&raw), None);
        assert_eq!(unwrap(&raw).unwrap(), (None, raw.clone()));
    }

    #[test]
    fn a_padded_member_is_seen_up_to_its_alignment() {
        let plain = b"padded padded padded".to_vec();
        for (wrap, mut packed) in [
            (Wrap::Lz10, lz10::compress(&plain)),
            (Wrap::Lz11, lz11::compress(&plain)),
        ] {
            packed.resize(packed.len() + 0x7F, 0);
            assert_eq!(detect(&packed), None);
            assert_eq!(detect_padded(&packed, 0x80), Some(wrap));
            assert_eq!(detect_padded(&packed, 0x7F), None);
            assert_eq!(
                unwrap_padded(&packed, 0x80).unwrap(),
                (Some(wrap), plain.clone())
            );
            packed.push(1);
            assert_eq!(detect_padded(&packed, 0x1000), None, "padding is zeros");
        }
        assert_eq!(
            unwrap_padded(b"raw", 0x80).unwrap(),
            (None, b"raw".to_vec())
        );
    }

    #[test]
    fn sizes_are_read_from_the_header_and_progress_can_stop() {
        assert_eq!(plain_len(&lz11::compress(&[7; 300])), Some(300));
        assert_eq!(plain_len(&[0x10, 0, 0, 0, 0, 0, 0, 1]), Some(1 << 24));
        assert_eq!(plain_len(b"CGFX"), None);
        let stop = |_: u64, _: u64| false;
        assert!(matches!(
            pack_with(Wrap::Lz11, vec![1; 9], &stop),
            Err(ArchiveError::Cancelled)
        ));
        let packed = pack_with(Wrap::Lz10, vec![1; 9], &no_progress).unwrap();
        assert_eq!(
            rewrap_with(Some(Wrap::Lz10), &packed, vec![1; 9], &stop).unwrap(),
            packed
        );
    }

    #[test]
    fn crilayla_size_only_where_stated() {
        let mut plain: Vec<u8> = (0..0x100).map(|i| i as u8).collect();
        plain.extend(b"stated only");
        let b = crate::testing::crilayla_literals(&plain);
        assert_eq!(plain_len(&b), None, "no answer from a bare start");
        assert_eq!(unpacked_len(Wrap::Crilayla, &b), Some(plain.len() as u64));
        assert_eq!(detect(&b), None);
    }
}
