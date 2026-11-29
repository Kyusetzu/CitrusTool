//! zlib streams (RFC 1950) through the reference zlib that `libz-sys` compiles in (never the
//! system library, which may be zlib-ng and compress differently). Games keep zlib streams inside
//! their own containers, which state the plain size; so this is no wrapper that `wrap::detect`
//! ever finds. Compression is level 6, memLevel 8, windowBits 15, as the games' encoders ran it, so
//! unchanged data packs to the bytes it had.
//!
//! All `unsafe` of the crate's zlib use is here.

use std::ffi::{c_int, c_uint};
use std::mem::{MaybeUninit, size_of};

use libz_sys as z;

use crate::ArchiveError;
use crate::wrap::{Progress, no_progress};

/// The most a stream without a stated size may unpack to: the crate's member cap
/// ([`crate::members::MAX_MEMBER`]).
pub const MAX_MEMBER: usize = crate::members::MAX_MEMBER as usize;
/// How much input the encoder takes between two reports.
const CHUNK: usize = 1 << 20;
/// The most one zlib call is given (its counters are 32 bits).
const CALL: usize = 1 << 30;
/// Deflate never makes more than this many bytes of a stored byte.
const MAX_RATIO: usize = 1032;

fn bad(why: impl Into<String>) -> ArchiveError {
    ArchiveError::format("zlib stream", why)
}

/// A zlib stream state that is ended when dropped. It lives on the heap: zlib keeps a pointer
/// back to it, so it must not move after the init call.
struct Stream {
    raw: Box<MaybeUninit<z::z_stream>>,
    deflate: bool,
}

impl Stream {
    fn new(deflate: bool) -> Result<Stream, ArchiveError> {
        let mut raw = Box::new(MaybeUninit::<z::z_stream>::zeroed());
        let size = size_of::<z::z_stream>() as c_int;
        // SAFETY: `raw` is a zeroed z_stream, which is what zlib wants before an init call (null
        // allocators and opaque select its defaults); the pointer stays valid and unmoved (boxed)
        // until `Drop`. The version string is zlib's own.
        let rc = unsafe {
            let p = raw.as_mut_ptr();
            if deflate {
                z::deflateInit2_(
                    p,
                    6,
                    z::Z_DEFLATED,
                    15,
                    8,
                    z::Z_DEFAULT_STRATEGY,
                    z::zlibVersion(),
                    size,
                )
            } else {
                z::inflateInit2_(p, 15, z::zlibVersion(), size)
            }
        };
        if rc != z::Z_OK {
            // a failed init allocated nothing that needs an end call
            return Err(bad(format!("cannot start (code {rc})")));
        }
        Ok(Stream { raw, deflate })
    }

    fn get(&mut self) -> &mut z::z_stream {
        // SAFETY: `new` returned only after a successful init, which set every field zlib reads
        // (the allocators included); this is the only reference while it lives.
        unsafe { &mut *self.raw.as_mut_ptr() }
    }

    /// Hands zlib `input` and `out`'s spare room (at most `room` bytes) for one call; gives the
    /// result code and how many bytes of each were used.
    fn step(
        &mut self,
        input: &[u8],
        out: &mut Vec<u8>,
        room: usize,
        flush: c_int,
    ) -> (c_int, usize, usize) {
        let room = room.min(out.spare_capacity_mut().len()).min(CALL);
        let take = input.len().min(CALL);
        let deflate = self.deflate;
        let spare = out.spare_capacity_mut().as_mut_ptr().cast::<u8>();
        let s = self.get();
        s.next_in = input.as_ptr().cast_mut();
        s.avail_in = take as c_uint;
        s.next_out = spare;
        s.avail_out = room as c_uint;
        // SAFETY: the stream is initialised; `next_in` points at `take` readable bytes of `input`
        // and `next_out` at `room` writable bytes of `out`'s spare capacity, both alive for the
        // call (zlib does not write to the input despite the `*mut`); counts are re-read below.
        let rc = unsafe {
            if deflate {
                z::deflate(s, flush)
            } else {
                z::inflate(s, flush)
            }
        };
        let used_in = take - s.avail_in as usize;
        let made = room - s.avail_out as usize;
        // the pointers must not outlive the buffers they name
        s.next_in = std::ptr::null_mut();
        s.next_out = std::ptr::null_mut();
        // SAFETY: zlib wrote `made` bytes into the spare capacity.
        unsafe { out.set_len(out.len() + made) };
        (rc, used_in, made)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let deflate = self.deflate;
        let s = self.get();
        // SAFETY: the stream was initialised by `new` and is ended exactly once, here.
        unsafe {
            if deflate {
                z::deflateEnd(s);
            } else {
                z::inflateEnd(s);
            }
        }
    }
}

