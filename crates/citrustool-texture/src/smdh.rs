//! SMDH (`exefs/icon.bin`): what the HOME Menu shows of a title. Sixteen sets of names, then two
//! images in the GPU's order: 24×24 and 48×48, RGB565. Every other byte stays when one changes.

use crate::TextureError;
use crate::pica::{self, Format, Rgba};

const WHAT: &str = "SMDH";
/// The size of an SMDH.
pub const LEN: usize = 0x36C0;
const TITLES: usize = 8;
const TITLE_LEN: usize = 0x200;
const SHORT_UNITS: usize = 0x40;
const LONG_UNITS: usize = 0x80;
const PUBLISHER_UNITS: usize = 0x40;
const SMALL: usize = 0x2040;
const LARGE: usize = 0x24C0;

/// The languages of the name sets, in order; the last four are not used.
pub const LANGUAGES: [&str; 16] = [
    "Japanese",
    "English",
    "French",
    "German",
    "Italian",
    "Spanish",
    "Simplified Chinese",
    "Korean",
    "Dutch",
    "Portuguese",
    "Russian",
    "Traditional Chinese",
    "Unused 1",
    "Unused 2",
    "Unused 3",
    "Unused 4",
];

/// One language's names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Title {
    pub short: String,
    pub long: String,
    pub publisher: String,
}

fn check(b: &[u8]) -> Result<(), TextureError> {
    if b.len() != LEN || !b.starts_with(b"SMDH") {
        return Err(TextureError::format(WHAT, "not an SMDH of its size"));
    }
    Ok(())
}

fn text_at(b: &[u8], at: usize, units: usize) -> String {
    let raw: Vec<u16> = b[at..at + 2 * units]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&raw)
}

/// The names of each language.
pub fn titles(b: &[u8]) -> Result<Vec<Title>, TextureError> {
    check(b)?;
    Ok((0..LANGUAGES.len())
        .map(|i| {
            let at = TITLES + TITLE_LEN * i;
            Title {
                short: text_at(b, at, SHORT_UNITS),
                long: text_at(b, at + 2 * SHORT_UNITS, LONG_UNITS),
                publisher: text_at(b, at + 2 * (SHORT_UNITS + LONG_UNITS), PUBLISHER_UNITS),
            }
        })
        .collect())
}

fn put_text(
    out: &mut [u8],
    at: usize,
    units: usize,
    text: &str,
    what: &str,
) -> Result<(), TextureError> {
    let raw: Vec<u16> = text.encode_utf16().collect();
    // the last place stays for the end
    if raw.len() >= units {
        return Err(TextureError::format(
            WHAT,
            format!("{what} has {} characters, {} fit", raw.len(), units - 1),
        ));
    }
    if raw.contains(&0) {
        return Err(TextureError::format(WHAT, format!("{what} holds a zero")));
    }
    out[at..at + 2 * units].fill(0);
    for (i, u) in raw.iter().enumerate() {
        out[at + 2 * i..at + 2 * i + 2].copy_from_slice(&u.to_le_bytes());
    }
    Ok(())
}

/// Writes one language's names. Bytes behind a name's end go to zero only in a field that changed.
pub fn set_title(b: &mut [u8], language: usize, title: &Title) -> Result<(), TextureError> {
    check(b)?;
    if language >= LANGUAGES.len() {
        return Err(TextureError::format(WHAT, "there are sixteen languages"));
    }
    let now = &titles(b)?[language];
    let at = TITLES + TITLE_LEN * language;
    if now.short != title.short {
        put_text(b, at, SHORT_UNITS, &title.short, "the short name")?;
    }
    if now.long != title.long {
        put_text(
            b,
            at + 2 * SHORT_UNITS,
            LONG_UNITS,
            &title.long,
            "the long name",
        )?;
    }
    if now.publisher != title.publisher {
        put_text(
            b,
            at + 2 * (SHORT_UNITS + LONG_UNITS),
            PUBLISHER_UNITS,
            &title.publisher,
            "the publisher",
        )?;
    }
    Ok(())
}

