//! What a project's file is: its category (Text, Model, Texture, …), its format and a short look
//! inside containers, read from the file's header without unpacking anything.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// What a file holds, as a front end names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Text,
    Model,
    Texture,
    Animation,
    Layout,
    Archive,
    Font,
    Sound,
    Shader,
    Effect,
    Code,
    System,
    Compressed,
}

impl Category {
    pub const ALL: [Category; 13] = [
        Category::Text,
        Category::Model,
        Category::Texture,
        Category::Animation,
        Category::Layout,
        Category::Archive,
        Category::Font,
        Category::Sound,
        Category::Shader,
        Category::Effect,
        Category::Code,
        Category::System,
        Category::Compressed,
    ];

    /// The word a front end shows ("Model").
    pub fn label(self) -> &'static str {
        match self {
            Category::Text => "Text",
            Category::Model => "Model",
            Category::Texture => "Texture",
            Category::Animation => "Animation",
            Category::Layout => "Layout",
            Category::Archive => "Archive",
            Category::Font => "Font",
            Category::Sound => "Sound",
            Category::Shader => "Shader",
            Category::Effect => "Effect",
            Category::Code => "Code",
            Category::System => "System",
            Category::Compressed => "Compressed",
        }
    }

    /// The category of a lower-case label, as the CLI takes it.
    pub fn parse(word: &str) -> Option<Category> {
        Category::ALL
            .into_iter()
            .find(|c| c.label().eq_ignore_ascii_case(word))
    }
}

/// A file's category, format ("CGFX") and a summary of its content ("2 models · 5 textures").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileKind {
    pub category: Category,
    pub format: &'static str,
    pub detail: Option<String>,
}

impl FileKind {
    fn new(category: Category, format: &'static str) -> FileKind {
        FileKind {
            category,
            format,
            detail: None,
        }
    }

    /// ExHeader, logo, plain region, ExeFS icon and banner.
    pub fn system() -> FileKind {
        FileKind::new(Category::System, "NCCH")
    }

    /// The ExeFS's code.
    pub fn code() -> FileKind {
        FileKind::new(Category::Code, "ExeFS code")
    }

    /// "CGFX · 2 models · 5 textures".
    pub fn describe(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{} · {detail}", self.format),
            None => self.format.to_string(),
        }
    }

    /// [`FileKind::describe`] as a list with commas, for the GUI's details line ("CGFX, 2
    /// models"); the CLI keeps its dots.
    pub fn describe_list(&self) -> String {
        self.describe().replace(" · ", ", ")
    }
}

/// How much of a file's start is read: enough for a container's table of contents.
const HEAD: u64 = 64 * 1024;
/// A CLIM/FLIM texture names itself in its last 0x28 bytes.
const TAIL: u64 = 0x28;

/// The kind of the file at `path`, or None for a file this does not know (or cannot read).
pub fn detect(path: &Path) -> Option<FileKind> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut head = Vec::new();
    (&mut file).take(HEAD).read_to_end(&mut head).ok()?;
    let mut tail = Vec::new();
    if len >= TAIL {
        file.seek(SeekFrom::Start(len - TAIL)).ok()?;
        file.take(TAIL).read_to_end(&mut tail).ok()?;
    }
    let name = path.file_name()?.to_str()?;
    detect_bytes(name, &head, &tail)
}

