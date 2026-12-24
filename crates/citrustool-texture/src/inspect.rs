//! Read-only looks into an image and the file it comes from, for the texture views: how the
//! values spread (histogram), one channel as grey, where a pixel is stored (with its ETC1 block),
//! the blocks of a texture file, and what other formats would cost and lose.

use crate::pica::{self, Format, Rgba};
use crate::{cgfx, clim, ctpk, darc, etc1, flim, gftex};

/// How many pixels have each value, per channel and for the luminance (Rec. 601).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Histogram {
    pub red: [u32; 256],
    pub green: [u32; 256],
    pub blue: [u32; 256],
    pub alpha: [u32; 256],
    pub luminance: [u32; 256],
}

/// The histogram of every pixel of `image`.
pub fn histogram(image: &Rgba) -> Histogram {
    let mut h = Histogram {
        red: [0; 256],
        green: [0; 256],
        blue: [0; 256],
        alpha: [0; 256],
        luminance: [0; 256],
    };
    for &p in &image.pixels {
        h.red[usize::from(p[0])] += 1;
        h.green[usize::from(p[1])] += 1;
        h.blue[usize::from(p[2])] += 1;
        h.alpha[usize::from(p[3])] += 1;
        h.luminance[usize::from(pica::luma(p))] += 1;
    }
    h
}

/// Which part of a picture to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Red,
    Green,
    Blue,
    Alpha,
    /// The colour without its alpha.
    Colour,
}

/// One channel of `image` as an opaque grey picture; `Colour` is the RGB, opaque.
pub fn channel(image: &Rgba, channel: Channel) -> Rgba {
    let pixels = image
        .pixels
        .iter()
        .map(|&[r, g, b, a]| {
            let grey = |v: u8| [v, v, v, 255];
            match channel {
                Channel::Red => grey(r),
                Channel::Green => grey(g),
                Channel::Blue => grey(b),
                Channel::Alpha => grey(a),
                Channel::Colour => [r, g, b, 255],
            }
        })
        .collect();
    Rgba {
        width: image.width,
        height: image.height,
        pixels,
    }
}

/// Where one pixel of a texture is stored, and what it reads as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelSource {
    /// The pixel as `pica::decode` gives it.
    pub rgba: [u8; 4],
    /// Where its bytes start in the level's data: the pixel's own bytes (for 4-bit formats the
    /// byte it shares with its neighbour), or for ETC1 and ETC1A4 the whole block's (alpha first).
    pub offset: usize,
    pub bytes: Vec<u8>,
    /// For ETC1 and ETC1A4: the block's colour word and its 16 pixels decoded, `[row][column]`,
    /// with the block's alpha (255 for ETC1).
    pub block: Option<(u64, [[[u8; 4]; 4]; 4])>,
}

/// Where pixel (`x`, `y`) of level 0 of a `width`×`height` texture lies in `data`, in the tile and
/// Z order `pica::decode` reads. None when the size is not whole tiles, the point is outside or the
/// data is too short.
pub fn pixel_source(
    format: Format,
    data: &[u8],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
) -> Option<PixelSource> {
    if width == 0 || height == 0 || width % 8 != 0 || height % 8 != 0 || x >= width || y >= height {
        return None;
    }
    let need = width.checked_mul(height)?.checked_mul(format.bits())? / 8;
    if data.len() < need {
        return None;
    }
    if format.lossy() {
        let size = pica::etc_block_bytes(format);
        let offset = pica::block_index(width, x, y) * size;
        let bytes = data.get(offset..offset + size)?.to_vec();
        let word_of =
            |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or_default());
        let (alpha, word) = if format == Format::Etc1A4 {
            (Some(etc1::decode_alpha(word_of(0))), word_of(8))
        } else {
            (None, word_of(0))
        };
        let colours = etc1::decode_block(word);
        let mut block = [[[0u8; 4]; 4]; 4];
        for (row, out) in block.iter_mut().enumerate() {
            for (column, p) in out.iter_mut().enumerate() {
                let [r, g, b] = colours[row][column];
                *p = [r, g, b, alpha.map_or(255, |a| a[row][column])];
            }
        }
        Some(PixelSource {
            rgba: block[y % 4][x % 4],
            offset,
            bytes,
            block: Some((word, block)),
        })
    } else {
        let i = pica::pixel_index(width, x, y);
        let (offset, len) = match format.bits() {
            4 => (i / 2, 1),
            bits => (i * bits / 8, bits / 8),
        };
        Some(PixelSource {
            rgba: pica::read_pixel(format, data, i),
            offset,
            bytes: data.get(offset..offset + len)?.to_vec(),
            block: None,
        })
    }
}

