//! PTCL (`SPBD`): a game's particle effects. Sets of emitters, the emitters' images one after the
//! other, and at the end the names. Each emitter names its image's size, format and place, so an
//! image can change in place. What else an emitter holds is not understood here and stays as it is.

use crate::TextureError;
use crate::layout::{u16_at, u32_at};
use crate::pica::{self, Format, Rgba};

const WHAT: &str = "PTCL";
const SET: usize = 0x1C;
/// An emitter's words that say where its image lies.
pub const IMAGE_WORDS: std::ops::Range<usize> = 5..10;

fn bad(why: &str) -> TextureError {
    TextureError::format(WHAT, why)
}

/// An emitter's image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub format: Format,
    /// In the file.
    pub offset: usize,
    pub size: usize,
}

/// One emitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emitter {
    pub set: String,
    pub name: String,
    /// Where it starts in the file.
    pub offset: usize,
    /// Its image, where its words read as one.
    pub image: Option<Image>,
}

fn name_at(b: &[u8], names: usize, at: usize) -> String {
    let from = names.saturating_add(at);
    let tail = b.get(from..).unwrap_or_default();
    let end = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
    tail[..end].iter().map(|&c| c as char).collect()
}

/// The emitters of a PTCL, set by set.
pub fn emitters(b: &[u8]) -> Result<Vec<Emitter>, TextureError> {
    if b.get(..4) != Some(b"SPBD".as_slice()) {
        return Err(bad("no SPBD header"));
    }
    let sets = u32_at(b, 8)? as usize;
    let names = u32_at(b, 0x10)? as usize;
    let images = u32_at(b, 0x14)? as usize;
    let images_size = u32_at(b, 0x18)? as usize;
    if sets > b.len() / SET
        || names > b.len()
        || images.checked_add(images_size).is_none_or(|e| e > b.len())
    {
        return Err(bad("sections outside the file"));
    }
    let mut out = Vec::new();
    // an emitter is hundreds of bytes: a table naming the same ones over cannot make more of them
    let most = b.len() / 0x100;
    for s in 0..sets {
        let at = 0x1C + SET * s;
        let set = name_at(b, names, u32_at(b, at + 8)? as usize);
        let count = u32_at(b, at + 0x10)? as usize;
        let list = u32_at(b, at + 0x14)? as usize;
        if count > most.saturating_sub(out.len()) {
            return Err(bad("more emitters than the file can hold"));
        }
        for i in 0..count {
            let e = u32_at(b, list.saturating_add(8 * i))? as usize;
            let format = u32_at(b, e + 0x18)?;
            let (width, height) = (
                usize::from(u16_at(b, e + 0x14)?),
                usize::from(u16_at(b, e + 0x16)?),
            );
            let (size, from) = (u32_at(b, e + 0x20)? as usize, u32_at(b, e + 0x24)? as usize);
            let image = Format::from_pica(format)
                .filter(|&f| {
                    width > 0
                        && height > 0
                        && width % 8 == 0
                        && height % 8 == 0
                        && pica::data_size(f, width, height, 1) == size
                        && from.checked_add(size).is_some_and(|e| e <= images_size)
                })
                .map(|format| Image {
                    width,
                    height,
                    format,
                    offset: images + from,
                    size,
                });
            out.push(Emitter {
                set: set.clone(),
                name: name_at(b, names, u32_at(b, e + 0xC)? as usize),
                offset: e,
                image,
            });
        }
    }
    Ok(out)
}

/// The images of a PTCL, each once, by where they lie.
pub fn images(b: &[u8]) -> Result<Vec<(String, Image)>, TextureError> {
    let mut out: Vec<(String, Image)> = Vec::new();
    for e in emitters(b)? {
        if let Some(image) = e.image
            && !out.iter().any(|(_, i)| i.offset == image.offset)
        {
            out.push((format!("{:06x}_{}", image.offset, safe(&e.name)), image));
        }
    }
    out.sort_by_key(|(_, i)| i.offset);
    Ok(out)
}