/// The kind of a file named `name` from its first bytes (`head`) and its last 0x28 (`tail`).
pub fn detect_bytes(name: &str, head: &[u8], tail: &[u8]) -> Option<FileKind> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, ext)| ext);
    let magic = head.get(..4).unwrap_or_default();
    let kind = match magic {
        b"CGFX" => cgfx(head),
        b"darc" => darc(head),
        b"SARC" => sarc(head),
        b"MsgS" => FileKind::new(Category::Text, "MSBT"),
        b"MsgF" => FileKind::new(Category::Text, "MSBF"),
        b"CFNT" | b"CFNU" => FileKind::new(Category::Font, "BCFNT"),
        b"FFNT" => FileKind::new(Category::Font, "BFFNT"),
        b"CSTM" => FileKind::new(Category::Sound, "BCSTM"),
        b"CWAV" => FileKind::new(Category::Sound, "BCWAV"),
        b"CSAR" => FileKind::new(Category::Sound, "BCSAR"),
        b"CBNK" => FileKind::new(Category::Sound, "BCBNK"),
        b"CWAR" => FileKind::new(Category::Sound, "BCWAR"),
        b"CSEQ" => FileKind::new(Category::Sound, "BCSEQ"),
        b"CGRP" => FileKind::new(Category::Sound, "BCGRP"),
        b"CWSD" => FileKind::new(Category::Sound, "BCWSD"),
        b"BCH\0" => FileKind::new(Category::Model, "BCH"),
        b"DVLB" => FileKind::new(Category::Shader, "SHBIN"),
        b"SPBD" => FileKind::new(Category::Effect, "PTCL"),
        b"Yaz0" => FileKind::new(Category::Compressed, "Yaz0"),
        b"CRAG" => garc(head),
        _ => match (tail.get(..4), ext) {
            (Some(b"CLIM"), _) => FileKind::new(Category::Texture, "BCLIM"),
            (Some(b"FLIM"), _) => FileKind::new(Category::Texture, "BFLIM"),
            (_, "umsbt") => FileKind::new(Category::Text, "UMSBT"),
            (_, "ctpk") => FileKind::new(Category::Texture, "CTPK"),
            (_, "cro") => FileKind::new(Category::Code, "CRO"),
            (_, "crs") => FileKind::new(Category::Code, "CRS"),
            (_, "crr") => FileKind::new(Category::Code, "CRR"),
            _ if lz(&lower, head) => FileKind::new(Category::Compressed, "LZ"),
            _ => return None,
        },
    };
    Some(kind)
}

/// Every format [`detect_bytes`] and the archive readers name, to read a cached kind back.
pub const FORMATS: &[&str] = &[
    "NCCH",
    "ExeFS code",
    "CGFX",
    "DARC",
    "SARC",
    "MSBT",
    "MSBF",
    "BCFNT",
    "BFFNT",
    "BCSTM",
    "BCWAV",
    "BCSAR",
    "BCBNK",
    "BCWAR",
    "BCSEQ",
    "BCGRP",
    "BCWSD",
    "BCH",
    "SHBIN",
    "PTCL",
    "Yaz0",
    "GARC",
    "BCLIM",
    "BFLIM",
    "UMSBT",
    "CTPK",
    "CRO",
    "CRS",
    "CRR",
    "LZ",
    "LZ11",
    "Pack",
];

/// The format named `name` as [`FileKind::format`] holds it, if this knows it.
pub fn known_format(name: &str) -> Option<&'static str> {
    FORMATS.iter().copied().find(|f| *f == name)
}