/// A named stretch of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub offset: usize,
    pub size: usize,
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn section(name: impl Into<String>, offset: usize, size: usize) -> Section {
    Section {
        name: name.into(),
        offset,
        size,
    }
}

/// The parts of a texture file, by offset: a BCLIM's or BFLIM's pixels, header and `imag` block; a
/// CGFX's header, blocks, texture dictionary, texture objects and each texture's pixels; a CTPK's
/// header, entries, tables and each texture's pixels; a GF texture's header and pixels; a DARC's
/// header, table, names and files; a BCLYT's or BCLAN's header and sections. Any other file is
/// one section, `file`; an empty one has none. Sections stay inside the file; a CGFX's dictionary
/// and textures lie inside its blocks.
pub fn sections(bytes: &[u8]) -> Vec<Section> {
    let mut out = if crate::darc::is_darc(bytes) {
        darc_sections(bytes)
    } else if bytes.starts_with(b"CGFX") {
        cgfx_sections(bytes)
    } else if bytes.starts_with(b"CTPK") {
        ctpk_sections(bytes)
    } else if let Ok(all) = gftex::textures(bytes) {
        let mut parts = vec![section("header", 0, 0x80)];
        parts.extend(
            all.iter()
                .map(|t| section(format!("texture {}", t.name), t.offset, t.size)),
        );
        parts
    } else if bytes.starts_with(b"CLYT") || bytes.starts_with(b"CLAN") {
        block_sections(bytes)
    } else if let (Ok(_), Some(footer)) = (clim::read(bytes), bytes.len().checked_sub(0x28)) {
        vec![
            section("pixels", 0, footer),
            section("CLIM header", footer, 0x14),
            section("imag", footer + 0x14, 0x14),
        ]
    } else if let (Ok(_), Some(footer)) = (flim::read(bytes), bytes.len().checked_sub(0x28)) {
        vec![
            section("pixels", 0, footer),
            section("FLIM header", footer, 0x14),
            section("imag", footer + 0x14, 0x14),
        ]
    } else {
        Vec::new()
    };
    out.retain(|s| {
        s.offset
            .checked_add(s.size)
            .is_some_and(|end| end <= bytes.len())
    });
    if out.is_empty() && !bytes.is_empty() {
        out.push(section("file", 0, bytes.len()));
    }
    out.sort_by_key(|s| (s.offset, std::cmp::Reverse(s.size)));
    out
}

/// A BCLYT's or BCLAN's header and its sections, each named by its magic, as far as they fit.
fn block_sections(b: &[u8]) -> Vec<Section> {
    let header = b
        .get(6..8)
        .map_or(0, |h| usize::from(u16::from_le_bytes([h[0], h[1]])));
    let mut out = vec![section("header", 0, header)];
    let count = u32_at(b, 0x10).unwrap_or(0);
    let mut at = header;
    for _ in 0..count.min(b.len() / 8) {
        let (Some(magic), Some(size)) = (b.get(at..at + 4), u32_at(b, at + 4)) else {
            break;
        };
        if size < 8 || at.checked_add(size).is_none_or(|end| end > b.len()) {
            break;
        }
        out.push(section(String::from_utf8_lossy(magic), at, size));
        at += size;
    }
    out
}