/// The two images, by the names the export uses.
pub fn read_icons(b: &[u8]) -> Result<[(&'static str, Rgba); 2], TextureError> {
    check(b)?;
    Ok([
        (
            "icon_small",
            pica::decode(Format::Rgb565, &b[SMALL..LARGE], 24, 24)?,
        ),
        (
            "icon_large",
            pica::decode(Format::Rgb565, &b[LARGE..LEN], 48, 48)?,
        ),
    ])
}

/// Replaces an image by its name; it must have its size.
pub fn set_icon(b: &mut [u8], name: &str, image: &Rgba) -> Result<(), TextureError> {
    check(b)?;
    let (at, size) = match name {
        "icon_small" => (SMALL, 24),
        "icon_large" => (LARGE, 48),
        other => return Err(TextureError::NotTexture(format!("icon: {other}"))),
    };
    if (image.width, image.height) != (size, size) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "{name} is {size}×{size}, the picture {}×{}",
                image.width, image.height
            ),
        ));
    }
    let data = pica::encode(Format::Rgb565, image)?;
    b[at..at + data.len()].copy_from_slice(&data);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::smdh_bytes;

    #[test]
    fn names_read_per_language() {
        let mut b = smdh_bytes();
        let t = Title {
            short: "Short".into(),
            long: "Long name".into(),
            publisher: "Maker".into(),
        };
        set_title(&mut b, 2, &t).unwrap();
        let all = titles(&b).unwrap();
        assert_eq!(all[2], t);
        assert_eq!(all[1], Title::default());
    }

    #[test]
    fn a_name_that_changes_touches_only_its_field() {
        let mut b = smdh_bytes();
        let before = b.clone();
        let mut t = titles(&b).unwrap()[1].clone();
        t.long = "Ab".into();
        set_title(&mut b, 1, &t).unwrap();
        let at = TITLES + TITLE_LEN + 2 * SHORT_UNITS;
        for (i, (x, y)) in before.iter().zip(&b).enumerate() {
            if x != y {
                assert!((at..at + 4).contains(&i), "{i:#x}");
            }
        }
    }

    #[test]
    fn writing_the_same_names_changes_nothing() {
        let mut b = smdh_bytes();
        // junk behind a name's end stays when the name does not change
        b[TITLES + 0x70] = 0x55;
        let before = b.clone();
        let t = titles(&b).unwrap()[0].clone();
        set_title(&mut b, 0, &t).unwrap();
        assert_eq!(b, before);
    }

    #[test]
    fn a_name_too_long_is_refused_and_says_how_long() {
        let mut b = smdh_bytes();
        let t = Title {
            short: "x".repeat(0x40),
            ..Title::default()
        };
        let why = set_title(&mut b, 0, &t).unwrap_err().to_string();
        assert!(why.contains("63 fit"), "{why}");
        let t = Title {
            short: "a\0b".into(),
            ..Title::default()
        };
        assert!(set_title(&mut b, 0, &t).is_err());
        assert!(set_title(&mut b, 16, &Title::default()).is_err());
    }

    #[test]
    fn images_go_and_come_back() {
        let mut b = smdh_bytes();
        let icons = read_icons(&b).unwrap();
        assert_eq!(icons[0].1.width, 24);
        assert_eq!(icons[1].1.width, 48);
        let mut image = Rgba::new(48, 48);
        image.pixels.fill([255, 0, 0, 255]);
        image.pixels[0] = [0, 0, 255, 255];
        set_icon(&mut b, "icon_large", &image).unwrap();
        let now = read_icons(&b).unwrap();
        assert_eq!(now[1].1.get(0, 0), [0, 0, 255, 255]);
        assert_eq!(now[1].1.get(47, 47), [255, 0, 0, 255]);
        assert_eq!(now[0].1, icons[0].1);
        assert!(set_icon(&mut b, "icon_small", &image).is_err());
        assert!(set_icon(&mut b, "other", &image).is_err());
    }

    #[test]
    fn what_is_no_smdh_is_refused() {
        assert!(titles(b"SMDH").is_err());
        assert!(read_icons(&vec![0; LEN]).is_err());
    }
}
