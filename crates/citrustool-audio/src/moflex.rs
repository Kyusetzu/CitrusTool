//! MOFLEX: the video files of 3DS games. The file is a run of packets without a header or an
//! index: a sync header (time, packet size, the list of streams) comes back every now and then,
//! and each packet carries pieces of the streams' frames. This reads the container, every
//! frame's time and size, and decodes the sound. The pictures are for CitrusTool-Video.

use std::ops::Range;

use crate::AudioError;
use crate::fast;
use crate::ima::State;

/// The most frames and pieces of frames read (the longest video seen has some 20,000).
const MAX_PIECES: usize = 4 << 20;
/// Bytes of one channel in a turn of IMA-ADPCM sound, two samples each.
const TURN: usize = 128;

fn bad(why: impl Into<String>) -> AudioError {
    AudioError::format("MOFLEX", why)
}

/// How a video stream shows two eyes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eyes {
    One,
    /// The pictures alternate, the left eye's first.
    Alternate,
    /// A layout no file seen has.
    Other(u8),
}

/// How a sound stream is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Fast,
    Ima,
    Other(u8),
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::Fast => "FastAudio",
            Codec::Ima => "IMA-ADPCM",
            Codec::Other(_) => "an unknown codec",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video {
        codec: u8,
        width: u16,
        height: u16,
        /// Pictures a second as the header says it: a number over another. The frames' times are
        /// right where this is not.
        rate: (u16, u16),
        eyes: Eyes,
    },
    Sound {
        codec: Codec,
        rate: u32,
        channels: usize,
    },
    /// An index of the key pictures of a stream.
    Timeline { of: u8 },
}

/// One frame: a picture, or some samples of sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Microseconds from the start.
    pub time: i64,
    /// It needs no frame before it.
    pub key: bool,
    /// Its pieces, in [`Movie::pieces`].
    pieces: Range<u32>,
    pub size: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    /// The number the packets name it by.
    pub index: u8,
    pub kind: Kind,
    pub frames: Vec<Frame>,
}

/// What a file is made of, byte by byte.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sizes {
    pub packets: usize,
    pub payload: usize,
    /// Everything that is no frame's: sync headers, stream lists, piece headers, padding.
    pub other: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movie {
    pub streams: Vec<Stream>,
    pub sizes: Sizes,
    /// Where the pieces of all frames lie in the file.
    pieces: Vec<Range<u32>>,
}

struct Sync {
    time: i64,
    packet: usize,
}

const SYNC: usize = 14;

/// The sync header at the start of `b`: its checksum covers the time only.
fn sync(b: &[u8]) -> Option<Sync> {
    let b = b.get(..SYNC)?;
    let word = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
    let sum = 0xAAAA ^ word(4) ^ word(6) ^ word(8) ^ word(10);
    if &b[..2] != b"L2" || word(2) != sum {
        return None;
    }
    Some(Sync {
        time: i64::from_be_bytes(b[4..12].try_into().expect("8 bytes")),
        packet: usize::from(word(12)) + 1,
    })
}

/// Whether a file with this start is a MOFLEX: a sync header at time 1 and a list of streams.
pub fn is(head: &[u8]) -> bool {
    sync(head).is_some_and(|s| s.time == 1 && s.packet >= 0x100)
        && matches!(
            head.get(SYNC..SYNC + 2),
            Some([1, 12] | [2, 6] | [3, 13] | [4, 2])
        )
}

/// Reads numbers of seven bits a byte, the highest first.
struct Bytes<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn number(&mut self) -> Option<usize> {
        let mut v = 0;
        for _ in 0..4 {
            let b = *self.b.get(self.at)?;
            self.at += 1;
            v = v << 7 | usize::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let part = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(part)
    }
}