/// What an inflate run found.
struct Inflated {
    out: Vec<u8>,
    /// The stream's end was reached.
    ended: bool,
    /// Input bytes used.
    used: usize,
}

/// Inflates `b` up to `limit` bytes (at most [`MAX_MEMBER`]). Output grows with the stream, so a
/// stated size the input cannot make costs nothing. A cut-off input gives what it makes (`ended`
/// false). Only the input bytes zlib took count as walked.
fn inflate(b: &[u8], limit: usize) -> Result<Inflated, ArchiveError> {
    let limit = limit.min(MAX_MEMBER + 1);
    let mut st = Stream::new(false)?;
    let mut out: Vec<u8> = Vec::new();
    let mut used = 0;
    let mut ended = false;
    let mut failed = None;
    while out.len() < limit {
        if out.spare_capacity_mut().is_empty() {
            let want = out.len().max(1 << 16).min(limit - out.len());
            if out.try_reserve(want).is_err() {
                failed = Some(bad("out of memory"));
                break;
            }
        }
        let room = limit - out.len();
        let (rc, took, made) = st.step(&b[used..], &mut out, room, z::Z_NO_FLUSH);
        used += took;
        match rc {
            z::Z_STREAM_END => {
                ended = true;
                break;
            }
            z::Z_OK => {}
            // no progress possible: the input ran out
            z::Z_BUF_ERROR if took == 0 && made == 0 => break,
            z::Z_BUF_ERROR => {}
            z::Z_NEED_DICT => failed = Some(bad("needs a dictionary")),
            z::Z_DATA_ERROR => failed = Some(bad("damaged data")),
            code => failed = Some(bad(format!("zlib error {code}"))),
        }
        if failed.is_some() {
            break;
        }
    }
    crate::wrap::note_decode(used, used);
    match failed {
        Some(e) => Err(e),
        None => Ok(Inflated { out, ended, used }),
    }
}

/// The `expected` bytes (at most [`MAX_MEMBER`]) the whole of `b` unpacks to: the stream must end there, with no byte
/// left in `b` and no byte more in the output.
pub fn decompress(b: &[u8], expected: usize) -> Result<Vec<u8>, ArchiveError> {
    if expected > MAX_MEMBER || expected > b.len().saturating_mul(MAX_RATIO).saturating_add(64) {
        return Err(bad("the stated size is more than the data can make"));
    }
    let r = inflate(b, expected.saturating_add(1))?;
    if !r.ended {
        return Err(bad(if r.out.len() > expected {
            "longer than stated"
        } else {
            "ends early"
        }));
    }
    if r.out.len() != expected {
        return Err(bad(format!("{} bytes, {expected} stated", r.out.len())));
    }
    if r.used != b.len() {
        return Err(bad("bytes after the stream"));
    }
    Ok(r.out)
}

/// The first `limit` unpacked bytes (all of them when there are fewer; `limit` is clamped to
/// [`MAX_MEMBER`]); `b` may be cut off after the data that makes them.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, ArchiveError> {
    Ok(inflate(b, limit.min(MAX_MEMBER))?.out)
}

/// The whole of `b` unpacked when no size is stated: the stream must end at the end of `b`, and
/// unpack to at most [`MAX_MEMBER`] bytes.
pub fn decompress_all(b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let r = inflate(b, MAX_MEMBER + 1)?;
    if !r.ended || r.out.len() > MAX_MEMBER {
        return Err(bad("ends early or is too large"));
    }
    if r.used != b.len() {
        return Err(bad("bytes after the stream"));
    }
    Ok(r.out)
}

/// The whole of `b` unpacked when it makes at most `limit` bytes (clamped to [`MAX_MEMBER`]):
/// `None` when it makes more (nothing past `limit` + 1 bytes is made), an error when it is no
/// whole stream (it ends early, is damaged or has bytes after it).
pub fn decompress_within(b: &[u8], limit: usize) -> Result<Option<Vec<u8>>, ArchiveError> {
    let limit = limit.min(MAX_MEMBER);
    let r = inflate(b, limit + 1)?;
    if r.out.len() > limit {
        return Ok(None);
    }
    if !r.ended {
        return Err(bad("ends early"));
    }
    if r.used != b.len() {
        return Err(bad("bytes after the stream"));
    }
    Ok(Some(r.out))
}

