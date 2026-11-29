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

/// The most a stream without a stated size may unpack to (as for the other codecs).
pub const MAX: usize = 64 << 20;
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

/// Inflates `b` up to `limit` bytes. Output grows with the stream, so a stated size the input
/// cannot make costs nothing. A cut-off input gives what it makes (`ended` false).
fn inflate(b: &[u8], limit: usize) -> Result<Inflated, ArchiveError> {
    crate::wrap::note_decode(b.len(), b.len());
    let mut st = Stream::new(false)?;
    let mut out: Vec<u8> = Vec::new();
    let mut used = 0;
    let mut ended = false;
    while out.len() < limit {
        if out.spare_capacity_mut().is_empty() {
            let want = (out.len().max(1 << 16)).min(limit - out.len());
            out.reserve(want);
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
            z::Z_NEED_DICT => return Err(bad("needs a dictionary")),
            z::Z_DATA_ERROR => return Err(bad("damaged data")),
            code => return Err(bad(format!("zlib error {code}"))),
        }
    }
    Ok(Inflated { out, ended, used })
}

/// The `expected` bytes the whole of `b` unpacks to: the stream must end there, with no byte
/// left in `b` and no byte more in the output.
pub fn decompress(b: &[u8], expected: usize) -> Result<Vec<u8>, ArchiveError> {
    if expected > b.len().saturating_mul(MAX_RATIO).saturating_add(64) {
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

/// The first `limit` unpacked bytes (all of them when there are fewer); `b` may be cut off
/// after the data that makes them.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, ArchiveError> {
    Ok(inflate(b, limit)?.out)
}

/// The whole of `b` unpacked when no size is stated: the stream must end at the end of `b`, and
/// unpack to at most [`MAX`] bytes.
pub fn decompress_all(b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let r = inflate(b, MAX + 1)?;
    if !r.ended || r.out.len() > MAX {
        return Err(bad("ends early or is too large"));
    }
    if r.used != b.len() {
        return Err(bad("bytes after the stream"));
    }
    Ok(r.out)
}

/// `b` as a zlib stream: level 6, memLevel 8, windowBits 15.
pub fn compress(b: &[u8]) -> Vec<u8> {
    match compress_with(b, &no_progress) {
        Ok(v) => v,
        Err(e) => unreachable!("zlib cannot fail on memory it was given: {e}"),
    }
}

/// [`compress`] reporting at least every MiB of input; false from `progress` stops it.
pub fn compress_with(b: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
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
    let mut out: Vec<u8> = Vec::with_capacity(bound.saturating_add(16));
    let mut at = 0;
    loop {
        let end = (at + CHUNK).min(b.len());
        let last = end == b.len();
        let flush = if last { z::Z_FINISH } else { z::Z_NO_FLUSH };
        let mut input = &b[at..end];
        loop {
            if out.spare_capacity_mut().is_empty() {
                out.reserve(1 << 16);
            }
            let room = out.spare_capacity_mut().len();
            let (rc, took, _) = st.step(input, &mut out, room, flush);
            input = &input[took..];
            match rc {
                z::Z_STREAM_END if last => break,
                z::Z_OK | z::Z_BUF_ERROR if !(input.is_empty() && !last) => {}
                z::Z_OK | z::Z_BUF_ERROR => break,
                code => return Err(bad(format!("zlib error {code}"))),
            }
            if input.is_empty() && !last {
                break;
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
            let packed = compress(&plain);
            assert_eq!(packed[0], 0x78);
            assert_eq!(decompress(&packed, plain.len()).unwrap(), plain);
            assert_eq!(decompress_all(&packed).unwrap(), plain);
            assert_eq!(compress(&plain), packed, "deterministic");
        }
    }

    #[test]
    fn zlib_is_stock_one_x() {
        let v = unsafe { std::ffi::CStr::from_ptr(libz_sys::zlibVersion()) };
        let v = v.to_str().unwrap();
        assert!(v.starts_with("1."), "{v}");
        assert!(!v.contains("zlib-ng") && !v.contains("ng"), "{v}");
    }

    #[test]
    fn zlib_known_vector() {
        // pinned bytes of "hello hello hello hello\n" at level 6 (a stream any zlib 1.x writes; cross-checked against Python's zlib)
        const PLAIN: &[u8] = b"hello hello hello hello\n";
        const PACKED: [u8; 17] = [
            0x78, 0x9C, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57, 0xC8, 0x40, 0x27, 0xB9, 0x00, 0x70,
            0xBE, 0x08, 0xBB,
        ];
        assert_eq!(compress(PLAIN), PACKED);
        assert_eq!(decompress(&PACKED, PLAIN.len()).unwrap(), PLAIN);
    }

    #[test]
    fn zlib_rejects_trailing_bytes_and_wrong_size() {
        let plain = noise(5000, 3);
        let packed = compress(&plain);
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
        let packed = compress(b"tiny");
        // a stated size far past what the bytes can make fails without reserving it
        assert!(decompress(&packed, usize::MAX).is_err());
        assert!(decompress(&packed, 1 << 40).is_err());
        assert_eq!(decompress_prefix(&packed, usize::MAX).unwrap(), b"tiny");
        // a bomb stops at the limit
        let bomb = compress(&vec![0u8; 8 << 20]);
        assert_eq!(decompress_prefix(&bomb, 1000).unwrap().len(), 1000);
        assert!(decompress_prefix(&bomb, usize::MAX).unwrap().len() == 8 << 20);
    }

    #[test]
    fn zlib_every_prefix() {
        let plain = noise(3000, 4);
        let packed = compress(&plain);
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
        let packed = compress(&noise(500, 5));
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
        assert_eq!(wrap::pack(Wrap::Zlib, plain), packed);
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
        assert_eq!(packed, compress(&big));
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
}
