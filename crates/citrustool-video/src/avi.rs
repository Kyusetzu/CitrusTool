//! An AVI file of JPEG pictures and plain samples: large, but every player and editor takes it.

use std::io::{self, SeekFrom};

use citrus_core::output::WriteSeek;

/// The most bytes an AVI without extensions holds that all programs read.
pub const LIMIT: u64 = (1 << 31) - 1;

/// What goes into the headers.
pub struct Shape {
    pub width: usize,
    pub height: usize,
    /// Microseconds from one picture to the next.
    pub step: f64,
    pub pictures: usize,
    /// Samples a second, channels, and samples of each.
    pub sound: Option<(u32, usize, usize)>,
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend(id);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
}

fn words(out: &mut Vec<u8>, list: &[u32]) {
    list.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

/// The headers up to the first picture. `largest` is the most bytes a picture has.
fn header(shape: &Shape, largest: u32) -> Vec<u8> {
    let (width, height) = (shape.width as u32, shape.height as u32);
    let pictures = shape.pictures as u32;
    let mut lists = Vec::new();
    let mut main = Vec::new();
    let streams = 1 + u32::from(shape.sound.is_some());
    // it has an index, and sound lies between the pictures
    let flags = 0x110;
    #[rustfmt::skip]
    words(&mut main, &[
        shape.step.round() as u32, 0, 0, flags, pictures, 0, streams, largest, width, height,
        0, 0, 0, 0,
    ]);
    chunk(&mut lists, b"avih", &main);
    // the rate as a fraction, exact to a hundredth of a microsecond
    let step = (shape.step * 100.0).round() as u32;
    let mut stream = b"vidsMJPG".to_vec();
    #[rustfmt::skip]
    words(&mut stream, &[0, 0, 0, step, 100_000_000, 0, pictures, largest, u32::MAX, 0]);
    [0, 0, width as u16, height as u16]
        .iter()
        .for_each(|v| stream.extend(v.to_le_bytes()));
    let mut format = Vec::new();
    words(&mut format, &[40, width, height, 1 | 24 << 16]);
    format.extend(b"MJPG");
    words(&mut format, &[width * height * 3, 0, 0, 0, 0]);
    let mut one = b"strl".to_vec();
    chunk(&mut one, b"strh", &stream);
    chunk(&mut one, b"strf", &format);
    chunk(&mut lists, b"LIST", &one);
    if let Some((rate, channels, samples)) = shape.sound {
        let frame = 2 * channels as u32;
        let mut stream = b"auds\0\0\0\0".to_vec();
        #[rustfmt::skip]
        words(&mut stream, &[
            0, 0, 0, frame, rate * frame, 0, samples as u32, rate * frame, u32::MAX, frame, 0, 0,
        ]);
        let mut format = Vec::new();
        words(
            &mut format,
            &[1 | (channels as u32) << 16, rate, rate * frame],
        );
        words(&mut format, &[frame | 16 << 16]);
        let mut one = b"strl".to_vec();
        chunk(&mut one, b"strh", &stream);
        chunk(&mut one, b"strf", &format);
        chunk(&mut lists, b"LIST", &one);
    }
    let mut out = b"RIFF\0\0\0\0AVI ".to_vec();
    let mut all = b"hdrl".to_vec();
    all.extend(lists);
    chunk(&mut out, b"LIST", &all);
    out.extend(b"LIST\0\0\0\0movi");
    out
}

/// Writes pictures and sound in turn, and the sizes and the index at the end.
pub struct Writer<'a> {
    out: &'a mut dyn WriteSeek,
    shape: Shape,
    /// Bytes written so far, and those before the pictures.
    at: u64,
    start: u64,
    index: Vec<u8>,
    largest: u32,
}

impl<'a> Writer<'a> {
    pub fn new(out: &'a mut dyn WriteSeek, shape: Shape) -> io::Result<Writer<'a>> {
        let head = header(&shape, 0);
        out.write_all(&head)?;
        Ok(Writer {
            out,
            shape,
            at: head.len() as u64,
            start: head.len() as u64 - 4,
            index: Vec::new(),
            largest: 0,
        })
    }

    fn put(&mut self, id: &[u8; 4], body: &[u8]) -> io::Result<()> {
        let size = body.len() as u64 + 8 + (body.len() as u64 & 1);
        if self.at + size + self.index.len() as u64 + 32 > LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "an AVI file holds no more than 2 GB; save its pictures instead",
            ));
        }
        self.index.extend(id);
        let at = (self.at - self.start) as u32;
        words(&mut self.index, &[0x10, at, body.len() as u32]);
        self.out.write_all(id)?;
        self.out.write_all(&(body.len() as u32).to_le_bytes())?;
        self.out.write_all(body)?;
        if body.len() % 2 == 1 {
            self.out.write_all(&[0])?;
        }
        self.at += size;
        Ok(())
    }

    /// The next picture, a JPEG file.
    pub fn picture(&mut self, jpeg: &[u8]) -> io::Result<()> {
        self.largest = self.largest.max(jpeg.len() as u32);
        self.put(b"00dc", jpeg)
    }

    /// The next samples, the channels in turn.
    pub fn samples(&mut self, samples: &[u8]) -> io::Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        self.put(b"01wb", samples)
    }

    pub fn finish(self) -> io::Result<()> {
        let mut index = Vec::with_capacity(self.index.len() + 8);
        chunk(&mut index, b"idx1", &self.index);
        self.out.write_all(&index)?;
        // now the sizes are known
        let all = self.at + index.len() as u64;
        let mut head = header(&self.shape, self.largest);
        head[4..8].copy_from_slice(&(all as u32 - 8).to_le_bytes());
        let movi = self.start as usize - 4;
        head[movi..movi + 4].copy_from_slice(&((self.at - self.start) as u32).to_le_bytes());
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&head)
    }
}