/// How many bytes the whole of `b` unpacks to, when it is one whole stream (it ends at the end
/// of `b`) of at most [`MAX_MEMBER`] bytes. Nothing is kept of the output: it is decoded into a
/// buffer of 64 KiB, so a check costs one walk and no allocation for the size it makes.
pub fn validate(b: &[u8]) -> Result<u64, ArchiveError> {
    let mut st = Stream::new(false)?;
    let mut out: Vec<u8> = Vec::with_capacity(1 << 16);
    let (mut used, mut made) = (0usize, 0u64);
    let result = loop {
        out.clear();
        let room = out.capacity();
        let (rc, took, n) = st.step(&b[used..], &mut out, room, z::Z_NO_FLUSH);
        used += took;
        made += n as u64;
        if made > MAX_MEMBER as u64 {
            break Err(bad("larger than 64 MiB"));
        }
        match rc {
            z::Z_STREAM_END if used == b.len() => break Ok(made),
            z::Z_STREAM_END => break Err(bad("bytes after the stream")),
            z::Z_OK => {}
            z::Z_BUF_ERROR if took == 0 && n == 0 => break Err(bad("ends early")),
            z::Z_BUF_ERROR => {}
            z::Z_NEED_DICT => break Err(bad("needs a dictionary")),
            z::Z_DATA_ERROR => break Err(bad("damaged data")),
            code => break Err(bad(format!("zlib error {code}"))),
        }
    };
    crate::wrap::note_decode(used, used);
    result
}

/// `b` as a zlib stream: level 6, memLevel 8, windowBits 15; refused when `b` is more than
/// [`MAX_MEMBER`] bytes, which no reader here would unpack again.
pub fn compress(b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    compress_with(b, &no_progress)
}

/// [`compress`] reporting at least every MiB of input; false from `progress` stops it. More than
/// [`MAX_MEMBER`] bytes are refused before anything is done.
pub fn compress_with(b: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    if b.len() > MAX_MEMBER {
        return Err(bad("the plain bytes are larger than 64 MiB"));
    }
    deflate(b, progress)
}