/// The list of streams at the start of `b` and its length; `None` when it is no such list.
fn list(b: &[u8]) -> Option<(Vec<(u8, Kind)>, usize)> {
    let mut r = Bytes { b, at: 0 };
    let mut out: Vec<(u8, Kind)> = Vec::new();
    loop {
        let (id, size) = (r.number()?, r.number()?);
        if (id, size) == (0, 0) {
            return Some((out, r.at));
        }
        let body = r.take(size)?;
        let word = |i: usize| u16::from_be_bytes([body[i], body[i + 1]]);
        let kind = match (id, size) {
            (1, 12) | (3, 13) => Kind::Video {
                codec: body[1],
                rate: (word(2), word(4)),
                width: word(6),
                height: word(8),
                eyes: match body.get(12).map(|v| v & 15) {
                    None | Some(6) => Eyes::One,
                    Some(0) => Eyes::Alternate,
                    Some(other) => Eyes::Other(other),
                },
            },
            // no console plays more; the numbers go into sums further on
            (2, 6) if body[5] >= 8 || body[2] >= 4 => return None,
            (2, 6) => Kind::Sound {
                codec: match body[1] {
                    0 => Codec::Fast,
                    1 => Codec::Ima,
                    other => Codec::Other(other),
                },
                rate: u32::from_be_bytes([0, body[2], body[3], body[4]]) + 1,
                channels: usize::from(body[5]) + 1,
            },
            (4, 2) => Kind::Timeline { of: body[1] },
            _ => return None,
        };
        if out.iter().any(|(i, _)| *i == body[0]) || out.len() == 16 {
            return None;
        }
        out.push((body[0], kind));
    }
}

/// The streams a file's start lists, for a look without reading the file.
pub fn streams(head: &[u8]) -> Option<Vec<Kind>> {
    is(head)
        .then(|| list(&head[SYNC..]))
        .flatten()
        .map(|(l, _)| l.into_iter().map(|(_, k)| k).collect())
}

/// Reads bits from the highest on.
struct Bits<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u64> {
        let v = self.b.get(self.at / 8)? >> (7 - self.at % 8) & 1;
        self.at += 1;
        Some(v.into())
    }
    fn bits(&mut self, n: usize) -> Option<u64> {
        (0..n).try_fold(0, |v, _| Some(v << 1 | self.bit()?))
    }
    /// How many zeros come before a one; at most eight.
    fn zeros(&mut self) -> Option<usize> {
        (0..=8).find_map(|n| match self.bit() {
            None => Some(None),
            Some(1) => Some(Some(n)),
            Some(_) => None,
        })?
    }
    /// A small number: the zeros before a one say how many bits follow.
    fn small(&mut self) -> Option<u64> {
        let n = self.zeros()?;
        self.bits(n + 1)
    }
}

/// A piece of a frame, and what it says when it is the frame's last.
struct Piece {
    stream: u8,
    /// Whether the frame is a key frame, and its time from the last sync header.
    last: Option<(bool, i64)>,
    size: usize,
    header: usize,
}

fn piece(b: &[u8]) -> Option<Piece> {
    let mut r = Bits { b, at: 0 };
    let stream = r.small()? as u8;
    let last = match r.bit()? {
        0 => None,
        _ => {
            let kind = r.small()?;
            let back = r.bit()? == 1;
            let n = r.zeros()?;
            let time = r.bits(28 + 2 * n)? as i64;
            Some((kind == 0, if back { -time } else { time }))
        }
    };
    let size = r.bits(13)? as usize + 1;
    Some(Piece {
        stream,
        last,
        size,
        header: r.at.div_ceil(8),
    })
}