fn ctpk_sections(b: &[u8]) -> Vec<Section> {
    let mut out = vec![section("header", 0, 0x20)];
    let (Ok(textures), Some(hashes)) = (ctpk::textures(b), u32_at(b, 0x10)) else {
        return out;
    };
    let entries = 0x20 * textures.len();
    out.push(section("entries", 0x20, entries));
    // the levels' sizes, then the names, up to the hash table
    let tables = 0x20 + entries;
    let sizes = 4 * textures.iter().map(|t| t.levels as usize).sum::<usize>();
    out.push(section("level sizes", tables, sizes));
    if let Some(names) = hashes.checked_sub(tables + sizes) {
        out.push(section("names", tables + sizes, names));
    }
    out.push(section("name hashes", hashes, 8 * textures.len()));
    if let Some(options) = u32_at(b, 0x14) {
        out.push(section("options", options, 4 * textures.len()));
    }
    for t in textures {
        out.push(section(format!("texture {}", t.name), t.offset, t.size));
    }
    out
}

fn darc_sections(b: &[u8]) -> Vec<Section> {
    let mut out = vec![section("header", 0, 0x1C.min(b.len()))];
    let (Some(table), Some(table_len), Ok(files)) =
        (u32_at(b, 0x10), u32_at(b, 0x14), darc::files(b))
    else {
        return out;
    };
    let Some(count) = u32_at(b, table + 8) else {
        return out;
    };
    out.push(section("table", table, 12 * count));
    let names = table + 12 * count;
    if let Some(len) = (table + table_len).checked_sub(names) {
        out.push(section("names", names, len));
    }
    for f in files {
        out.push(section(f.path, f.offset, f.size));
    }
    out
}

fn cgfx_sections(b: &[u8]) -> Vec<Section> {
    let header = b
        .get(6..8)
        .map_or(0, |h| usize::from(u16::from_le_bytes([h[0], h[1]])));
    let mut out = vec![section("header", 0, header)];
    // the blocks (DATA, IMAG) follow the header, each with its size after the magic
    let blocks = u32_at(b, 0x10).unwrap_or(0);
    let mut at = header;
    for _ in 0..blocks.min(16) {
        let (Some(magic), Some(size)) = (b.get(at..at + 4), u32_at(b, at + 4)) else {
            break;
        };
        if size < 8 || !magic.iter().all(u8::is_ascii_alphanumeric) {
            break;
        }
        out.push(section(String::from_utf8_lossy(magic), at, size));
        at += size;
    }
    let Ok(dictionary) = cgfx::texture_dictionary(b) else {
        return out;
    };
    if let Some(dict) = cgfx::relative(b, header + 20) {
        out.push(section("textures DICT", dict, 0x1C + 16 * dictionary.len()));
    }
    for (name, at) in &dictionary {
        if b.get(at + 4..at + 8) != Some(b"TXOB".as_slice()) {
            continue;
        }
        // a texture object runs to the end of its image descriptor
        let end = cgfx::relative(b, at + 0x38)
            .filter(|&image| image > *at)
            .map_or(at + 0x3C, |image| image + 0x10);
        out.push(section(
            format!("TXOB {name}"),
            *at,
            end.saturating_sub(*at),
        ));
    }
    if let Ok(textures) = cgfx::textures(b) {
        for t in textures {
            out.push(section(format!("{} pixels", t.name), t.offset, t.size));
        }
    }
    out
}

/// What one format would do to an image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub format: Format,
    /// The bytes of one level (the image padded to whole tiles).
    pub bytes: usize,
    /// The mean difference per channel after encoding and decoding, 0 to 255.
    pub mean_error: f32,
    /// The size the error was measured on: the image's own, or shrunk to fit `COMPARE_LIMIT`.
    pub compared: [usize; 2],
}

/// The largest side `compare_encodings` encodes, so a comparison stays quick.
pub const COMPARE_LIMIT: usize = 1024;