/// A GARC: its entry count (FATO, right after the header) as the detail.
fn garc(head: &[u8]) -> FileKind {
    let mut kind = FileKind::new(Category::Archive, "GARC");
    let entries = (|| {
        let fato = usize::try_from(u32_at(head, 4)?).ok()?;
        (head.get(fato..fato.checked_add(4)?)? == b"OTAF").then_some(())?;
        u16_at(head, fato + 8)
    })();
    if let Some(n) = entries {
        kind.detail = counts(&[(u32::from(n), "entry", "entries")]).or(Some("empty".into()));
    }
    kind
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// "2 models · 1 texture": the non-zero counts.
fn counts(parts: &[(u32, &str, &str)]) -> Option<String> {
    let words: Vec<String> = parts
        .iter()
        .filter(|(n, ..)| *n > 0)
        .map(|&(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect();
    (!words.is_empty()).then(|| words.join(" · "))
}

/// How a CGFX's detail counts its textures ("1 texture", "2 textures").
const TEXTURE: (&str, &str) = ("texture", "textures");

/// Whether a CGFX kind holds textures, as its detail counts them.
pub fn holds_textures(kind: &FileKind) -> bool {
    kind.format == "CGFX"
        && kind.detail.as_deref().is_some_and(|d| {
            d.split(" · ").any(|part| {
                part.ends_with(&format!(" {}", TEXTURE.0))
                    || part.ends_with(&format!(" {}", TEXTURE.1))
            })
        })
}

/// A CGFX (.bcres): its DATA block opens with 16 (count, offset) dictionaries, in this order:
/// models, textures, LUTs, materials, shaders, cameras, lights, fogs, environments, then
/// skeletal, material, visibility, camera, light and fog animations, then emitters.
fn cgfx(head: &[u8]) -> FileKind {
    let mut kind = FileKind::new(Category::Model, "CGFX");
    let Some(data) = u16_at(head, 6).map(usize::from) else {
        return kind;
    };
    if head.get(data..data + 4) != Some(b"DATA".as_slice()) {
        return kind;
    }
    let Some(dicts) = (0..16)
        .map(|i| u32_at(head, data + 8 + 8 * i))
        .collect::<Option<Vec<u32>>>()
    else {
        return kind;
    };
    let animations: u32 = dicts[9..15].iter().sum();
    kind.category = if dicts[0] > 0 {
        Category::Model
    } else if dicts[1] > 0 {
        Category::Texture
    } else if animations > 0 {
        Category::Animation
    } else if dicts[4] > 0 {
        Category::Shader
    } else {
        Category::Model
    };
    kind.detail = counts(&[
        (dicts[0], "model", "models"),
        (dicts[1], TEXTURE.0, TEXTURE.1),
        (animations, "animation", "animations"),
    ]);
    kind
}

/// What an archive's file names say: a layout among them, or textures only.
struct Contents {
    layout: bool,
    textures_only: bool,
}

impl Contents {
    fn new() -> Contents {
        Contents {
            layout: false,
            textures_only: true,
        }
    }

    fn note(&mut self, name: &str) {
        let name = name.to_ascii_lowercase();
        self.layout |= name.ends_with(".bclyt") || name.ends_with(".bflyt");
        self.textures_only &= name.ends_with(".bclim") || name.ends_with(".bflim");
    }
}

fn archive(format: &'static str, files: Option<(u32, Contents)>) -> FileKind {
    match files {
        Some((n, seen)) => FileKind {
            category: if seen.layout {
                Category::Layout
            } else if n > 0 && seen.textures_only {
                Category::Texture
            } else {
                Category::Archive
            },
            format,
            detail: counts(&[(n, "file", "files")]).or(Some("empty".into())),
        },
        None => FileKind::new(Category::Archive, format),
    }
}

/// A DARC (.arc): a table of 12-byte entries (name offset with bit 24 for folders, offset,
/// size), the root's size being the number of entries, then the UTF-16 names.
fn darc(head: &[u8]) -> FileKind {
    let files = (|| {
        let table = usize::try_from(u32_at(head, 0x10)?).ok()?;
        let entries = usize::try_from(u32_at(head, table + 8)?).ok()?;
        let names = table.checked_add(entries.checked_mul(12)?)?;
        let mut files = 0u32;
        let mut seen = Contents::new();
        for i in 0..entries {
            let attr = u32_at(head, table + 12 * i)?;
            if attr & 0x0100_0000 != 0 {
                continue;
            }
            files += 1;
            let at = names.checked_add(usize::try_from(attr & 0x00FF_FFFF).ok()?)?;
            let units: Vec<u16> = head
                .get(at..)?
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .collect();
            seen.note(&String::from_utf16_lossy(&units));
        }
        Some((files, seen))
    })();
    archive("DARC", files)
}

/// A SARC: SFAT (count at 0x1A, 16-byte nodes whose attribute holds the name offset / 4 when
/// bit 24 is set), then SFNT with the names.
fn sarc(head: &[u8]) -> FileKind {
    let files = (|| {
        let sfat = usize::from(u16_at(head, 4)?);
        if head.get(sfat..sfat + 4)? != b"SFAT" {
            return None;
        }
        let count = usize::from(u16_at(head, sfat + 6)?);
        let nodes = sfat + usize::from(u16_at(head, sfat + 4)?);
        let sfnt = nodes.checked_add(count.checked_mul(16)?)?;
        let names = sfnt + usize::from(u16_at(head, sfnt + 4)?);
        let mut seen = Contents::new();
        for i in 0..count {
            let attr = u32_at(head, nodes + 16 * i + 4)?;
            if attr & 0x0100_0000 == 0 {
                continue;
            }
            let at = names.checked_add(usize::try_from(attr & 0xFFFF).ok()? * 4)?;
            let name: Vec<u8> = head
                .get(at..)?
                .iter()
                .copied()
                .take_while(|&b| b != 0)
                .collect();
            seen.note(&String::from_utf8_lossy(&name));
        }
        Some((u32::try_from(count).ok()?, seen))
    })();
    archive("SARC", files)
}

/// LZ10/LZ11 has no magic of its own: only a name that says so ("_LZ.bin", ".lz") with the
/// type byte counts.
fn lz(lower: &str, head: &[u8]) -> bool {
    let named = lower.ends_with(".lz") || lower.contains("_lz.");
    named && matches!(head.first(), Some(0x10 | 0x11))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str, head: &[u8]) -> Option<FileKind> {
        detect_bytes(name, head, &[])
    }

    /// A CGFX with the given dictionary counts.
    fn cgfx_bytes(counts: [u32; 16]) -> Vec<u8> {
        let mut b = b"CGFX\xff\xfe\x14\x00".to_vec();
        b.extend([0; 12]);
        b.extend(b"DATA");
        b.extend(0u32.to_le_bytes());
        for n in counts {
            b.extend(n.to_le_bytes());
            b.extend(0u32.to_le_bytes());
        }
        b
    }

    #[test]
    fn garc_counts_its_entries() {
        let b = citrustool_archive::testing::garc_bytes(
            0x0400,
            4,
            &[vec![(0, b"a".to_vec(), 0)], vec![(0, b"b".to_vec(), 0)]],
        );
        let k = kind("0", &b).unwrap();
        assert_eq!((k.category, k.format), (Category::Archive, "GARC"));
        assert_eq!(k.detail.as_deref(), Some("2 entries"));
        assert_eq!(known_format(k.format), Some("GARC"));
        assert_eq!(kind("0", b"CRAG").unwrap().detail, None);
    }

    #[test]
    fn textures_are_told_from_the_detail() {
        let mut k = FileKind::new(Category::Model, "CGFX");
        assert!(!holds_textures(&k));
        k.detail = Some("1 model · 2 textures · LZ11".into());
        assert!(holds_textures(&k));
        k.detail = Some("1 model · 1 texture".into());
        assert!(holds_textures(&k));
        k.detail = Some("1 model".into());
        assert!(!holds_textures(&k));
    }

    #[test]
    fn known_formats_cover_detection() {
        let heads: [&[u8]; 22] = [
            b"CGFX",
            b"darc",
            b"SARC",
            b"MsgStdBn",
            b"MsgFlwBn",
            b"CFNT",
            b"CFNU",
            b"FFNT",
            b"CSTM",
            b"CWAV",
            b"CSAR",
            b"CBNK",
            b"CWAR",
            b"CSEQ",
            b"CGRP",
            b"CWSD",
            b"BCH\0",
            b"DVLB",
            b"SPBD",
            b"Yaz0",
            b"CRAG",
            b"\x11\x00\x00\x00",
        ];
        let mut kinds: Vec<FileKind> = heads
            .iter()
            .map(|head| kind("x_LZ.bin", head).unwrap())
            .collect();
        for tail in [b"CLIM", b"FLIM"] {
            kinds.push(detect_bytes("x", b"", tail).unwrap());
        }
        for name in ["a.umsbt", "a.ctpk", "a.cro", "a.crs", "a.crr"] {
            kinds.push(kind(name, b"").unwrap());
        }
        kinds.extend([FileKind::system(), FileKind::code()]);
        for k in &kinds {
            assert_eq!(known_format(k.format), Some(k.format));
        }
        // every listed format is one detection or the archives (LZ11, Pack) name
        let seen: std::collections::BTreeSet<&str> = kinds
            .iter()
            .map(|k| k.format)
            .chain(["LZ11", "Pack"])
            .collect();
        assert_eq!(seen, FORMATS.iter().copied().collect());
        assert_eq!(known_format("nope"), None);
    }

    #[test]
    fn cgfx_is_named_by_what_it_holds() {
        let mut c = [0; 16];
        c[0] = 2;
        c[1] = 5;
        c[9] = 1;
        let k = kind("a.bcres", &cgfx_bytes(c)).unwrap();
        assert_eq!(k.category, Category::Model);
        assert_eq!(k.describe(), "CGFX · 2 models · 5 textures · 1 animation");
        // the GUI's details line lists with commas
        assert_eq!(k.describe_list(), "CGFX, 2 models, 5 textures, 1 animation");
        let mut t = [0; 16];
        t[1] = 1;
        let k = kind("t.bcres", &cgfx_bytes(t)).unwrap();
        assert_eq!(
            (k.category, k.detail.as_deref()),
            (Category::Texture, Some("1 texture"))
        );
        let mut a = [0; 16];
        a[10] = 3;
        assert_eq!(
            kind("a.bcres", &cgfx_bytes(a)).unwrap().category,
            Category::Animation
        );
        let mut s = [0; 16];
        s[4] = 1;
        assert_eq!(
            kind("s.bcsdr", &cgfx_bytes(s)).unwrap().category,
            Category::Shader
        );
    }

    #[test]
    fn cgfx_without_a_data_block_is_a_model_without_detail() {
        let k = kind("x.bcres", b"CGFX\xff\xfe\x14\x00").unwrap();
        assert_eq!((k.category, k.detail), (Category::Model, None));
        let mut b = cgfx_bytes([0; 16]);
        b.truncate(40);
        assert_eq!(kind("x.bcres", &b).unwrap().detail, None);
    }

    fn darc_bytes(entries: &[(&str, bool)]) -> Vec<u8> {
        // root + entries; names after the table
        let mut names: Vec<u8> = vec![0, 0];
        let mut table = Vec::new();
        let count = entries.len() as u32 + 1;
        table.extend(0x0100_0000u32.to_le_bytes());
        table.extend(0u32.to_le_bytes());
        table.extend(count.to_le_bytes());
        for (name, dir) in entries {
            let attr = names.len() as u32 | if *dir { 0x0100_0000 } else { 0 };
            for u in name.encode_utf16().chain([0]) {
                names.extend(u.to_le_bytes());
            }
            table.extend(attr.to_le_bytes());
            table.extend(0u32.to_le_bytes());
            table.extend(0u32.to_le_bytes());
        }
        let mut b = b"darc\xff\xfe\x1c\x00".to_vec();
        b.extend(0x0100_0000u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(0x1Cu32.to_le_bytes());
        b.extend(((table.len() + names.len()) as u32).to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(table);
        b.extend(names);
        b
    }

    #[test]
    fn darc_counts_files_and_spots_a_layout() {
        let layout = darc_bytes(&[("blyt", true), ("menu.bclyt", false), ("bg.bclim", false)]);
        let k = kind("menu.arc", &layout).unwrap();
        assert_eq!(k.category, Category::Layout);
        assert_eq!(k.describe(), "DARC · 2 files");
        assert_eq!(k.describe_list(), "DARC, 2 files");
        let plain = darc_bytes(&[("a.bin", false)]);
        let icons = darc_bytes(&[("timg", true), ("a.bclim", false), ("b.BCLIM", false)]);
        assert_eq!(
            kind("icons.arc", &icons).unwrap().category,
            Category::Texture
        );
        let k = kind("data.arc", &plain).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Archive, "DARC · 1 file".into())
        );
        // a table past what was read: an archive without a count
        let k = kind("cut.arc", &layout[..0x24]).unwrap();
        assert_eq!((k.category, k.detail), (Category::Archive, None));
    }

    fn sarc_bytes(names: &[&str]) -> Vec<u8> {
        let mut b = b"SARC\x14\x00\xff\xfe".to_vec();
        b.extend([0; 12]);
        b.extend(b"SFAT\x0c\x00");
        b.extend((names.len() as u16).to_le_bytes());
        b.extend(0x65u32.to_le_bytes());
        let mut table = Vec::new();
        for (i, name) in names.iter().enumerate() {
            b.extend(0u32.to_le_bytes());
            b.extend((0x0100_0000u32 | (table.len() / 4) as u32).to_le_bytes());
            b.extend([0; 8]);
            table.extend(name.as_bytes());
            table.push(0);
            while table.len() % 4 != 0 {
                table.push(0);
            }
            let _ = i;
        }
        b.extend(b"SFNT\x08\x00\x00\x00");
        b.extend(table);
        b
    }

    #[test]
    fn sarc_counts_files_and_spots_a_layout() {
        let k = kind("ui.szs", &sarc_bytes(&["blyt/top.bflyt", "timg/a.bflim"])).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Layout, "SARC · 2 files".into())
        );
        let k = kind("x.sarc", &sarc_bytes(&["a.bin"])).unwrap();
        assert_eq!(k.category, Category::Archive);
    }

    #[test]
    fn magic_names_the_simple_formats() {
        for (magic, category, format) in [
            (&b"MsgStdBn"[..4], Category::Text, "MSBT"),
            (b"MsgF", Category::Text, "MSBF"),
            (b"CFNT", Category::Font, "BCFNT"),
            (b"CSTM", Category::Sound, "BCSTM"),
            (b"CWAV", Category::Sound, "BCWAV"),
            (b"BCH\0", Category::Model, "BCH"),
            (b"DVLB", Category::Shader, "SHBIN"),
            (b"SPBD", Category::Effect, "PTCL"),
            (b"Yaz0", Category::Compressed, "Yaz0"),
        ] {
            let k = kind("f.bin", magic).unwrap();
            assert_eq!((k.category, k.format), (category, format));
        }
    }

    #[test]
    fn names_and_tails_cover_formats_without_a_magic() {
        let mut tail = b"CLIM".to_vec();
        tail.extend([0; 0x24]);
        let k = detect_bytes("a.bclim", &[0; 8], &tail).unwrap();
        assert_eq!((k.category, k.format), (Category::Texture, "BCLIM"));
        assert_eq!(kind("T.umsbt", &[0x30, 0, 0, 0]).unwrap().format, "UMSBT");
        assert_eq!(
            kind("icon.ctpk", &[0xff; 4]).unwrap().category,
            Category::Texture
        );
        assert_eq!(
            kind("Module.cro", &[1; 4]).unwrap().category,
            Category::Code
        );
        assert_eq!(
            kind("face_LZ.bin", &[0x11, 0, 1, 0]).unwrap().category,
            Category::Compressed
        );
        // the type byte alone is not enough
        assert_eq!(kind("data.bin", &[0x11, 0, 1, 0]), None);
        assert_eq!(kind("empty.bin", &[]), None);
    }

    #[test]
    fn category_labels_parse_back() {
        for c in Category::ALL {
            assert_eq!(Category::parse(&c.label().to_lowercase()), Some(c));
        }
        assert_eq!(Category::parse("nope"), None);
    }

    #[test]
    fn detect_reads_head_and_tail_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.bclim");
        let mut bytes = vec![0u8; 100];
        bytes.extend(b"CLIM");
        bytes.extend([0; 0x24]);
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(detect(&path).unwrap().format, "BCLIM");
        assert_eq!(detect(&dir.path().join("missing")), None);
    }
}