/// The video in `b`, every byte accounted for.
pub fn read(b: &[u8]) -> Result<Movie, AudioError> {
    if !is(b) || b.len() > u32::MAX as usize {
        return Err(bad("not a video"));
    }
    let (known, _) = list(&b[SYNC..]).ok_or_else(|| bad("a list of streams that is not known"))?;
    let mut streams: Vec<Stream> = known
        .iter()
        .map(|&(index, kind)| Stream {
            index,
            kind,
            frames: Vec::new(),
        })
        .collect();
    let mut pieces: Vec<Range<u32>> = Vec::new();
    // the pieces of each stream's frame not finished yet
    let mut open: Vec<Vec<Range<u32>>> = vec![Vec::new(); streams.len()];
    let mut sizes = Sizes::default();
    let (mut time, mut packet) = (0i64, 0usize);
    let mut waiting = 0;
    let mut at = 0;
    while at < b.len() {
        let start = at;
        let broken = |what: &str| bad(format!("{what} in the packet at {start:#x}"));
        if let Some(s) = sync(&b[at..]) {
            let (again, len) = list(&b[at + SYNC..]).ok_or_else(|| broken("a broken list"))?;
            if again != known {
                return Err(broken("other streams than at the start"));
            }
            (time, packet) = (s.time, s.packet);
            at += SYNC + len;
        }
        let end = start.saturating_add(packet).min(b.len());
        let flags = *b.get(at).ok_or_else(|| broken("no block byte"))?;
        at += 1;
        if flags & 2 != 0 {
            return Err(AudioError::Unsupported(
                "a MOFLEX whose packets are counted".into(),
            ));
        }
        // a zero byte, or the packet's full size, ends it
        while at < end {
            if b[at] == 0 {
                at += 1;
                break;
            }
            let p = piece(&b[at..end]).ok_or_else(|| broken("a broken piece"))?;
            let i = streams
                .iter()
                .position(|s| s.index == p.stream)
                .ok_or_else(|| broken("a stream the list lacks"))?;
            let from = at + p.header;
            let to = from + p.size;
            if to > end {
                return Err(broken("a piece past the end"));
            }
            at = to;
            sizes.payload += p.size;
            waiting += 1;
            if pieces.len() + waiting > MAX_PIECES {
                return Err(bad("too many pieces"));
            }
            open[i].push(from as u32..to as u32);
            if let Some((key, offset)) = p.last {
                let first = pieces.len() as u32;
                waiting -= open[i].len();
                let size = open[i].iter().map(|r| (r.end - r.start) as usize).sum();
                pieces.append(&mut open[i]);
                streams[i].frames.push(Frame {
                    time: time
                        .checked_add(offset)
                        .ok_or_else(|| broken("a time out of range"))?,
                    key,
                    pieces: first..pieces.len() as u32,
                    size,
                });
            }
        }
        if flags & 1 == 0 {
            // of one size: what is left holds old bytes
            at = start + packet;
            if at > b.len() {
                return Err(broken("the file ends"));
            }
        }
        sizes.packets += 1;
    }
    if open.iter().any(|o| !o.is_empty()) {
        return Err(bad("the file ends in the middle of a frame"));
    }
    sizes.other = b.len() - sizes.payload;
    Ok(Movie {
        streams,
        sizes,
        pieces,
    })
}