/// [`compress_with`] without the size cap (a test's bomb needs more).
fn deflate(b: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    let total = b.len() as u64;
    if !progress(0, total) {
        return Err(ArchiveError::Cancelled);
    }
    let mut st = Stream::new(true)?;
    let bound = {
        let s = st.get();
        // SAFETY: the stream is initialised and `deflateBound` only reads it.
        unsafe { z::deflateBound(s, b.len() as std::ffi::c_ulong) as usize }
    };
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(bound.saturating_add(16))
        .map_err(|_| bad("out of memory"))?;
    let mut at = 0;
    loop {
        let end = (at + CHUNK).min(b.len());
        let last = end == b.len();
        let flush = if last { z::Z_FINISH } else { z::Z_NO_FLUSH };
        let mut input = &b[at..end];
        loop {
            if out.spare_capacity_mut().is_empty() {
                out.try_reserve(1 << 16).map_err(|_| bad("out of memory"))?;
            }
            let room = out.spare_capacity_mut().len();
            let (rc, took, _) = st.step(input, &mut out, room, flush);
            input = &input[took..];
            match rc {
                z::Z_STREAM_END if last => break,
                z::Z_OK | z::Z_BUF_ERROR => {
                    // this chunk is taken, the next one comes after the report
                    if input.is_empty() && !last {
                        break;
                    }
                }
                code => return Err(bad(format!("zlib error {code}"))),
            }
        }
        at = end;
        if !progress(at as u64, total) {
            return Err(ArchiveError::Cancelled);
        }
        if last {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrap::{self, Wrap};
    use std::cell::RefCell;

    const DYNAMIC: &str = "789cedced71584201405c0566e017c1851cbc145c4c4538284eab78e3d67a782f1fa9989e418c5906058e296787166d343cfc705f4ae9a3230dca33d407664404884eb2df5a2448fbc612ba6b3c633b88418d54ea579507ca80c532d7d2aabc250c95cf2da4cd84f1ea11d775e5027d2c69121c429eb69beb24ff24010b6c2d18adb1cf0fedffbcdde17948cce96";

    /// Bytes that are not trivially compressible, from a fixed seed.
    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut s = seed;
        (0..n)
            .map(|i| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                if i % 7 < 3 {
                    (s >> 24) as u8
                } else {
                    b"citrus"[i % 6]
                }
            })
            .collect()
    }

    #[test]
    fn zlib_round_trip_empty_short_long() {
        for plain in [Vec::new(), b"a".to_vec(), noise(100, 1), noise(3 << 20, 2)] {
            let packed = compress(&plain).unwrap();
            assert_eq!(packed[0], 0x78);
            assert_eq!(decompress(&packed, plain.len()).unwrap(), plain);
            assert_eq!(decompress_all(&packed).unwrap(), plain);
            assert_eq!(compress(&plain).unwrap(), packed, "deterministic");
        }
    }

    #[test]
    fn zlib_is_the_bundled_one() {
        let v = unsafe { std::ffi::CStr::from_ptr(libz_sys::zlibVersion()) };
        let v = v.to_str().unwrap();
        // libz-sys 1.1.33 compiles in this snapshot of the reference zlib, never the system one
        // (which may be zlib-ng and prints "1.3.1.zlib-ng")
        assert_eq!(v, "1.4");
    }

    #[test]
    fn zlib_known_vector() {
        // pinned bytes of "hello hello hello hello\n" at level 6 (a stream any zlib 1.x writes; cross-checked against Python's zlib)
        const PLAIN: &[u8] = b"hello hello hello hello\n";
        const PACKED: [u8; 17] = [
            0x78, 0x9C, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57, 0xC8, 0x40, 0x27, 0xB9, 0x00, 0x70,
            0xBE, 0x08, 0xBB,
        ];
        assert_eq!(compress(PLAIN).unwrap(), PACKED);
        assert_eq!(decompress(&PACKED, PLAIN.len()).unwrap(), PLAIN);
    }

    #[test]
    fn zlib_known_vector_dynamic_huffman() {
        let plain: Vec<u8> = (0..600u32)
            .map(|i| {
                b"the quick brown fox jumps over a lazy dog, 0123456789"
                    [((i * i + i / 3) % 53) as usize]
            })
            .collect();
        let packed = compress(&plain).unwrap();
        assert_eq!(packed[2] & 6, 4, "a dynamic Huffman block");
        assert_eq!(
            hex(&packed),
            DYNAMIC,
            "pinned from this zlib; the real check is the backstop"
        );
        assert_eq!(decompress(&packed, plain.len()).unwrap(), plain);
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn zlib_chunked_equals_one_shot() {
        for n in [0, 1, 1000, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 12345] {
            let plain = noise(n, 7);
            let mut st = Stream::new(true).unwrap();
            let mut one = Vec::with_capacity(n + n / 100 + 1024);
            let room = one.capacity();
            let (rc, took, _) = st.step(&plain, &mut one, room, z::Z_FINISH);
            assert_eq!((rc, took), (z::Z_STREAM_END, n), "{n}");
            assert_eq!(compress(&plain).unwrap(), one, "{n}");
        }
    }

    #[test]
    fn zlib_rejects_trailing_bytes_and_wrong_size() {
        let plain = noise(5000, 3);
        let packed = compress(&plain).unwrap();
        let mut more = packed.clone();
        more.push(0);
        assert!(decompress(&more, plain.len()).is_err(), "trailing byte");
        assert!(decompress(&packed, plain.len() - 1).is_err(), "too small");
        assert!(decompress(&packed, plain.len() + 1).is_err(), "too large");
        assert!(
            decompress(&packed[..packed.len() - 1], plain.len()).is_err(),
            "cut"
        );
        let mut bad = packed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(decompress(&bad, plain.len()).is_err(), "adler");
        assert!(decompress(&[], 0).is_err());
        assert!(decompress_all(&more).is_err());
    }

    #[test]
    fn zlib_hostile_size_bounded() {
        let packed = compress(b"tiny").unwrap();
        // a stated size far past what the bytes can make fails without reserving it
        assert!(decompress(&packed, usize::MAX).is_err());
        assert!(decompress(&packed, 1 << 40).is_err());
        assert_eq!(decompress_prefix(&packed, usize::MAX).unwrap(), b"tiny");
        // a bomb stops at the limit
        let bomb = deflate(&vec![0u8; MAX_MEMBER + (1 << 20)], &no_progress).unwrap();
        assert_eq!(decompress_prefix(&bomb, 1000).unwrap().len(), 1000);
        // the member cap holds: a stated size or limit above it is refused or clamped
        assert!(decompress(&bomb, MAX_MEMBER + 1).is_err());
        assert!(decompress(&bomb, MAX_MEMBER + (1 << 20)).is_err());
        assert_eq!(
            decompress_prefix(&bomb, usize::MAX).unwrap().len(),
            MAX_MEMBER
        );
        assert_eq!(
            decompress_prefix(&bomb, MAX_MEMBER + 5).unwrap().len(),
            MAX_MEMBER
        );
        assert!(decompress_all(&bomb).is_err());
        let exact = compress(&vec![7u8; MAX_MEMBER]).unwrap();
        assert_eq!(decompress(&exact, MAX_MEMBER).unwrap().len(), MAX_MEMBER);
        assert_eq!(decompress_all(&exact).unwrap().len(), MAX_MEMBER);
    }

    #[test]
    fn zlib_every_prefix() {
        let plain = noise(3000, 4);
        let packed = compress(&plain).unwrap();
        for k in 0..=packed.len() {
            if let Ok(got) = decompress_prefix(&packed[..k], usize::MAX) {
                assert!(plain.starts_with(&got), "cut {k}");
            }
            assert!(
                k == packed.len() || decompress(&packed[..k], plain.len()).is_err(),
                "cut {k}"
            );
        }
        assert_eq!(decompress_prefix(&packed, 10).unwrap(), plain[..10]);
    }

    #[test]
    fn zlib_never_detected() {
        let packed = compress(&noise(500, 5)).unwrap();
        assert_eq!(&packed[..2], [0x78, 0x9C]);
        assert_eq!(wrap::detect(&packed), None);
        assert_eq!(wrap::by_type(&packed), None);
        assert_eq!(wrap::codec_of(&packed), None);
        let mut pad = packed.clone();
        pad.resize(packed.len() + 8, 0);
        assert_eq!(wrap::detect_padded(&pad, 8), None);
        assert_eq!(wrap::head(&packed, packed.len(), 16), None);
        assert_eq!(Wrap::Zlib.name(), "zlib");
        assert_eq!(wrap::unpacked_len(Wrap::Zlib, &packed), None);
        assert_eq!(wrap::plain_len(&packed), None);
        let plain = noise(500, 5);
        assert_eq!(wrap::unpack(Wrap::Zlib, &packed).unwrap(), plain);
        assert_eq!(wrap::pack(Wrap::Zlib, plain).unwrap(), packed);
    }

    #[test]
    fn zlib_progress_and_cancel() {
        let big = noise(5 << 20, 6);
        let seen = RefCell::new(Vec::new());
        let note = |d: u64, t: u64| {
            seen.borrow_mut().push((d, t));
            true
        };
        let packed = compress_with(&big, &note).unwrap();
        assert_eq!(packed, compress(&big).unwrap());
        let s = seen.borrow();
        assert_eq!(s.first(), Some(&(0, big.len() as u64)));
        assert_eq!(s.last(), Some(&(big.len() as u64, big.len() as u64)));
        assert!(s.len() >= 5 && s.windows(2).all(|w| w[0].0 <= w[1].0));
        let calls = RefCell::new(0);
        let stop = |_: u64, _: u64| {
            *calls.borrow_mut() += 1;
            *calls.borrow() < 3
        };
        assert!(matches!(
            compress_with(&big, &stop),
            Err(ArchiveError::Cancelled)
        ));
        assert!(matches!(
            wrap::pack_with(Wrap::Zlib, big, &|_, _| false),
            Err(ArchiveError::Cancelled)
        ));
    }

    #[test]
    fn zlib_compress_refuses_more_than_max_member() {
        let big = vec![0u8; MAX_MEMBER + 1];
        let err = compress(&big).unwrap_err();
        assert!(err.to_string().contains("larger than 64 MiB"), "{err}");
        let calls = RefCell::new(0);
        let r = compress_with(&big, &|_, _| {
            *calls.borrow_mut() += 1;
            true
        });
        assert!(r.is_err());
        assert_eq!(*calls.borrow(), 0, "refused before it starts");
        assert!(wrap::pack(Wrap::Zlib, big).is_err());
        assert!(compress(&vec![0u8; MAX_MEMBER]).is_ok());
    }
}