fn safe(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// An image's picture.
pub fn picture(b: &[u8], image: &Image) -> Result<Rgba, TextureError> {
    let data = b
        .get(image.offset..image.offset + image.size)
        .ok_or_else(|| bad("an image outside the file"))?;
    pica::decode(image.format, data, image.width, image.height)
}

/// Replaces an image's pixels; every emitter that uses it shows the new one.
pub fn set_picture(b: &mut [u8], image: &Image, picture: &Rgba) -> Result<(), TextureError> {
    if (picture.width, picture.height) != (image.width, image.height) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "the image is {}×{}, the picture {}×{}",
                image.width, image.height, picture.width, picture.height
            ),
        ));
    }
    let data = pica::encode(image.format, picture)?;
    b.get_mut(image.offset..image.offset + data.len())
        .ok_or_else(|| bad("an image outside the file"))?
        .copy_from_slice(&data);
    Ok(())
}

/// How many 32-bit words of an emitter can be looked at: the smallest emitter of the two games.
pub const WORDS: usize = 125;

/// An emitter's words as the file holds them.
pub fn words(b: &[u8], emitter: &Emitter) -> Result<Vec<u32>, TextureError> {
    (0..WORDS)
        .map(|i| u32_at(b, emitter.offset + 4 * i))
        .collect()
}

/// Writes one word of an emitter. Those that place its image are refused: they must agree with what
/// lies there.
pub fn set_word(
    b: &mut [u8],
    emitter: &Emitter,
    word: usize,
    value: u32,
) -> Result<(), TextureError> {
    if word >= WORDS {
        return Err(bad("no such word"));
    }
    if IMAGE_WORDS.contains(&word) {
        return Err(bad("this word places the emitter's image"));
    }
    let at = emitter.offset + 4 * word;
    b.get_mut(at..at + 4)
        .ok_or_else(|| bad("an emitter outside the file"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::ptcl_bytes;

    #[test]
    fn emitters_read_with_their_sets_and_images() {
        let b = ptcl_bytes();
        let list = emitters(&b).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(
            (list[0].set.as_str(), list[0].name.as_str()),
            ("smoke", "a")
        );
        let i = list[0].image.unwrap();
        assert_eq!((i.width, i.height, i.format), (8, 8, Format::La8));
        assert_eq!(list[1].image, list[0].image, "two share one");
        assert_ne!(list[2].image, list[0].image);
        assert_eq!(images(&b).unwrap().len(), 2);
    }

    #[test]
    fn an_image_goes_and_comes_back_and_nothing_else_changes() {
        let mut b = ptcl_bytes();
        let before = b.clone();
        let (_, image) = images(&b).unwrap()[1];
        let mut p = picture(&b, &image).unwrap();
        set_picture(&mut b, &image, &p).unwrap();
        assert_eq!(b, before, "lossless");
        p.pixels[0] = [255, 255, 255, 0];
        set_picture(&mut b, &image, &p).unwrap();
        assert_eq!(picture(&b, &image).unwrap(), p);
        assert_eq!(emitters(&b).unwrap(), emitters(&before).unwrap());
        assert!(set_picture(&mut b, &image, &Rgba::new(16, 8)).is_err());
    }

    #[test]
    fn words_can_change_except_those_that_place_the_image() {
        let mut b = ptcl_bytes();
        let e = emitters(&b).unwrap().remove(0);
        set_word(&mut b, &e, 14, 7).unwrap();
        assert_eq!(words(&b, &e).unwrap()[14], 7);
        assert!(set_word(&mut b, &e, 8, 7).is_err());
        assert!(set_word(&mut b, &e, WORDS, 7).is_err());
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let b = ptcl_bytes();
        for cut in 0..b.len().min(0x400) {
            let _ = emitters(&b[..cut]);
        }
        for at in 0..b.len().min(0x400) {
            let mut d = b.clone();
            d[at] ^= 0xFF;
            if let Ok(list) = images(&d) {
                for (_, i) in list {
                    let _ = picture(&d, &i);
                }
            }
        }
        assert!(emitters(b"SPBD").is_err());
    }

    #[test]
    fn a_small_file_cannot_unfold_into_many_emitters() {
        let mut b = vec![0u8; 1 << 16];
        b[..4].copy_from_slice(b"SPBD");
        let sets = (b.len() - 0x1C) / SET;
        b[8..12].copy_from_slice(&(sets as u32).to_le_bytes());
        for s in 0..sets {
            let at = 0x1C + SET * s + 0x10;
            b[at..at + 4].copy_from_slice(&0x100u32.to_le_bytes());
        }
        assert!(emitters(&b).is_err());
    }
}