/// "0:12" or "3.4 s" for microseconds.
fn clock(us: i64) -> String {
    let seconds = us as f64 / 1e6;
    if seconds < 10.0 {
        return format!("{seconds:.1} s");
    }
    let s = seconds.round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Stream {
    /// Microseconds from one picture to the next, from the pictures' own times (both eyes of a
    /// pair have the same).
    fn step(&self) -> Option<f64> {
        let (first, last) = (self.frames.first()?.time, self.frames.last()?.time);
        let steps = self.frames.windows(2).filter(|w| w[0].time != w[1].time);
        let n = steps.count();
        (n > 0 && last > first).then_some((last as f64 - first as f64) / n as f64)
    }

    /// Pictures a second, each eye for itself.
    pub fn pictures_a_second(&self) -> Option<f64> {
        self.step().map(|us| 1e6 / us)
    }

    /// Samples of a sound stream: what its frames' sizes say, or, for a codec that is not known,
    /// their times.
    pub fn samples(&self) -> usize {
        match self.kind {
            Kind::Sound {
                codec: Codec::Other(_),
                rate,
                ..
            } => match (self.step(), self.frames.first(), self.frames.last()) {
                (Some(step), Some(a), Some(z)) => {
                    ((z.time as f64 - a.time as f64 + step) * f64::from(rate) / 1e6) as usize
                }
                _ => 0,
            },
            Kind::Sound {
                codec, channels, ..
            } => self
                .frames
                .iter()
                .map(|f| frame_samples(codec, channels, f.size))
                .sum(),
            _ => 0,
        }
    }

    /// "400 x 240, 29.9 pictures a second, 11.6 s, 3D, left eye first" or
    /// "IMA-ADPCM, 2 channels, 32728 Hz, 0:12".
    pub fn facts(&self) -> String {
        match self.kind {
            Kind::Video {
                width,
                height,
                eyes,
                ..
            } => {
                let mut parts = vec![format!("{width} x {height}")];
                if let Some(rate) = self.pictures_a_second() {
                    parts.push(format!("{rate:.1} pictures a second"));
                    let step = self.step().unwrap_or(0.0) as i64;
                    let (a, z) = (&self.frames[0], &self.frames[self.frames.len() - 1]);
                    parts.push(clock(z.time.saturating_sub(a.time).saturating_add(step)));
                }
                match eyes {
                    Eyes::One => {}
                    Eyes::Alternate => parts.push("3D, left eye first".into()),
                    Eyes::Other(n) => parts.push(format!("3D in layout {n}")),
                }
                parts.join(", ")
            }
            Kind::Sound {
                codec,
                rate,
                channels,
            } => {
                // far apart times give more than a whole number holds
                let time = self.samples() as f64 * 1e6 / f64::from(rate);
                format!(
                    "{}, {}, {rate} Hz, {}",
                    codec.name(),
                    if channels == 1 {
                        "1 channel".into()
                    } else {
                        format!("{channels} channels")
                    },
                    clock(time as i64)
                )
            }
            Kind::Timeline { of } => format!("an index of stream {of}"),
        }
    }
}

/// The samples of each channel in a frame of `size` bytes.
fn frame_samples(codec: Codec, channels: usize, size: usize) -> usize {
    match codec {
        Codec::Ima => size.saturating_sub(4 * channels) / channels * 2,
        Codec::Fast => size / (fast::BLOCK * channels) * fast::SAMPLES,
        Codec::Other(_) => 0,
    }
}

impl Movie {
    /// The bytes of `frame` in the file `b`.
    pub fn frame(&self, b: &[u8], frame: &Frame) -> Vec<u8> {
        let mut out = Vec::with_capacity(frame.size);
        for r in &self.pieces[frame.pieces.start as usize..frame.pieces.end as usize] {
            out.extend_from_slice(&b[r.start as usize..r.end as usize]);
        }
        out
    }

    /// The video streams' facts, one line each.
    pub fn pictures(&self) -> Vec<String> {
        self.streams
            .iter()
            .filter(|s| matches!(s.kind, Kind::Video { .. }))
            .map(Stream::facts)
            .collect()
    }

    /// The sound streams.
    pub fn sounds(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|s| matches!(s.kind, Kind::Sound { .. }))
    }

    /// The samples of `sound`, one of [`Movie::sounds`], from the file `b`.
    pub fn decode(&self, b: &[u8], sound: &Stream) -> Result<Vec<Vec<i16>>, AudioError> {
        let Kind::Sound {
            codec, channels, ..
        } = sound.kind
        else {
            return Err(bad("not a sound stream"));
        };
        // its size is only known where the codec is
        if let Codec::Other(_) = codec {
            return Err(AudioError::Unsupported(format!(
                "playing a video's sound in {}",
                codec.name()
            )));
        }
        let mut out = vec![Vec::with_capacity(sound.samples()); channels];
        let mut fast = vec![fast::Decoder::default(); channels];
        for f in &sound.frames {
            let bytes = self.frame(b, f);
            match codec {
                Codec::Ima => {
                    ima_frame(&bytes, &mut out)?;
                }
                Codec::Fast => {
                    if bytes.len() % (fast::BLOCK * channels) != 0 {
                        return Err(bad(format!("a frame of sound of {} bytes", bytes.len())));
                    }
                    for (i, block) in bytes.chunks_exact(fast::BLOCK).enumerate() {
                        let block = block.try_into().expect("a whole block");
                        fast[i % channels].block(block, &mut out[i % channels]);
                    }
                }
                Codec::Other(_) => unreachable!("refused above"),
            }
        }
        Ok(out)
    }
}

