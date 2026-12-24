//! SMDH (`exefs/icon.bin`): what the HOME Menu shows of a title. Sixteen sets of names, then two
//! images in the GPU's order: 24×24 and 48×48, RGB565. Between them lie the settings: age ratings,
//! regions and switches. Every other byte stays when one changes.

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
const RATINGS: usize = 0x2008;
const REGION: usize = 0x2018;
const FLAGS: usize = 0x2028;
const EULA: usize = 0x202C;
const STREETPASS: usize = 0x2034;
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

/// The boards that rate by age: the place of their rating, their name, where they count.
pub const BOARDS: [(usize, &str, &str); 9] = [
    (0, "CERO", "Japan"),
    (1, "ESRB", "North America"),
    (3, "USK", "Germany"),
    (4, "PEGI", "Europe"),
    (6, "PEGI-PT", "Portugal"),
    (7, "PEGI-BBFC", "United Kingdom"),
    (8, "COB", "Australia"),
    (9, "GRB", "South Korea"),
    (10, "CGSRR", "Taiwan"),
];

/// The regions a title starts in: their bit and name.
pub const REGIONS: [(u32, &str); 7] = [
    (1, "Japan"),
    (2, "America"),
    (4, "Europe"),
    (8, "Australia"),
    (0x10, "China"),
    (0x20, "Korea"),
    (0x40, "Taiwan"),
];
/// The regions of a title that starts everywhere.
pub const EVERY_REGION: u32 = 0x7FFF_FFFF;

/// One switch of a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flag {
    pub bit: u32,
    /// Its name for the command line.
    pub key: &'static str,
    pub label: &'static str,
}

const fn flag(bit: u32, key: &'static str, label: &'static str) -> Flag {
    Flag { bit, key, label }
}

/// The switches that are known, in the order of their bits.
pub const FLAGS_KNOWN: [Flag; 12] = [
    flag(0x1, "visible", "Shown on the HOME Menu"),
    flag(0x2, "autoboot", "Starts with the console"),
    flag(0x4, "3d", "Uses the 3D effect"),
    flag(0x8, "eula", "Asks for the user agreement first"),
    flag(0x10, "autosave", "Saves by itself when closed"),
    flag(0x20, "extended-banner", "Has an extended banner"),
    flag(0x40, "rating", "Needs an age rating"),
    flag(0x80, "save-data", "Has save data"),
    flag(0x100, "record", "Its play time is recorded"),
    flag(0x400, "no-backup", "Its save data cannot be backed up"),
    flag(0x800, "miiverse", "Can be started from Miiverse"),
    flag(0x1000, "new-3ds", "Only for the New 3DS"),
];

/// What the icon file says of a title besides names and pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// By [`BOARDS`]' places: 0x80 rated, 0x40 pending, 0x20 no limit, the age below.
    pub ratings: [u8; 16],
    /// A bit per region of [`REGIONS`], or [`EVERY_REGION`].
    pub regions: u32,
    /// Bits of [`FLAGS_KNOWN`]; others stay.
    pub flags: u32,
    /// The version of the user agreement: major, minor.
    pub eula: (u8, u8),
    /// The title's number for StreetPass, 0 for none.
    pub streetpass: u32,
}

impl Settings {
    /// These settings with what changed from `old` to `new`: what someone else wrote meanwhile
    /// stays.
    pub fn with_change(mut self, old: &Settings, new: &Settings) -> Settings {
        for (i, rating) in new.ratings.iter().enumerate() {
            if old.ratings[i] != *rating {
                self.ratings[i] = *rating;
            }
        }
        let regions = old.regions ^ new.regions;
        self.regions = self.regions & !regions | new.regions & regions;
        let flags = old.flags ^ new.flags;
        self.flags = self.flags & !flags | new.flags & flags;
        self
    }
}

/// What a rating says, as the command line takes it.
pub fn rating_text(v: u8) -> String {
    match v {
        0 => "none".into(),
        0x80 => "all".into(),
        0xC0 => "pending".into(),
        0x81..=0x9F => (v & 0x1F).to_string(),
        other => format!("{other:#04x}"),
    }
}

/// The rating `text` names: what [`rating_text`] writes, or an age from 0 to 31.
pub fn rating(text: &str) -> Option<u8> {
    match text.to_ascii_lowercase().as_str() {
        "none" => Some(0),
        "all" => Some(0x80),
        "pending" => Some(0xC0),
        t => match t.strip_prefix("0x") {
            Some(hex) => u8::from_str_radix(hex, 16).ok(),
            None => t.parse().ok().filter(|v| *v < 32).map(|v: u8| 0x80 | v),
        },
    }
}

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

/// The settings.
pub fn settings(b: &[u8]) -> Result<Settings, TextureError> {
    check(b)?;
    let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    let mut ratings = [0; 16];
    ratings.copy_from_slice(&b[RATINGS..REGION]);
    Ok(Settings {
        ratings,
        regions: word(REGION),
        flags: word(FLAGS),
        eula: (b[EULA + 1], b[EULA]),
        streetpass: word(STREETPASS),
    })
}

/// Writes the settings in place.
pub fn set_settings(b: &mut [u8], s: &Settings) -> Result<(), TextureError> {
    check(b)?;
    b[RATINGS..REGION].copy_from_slice(&s.ratings);
    for (at, v) in [
        (REGION, s.regions),
        (FLAGS, s.flags),
        (STREETPASS, s.streetpass),
    ] {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    (b[EULA + 1], b[EULA]) = s.eula;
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

    /// Every setting has bytes of its own, and what is not known stays.
    #[test]
    fn settings_go_and_come_back() {
        let mut b: Vec<u8> = (0..LEN).map(|i| (i * 7) as u8).collect();
        b[..4].copy_from_slice(b"SMDH");
        let before = b.clone();
        let old = settings(&b).unwrap();
        set_settings(&mut b, &old).unwrap();
        assert_eq!(b, before);
        let mut new = old;
        new.ratings[1] = 0x8A;
        new.regions = EVERY_REGION;
        new.flags ^= 0x2;
        new.eula = (3, 1);
        new.streetpass = 0x1234;
        set_settings(&mut b, &new).unwrap();
        assert_eq!(settings(&b).unwrap(), new);
        assert_eq!(b[0x2009], 0x8A);
        assert_eq!(b[0x2018..0x201C], [0xFF, 0xFF, 0xFF, 0x7F]);
        assert_eq!(b[0x202C..0x202E], [1, 3]);
        assert_eq!(b[0x2034..0x2038], [0x34, 0x12, 0, 0]);
        for (i, (x, y)) in before.iter().zip(&b).enumerate() {
            let known = [0x2008..0x201C, 0x2028..0x202E, 0x2034..0x2038];
            assert!(x == y || known.iter().any(|r| r.contains(&i)), "{i:#x}");
        }
        assert!(settings(b"SMDH").is_err());
    }

    #[test]
    fn a_rating_reads_as_it_is_written() {
        for v in 0..=u8::MAX {
            assert_eq!(rating(&rating_text(v)), Some(v), "{v:#x}");
        }
        assert_eq!(rating("0"), Some(0x80));
        assert_eq!(rating("18"), Some(0x92));
        assert_eq!(
            (rating("32"), rating("-1"), rating("old")),
            (None, None, None)
        );
    }

    #[test]
    fn what_is_no_smdh_is_refused() {
        assert!(titles(b"SMDH").is_err());
        assert!(read_icons(&vec![0; LEN]).is_err());
    }
}