/// `image` encoded in each of `formats` and read back: the cost and the loss, least loss first
/// (then fewest bytes). An image that is not whole tiles is padded with its edge pixels; only the
/// visible part counts. An image over `COMPARE_LIMIT` on a side is shrunk to fit first (the error
/// is the shrunk image's, `compared` says its size; `bytes` stay the whole image's). An empty
/// image gives nothing.
pub fn compare_encodings(image: &Rgba, formats: &[Format]) -> Vec<Candidate> {
    compare_encodings_while(image, formats, || true).unwrap_or_default()
}

/// `compare_encodings` that asks `go_on` before each format and gives None at the first no, so
/// a caller can cancel a long run.
pub fn compare_encodings_while(
    image: &Rgba,
    formats: &[Format],
    go_on: impl Fn() -> bool,
) -> Option<Vec<Candidate>> {
    let (w, h) = (image.width, image.height);
    if w == 0 || h == 0 || image.pixels.len() != w * h || w > 4096 || h > 4096 {
        return Some(Vec::new());
    }
    let full = |format: Format| w.div_ceil(8) * 8 * h.div_ceil(8) * 8 * format.bits() / 8;
    let shrunk;
    let image = if w.max(h) > COMPARE_LIMIT {
        let fit = |v: usize| (v * COMPARE_LIMIT).div_ceil(w.max(h)).max(1);
        shrunk = pica::shrink(image, fit(w), fit(h));
        &shrunk
    } else {
        image
    };
    let (w, h) = (image.width, image.height);
    let (pw, ph) = (w.div_ceil(8) * 8, h.div_ceil(8) * 8);
    let mut padded = Rgba::new(pw, ph);
    for y in 0..ph {
        for x in 0..pw {
            padded.pixels[y * pw + x] = image.get(x.min(w - 1), y.min(h - 1));
        }
    }
    let mut out = Vec::new();
    for &format in formats {
        if !go_on() {
            return None;
        }
        let candidate = (|| {
            let data = pica::encode(format, &padded).ok()?;
            let back = pica::decode(format, &data, pw, ph).ok()?;
            let mut total = 0u64;
            for y in 0..h {
                for x in 0..w {
                    let (a, b) = (image.get(x, y), back.get(x, y));
                    total += (0..4).map(|c| u64::from(a[c].abs_diff(b[c]))).sum::<u64>();
                }
            }
            Some(Candidate {
                format,
                bytes: full(format),
                mean_error: total as f32 / (4 * w * h) as f32,
                compared: [w, h],
            })
        })();
        out.extend(candidate);
    }
    out.sort_by(|a, b| {
        a.mean_error
            .total_cmp(&b.mean_error)
            .then(a.bytes.cmp(&b.bytes))
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{cgfx_bytes, clim_bytes, darc_bytes};

    const FAMILIES: [Format; 6] = [
        Format::Rgba8,
        Format::Rgb565,
        Format::La8,
        Format::A4,
        Format::Etc1,
        Format::Etc1A4,
    ];

    fn counting(len: usize) -> Vec<u8> {
        (0..len).map(|k| (k * 37 + k / 7) as u8).collect()
    }

    fn picture(w: usize, h: usize) -> Rgba {
        let mut i = Rgba::new(w, h);
        for y in 0..h {
            for x in 0..w {
                i.pixels[y * w + x] = [(x * 16) as u8, (y * 16) as u8, ((x + y) * 8) as u8, 200];
            }
        }
        i
    }

    #[test]
    fn a_gf_textures_parts_are_its_header_and_its_pixels() {
        let mut b = crate::testing::gftex_bytes("a.tga", 8, 8, Format::Etc1, 1);
        b.resize(b.len() + 0x60, 0);
        let parts: Vec<_> = sections(&b)
            .into_iter()
            .map(|s| (s.name, s.offset, s.size))
            .collect();
        assert_eq!(
            parts,
            [
                ("header".to_string(), 0, 0x80),
                ("texture a".to_string(), 0x80, 32)
            ]
        );
    }

    #[test]
    fn a_ctpks_parts_cover_the_file_up_to_the_padding() {
        let one = |n| (n, 8, 8, Format::Rgba8, 1);
        let b = crate::testing::ctpk_bytes(&[one("a.tga"), one("bc.tga")]);
        let all = sections(&b);
        let names: Vec<_> = all.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "header",
                "entries",
                "level sizes",
                "names",
                "name hashes",
                "options",
                "texture a",
                "texture bc"
            ]
        );
        for pair in all[..6].windows(2) {
            assert_eq!(pair[0].offset + pair[0].size, pair[1].offset);
        }
        assert_eq!(all[7].offset + all[7].size, b.len());
    }

    #[test]
    fn layout_and_animation_sections_follow_their_headers() {
        use crate::testing::{TestKind, TestMaterial, TestPane, anim_bytes, layout_bytes};
        let mut root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
        root.children.push(TestPane::picture("pic", [4.0, 4.0]));
        let lyt = layout_bytes([20.0, 20.0], &[], &[], &[TestMaterial::plain("m")], &root);
        let s = sections(&lyt);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names[0], "header");
        assert_eq!(s[0].offset, 0);
        assert!(
            names.contains(&"lyt1") && names.contains(&"mat1"),
            "{names:?}"
        );
        assert_eq!(
            names.iter().filter(|n| **n == "pan1").count(),
            1,
            "{names:?}"
        );
        assert!(
            names.contains(&"pic1") && names.contains(&"pas1"),
            "{names:?}"
        );
        let last = s.last().unwrap();
        assert_eq!(
            last.offset + last.size,
            lyt.len(),
            "the sections reach the end"
        );
        let anim = sections(&anim_bytes(5, false, &[], &[]));
        assert!(anim.iter().any(|s| s.name == "pai1"), "{anim:?}");
        // a section count that runs past the end keeps what fits
        let mut cut = lyt.clone();
        cut.truncate(lyt.len() - 4);
        assert!(
            sections(&cut)
                .iter()
                .all(|s| s.offset + s.size <= cut.len())
        );
    }

    #[test]
    fn histogram_counts_every_pixel() {
        let mut i = Rgba::new(3, 2);
        i.pixels = vec![
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [10, 20, 30, 0],
            [10, 20, 30, 0],
            [255, 0, 0, 255],
            [0, 0, 0, 255],
        ];
        let h = histogram(&i);
        for channel in [&h.red, &h.green, &h.blue, &h.alpha, &h.luminance] {
            assert_eq!(channel.iter().sum::<u32>(), 6);
        }
        assert_eq!(h.red[10], 2);
        assert_eq!(h.green[20], 2);
        assert_eq!(h.alpha[0], 2);
        assert_eq!(h.luminance[0], 2);
        assert_eq!(h.luminance[255], 1);
        assert_eq!(h.luminance[76], 1, "pure red is 0.299 light");
        assert_eq!(histogram(&Rgba::new(0, 0)).red.iter().sum::<u32>(), 0);
    }

    #[test]
    fn alpha_channel_is_grey() {
        let mut i = Rgba::new(2, 1);
        i.pixels = vec![[1, 2, 3, 40], [5, 6, 7, 200]];
        assert_eq!(
            channel(&i, Channel::Alpha).pixels,
            vec![[40, 40, 40, 255], [200, 200, 200, 255]]
        );
        assert_eq!(channel(&i, Channel::Green).pixels[1], [6, 6, 6, 255]);
        assert_eq!(channel(&i, Channel::Colour).pixels[0], [1, 2, 3, 255]);
        let c = channel(&i, Channel::Red);
        assert_eq!((c.width, c.height), (2, 1));
    }

    #[test]
    fn pixel_source_matches_decode() {
        let (w, h) = (16, 16);
        for format in FAMILIES {
            let data = counting(pica::data_size(format, w, h, 1));
            let decoded = pica::decode(format, &data, w, h).unwrap();
            for (x, y) in [
                (0, 0),
                (7, 0),
                (8, 0),
                (0, 7),
                (7, 7),
                (8, 8),
                (3, 4),
                (15, 15),
                (9, 14),
            ] {
                let s = pixel_source(format, &data, w, h, x, y).unwrap();
                assert_eq!(s.rgba, decoded.get(x, y), "{} at {x},{y}", format.name());
                assert_eq!(
                    &data[s.offset..s.offset + s.bytes.len()],
                    s.bytes.as_slice()
                );
                assert_eq!(s.block.is_some(), format.lossy());
            }
        }
        // the same bytes a pixel names, read back as one pixel, give the pixel
        let s = pixel_source(Format::Rgba8, &counting(1024), 16, 16, 9, 1).unwrap();
        assert_eq!(s.rgba, [s.bytes[3], s.bytes[2], s.bytes[1], s.bytes[0]]);
        // outside, uneven or short: nothing
        assert!(pixel_source(Format::Rgba8, &counting(1024), 16, 16, 16, 0).is_none());
        assert!(pixel_source(Format::Rgba8, &counting(1024), 12, 16, 0, 0).is_none());
        assert!(pixel_source(Format::Rgba8, &counting(100), 16, 16, 0, 0).is_none());
        assert!(pixel_source(Format::Etc1A4, &[], 0, 0, 0, 0).is_none());
        assert!(pixel_source(Format::Rgba8, &[], usize::MAX - 7, 8, 0, 0).is_none());
    }

    #[test]
    fn etc1_block_round_trips_with_decode_block() {
        let (w, h) = (16, 8);
        for format in [Format::Etc1, Format::Etc1A4] {
            let data = counting(pica::data_size(format, w, h, 1));
            let decoded = pica::decode(format, &data, w, h).unwrap();
            let s = pixel_source(format, &data, w, h, 13, 6).unwrap();
            let (word, block) = s.block.unwrap();
            assert_eq!(s.bytes.len(), if format == Format::Etc1A4 { 16 } else { 8 });
            let colours = etc1::decode_block(word);
            // block (12..16, 4..8) is the second tile's fourth block
            for row in 0..4 {
                for column in 0..4 {
                    let p = block[row][column];
                    assert_eq!([p[0], p[1], p[2]], colours[row][column]);
                    assert_eq!(p, decoded.get(12 + column, 4 + row));
                }
            }
            let size = s.bytes.len();
            assert_eq!(s.offset, 7 * size);
            assert_eq!(
                word.to_le_bytes(),
                data[s.offset + size - 8..s.offset + size]
            );
        }
    }

    #[test]
    fn sections_of_bclim_and_darc() {
        let clim = clim_bytes(20, 10, Format::Rgba8);
        let pixels = 32 * 16 * 4;
        assert_eq!(
            sections(&clim),
            vec![
                section("pixels", 0, pixels),
                section("CLIM header", pixels, 0x14),
                section("imag", pixels + 0x14, 0x14),
            ]
        );
        let flim = crate::testing::flim_bytes(20, 10, Format::Rgba8, 4);
        assert_eq!(
            sections(&flim),
            vec![
                section("pixels", 0, pixels),
                section("FLIM header", pixels, 0x14),
                section("imag", pixels + 0x14, 0x14),
            ]
        );
        let darc = darc_bytes(&[("a/b.bclim", clim.clone()), ("c.bin", vec![1, 2, 3])]);
        let s = sections(&darc);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["header", "table", "names", "a/b.bclim", "c.bin"]);
        let files = darc::files(&darc).unwrap();
        assert_eq!((s[3].offset, s[3].size), (files[0].offset, clim.len()));
        assert_eq!(s[4].size, 3);
        assert!(s.iter().all(|x| x.offset + x.size <= darc.len()));

        let cgfx = cgfx_bytes(&[("t", 8, 8, Format::Rgba8, 1)], &[]);
        let s = sections(&cgfx);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"header"));
        assert!(names.contains(&"textures DICT"));
        assert!(names.contains(&"TXOB t"));
        let t = &cgfx::textures(&cgfx).unwrap()[0];
        assert!(s.contains(&section("t pixels", t.offset, 256)));

        assert_eq!(sections(b"hello"), vec![section("file", 0, 5)]);
        assert!(sections(&[]).is_empty());
        // broken headers fall back to the whole file and never panic
        for broken in [
            &b"darc\xff\xff\xff\xff"[..],
            b"CGFX\xff\xfe\xff\xff\x00\x00\x00\x00\xff\xff\xff\xff\x09\x00\x00\x00",
        ] {
            let s = sections(broken);
            assert!(s.iter().all(|x| x.offset + x.size <= broken.len()));
            assert!(!s.is_empty());
        }
        let mut cut = darc.clone();
        cut.truncate(40);
        assert!(!sections(&cut).is_empty());
    }

    #[test]
    fn compare_encodings_shrinks_big_images_and_says_so() {
        let big = picture(1032, 16);
        let c = compare_encodings(&big, &[Format::Rgba8, Format::Etc1]);
        assert_eq!(c.len(), 2);
        for x in &c {
            assert_eq!(x.compared, [1024, 16], "{}", x.format.name());
        }
        // the cost is the whole image's, padded to tiles
        assert_eq!(c[0].format, Format::Rgba8);
        assert_eq!(c[0].bytes, 1032 * 16 * 4);
        assert_eq!(c[1].bytes, 1032 * 16 / 2);
        let small = compare_encodings(&picture(12, 10), &[Format::Rgba8]);
        assert_eq!(small[0].compared, [12, 10]);
    }

    #[test]
    fn a_cancelled_comparison_stops_between_formats() {
        let image = picture(12, 10);
        let asked = std::cell::Cell::new(0);
        let stop_after_one = || {
            asked.set(asked.get() + 1);
            asked.get() <= 1
        };
        let c = compare_encodings_while(
            &image,
            &[Format::Rgba8, Format::Etc1, Format::L4],
            stop_after_one,
        );
        assert_eq!(c, None);
        assert_eq!(
            asked.get(),
            2,
            "it asks before each format and stops at the first no"
        );
        let all = compare_encodings_while(&image, &[Format::Rgba8, Format::Etc1], || true);
        assert_eq!(
            all,
            Some(compare_encodings(&image, &[Format::Rgba8, Format::Etc1]))
        );
    }

    #[test]
    fn compare_encodings_orders_by_error() {
        let image = picture(12, 10);
        let c = compare_encodings(
            &image,
            &[
                Format::Etc1,
                Format::L4,
                Format::Rgba8,
                Format::Rgba4,
                Format::A8,
            ],
        );
        assert_eq!(c.len(), 5);
        assert_eq!(c[0].format, Format::Rgba8);
        assert_eq!(c[0].mean_error, 0.0, "lossless");
        assert_eq!(c[0].bytes, 16 * 16 * 4);
        assert!(c.windows(2).all(|p| p[0].mean_error <= p[1].mean_error));
        assert!(c.iter().skip(1).all(|x| x.mean_error > 0.0));
        let etc = c.iter().find(|x| x.format == Format::Etc1).unwrap();
        assert_eq!(etc.bytes, 16 * 16 / 2);
        // opaque greys lose nothing in L8 either
        let mut grey = Rgba::new(8, 8);
        for (k, p) in grey.pixels.iter_mut().enumerate() {
            *p = [k as u8 * 4, k as u8 * 4, k as u8 * 4, 255];
        }
        let c = compare_encodings(&grey, &[Format::L8, Format::Rgb8]);
        assert!(c.iter().all(|x| x.mean_error == 0.0));
        assert_eq!(c[0].format, Format::L8, "fewer bytes first on a tie");
        assert!(compare_encodings(&Rgba::new(0, 0), &[Format::Rgba8]).is_empty());
    }
}