/// Decodes a frame of IMA-ADPCM sound onto `out`: each channel's state, then the channels in
/// turn. Returns the states it leaves.
fn ima_frame(b: &[u8], out: &mut [Vec<i16>]) -> Result<Vec<State>, AudioError> {
    let channels = out.len();
    let body = 4 * channels;
    if b.len() < body || (b.len() - body) % (TURN * channels) != 0 {
        return Err(bad(format!("a frame of sound of {} bytes", b.len())));
    }
    let word = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let mut states = (0..channels)
        .map(|c| {
            let step = usize::from(word(4 * c));
            let sample = i32::from(word(4 * c + 2) as i16);
            (step <= 88)
                .then_some(State { sample, step })
                .ok_or_else(|| bad("a step out of range"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (i, turn) in b[body..].chunks_exact(TURN).enumerate() {
        let c = i % channels;
        for &byte in turn {
            out[c].push(states[c].next_added(byte & 15));
            out[c].push(states[c].next_added(byte >> 4));
        }
    }
    Ok(states)
}

/// For the check over real files: whether each frame of `sound` leaves the state the next one
/// starts with, as (right, all).
#[cfg(any(test, feature = "test-support"))]
pub fn states_that_hold(b: &[u8], movie: &Movie, sound: &Stream) -> (usize, usize) {
    let Kind::Sound {
        codec: Codec::Ima,
        channels,
        ..
    } = sound.kind
    else {
        return (0, 0);
    };
    let (mut right, mut all) = (0, 0);
    let mut left: Option<Vec<State>> = None;
    for f in &sound.frames {
        let bytes = movie.frame(b, f);
        if let Some(left) = left.take() {
            for (c, s) in left.iter().enumerate() {
                let at = |i: usize| u16::from_le_bytes([bytes[4 * c + i], bytes[4 * c + i + 1]]);
                all += 1;
                right += usize::from(
                    usize::from(at(0)) == s.step && i32::from(at(2) as i16) == s.sample,
                );
            }
        }
        left = ima_frame(&bytes, &mut vec![Vec::new(); channels]).ok();
    }
    (right, all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::moflex_bytes;

    #[test]
    fn a_video_tells_its_streams_and_gives_its_sound() {
        let b = moflex_bytes(true);
        assert!(is(&b));
        let m = read(&b).unwrap();
        assert_eq!(m.sizes.payload + m.sizes.other, b.len());
        assert_eq!(
            m.pictures(),
            ["400 x 240, 29.9 pictures a second, 0.3 s, 3D, left eye first"]
        );
        let sound = m.sounds().next().unwrap();
        assert_eq!(sound.facts(), "IMA-ADPCM, 2 channels, 32728 Hz, 0.3 s");
        let pcm = m.decode(&b, sound).unwrap();
        assert_eq!((pcm.len(), pcm[0].len()), (2, sound.samples()));
        // the tone the builder wrote, as closely as the codec keeps it once it has caught up
        let want = crate::testing::tone(sound.samples(), 32_728, 440.0, 9000.0);
        let off = pcm[0]
            .iter()
            .zip(&want)
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs());
        assert!(off.skip(200).max().unwrap() < 1500);
        assert!(pcm[1].iter().all(|&v| v.abs() < 8), "the second is silent");
        assert_eq!(states_that_hold(&b, &m, sound), (18, 18));
        // the frames are whole, however the packets cut them
        let video = &m.streams[0];
        assert_eq!(video.frames.len(), 20);
        assert!(video.frames[0].key && !video.frames[1].key);
        assert_eq!(m.frame(&b, &video.frames[3]), vec![3u8; 5003]);
        assert_eq!(
            streams(&b[..64]).unwrap().len(),
            2,
            "its start lists the streams"
        );
    }

    #[test]
    fn packets_of_one_size_and_no_sound() {
        let b = moflex_bytes(false);
        let m = read(&b).unwrap();
        assert_eq!(m.sounds().count(), 0);
        assert_eq!(b.len() % 4096, 0);
        assert_eq!(m.frame(&b, &m.streams[0].frames[7]), vec![7u8; 5007]);
    }

    #[test]
    fn damaged_videos_are_errors_not_panics() {
        for b in [moflex_bytes(true), moflex_bytes(false)] {
            let packets = b.len() / 4096;
            for cut in (0..b.len()).step_by(97).chain(0..200) {
                let _ = read(&b[..cut]);
            }
            assert!(read(&b[..b.len() - 5000]).is_err());
            for at in (0..200).chain((1..packets).flat_map(|p| p * 4096..p * 4096 + 24)) {
                for v in [0, 1, 0x4C, 0x7F, 0x80, 0xFF] {
                    let mut m = b.clone();
                    m[at] = v;
                    if let Ok(movie) = read(&m) {
                        for s in movie.sounds() {
                            let _ = movie.decode(&m, s);
                            let _ = s.facts();
                        }
                        let _ = movie.pictures();
                    }
                }
            }
        }
    }

    /// A sync header at `time` with the streams `list`.
    fn begin(time: i64, list: &[u8]) -> Vec<u8> {
        let word = time.to_be_bytes();
        let sum = word
            .chunks_exact(2)
            .fold(0xAAAA, |s, w| s ^ u16::from_be_bytes([w[0], w[1]]));
        let mut b = b"L2".to_vec();
        b.extend(sum.to_be_bytes());
        b.extend(word);
        b.extend(4095u16.to_be_bytes());
        b.extend(list);
        b
    }

    #[test]
    fn far_times_are_shown_not_a_crash() {
        const PICTURES: [u8; 17] = [3, 13, 0, 0, 0, 60, 0, 1, 1, 0x90, 0, 240, 1, 1, 6, 0, 0];
        let two = |time: i64| {
            let mut b = Vec::new();
            for t in [1, time] {
                b.extend(begin(t, &PICTURES));
                b.extend([9, 0xB2, 0, 0, 0, 0, 0, 7, 0]);
            }
            b
        };
        let facts = |time| read(&two(time)).unwrap().pictures();
        assert_eq!(
            facts(1_000_001),
            ["400 x 240, 1.0 pictures a second, 2.0 s"]
        );
        let far = facts(i64::MAX);
        assert!(!far[0].contains('-'), "{far:?}");
        // a sound of a codec that is not known goes by the times too
        for time in [1 << 50, i64::MAX] {
            let mut b = Vec::new();
            for t in [1, time] {
                b.extend(begin(t, &[2, 6, 0, 2, 0, 0x7F, 0xFF, 1, 0, 0]));
                b.extend([9, 0xB2, 0, 0, 0, 0, 0, 7, 0]);
            }
            let read = read(&b).unwrap();
            let far: Vec<String> = read.streams.iter().map(Stream::facts).collect();
            assert!(!far[0].contains('-'), "{far:?}");
        }
    }

    #[test]
    fn a_sound_no_console_plays_is_refused() {
        for (rate, channels, reads) in [
            ([0, 0x7F, 0xFF], 1, true),
            ([3, 0, 0], 7, true),
            ([4, 0, 0], 1, false),
            ([0, 0x7F, 0xFF], 8, false),
        ] {
            let [a, b, c] = rate;
            let list = [2, 6, 0, 1, a, b, c, channels, 0, 0];
            assert_eq!(streams(&begin(1, &list)).is_some(), reads, "{list:?}");
        }
    }

    #[test]
    fn a_codec_not_known_is_as_long_as_its_times_say() {
        let known = read(&crate::testing::moflex_with(Some(1))).unwrap();
        let other = read(&crate::testing::moflex_with(Some(2))).unwrap();
        let samples = |m: &Movie| m.sounds().next().unwrap().samples() as f64;
        assert!((samples(&other) / samples(&known) - 1.0).abs() < 0.05);
        assert!(!other.sounds().next().unwrap().facts().ends_with(" 0.0 s"));
    }
}
