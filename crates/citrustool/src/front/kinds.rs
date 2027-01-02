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
    Video,
    Shader,
    Effect,
    Code,
    System,
    Compressed,
    /// A zero-length slot of an archive.
    Empty,
}

impl Category {
    pub const ALL: [Category; 15] = [
        Category::Text,
        Category::Model,
        Category::Texture,
        Category::Animation,
        Category::Layout,
        Category::Archive,
        Category::Font,
        Category::Sound,
        Category::Video,
        Category::Shader,
        Category::Effect,
        Category::Code,
        Category::System,
        Category::Compressed,
        Category::Empty,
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
            Category::Video => "Video",
            Category::Shader => "Shader",
            Category::Effect => "Effect",
            Category::Code => "Code",
            Category::System => "System",
            Category::Compressed => "Compressed",
            Category::Empty => "Empty",
        }
    }

    /// The name a kept verdict ([`detect_kept`]) gives the category: fixed, apart from the label
    /// a front end shows and the order of [`Self::ALL`].
    fn verdict_name(self) -> &'static str {
        match self {
            Category::Text => "text",
            Category::Model => "model",
            Category::Texture => "texture",
            Category::Animation => "animation",
            Category::Layout => "layout",
            Category::Archive => "archive",
            Category::Font => "font",
            Category::Sound => "sound",
            Category::Video => "video",
            Category::Shader => "shader",
            Category::Effect => "effect",
            Category::Code => "code",
            Category::System => "system",
            Category::Compressed => "compressed",
            Category::Empty => "empty",
        }
    }

    /// The category of a lower-case label, as the CLI takes it.
    pub fn parse(word: &str) -> Option<Category> {
        Category::ALL
            .into_iter()
            .find(|c| c.label().eq_ignore_ascii_case(word))
    }
}

/// A file's category, format ("CGFX") and a summary of its content ("2 models, 5 textures").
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

    /// A zero-length slot of an archive (a GARC sub-file or a pack member).
    pub fn empty() -> FileKind {
        FileKind::new(Category::Empty, "Empty")
    }

    /// "CGFX, 2 models, 5 textures".
    pub fn describe(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}, {detail}", self.format),
            None => self.format.to_string(),
        }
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
        (&mut file).take(TAIL).read_to_end(&mut tail).ok()?;
    }
    let name = path.file_name()?.to_str()?;
    // a BG4's or GF model pack's names, an RZPK's, LCPK's, FARC's or CPK's tables may run past
    // the head: they are read in full, never the data
    while let Some(h) = citrustool_archive::container::table_len(&head)
        .filter(|&h| h as u64 <= len && h > head.len())
    {
        let had = head.len();
        file.seek(SeekFrom::Start(head.len() as u64)).ok()?;
        (&mut file)
            .take((h - head.len()) as u64)
            .read_to_end(&mut head)
            .ok()?;
        if head.len() == had {
            break;
        }
    }
    use citrustool_archive::Kind;
    if let Some(
        kind @ (Kind::Obt
        | Kind::Bg4
        | Kind::Rzpk
        | Kind::Lcpk
        | Kind::GfModel
        | Kind::Bundle2d
        | Kind::Farc
        | Kind::Cpk),
    ) = citrustool_archive::container::detect_file(&head, len, Some(name), None, &tail)
    {
        return container_kind(kind, &head, len);
    }
    // a loose CRILAYLA file is only that: no tool unpacks one in place (only a CPK's table says
    // CRILAYLA; its members are told by their plain prefix), `decompress` does
    if citrustool_archive::crilayla::is_crilayla(&head, len) {
        return Some(FileKind::new(
            Category::Compressed,
            citrustool_archive::wrap::Wrap::Crilayla.name(),
        ));
    }
    // BLZ is read from the end: a file whose footer says so is read whole, as an open does,
    // unless its head tells what it is already (listing's one exception to reading heads only)
    if (head.len() as u64) < len
        && citrustool_archive::wrap::by_footer(&tail, len).is_some()
        && citrustool_archive::wrap::may_read_whole(&head, len, Some(name))
    {
        file.seek(SeekFrom::Start(head.len() as u64)).ok()?;
        file.read_to_end(&mut head).ok()?;
    }
    // what the head unpacks to, if known; an LZ10 or LZ11 start may be a chain of streams
    // whatever its streams hold
    let inner = loose_packed(&head, len);
    let lz =
        citrustool_archive::wrap::by_type(&head).is_some_and(citrustool_archive::wrap::may_chain);
    let packed = (inner.is_some() || lz).then(|| {
        // the file must be that one stream, or a chain. A head that is the whole file tells it in
        // full; else only a first stream ending inside the first MiB tells (no more is read
        // while listing); opening the file checks the whole of it
        if head.len() as u64 >= len {
            return whole_stream(&head, inner);
        }
        // CX LH comes in no chains (chain_len knows LZ10 and LZ11): its head and the inner
        // header's own size tell (sound_inside), as for a file past the probe; walking its whole
        // stream would cost as much as unpacking it, and opening the file checks it anyway
        if head.first() == Some(&0x40) {
            return inner;
        }
        let mut probe = Vec::new();
        let mut f = std::fs::File::open(path).ok()?;
        (&mut f)
            .take(citrustool_archive::wrap::CHAIN_PROBE)
            .read_to_end(&mut probe)
            .ok()?;
        if probe.len() as u64 >= len {
            return whole_stream(&probe, inner);
        }
        if !citrustool_archive::wrap::ends_early(&probe, len) {
            return inner;
        }
        // the head shows a chain: the whole file (at most the 64 MiB an open takes) tells by the
        // full check, so listing and opening agree; past that it opens as no chain
        citrustool_archive::wrap::chain_by_head(&probe, len)?;
        if len > citrustool_archive::container::MAX_CHAIN {
            return None;
        }
        f.read_to_end(&mut probe).ok()?;
        whole_stream(&probe, None)
    });
    packed
        .flatten()
        .or_else(|| detect_bytes(name, &head, &tail, len))
}

/// The verdicts a listing of kinds keeps ([`citrustool_archive::verdicts`]).
pub const VERDICT_TOOL: &str = "kinds";

/// The version of [`detect`] the kept kinds are made by: bumped with any change to what
/// `detect` finds of a file (a new format, a rule fixed), so verdicts of the version before are
/// dropped ([`citrustool_archive::verdicts`]). 2: RZPK, FARC, CPK, CRILAYLA, CRI audio, LZ
/// chains as archives by their full check. 3: a CGFX's particle sets apart from its models.
/// 4: a chain past the probe by its full check, a loose CRILAYLA file only "CRILAYLA". 5: a
/// BCH by its counts of models, textures and animations. 6: a BCH that ends before its counts
/// is not readable. 7: Game Freak text by its header and size. 8: the BCH gate table of survey
/// C (older versions' animations, 0x21 lights, 0x04 materials). 9: layouts and layout animations
/// of their own (BCLYT, BCLAN, BFLYT, BFLAN), a CTPK's count of textures. 10: LCPK, GF model packs
/// and textures, parameter tables, the streams of Mario Golf. 11: archive fonts (BCFNA) and videos
/// (MOFLEX). 12: trees of parameters (BYML). 13: object lists, hit tables and places of map
/// pictures as tables, course layouts (KMP). 14: collision (KCL). 15: 2D
/// bundles. 16: motions of Pokémon games, visibility animations read in every version of BCH.
/// 17: models, shaders and motions of Pokémon Sun to Ultra Moon. 18: particle sets whose records lie
/// far into a CGFX.
pub const VERDICT_JUDGE: u32 = 18;

/// [`detect`] of the file at the project path `rel` under `root`, from `verdicts` when they hold
/// one for the file as it is now; a new verdict is kept there.
pub fn detect_kept(
    root: &Path,
    rel: &str,
    verdicts: &mut citrustool_archive::verdicts::Verdicts,
) -> Option<FileKind> {
    use citrustool_archive::verdicts::Stamp;
    let path = root.join(rel);
    let stamp = Stamp::of(&path);
    if let Some(kept) = stamp
        .as_ref()
        .and_then(|s| verdicts.get(rel, s))
        .and_then(decode_kind)
    {
        return kept;
    }
    let kind = detect(&path);
    // the file's state may have moved while it was read: kept only for the state before
    if let Some(stamp) = stamp
        && Stamp::of(&path) == Some(stamp)
    {
        verdicts.put(rel, stamp, encode_kind(kind.as_ref()));
    }
    kind
}

/// A kind as a verdict keeps it: none, or its category (by [`Category::verdict_name`]), format
/// and detail.
fn encode_kind(kind: Option<&FileKind>) -> Vec<u8> {
    let Some(kind) = kind else {
        return vec![0];
    };
    let category = kind.category.verdict_name();
    let mut b = vec![1, category.len() as u8];
    b.extend(category.as_bytes());
    b.push(kind.format.len() as u8);
    b.extend(kind.format.as_bytes());
    if let Some(detail) = &kind.detail {
        b.push(1);
        b.extend(detail.as_bytes());
    } else {
        b.push(0);
    }
    b
}

/// The kind a verdict keeps ([`encode_kind`]): `Some(None)` for a file of no known kind, None
/// for bytes that are no kept kind (a category or format this does not know).
fn decode_kind(b: &[u8]) -> Option<Option<FileKind>> {
    match b {
        [0] => Some(None),
        [1, c, rest @ ..] => {
            let name = std::str::from_utf8(rest.get(..usize::from(*c))?).ok()?;
            let category = Category::ALL
                .into_iter()
                .find(|k| k.verdict_name() == name)?;
            let [n, rest @ ..] = rest.get(usize::from(*c)..)? else {
                return None;
            };
            let format = known_format(std::str::from_utf8(rest.get(..usize::from(*n))?).ok()?)?;
            let detail = match rest.get(usize::from(*n)..)? {
                [0] => None,
                [1, detail @ ..] => Some(String::from_utf8(detail.to_vec()).ok()?),
                _ => return None,
            };
            Some(Some(FileKind {
                category,
                format,
                detail,
            }))
        }
        _ => None,
    }
}

/// `kind` (what the start of the packed file `b` unpacks to, if known) when `b` is one whole
/// stream; a chain of LZ streams when the first stream ends early and more follow; else None
/// (the name decides).
fn whole_stream(b: &[u8], kind: Option<FileKind>) -> Option<FileKind> {
    use citrustool_archive::wrap;
    if wrap::detect(b).is_some() {
        return kind;
    }
    // a chain only by its full check, as an open checks it: one stream with data after it is
    // no container
    let (codec, _) = wrap::chain_len(b)?;
    let chain = citrustool_archive::lzchain::whole(b)?;
    Some(chain_kind(codec, Some(chain.streams.len())))
}

/// A chain of LZ streams of `codec` (a container of its streams), with how many when that is
/// known (the whole file was read).
pub(crate) fn chain_kind(
    codec: citrustool_archive::wrap::Wrap,
    streams: Option<usize>,
) -> FileKind {
    let mut chain = FileKind::new(
        Category::Archive,
        match codec {
            citrustool_archive::wrap::Wrap::Lz10 => "LZ10 chain",
            _ => "LZ11 chain",
        },
    );
    chain.detail = streams.map(|n| format!("{n} streams"));
    chain
}

/// The kind of a loose LZ10-, LZ11- or Yaz0-packed file of `len` bytes starting with `head`,
/// whatever its name: what its unpacked start is, marked with the codec ("MSBT, LZ10"). None when
/// the head is no packed start or what it unpacks to is not known; the name then decides ("LZ").
fn loose_packed(head: &[u8], len: u64) -> Option<FileKind> {
    let len = usize::try_from(len).ok()?;
    // a stream makes at least 8 bytes of 9 stored: a cut head makes that much for sure
    let limit = if head.len() >= len {
        usize::MAX
    } else {
        (head.len() * 8 / 9).saturating_sub(16)
    };
    use citrustool_archive::wrap::{self, Wrap};
    let (wrap, plain) = staged_head(head, len, limit)?;
    // a header that states the file's own length is a plain file, whatever its last bytes are
    if wrap == Wrap::Blz && wrap::plain_sound(head, len as u64) {
        return None;
    }
    let size = u32::try_from(wrap::unpacked_len(wrap, head)?).ok()?;
    // the tail only when the head unpacked to the whole file
    let tail = if plain.len() == size as usize {
        &plain[plain.len().saturating_sub(TAIL as usize)..]
    } else {
        &[]
    };
    match sound_inside(
        wrap,
        detect_bytes("", &plain, tail, u64::from(size)),
        &plain,
        size.into(),
    ) {
        Some(kind) => Some(packed(kind, wrap)),
        // BLZ shows its raw start: its magic must not tag the file
        None if wrap == Wrap::Blz => Some(FileKind::new(Category::Compressed, wrap.name())),
        None => None,
    }
}

/// The kind of a CRILAYLA file or member of `len` stored bytes starting as `head`, whose last
/// bytes are `tail` (at least its 0x100-byte plain prefix): what its first plain bytes are,
/// marked CRILAYLA ("CGFX, CRILAYLA"), from [`citrustool_archive::crilayla::prefix_of`], nothing
/// decoded. A kind only a footer tells (BCLIM, BFLIM) is not seen in the prefix: such a file is
/// "CRILAYLA". None when `head` is no CRILAYLA header.
pub(crate) fn crilayla_kind(head: &[u8], tail: &[u8], len: u64) -> Option<FileKind> {
    use citrustool_archive::crilayla;
    use citrustool_archive::wrap::Wrap;
    if !crilayla::is_crilayla(head, len) {
        return None;
    }
    let plain_len = crilayla::plain_len(head)?;
    let prefix = crilayla::prefix_of(tail)?;
    Some(
        match sound_inside(
            Wrap::Crilayla,
            detect_bytes("", prefix, &[], plain_len),
            prefix,
            plain_len,
        ) {
            Some(kind) => packed(kind, Wrap::Crilayla),
            None => FileKind::new(Category::Compressed, Wrap::Crilayla.name()),
        },
    )
}

/// How many plain bytes a first round of [`staged_head`] makes: a CGFX header names where its
/// dictionaries lie.
const FIRST_ROUND: usize = 0x40;

/// [`citrustool_archive::wrap::head`] of `head` for `limit` bytes, but a CX LH stream (whose
/// decode costs most) in rounds on one decoder: a CGFX inside is unpacked only as far as its
/// header and the counts of its 16 dictionaries ([`cgfx`] reads no more), anything else to
/// `limit` as before.
fn staged_head(
    head: &[u8],
    len: usize,
    limit: usize,
) -> Option<(citrustool_archive::wrap::Wrap, Vec<u8>)> {
    use citrustool_archive::wrap::{self, Wrap};
    if head.first() != Some(&0x40) {
        return wrap::head(head, len, limit);
    }
    let mut rounds = wrap::rounds(head, len);
    let first = rounds.head(FIRST_ROUND.min(limit))?;
    let need = match &first {
        (Wrap::Lh, plain) if plain.starts_with(b"CGFX") => {
            u16_at(plain, 6).map_or(limit, |data| usize::from(data) + 8 + 16 * 8)
        }
        _ => limit,
    };
    if need <= first.1.len() {
        return Some(first);
    }
    rounds.head(need.min(limit))
}

/// `kind`, what the first plain bytes `plain` of a file of `len` plain bytes packed with `codec`
/// are, only when a CGFX, CFNT or CTPK header states that length ([`citrustool_archive::wrap::inner_sound`]): BLZ
/// leaves a start raw, so a magic alone shows through data of any kind.
pub(crate) fn sound_inside(
    codec: citrustool_archive::wrap::Wrap,
    kind: Option<FileKind>,
    plain: &[u8],
    len: u64,
) -> Option<FileKind> {
    kind.filter(|_| citrustool_archive::wrap::inner_sound(codec, plain, len))
}

/// `kind` marked as stored packed with `wrap`.
pub(crate) fn packed(mut kind: FileKind, wrap: citrustool_archive::wrap::Wrap) -> FileKind {
    let name = wrap.name();
    kind.detail = Some(match kind.detail {
        Some(detail) => format!("{detail}, {name}"),
        None => name.into(),
    });
    kind
}

/// The kind of a file named `name` of `len` bytes from its first bytes (`head`) and its last 0x28
/// (`tail`).
pub fn detect_bytes(name: &str, head: &[u8], tail: &[u8], len: u64) -> Option<FileKind> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, ext)| ext);
    let magic = head.get(..4).unwrap_or_default();
    let kind = match magic {
        b"CGFX" => cgfx(head),
        _ if citrustool_texture::gftex::is_texture(head) == Some(true) => {
            let mut k = FileKind::new(Category::Texture, "GF texture");
            k.detail = counts(&[(1, TEXTURE.0, TEXTURE.1)]);
            k
        }
        _ if citrustool_text::table::is_table(head, len) => {
            let mut k = FileKind::new(Category::Text, "Table");
            let (rows, columns) = citrustool_text::table::size(head, len)?;
            k.detail = counts(&[
                (rows as u32, "row", "rows"),
                (columns as u32, "column", "columns"),
            ]);
            k
        }
        _ if citrustool_text::byml::is_byml(head, len) => FileKind::new(Category::Text, "BYML"),
        _ if citrustool_text::course::is_course(head, len) => FileKind::new(Category::Text, "KMP"),
        b"darc" if citrustool_archive::darc::is_darc(head) => darc(head),
        b"SARC" => sarc(head)?,
        b"NARC" if citrustool_archive::narc::is_narc(head, len) => {
            FileKind::new(Category::Archive, "NARC")
        }
        b"CTPK" => {
            let mut k = FileKind::new(Category::Texture, "CTPK");
            k.detail =
                u16_at(head, 6).and_then(|n| counts(&[(u32::from(n), TEXTURE.0, TEXTURE.1)]));
            k
        }
        b"CLYT" => FileKind::new(Category::Layout, "BCLYT"),
        b"CLAN" => FileKind::new(Category::Layout, "BCLAN"),
        b"FLYT" => FileKind::new(Category::Layout, "BFLYT"),
        b"FLAN" => FileKind::new(Category::Layout, "BFLAN"),
        b"MsgS" => FileKind::new(Category::Text, "MSBT"),
        b"MsgF" => FileKind::new(Category::Text, "MSBF"),
        b"CFNT" | b"CFNU" => FileKind::new(Category::Font, "BCFNT"),
        b"CFNA" => FileKind::new(Category::Font, "BCFNA"),
        b"FFNT" => FileKind::new(Category::Font, "BFFNT"),
        b"CSTM" => FileKind::new(Category::Sound, "BCSTM"),
        b"CWAV" => FileKind::new(Category::Sound, "BCWAV"),
        b"CSAR" => FileKind::new(Category::Sound, "BCSAR"),
        b"CBNK" => FileKind::new(Category::Sound, "BCBNK"),
        b"CWAR" => FileKind::new(Category::Sound, "BCWAR"),
        b"CSEQ" => FileKind::new(Category::Sound, "BCSEQ"),
        b"CGRP" => FileKind::new(Category::Sound, "BCGRP"),
        b"CWSD" => FileKind::new(Category::Sound, "BCWSD"),
        b"BCH\0" => bch(head, len),
        _ if citrustool_model::kcl::is_kcl(head, len) => {
            let mut k = FileKind::new(Category::Model, "KCL");
            let n = citrustool_model::kcl::triangles(head)?;
            k.detail = counts(&[(n as u32, "triangle", "triangles")]);
            k
        }
        _ if citrustool_model::gfmodel::is_model(head) => {
            let mut k = FileKind::new(Category::Model, "GF model");
            if !citrustool_model::gfmodel::reads(head) {
                k.detail = Some(GF_NOTE.into());
            }
            k
        }
        _ if citrustool_model::gfmodel::is_shader(head) => {
            FileKind::new(Category::Shader, "GF shader")
        }
        _ if citrustool_model::gfanim::is_motions(head, len) => {
            let mut k = FileKind::new(Category::Animation, "GF motions");
            let n = citrustool_model::gfanim::count(head, len)?;
            k.detail = counts(&[(n as u32, "motion", "motions")]);
            k
        }
        _ if citrustool_model::gfmotion::is_motions(head, len) => {
            let mut k = FileKind::new(Category::Animation, "GF motions");
            let (motions, bones) = citrustool_model::gfmotion::counts(head, len)?;
            k.detail = counts(&[
                (motions as u32, "motion", "motions"),
                (bones as u32, "bone", "bones"),
            ]);
            k
        }
        b"DVLB" => FileKind::new(Category::Shader, "SHBIN"),
        b"SPBD" => FileKind::new(Category::Effect, "PTCL"),
        b"Yaz0" => FileKind::new(Category::Compressed, "Yaz0"),
        b"CRAG" => garc(head),
        b"BG4\0" if citrustool_archive::bg4::is_bg4(head, len) => {
            container_kind(citrustool_archive::Kind::Bg4, head, len)?
        }
        // Mario Golf's streams start with a checksum
        _ if citrustool_audio::golf::is(head) => FileKind::new(Category::Sound, "BCSTM"),
        _ if citrustool_audio::moflex::is(head) => video(head),
        _ if citrustool_text::gftext::head_says_gf(head, len) => {
            FileKind::new(Category::Text, "GF text")
        }
        _ if is_cia(head, len) => FileKind::new(Category::Archive, "CIA"),
        _ => match (footer(tail, len), ext) {
            (Some(b"CLIM"), _) => FileKind::new(Category::Texture, "BCLIM"),
            (Some(b"FLIM"), _) => bflim(tail, len),
            _ if lower == "cup_list" && len > 0 && len % 8 == 0 => {
                FileKind::new(Category::System, "cup_list")
            }
            (_, "umsbt") => FileKind::new(Category::Text, "UMSBT"),
            (_, "cro") => FileKind::new(Category::Code, "CRO"),
            (_, "crs") => FileKind::new(Category::Code, "CRS"),
            (_, "crr") => FileKind::new(Category::Code, "CRR"),
            _ if lz(&lower, head) => FileKind::new(Category::Compressed, "LZ"),
            _ => return None,
        },
    };
    Some(kind)
}

/// A MOFLEX by the list of streams at its start: "400 x 240 and 320 x 240, sound".
fn video(head: &[u8]) -> FileKind {
    use citrustool_audio::moflex::{Eyes, Kind, streams};
    let mut kind = FileKind::new(Category::Video, "MOFLEX");
    let streams = streams(head).unwrap_or_default();
    let pictures: Vec<String> = streams
        .iter()
        .filter_map(|s| match s {
            Kind::Video {
                width,
                height,
                eyes,
                ..
            } => {
                let eyes = if *eyes == Eyes::One { "" } else { " 3D" };
                Some(format!("{width} x {height}{eyes}"))
            }
            _ => None,
        })
        .collect();
    let mut parts = vec![pictures.join(" and ")];
    if streams.iter().any(|s| matches!(s, Kind::Sound { .. })) {
        parts.push("sound".into());
    }
    parts.retain(|p| !p.is_empty());
    kind.detail = (!parts.is_empty()).then(|| parts.join(", "));
    kind
}

/// `kind` (an archive or a pack) with how many of its slots are empty in its detail, before a
/// codec's mark ("AD, 3 members, 2 empty, LZ11"); none when none are. A count already there is
/// replaced, so counting again never doubles it.
pub fn count_empty(mut kind: FileKind, empty: usize) -> FileKind {
    let is_count = |part: &str| {
        part.strip_suffix(" empty")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    kind.detail = kind.detail.and_then(|detail| {
        let parts: Vec<&str> = detail.split(", ").filter(|p| !is_count(p)).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    });
    if empty == 0 {
        return kind;
    }
    let count = format!("{empty} empty");
    kind.detail = Some(match kind.detail {
        None => count,
        Some(detail) => match CODECS
            .into_iter()
            .map(citrustool_archive::wrap::Wrap::name)
            .find_map(|lz| Some((detail.strip_suffix(lz)?, lz)))
        {
            Some(("", lz)) => format!("{count}, {lz}"),
            Some((rest, lz)) if rest.ends_with(", ") => format!("{rest}{count}, {lz}"),
            _ => format!("{detail}, {count}"),
        },
    });
    kind
}

/// Every codec a kind's detail may end with ([`packed`]).
const CODECS: [citrustool_archive::wrap::Wrap; 9] = {
    use citrustool_archive::wrap::Wrap;
    [
        Wrap::Lz10,
        Wrap::Lz11,
        Wrap::Yaz0,
        Wrap::Lh,
        Wrap::Blz,
        Wrap::Zlib,
        Wrap::Ndcf,
        Wrap::Crilayla,
        Wrap::Camelot,
    ]
};

/// What a slot of `size` bytes is, from its `kind` as read or cached: Empty when it holds
/// nothing, else the kind.
pub fn settled(kind: Option<FileKind>, size: u64) -> Option<FileKind> {
    if size == 0 {
        Some(FileKind::empty())
    } else {
        kind
    }
}

/// What a front end says of a BG4 whose name hashes do not all match their names (none when
/// they do, or `kind` is no BG4).
pub fn bg4_hash_note(kind: &FileKind) -> Option<String> {
    if kind.format != "BG4" {
        return None;
    }
    let n = kind.detail.as_deref()?.split(", ").find_map(|part| {
        part.strip_suffix(HASH_DIFFERS)
            .or_else(|| part.strip_suffix(HASHES_DIFFER))
    })?;
    let n: usize = n.parse().ok()?;
    Some(if n == 1 {
        "1 member's name hash differs from the hash of its name: it is kept as it is, as every BG4 rebuild keeps names and hashes.".into()
    } else {
        format!(
            "{n} members' name hashes differ from the hashes of their names: they are kept as they are, as every BG4 rebuild keeps names and hashes."
        )
    })
}

/// What a front end says of an RZPK whenever it shows one (none when `kind` is no RZPK): the
/// field it keeps without knowing it ([`citrustool_archive::rzpk::NOTE`]).
pub fn rzpk_note(kind: &FileKind) -> Option<String> {
    (kind.format == "RZPK").then(|| {
        format!(
            "RZPK: {}. CitrusTool does not know what it means and leaves it as it is.",
            citrustool_archive::rzpk::NOTE
        )
    })
}

/// How a BG4's detail counts the name hashes that do not match ("1 name hash differs").
const HASH_DIFFERS: &str = " name hash differs";
const HASHES_DIFFER: &str = " name hashes differ";

/// The kind of an OBT, BG4, RZPK, LCPK, GF model pack, FARC or CPK container (`kind`) whose first
/// bytes are `head` (holding its table, a BG4's names too) and whose length is `len`: its member count, for a BG4 also how
/// many name hashes do not match; a BG4 index (version 0x0004, its data in another file) is no
/// container to open but a "BG4 index". None for any other kind, or a table that does not read.
pub fn container_kind(kind: citrustool_archive::Kind, head: &[u8], len: u64) -> Option<FileKind> {
    use citrustool_archive::{Kind, bg4, obt};
    match kind {
        Kind::Obt => {
            let n = obt::read_head(head, len).ok()?.len() as u32;
            let mut k = FileKind::new(Category::Archive, "OBT");
            k.detail = counts(&[(n, "member", "members")]);
            Some(k)
        }
        Kind::Bg4 => {
            let b = bg4::read_head(head, len).ok()?;
            if b.index_only {
                let mut k = FileKind::new(Category::Archive, "BG4 index");
                let n = b.entries.len() as u32;
                k.detail = Some(match counts(&[(n, "entry", "entries")]) {
                    Some(n) => format!("{n}, data in another file"),
                    None => "data in another file".into(),
                });
                return Some(k);
            }
            let n = b.members().count() as u32;
            let mut k = FileKind::new(Category::Archive, "BG4");
            let mut parts: Vec<String> = counts(&[(n, "member", "members")]).into_iter().collect();
            match b.hash_mismatches() {
                0 => {}
                1 => parts.push(format!("1{HASH_DIFFERS}")),
                m => parts.push(format!("{m}{HASHES_DIFFER}")),
            }
            k.detail = (!parts.is_empty())
                .then(|| parts.join(", "))
                .or(Some("empty".into()));
            Some(k)
        }
        Kind::Rzpk => {
            let n = citrustool_archive::rzpk::read_head(head, len)
                .ok()?
                .entries
                .len();
            Some(members_kind("RZPK", n))
        }
        Kind::Lcpk => {
            let n = citrustool_archive::lcpk::read_head(head, len).ok()?.len();
            Some(members_kind("LCPK", n))
        }
        Kind::GfModel => {
            let n = citrustool_archive::gfmodel::read_head(head, len)
                .ok()?
                .len();
            Some(members_kind("GF model pack", n))
        }
        Kind::Bundle2d => {
            let n = citrustool_archive::bundle2d::read_head(head, len)
                .ok()?
                .len();
            Some(members_kind("2D bundle", 2 * n))
        }
        Kind::Farc => {
            let n = citrustool_archive::farc::read_head(head, len)
                .ok()?
                .entries
                .len();
            Some(members_kind("FARC", n))
        }
        Kind::Cpk => {
            let n = citrustool_archive::cpk::read_head(head, len)
                .ok()?
                .entries
                .len();
            Some(members_kind("CPK", n))
        }
        _ => None,
    }
}

/// An ACB cue sheet or an AWB wave bank inside a CPK ([`citrustool_archive::cpk::is_cri_audio`]):
/// opens in hex.
pub fn cri_audio() -> FileKind {
    FileKind::new(Category::Sound, "CRI audio")
}

/// An archive of `format` with `n` members ("RZPK, 2 members"; "RZPK, empty" for none).
fn members_kind(format: &'static str, n: usize) -> FileKind {
    let mut k = FileKind::new(Category::Archive, format);
    k.detail = counts(&[(u32::try_from(n).unwrap_or(u32::MAX), "member", "members")])
        .or(Some("empty".into()));
    k
}

/// Why a BFLIM opens in hex: CitrusTool-Texture refuses its footer.
pub const FLIM_NOTE: &str = "Texture cannot read it";

/// A BFLIM's kind: noted when CitrusTool-Texture cannot read it (its footer alone tells).
fn bflim(tail: &[u8], len: u64) -> FileKind {
    let mut kind = FileKind::new(Category::Texture, "BFLIM");
    let reads = usize::try_from(len)
        .is_ok_and(|len| citrustool_texture::flim::read_footer(tail, len).is_ok());
    if !reads {
        kind.detail = Some(FLIM_NOTE.into());
    }
    kind
}

/// Whether CitrusTool-Texture reads a file of `kind` that the kind gives to it: a BFLIM only
/// when its footer reads.
pub fn texture_reads(kind: &FileKind) -> bool {
    !(kind.format == "BFLIM" && kind.detail.as_deref() == Some(FLIM_NOTE))
}

/// Why a BCH opens in hex only, as its kind's detail says: no header of a compat value the
/// samples have, or one a loader relocated already.
const BCH_NOTE: &str = "not readable yet";

/// What a BCH's detail says when a slot that holds items is one CitrusTool does not read yet
/// in its compat value ([`citrustool_h3d::support`]).
const BCH_PART: &str = "partly not read yet";

/// What a GF model's detail says when it is of a version that is not read.
const GF_NOTE: &str = "not read yet";

/// Whether a kind is a GF model that the model tool does not read ([`GF_NOTE`]).
pub fn gf_unreadable(kind: &FileKind) -> bool {
    let note = kind.detail.as_deref();
    kind.format == "GF model" && note.is_some_and(|d| d.starts_with(GF_NOTE))
}

/// Whether a kind is a BCH that no tool reads ([`BCH_NOTE`]).
pub fn bch_unreadable(kind: &FileKind) -> bool {
    kind.format == "BCH"
        && kind
            .detail
            .as_deref()
            .is_some_and(|d| d.starts_with(BCH_NOTE))
}

/// A BCH, by the item counts of its content header (the first 0x38 to 0xF8 bytes, read as
/// `citrustool_model::bch::models_known` and the texture tool read them): models (slot 0),
/// textures (slot 3) and animations (slots 8 and 9, and 10 when the header has 15 slots, as
/// the model tool lists them). A slot that holds items its compat value does not read yet
/// adds [`BCH_PART`]; the items of an animation slot that are listed count as read. A file of
/// `len` bytes that ends before its counts is not readable; when only `head` ends before them
/// (the file goes on), nothing more is said.
fn bch(head: &[u8], len: u64) -> FileKind {
    use citrustool_h3d::{Slot, Support};
    let mut kind = FileKind::new(Category::Model, "BCH");
    let unreadable = |mut kind: FileKind| {
        kind.detail = Some(BCH_NOTE.into());
        kind
    };
    // the counts are past the bytes at hand: past the file's end too, it cannot be read
    let cut = |kind: FileKind| {
        if head.len() as u64 >= len {
            unreadable(kind)
        } else {
            kind
        }
    };
    let Some(&compat) = head.get(4) else {
        return unreadable(kind);
    };
    let Some(header) = citrustool_h3d::header_len(compat).map(|l| l as usize) else {
        return unreadable(kind);
    };
    if u32_at(head, 8) != Some(header as u32) {
        return unreadable(kind);
    }
    // header flag bit 1: relocated by a loader, its items cannot be read
    if header >= 0x3C && head.get(header - 4).is_some_and(|f| f & 2 != 0) {
        return unreadable(kind);
    }
    // the content header ends where slot 0's name tree starts: 14 or 15 slots
    let slots = match u32_at(head, header + 8) {
        Some(0xA8) => 14,
        Some(0xB4) => 15,
        Some(_) => return unreadable(kind),
        None => return cut(kind),
    };
    let Some(count) = (0..slots)
        .map(|i| {
            let slot = match i {
                0 => Slot::Models,
                1 => Slot::Materials,
                2 => Slot::Shaders,
                3 => Slot::Textures,
                4 => Slot::Luts,
                n => Slot::Raw(n),
            };
            citrustool_h3d::head_count(head, slot).map(|n| (slot, n))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return cut(kind);
    };
    let n = |i: usize| count[i].1;
    // with 14 slots the last is another's
    let moving = if slots == 15 { 8..=10 } else { 8..=9 };
    // counts are the file's own words: a hostile one must not overflow
    let animations = moving.map(n).fold(0u32, u32::saturating_add);
    let read = |i: usize, slot: Slot| {
        citrustool_h3d::support(compat, slot) == Support::Read && (i != 10 || slots == 15)
    };
    let partly = (count.iter().enumerate()).any(|(i, &(slot, items))| items > 0 && !read(i, slot));
    let (models, textures) = (n(0), n(3));
    kind.category = if models > 0 {
        Category::Model
    } else if textures > 0 {
        Category::Texture
    } else if animations > 0 {
        Category::Animation
    } else {
        Category::Model
    };
    let mut detail = counts(&[
        (models, "model", "models"),
        (textures, TEXTURE.0, TEXTURE.1),
        (animations, "animation", "animations"),
    ]);
    if partly {
        detail = Some(match detail {
            Some(d) => format!("{d}, {BCH_PART}"),
            None => BCH_PART.into(),
        });
    }
    kind.detail = detail;
    kind
}

/// A CLIM/FLIM footer's magic, when its file-size field (at 0x0C) says the file is `len` long.
fn footer(tail: &[u8], len: u64) -> Option<&[u8]> {
    let size = u32_at(tail, 0x0C)?;
    (tail.len() == TAIL as usize && u64::from(size) == len).then(|| &tail[..4])
}

/// A CIA: its header size (0x2020) and sections that fit in the `len` bytes of the file. A GARC
/// entry's kind probe reads only 4 KiB, which does not reach the end of a CIA header, so a CIA
/// inside a GARC entry stays untagged; loose CIAs (64 KiB read) are tagged.
fn is_cia(head: &[u8], len: u64) -> bool {
    use citrus_core::formats::cia::{CiaHeader, CiaLayout};
    u32_at(head, 0) == Some(0x2020)
        && CiaHeader::parse(head)
            .ok()
            .and_then(|h| CiaLayout::compute(&h).ok())
            .is_some_and(|layout| layout.end <= len)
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
    "BCFNA",
    "BFFNT",
    "BCLYT",
    "BCLAN",
    "BFLYT",
    "BFLAN",
    "BCSTM",
    "BCWAV",
    "BCSAR",
    "BCBNK",
    "BCWAR",
    "BCSEQ",
    "BCGRP",
    "BCWSD",
    "MOFLEX",
    "BCH",
    "KCL",
    "GF motions",
    "GF model",
    "GF shader",
    "SHBIN",
    "PTCL",
    "Yaz0",
    "GARC",
    "NARC",
    "CIA",
    "cup_list",
    "Empty",
    "BCLIM",
    "BFLIM",
    "UMSBT",
    "CTPK",
    "GF texture",
    "Table",
    "BYML",
    "KMP",
    "CRO",
    "CRS",
    "CRR",
    "LZ",
    "LZ10",
    "LZ11",
    "LZ10 chain",
    "LZ11 chain",
    "Pack",
    "CX LH",
    "BLZ",
    "OBT",
    "BG4",
    "BG4 index",
    "RZPK",
    "LCPK",
    "GF model pack",
    "2D bundle",
    "FARC",
    "CPK",
    "CRI audio",
    "zlib",
    "NDCF",
    "CRILAYLA",
    "Camelot 0x60",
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

/// "2 models, 1 texture": the non-zero counts.
fn counts(parts: &[(u32, &str, &str)]) -> Option<String> {
    let words: Vec<String> = parts
        .iter()
        .filter(|(n, ..)| *n > 0)
        .map(|&(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// How a CGFX's detail counts its textures ("1 texture", "2 textures").
const TEXTURE: (&str, &str) = ("texture", "textures");

/// Whether a CGFX or BCH kind holds models, as its detail counts them.
pub fn holds_models(kind: &FileKind) -> bool {
    matches!(kind.format, "CGFX" | "BCH")
        && kind.detail.as_deref().is_some_and(|d| {
            d.split(", ")
                .any(|part| part.ends_with(" model") || part.ends_with(" models"))
        })
}

/// Whether a CGFX, BCH, CTPK or GF texture kind holds textures, as its detail counts them.
pub fn holds_textures(kind: &FileKind) -> bool {
    matches!(kind.format, "CGFX" | "BCH" | "CTPK" | "GF texture")
        && kind.detail.as_deref().is_some_and(|d| {
            d.split(", ").any(|part| {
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
    // a particle set has no meshes: Model lists it as no model, so neither does the tag
    let (models, particles) = match citrustool_model::cgfx::model_counts(head) {
        Some(counts) => counts,
        // the records lie past the head: in the 50,000 files of games with such a dictionary, those
        // with emitters hold particle sets alone and those without hold models alone
        None if dicts[15] > 0 => (0, dicts[0]),
        None => (dicts[0], 0),
    };
    kind.category = if models > 0 {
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
        (models, "model", "models"),
        (particles, "particle set", "particle sets"),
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

/// A SARC: a byte-order mark at 6, the SFAT at the header size (at 4), its count at 0x1A, 16-byte
/// nodes whose attribute holds the name offset / 4 when bit 24 is set, then SFNT with the names.
/// None without the mark or the SFAT. The names are read for a little-endian SARC only.
fn sarc(head: &[u8]) -> Option<FileKind> {
    if !citrustool_archive::sarc::is_sarc(head) {
        return None;
    }
    if head[6] == 0xFE {
        return Some(archive("SARC", None));
    }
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
    Some(archive("SARC", files))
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
    use citrustool_archive::wrap::Wrap;

    fn kind(name: &str, head: &[u8]) -> Option<FileKind> {
        detect_bytes(name, head, &[], head.len() as u64)
    }

    /// A pack of one motion of two bones.
    fn gf_moves() -> Vec<u8> {
        use citrustool_model::testing::{GfChannel, gf_motion, gf_motions};
        let motion = gf_motion(4, &vec![GfChannel::Rest; 9]);
        gf_motions(&[(0, "hips"), (1, "arm")], &[Some(motion)])
    }

    #[test]
    fn gf_text_is_tagged_by_its_header_and_size() {
        let bytes = citrustool_text::testing::gf_text(&["one", "two"]);
        let k = kind("0", &bytes).unwrap();
        assert_eq!((k.category, k.format), (Category::Text, "GF text"));
        // one byte more, and the size no longer matches
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(kind("0", &longer).is_none_or(|k| k.format != "GF text"));
    }

    #[test]
    fn a_loose_packed_file_shows_its_inner_kind_whatever_its_name() {
        use citrustool_archive::{lz10, lz11};
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path).map(|k| k.describe())
        };
        let mut font = b"CFNT\xff\xfe\x14\x00 and a font goes on".to_vec();
        let n = font.len() as u32;
        font[12..16].copy_from_slice(&n.to_le_bytes());
        let darc = darc_bytes(&[("timg", true), ("a.bclim", false)]);
        let mut big = b"MsgStdBn".to_vec();
        big.extend((0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
        assert_eq!(
            at("a.bcfnz", lz11::compress(&font)).as_deref(),
            Some("BCFNT, LZ11")
        );
        assert_eq!(
            at("b.arz", lz10::compress(&darc)),
            kind("x", &darc).map(|k| packed(k, Wrap::Lz10).describe())
        );
        assert_eq!(
            at("c.cmp", lz10::compress(&big)).as_deref(),
            Some("MSBT, LZ10")
        );
        // what unpacks to nothing known: the name decides
        assert_eq!(
            at("d_LZ.bin", lz11::compress(&[7; 300])).as_deref(),
            Some("LZ")
        );
        assert_eq!(at("e.bin", lz11::compress(&[7; 300])), None);
        assert_eq!(at("f.bin", vec![0x10; 64]), None);
    }

    #[test]
    fn a_blz_file_is_tagged_by_its_inner_kind_when_its_header_is_sound() {
        use citrustool_archive::blz;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path).map(|k| k.describe())
        };
        let mut cgfx = b"CGFX\xff\xfe\x14\x00".to_vec();
        cgfx.extend(b"a model, a model, a model and its data ".repeat(40));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let packed = blz::compress(&cgfx).unwrap();
        assert!(packed.starts_with(b"CGFX"));
        assert_eq!(at("a.bcrez", packed).as_deref(), Some("CGFX, BLZ"));
        // a CGFX-like start whose size is not the plain length: no CGFX
        cgfx[12..16].copy_from_slice(&7u32.to_le_bytes());
        let fake = blz::compress(&cgfx).unwrap();
        let tag = at("b.bin", fake);
        assert!(!tag.as_deref().unwrap_or("").contains("CGFX"), "{tag:?}");
        // larger than the head a listing reads
        let mut big = b"CFNT\xff\xfe\x14\x00".to_vec();
        let mut x = 0x2545_f491u32;
        big.extend((0..100_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        big.extend(b"and a long tail of glyphs ".repeat(4000));
        let n = big.len() as u32;
        big[12..16].copy_from_slice(&n.to_le_bytes());
        let packed = blz::compress(&big).unwrap();
        assert!(packed.len() as u64 > HEAD);
        assert_eq!(at("c.bcfnz", packed).as_deref(), Some("BCFNT, BLZ"));
    }

    #[test]
    fn a_large_packed_file_is_told_by_its_head_alone() {
        use citrustool_archive::lz11;
        let dir = tempfile::tempdir().unwrap();
        let mut big = darc_bytes(&[("a.bin", false)]);
        let mut x = 0x2545_f491u32;
        big.extend((0..1_300_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let mut stored = lz11::compress(&big);
        use citrustool_archive::wrap::CHAIN_PROBE;
        assert!(stored.len() as u64 > CHAIN_PROBE + 0x10000);
        // what lies past the head is never read: spoiling it changes nothing
        stored[CHAIN_PROBE as usize + 0x1000..].fill(0x55);
        let path = dir.path().join("UI_bin.bin");
        std::fs::write(&path, stored).unwrap();
        let k = detect(&path).unwrap();
        assert_eq!(k.format, "DARC", "{}", k.describe());
        assert!(k.describe().ends_with("LZ11"), "{}", k.describe());
        // a chain whose first stream ends inside the head is read whole and told by its full
        // check
        let mut chain = lz11::compress(&darc_bytes(&[("a.bin", false)]));
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(lz11::compress(&big));
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        std::fs::write(&path, chain).unwrap();
        let k = detect(&path).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Archive, "LZ11 chain, 2 streams".to_string())
        );
    }

    #[test]
    fn a_chain_of_lz11_streams_is_no_darc() {
        use citrustool_archive::lz11;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path)
        };
        let small = darc_bytes(&[("timg", true), ("a.bclim", false)]);
        // a first stream longer than the head the kind test reads
        let mut big = darc_bytes(&[("a.bin", false)]);
        big.extend((0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
        for first in [small.clone(), big] {
            let mut chain = lz11::compress(&first);
            chain.resize(chain.len().div_ceil(4) * 4, 0);
            chain.extend(lz11::compress(&small));
            // a chain ends at its last stream's fill
            chain.resize(chain.len().div_ceil(4) * 4, 0);
            let k = at("UI_bin.bin", chain).unwrap();
            assert_eq!(
                (k.category, k.describe()),
                (Category::Archive, "LZ11 chain, 2 streams".to_string())
            );
        }
        // one stream stays what it holds
        let k = at("one_bin.bin", lz11::compress(&small)).unwrap();
        assert_eq!(k.format, "DARC");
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
        assert!(!holds_textures(&k) && !holds_models(&k));
        k.detail = Some("1 model, 2 textures, LZ11".into());
        assert!(holds_textures(&k));
        k.detail = Some("1 model, 1 texture".into());
        assert!(holds_textures(&k));
        k.detail = Some("1 model".into());
        assert!(!holds_textures(&k));
    }

    #[test]
    fn known_formats_cover_detection() {
        let movie = citrustool_audio::testing::moflex_bytes(false);
        let heads: [&[u8]; 28] = [
            &movie,
            b"CFNA",
            b"CGFX",
            b"darc\xff\xfe\x1c\x00",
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
            b"CTPK",
            b"CLYT",
            b"CLAN",
            b"FLYT",
            b"FLAN",
            b"\x11\x00\x00\x00",
        ];
        let gf = citrustool_texture::testing::gftex_bytes(
            "a",
            8,
            8,
            citrustool_texture::pica::Format::Etc1,
            1,
        );
        assert_eq!(
            kind("a.bin", &gf).unwrap().describe(),
            "GF texture, 1 texture"
        );
        let table = citrustool_text::testing::table_bytes(0, &["a"], &["x"], &[vec![1, 0, 0, 0]]);
        assert_eq!(
            kind("a.bin", &table).unwrap().describe(),
            "Table, 1 row, 1 column"
        );
        let tree = citrustool_text::testing::byml_bytes("Id: 7\n");
        let k = kind("a.bin", &tree).unwrap();
        assert_eq!(
            (k.category, k.describe().as_str()),
            (Category::Text, "BYML")
        );
        let hits = citrustool_text::testing::hits_bytes(&[1, 2, 3, 4, 5, 6, 7, 9], 4);
        let k = kind("a.bin", &hits).unwrap();
        assert_eq!(
            (k.category, k.describe().as_str()),
            (Category::Text, "Table, 8 rows, 4 columns")
        );
        let course = citrustool_text::testing::course_bytes(3100);
        let k = kind("a.kmp", &course).unwrap();
        let ground = citrustool_model::testing::kcl_bytes(true);
        let g = kind("a.kcl", &ground).unwrap();
        assert_eq!(
            (g.category, g.describe().as_str()),
            (Category::Model, "KCL, 4 triangles")
        );
        assert_eq!((k.category, k.describe().as_str()), (Category::Text, "KMP"));
        let moves = gf_moves();
        let g = kind("a.bin", &moves).unwrap();
        assert_eq!(
            (g.category, g.describe().as_str()),
            (Category::Animation, "GF motions, 1 motion, 2 bones")
        );
        assert!(kind("a.bin", &moves[..moves.len() - 4]).is_none());
        let mut model = citrustool_model::testing::gf_model("Fs", "skin");
        let g = kind("a.bin", &model).unwrap();
        assert_eq!(
            (g.category, g.describe().as_str()),
            (Category::Model, "GF model")
        );
        model[..4].copy_from_slice(&0x1504_1213u32.to_le_bytes());
        let g = kind("a.bin", &model).unwrap();
        assert_eq!(g.describe(), "GF model, not read yet");
        let later = citrustool_model::testing::gf_anim(3, false, &[]);
        let later = citrustool_model::testing::gf_anims(&[None, Some(later.clone()), Some(later)]);
        let g = kind("a.bin", &later).unwrap();
        assert_eq!(
            (g.category, g.describe().as_str()),
            (Category::Animation, "GF motions, 2 motions")
        );
        let g = kind(
            "a.bin",
            &citrustool_model::testing::gf_shader("Fs", true, 0),
        )
        .unwrap();
        assert_eq!(
            (g.category, g.describe().as_str()),
            (Category::Shader, "GF shader")
        );
        let golf = b"\x24\xA6\x71\x99CSTM\xFF\xFE\x40\x00";
        assert_eq!(kind("a.bin", golf).unwrap().format, "BCSTM");
        for (sound, says) in [
            (true, "MOFLEX, 400 x 240 3D, sound"),
            (false, "MOFLEX, 400 x 240 3D"),
        ] {
            let movie = citrustool_audio::testing::moflex_bytes(sound);
            assert_eq!(kind("fs1.dat", &movie).unwrap().describe(), says);
            assert_eq!(kind("fs1.dat", &movie[..16]).unwrap().describe(), "MOFLEX");
        }
        let mut kinds: Vec<FileKind> = heads
            .iter()
            .map(|head| kind("x_LZ.bin", head).unwrap())
            .collect();
        for tail in [b"CLIM", b"FLIM"] {
            kinds.push(detect_bytes("x", b"", &footer(tail, 0x28), 0x28).unwrap());
        }
        for name in ["a.umsbt", "a.cro", "a.crs", "a.crr"] {
            kinds.push(kind(name, b"").unwrap());
        }
        kinds.push(kind("x", &sarc_bytes(&[])).unwrap());
        let narc = citrustool_archive::testing::narc_bytes(false, false, 4, &[]);
        kinds.push(kind("x", &narc).unwrap());
        kinds.push(cri_audio());
        kinds.push(kind("x", &gf).unwrap());
        kinds.push(kind("x", &table).unwrap());
        kinds.push(kind("x", &tree).unwrap());
        kinds.push(kind("cup_list", &[0; 0x800]).unwrap());
        let cia = cia_head(0xA00, 0x350, 0xB34, 0x100, 0);
        kinds.push(detect_bytes("x", &cia, &[], 0x4000).unwrap());
        let course = citrustool_text::testing::course_bytes(3100);
        kinds.push(kind("x", &course).unwrap());
        let ground = citrustool_model::testing::kcl_bytes(false);
        kinds.push(kind("x", &ground).unwrap());
        kinds.push(kind("x", &gf_moves()).unwrap());
        let model = citrustool_model::testing::gf_model("Fs", "skin");
        kinds.push(kind("x", &model).unwrap());
        let shader = citrustool_model::testing::gf_shader("Fs", true, 0);
        kinds.push(kind("x", &shader).unwrap());
        kinds.extend([FileKind::system(), FileKind::code(), FileKind::empty()]);
        for codec in [
            citrustool_archive::lz10::compress,
            citrustool_archive::lz11::compress,
        ] {
            let mut chain = codec(b"darc one");
            chain.resize(chain.len().div_ceil(4) * 4, 0);
            chain.extend(codec(b"darc two"));
            chain.resize(chain.len().div_ceil(4) * 4, 0);
            kinds.push(whole_stream(&chain, None).unwrap());
        }
        let bg4 = bg4_file();
        let obt = citrustool_archive::testing::obt_bytes(&[(0, b"ab"), (0, b"cd")]);
        let mut index = bg4.clone();
        index[4..6].copy_from_slice(&0x0004u16.to_le_bytes());
        index.truncate(u32::from_le_bytes(index[8..12].try_into().unwrap()) as usize);
        use citrustool_archive::Kind;
        use citrustool_archive::testing::{
            bundle2d_bytes, cpk_bytes, farc_bytes, gf_model_bytes, lcpk_bytes, rzpk_bytes,
        };
        let bundle = bundle2d_bytes(&[("a", b"ab", b"cd")]);
        let rzpk = rzpk_bytes(true, (0, 0), &[("a", b"ab")]);
        let lcpk = lcpk_bytes(&[("a", b"ab")]);
        let gf = gf_model_bytes([&[("a", b"ab")], &[("b", b"cd")], &[], &[], &[]]);
        let farc = farc_bytes(1, false, &[("a", b"ab")]);
        let cpk = cpk_bytes(0x20, &[(b"ab", 2)]);
        for (k, b) in [
            (Kind::Bg4, &bg4),
            (Kind::Obt, &obt),
            (Kind::Bg4, &index),
            (Kind::Rzpk, &rzpk),
            (Kind::Lcpk, &lcpk),
            (Kind::GfModel, &gf),
            (Kind::Bundle2d, &bundle),
            (Kind::Farc, &farc),
            (Kind::Cpk, &cpk),
        ] {
            kinds.push(container_kind(k, b, b.len() as u64).unwrap());
        }
        for k in &kinds {
            assert_eq!(known_format(k.format), Some(k.format));
        }
        // every listed format is one detection or the archives (LZ10, LZ11, Pack) and the
        // codecs name
        let seen: std::collections::BTreeSet<&str> = kinds
            .iter()
            .map(|k| k.format)
            .chain(["Pack"])
            .chain(CODECS.map(citrustool_archive::wrap::Wrap::name))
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
        assert_eq!(k.describe(), "CGFX, 2 models, 5 textures, 1 animation");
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
    fn layouts_and_their_animations_are_tagged_by_their_magic() {
        for (magic, format) in [
            (b"CLYT", "BCLYT"),
            (b"CLAN", "BCLAN"),
            (b"FLYT", "BFLYT"),
            (b"FLAN", "BFLAN"),
        ] {
            // a SARC without names shows them by their hash
            let k = kind("#1234abcd", magic).unwrap();
            assert_eq!((k.category, k.format), (Category::Layout, format));
            assert_eq!(known_format(format), Some(format));
        }
    }

    #[test]
    fn darc_counts_files_and_spots_a_layout() {
        let layout = darc_bytes(&[("blyt", true), ("menu.bclyt", false), ("bg.bclim", false)]);
        let k = kind("menu.arc", &layout).unwrap();
        assert_eq!(k.category, Category::Layout);
        assert_eq!(k.describe(), "DARC, 2 files");
        let plain = darc_bytes(&[("a.bin", false)]);
        let icons = darc_bytes(&[("timg", true), ("a.bclim", false), ("b.BCLIM", false)]);
        assert_eq!(
            kind("icons.arc", &icons).unwrap().category,
            Category::Texture
        );
        let k = kind("data.arc", &plain).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Archive, "DARC, 1 file".into())
        );
        // a table past what was read: an archive without a count
        let k = kind("cut.arc", &layout[..0x24]).unwrap();
        assert_eq!((k.category, k.detail), (Category::Archive, None));
    }

    #[test]
    fn a_darc_header_needs_its_size_0x1c() {
        // a BLZ-packed DARC keeps its first bytes plain, its header size reads otherwise
        let mut blz = darc_bytes(&[("a.bin", false)]);
        blz[6..8].copy_from_slice(&0x111Cu16.to_le_bytes());
        assert!(
            kind("x.arz", &blz).is_none_or(|k| k.format != "DARC"),
            "{:?}",
            kind("x.arz", &blz)
        );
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
            (Category::Layout, "SARC, 2 files".into())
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
        let k = detect_bytes("a.bclim", &[0; 8], &footer(b"CLIM", 0x30), 0x30).unwrap();
        assert_eq!((k.category, k.format), (Category::Texture, "BCLIM"));
        assert_eq!(kind("T.umsbt", &[0x30, 0, 0, 0]).unwrap().format, "UMSBT");
        assert_eq!(kind("icon.ctpk", &[0xff; 4]), None);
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

    /// A CLIM/FLIM footer (0x28 bytes) whose file-size field says `size`.
    fn footer(magic: &[u8; 4], size: u32) -> Vec<u8> {
        let mut t = magic.to_vec();
        t.extend(b"\xff\xfe\x14\x00");
        t.extend(0x0202_0000u32.to_le_bytes());
        t.extend(size.to_le_bytes());
        t.resize(0x28, 0);
        t
    }

    #[test]
    fn bclim_footer_needs_matching_size() {
        for (magic, format) in [(b"CLIM", "BCLIM"), (b"FLIM", "BFLIM")] {
            let k = detect_bytes("a.bin", &[0; 8], &footer(magic, 0x200), 0x200).unwrap();
            assert_eq!((k.category, k.format), (Category::Texture, format));
            assert_eq!(
                detect_bytes("a.bclim", &[0; 8], &footer(magic, 0x200), 0x240),
                None
            );
        }
    }

    #[test]
    fn a_bflim_texture_cannot_read_says_so() {
        use citrustool_texture::pica::Format;
        let of = |b: &[u8]| detect_bytes("a.bflim", &b[..8], &b[b.len() - 0x28..], b.len() as u64);
        let good = citrustool_texture::testing::flim_bytes(5, 20, Format::Rgba4, 4);
        let k = of(&good).unwrap();
        assert_eq!((k.format, k.detail.as_deref()), ("BFLIM", None));
        assert!(texture_reads(&k));
        let mut bad = good.clone();
        let at = bad.len() - 0x14 + 15;
        bad[at] = 1;
        let k = of(&bad).unwrap();
        assert_eq!((k.category, k.format), (Category::Texture, "BFLIM"));
        assert_eq!(k.detail.as_deref(), Some(FLIM_NOTE));
        assert!(!texture_reads(&k));
        let clim = citrustool_texture::testing::clim_bytes(8, 8, Format::Rgba4);
        assert!(texture_reads(&of(&clim).unwrap()));
    }

    #[test]
    fn sarc_needs_bom_and_sfat() {
        let good = sarc_bytes(&["a.bin"]);
        assert_eq!(kind("x.sarc", &good).unwrap().format, "SARC");
        // big-endian: header size in its byte order
        let mut be = b"SARC\x00\x14\xfe\xff".to_vec();
        be.extend([0; 12]);
        be.extend(b"SFAT\x00\x0c\x00\x00");
        assert_eq!(kind("x.sarc", &be).unwrap().format, "SARC");
        // no byte-order mark
        let mut no_bom = good.clone();
        no_bom[6..8].copy_from_slice(&[0, 0]);
        assert_eq!(kind("x.sarc", &no_bom), None);
        // no SFAT where the header says
        let mut no_sfat = good.clone();
        no_sfat[0x14..0x18].copy_from_slice(b"XXXX");
        assert_eq!(kind("x.sarc", &no_sfat), None);
    }

    #[test]
    fn ctpk_only_by_magic() {
        let k = kind("tex.bin", b"CTPK\x01\x00").unwrap();
        assert_eq!((k.category, k.format), (Category::Texture, "CTPK"));
        assert!(k.detail.is_none() && !holds_textures(&k), "too short");
        let k = kind("tex.bin", b"CTPK\x01\x00\x03\x00").unwrap();
        assert_eq!(k.describe(), "CTPK, 3 textures");
        assert!(holds_textures(&k));
        let k = kind("tex.bin", b"CTPK\x01\x00\x00\x00").unwrap();
        assert!(!holds_textures(&k), "an empty package");
        // a .ctpk that is a NARC
        let narc =
            citrustool_archive::testing::narc_bytes(false, false, 4, &[("t", b"x".as_slice())]);
        let k = kind("tex.ctpk", &narc).unwrap();
        assert_eq!(k.format, "NARC");
    }

    #[test]
    fn narc_by_magic_mark_and_chunks() {
        for big in [false, true] {
            let b = citrustool_archive::testing::narc_bytes(big, true, 4, &[("a/b", &[1; 0x30])]);
            let len = b.len() as u64;
            // a tail that looks like a CLIM footer of the right size stays NARC
            let k = detect_bytes("a.narc", &b, &footer(b"CLIM", len as u32), len).unwrap();
            assert_eq!((k.category, k.format), (Category::Archive, "NARC"));
            // magic and mark alone, or a chain past the end, are none
            let mut short = b.clone();
            short.truncate(0x20);
            assert_eq!(kind("a.narc", &short), None);
        }
        assert_eq!(kind("a.narc", b"NARC\x00\x00"), None);
        let mut bare = b"NARC\xfe\xff".to_vec();
        bare.resize(0x40, 0);
        assert_eq!(kind("a.narc", &bare), None);
    }

    #[test]
    fn raw_icon_not_tagged() {
        // a headerless 48x48 RGB565 icon named .ctpk
        let icon: Vec<u8> = (0..48 * 48 * 2).map(|i| (i * 7 % 251) as u8).collect();
        assert_eq!(kind("icon.ctpk", &icon), None);
    }

    #[test]
    fn cup_list_is_system() {
        let k = kind("cup_list", &[0; 0x800]).unwrap();
        assert_eq!((k.category, k.format), (Category::System, "cup_list"));
        assert_eq!(kind("cup_list", &[0; 5]), None);
    }

    /// A CIA header with the given section sizes.
    fn cia_head(cert: u32, ticket: u32, tmd: u32, content: u64, meta: u32) -> Vec<u8> {
        let mut h = vec![0u8; 0x2020];
        h[0..4].copy_from_slice(&0x2020u32.to_le_bytes());
        h[8..12].copy_from_slice(&cert.to_le_bytes());
        h[12..16].copy_from_slice(&ticket.to_le_bytes());
        h[16..20].copy_from_slice(&tmd.to_le_bytes());
        h[20..24].copy_from_slice(&meta.to_le_bytes());
        h[24..32].copy_from_slice(&content.to_le_bytes());
        h
    }

    #[test]
    fn update_cia_tagged() {
        let head = cia_head(0xA00, 0x350, 0xB34, 0x10_0000, 0x3AC0);
        // header 0x2040, cert to 0x2A40, ticket 0x2DC0, TMD 0x3900, content 0x103900, meta 0x1073C0
        let k = detect_bytes("0004000e00000000.cia", &head, &[], 0x10_73C0).unwrap();
        assert_eq!((k.category, k.format), (Category::Archive, "CIA"));
        assert_eq!(detect_bytes("x", &head, &[], 0x10_73BF), None);
        assert_eq!(detect_bytes("x", &head[..0x100], &[], 0x10_73C0), None);
        let huge = cia_head(0xA00, 0x350, 0xB34, u64::MAX - 8, 0);
        assert_eq!(detect_bytes("x", &huge, &[], u64::MAX), None);
    }

    #[test]
    fn bch_says_not_readable_yet() {
        // no header of a known compat value: nothing reads it
        let k = kind("a.bch", b"BCH\0").unwrap();
        assert_eq!((k.category, k.format), (Category::Model, "BCH"));
        assert_eq!(k.describe(), "BCH, not readable yet");
        let mut odd = citrustool_h3d::testing::bch_model();
        odd[4] = 0x30;
        assert_eq!(
            kind("a.bch", &odd).unwrap().describe(),
            "BCH, not readable yet"
        );
        // relocated by a loader (header flag bit 1): its items cannot be read
        let mut relocated = citrustool_h3d::testing::bch_model();
        relocated[0x44 - 4] |= 2;
        assert_eq!(
            kind("a.bch", &relocated).unwrap().describe(),
            "BCH, not readable yet"
        );
        // a cached kind is taken as it is: no note is added to it
        let mut cached = FileKind::new(Category::Model, "BCH");
        cached.detail = Some("1 model, LZ11".into());
        assert_eq!(settled(Some(cached.clone()), 9), Some(cached));
    }

    /// A 0x22 BCH of `scene` with one texture.
    fn bch_of(scene: &citrustool_h3d::testing::Scene) -> Vec<u8> {
        citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], scene)
    }

    /// [`citrustool_h3d::testing::animated_scene`] with the animations of slots 8 to 10 only
    /// (skeletal, material and visibility), the slots past them being raw.
    fn moving_scene() -> citrustool_h3d::testing::Scene {
        let mut scene = citrustool_h3d::testing::animated_scene();
        scene.animations.retain(|a| a.slot <= 10);
        scene
    }

    #[test]
    fn bch_kind_shows_counts() {
        use citrustool_archive::camelot;
        use citrustool_h3d::testing::{bch_model, model_scene};
        let scene = moving_scene();
        let anims = scene.animations.len();
        assert!(anims > 1 && scene.models.len() == 1);
        let bch_animated = || bch_of(&moving_scene());
        let want = format!("BCH, 1 model, 1 texture, {anims} animations");
        let k = kind("a.bch", &bch_animated()).unwrap();
        assert_eq!((k.category, k.describe()), (Category::Model, want.clone()));
        assert!(holds_textures(&k), "a BCH's textures go to Texture too");
        assert!(holds_models(&k));
        // the content header is all the tag needs: the bytes past it are not looked at
        let model = bch_model();
        let cut = 0x44 + 15 * 12;
        assert_eq!(
            kind("a.bch", &model[..cut]).unwrap().describe(),
            "BCH, 1 model, 1 texture"
        );
        // no model: a texture file, an animation file
        let mut textures = model_scene();
        textures.models.clear();
        textures.luts.clear();
        let k = kind("t.bch", &bch_of(&textures)).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Texture, "BCH, 1 texture".into())
        );
        let mut moves = moving_scene();
        moves.models.clear();
        moves.luts.clear();
        let k = kind(
            "m.bch",
            &citrustool_h3d::testing::scene(0x22, 15, &[], &moves),
        )
        .unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Animation, format!("BCH, {anims} animations"))
        );
        assert!(!holds_textures(&k));
        // behind Camelot 0x60, as a loose file: the prefix unpacked reaches the counts (zlib,
        // only an RZPK's, in `files_cmd`)
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path).map(|k| k.describe())
        };
        assert_eq!(
            at("a.cam", camelot::compress(&bch_animated()).unwrap()),
            Some(format!("{want}, Camelot 0x60"))
        );
    }

    #[test]
    fn a_bch_shorter_than_its_content_header_is_not_readable() {
        let model = citrustool_h3d::testing::bch_model();
        // the whole file ends before its counts
        // (the last count, slot 14's, ends 0x44 + 14 × 12 + 8 bytes in)
        for cut in [0x48, 0x50, 0x80, 0x44 + 14 * 12 + 7] {
            assert_eq!(
                kind("a.bch", &model[..cut]).unwrap().describe(),
                "BCH, not readable yet",
                "{cut:#x}"
            );
        }
        // only the bytes at hand end there: the file may hold them, so nothing is said
        let k = detect_bytes("a.bch", &model[..0x80], &[], model.len() as u64).unwrap();
        assert_eq!(k.describe(), "BCH");
    }

    #[test]
    fn bch_counts_past_u32_saturate() {
        let mut b = citrustool_h3d::testing::bch_animated();
        // the counts of slots 8 and 9, at 4 into each 12-byte entry of main (0x44 on)
        for slot in [8usize, 9] {
            let at = 0x44 + slot * 12 + 4;
            b[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        }
        let k = kind("a.bch", &b).unwrap();
        assert!(
            k.describe().contains(&format!("{} animations", u32::MAX)),
            "{}",
            k.describe()
        );
    }

    /// The tag of a BCH follows the gate table of `citrustool-h3d` ([`citrustool_h3d::support`]): a
    /// change to the table changes what the kept
    /// kinds say, so it must come with a bump of every kind cache.
    #[test]
    fn the_kind_cache_versions_pin_the_bch_gate_table() {
        use citrustool_h3d::{Slot, Support};
        let mut read = Vec::new();
        for compat in 0..=0xFFu8 {
            for k in 0..16u8 {
                let slot = match k {
                    0 => Slot::Models,
                    1 => Slot::Materials,
                    2 => Slot::Shaders,
                    3 => Slot::Textures,
                    4 => Slot::Luts,
                    n => Slot::Raw(n),
                };
                if citrustool_h3d::support(compat, slot) == Support::Read {
                    read.push(format!("{compat:02x}:{k}"));
                }
            }
        }
        let (rules, nested) = crate::front::archives::rule_versions();
        assert_eq!(
            (rules, nested, VERDICT_JUDGE, read.join(" ").as_str()),
            (
                23,
                21,
                18,
                "04:0 04:1 04:2 04:3 04:4 04:8 04:9 04:10 07:0 07:1 07:2 07:3 07:4 07:8 07:9 \
                 07:10 08:0 08:1 08:2 08:3 08:4 08:5 08:7 08:8 08:9 08:10 20:0 20:1 20:2 20:3 \
                 20:8 20:9 20:10 21:0 21:1 21:2 21:3 21:4 21:5 21:8 21:9 21:10 22:0 22:1 22:2 \
                 22:3 22:4 22:5 22:7 22:8 22:9 22:10"
            ),
            "the gate table changed: bump RULES, NESTED_RULES and VERDICT_JUDGE"
        );
    }

    #[test]
    fn a_gated_bch_kind_says_not_read_yet() {
        use citrustool_h3d::testing::{FogSpec, model_scene, scene};
        // 0x07 reads no fog (survey table 9): the slot is counted as not read yet
        let mut fogged = model_scene();
        fogged.fogs = vec![FogSpec {
            name: "mist".into(),
            kind: 0,
            flags: 0,
            color: [1, 2, 3, 4],
            start: 1.0,
            end: 2.0,
            density: 1.0,
        }];
        let k = kind("f.bch", &scene(0x07, 15, &[("tex", 8, 8, 0, 1)], &fogged)).unwrap();
        assert_eq!(k.describe(), "BCH, 1 model, 1 texture, partly not read yet");
        // 0x22 reads it: no note
        let k = kind("f.bch", &bch_of(&fogged)).unwrap();
        assert_eq!(k.describe(), "BCH, 1 model, 1 texture");
        // slots 11 to 13 are raw in every compat value
        let k = kind("a.bch", &citrustool_h3d::testing::bch_animated()).unwrap();
        assert!(
            k.describe().ends_with(", partly not read yet"),
            "{}",
            k.describe()
        );
        // an animation slot whose items are listed is no part left unread
        let mut moves = moving_scene();
        moves.models.clear();
        moves.luts.clear();
        let k = kind("a.bch", &scene(0x07, 15, &[], &moves)).unwrap();
        assert_eq!(
            k.describe(),
            format!("BCH, {} animations", moves.animations.len())
        );
        // with 14 slots the eleventh is another's, so what it holds is not read
        let k = kind("a.bch", &scene(0x04, 14, &[], &moves)).unwrap();
        assert_eq!(
            k.describe(),
            format!(
                "BCH, {} animations, partly not read yet",
                moves.animations.iter().filter(|a| a.slot < 10).count()
            )
        );
    }

    #[test]
    fn empty_kind_reads_back() {
        let k = FileKind::empty();
        assert_eq!((k.category, k.format), (Category::Empty, "Empty"));
        assert_eq!(Category::parse("empty"), Some(Category::Empty));
        assert_eq!(known_format("Empty"), Some("Empty"));
    }

    #[test]
    fn category_labels_parse_back() {
        for c in Category::ALL {
            assert_eq!(Category::parse(&c.label().to_lowercase()), Some(c));
        }
        assert_eq!(Category::parse("nope"), None);
    }

    /// A CGFX whose header states its own length, as a packed file's inner kind must.
    fn sound_cgfx() -> Vec<u8> {
        let mut cgfx = cgfx_bytes([0; 16]);
        cgfx.extend(b"a model, a model, a model and its data ".repeat(40));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        cgfx
    }

    #[test]
    fn cx_file_tagged_by_inner_kind() {
        use citrustool_archive::lh;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path)
        };
        for name in ["a.cx", "b.z", "c.bin"] {
            let k = at(name, lh::compress(&sound_cgfx())).unwrap();
            assert_eq!(k.format, "CGFX", "{name}: {}", k.describe());
            assert!(k.describe().ends_with(", CX LH"), "{}", k.describe());
        }
        let sarc = sarc_bytes(&["a.msbt"]);
        let k = at("d.cx", lh::compress(&sarc)).unwrap();
        assert_eq!((k.format, k.describe().ends_with("CX LH")), ("SARC", true));
        // "@" text is no CX LH
        assert_eq!(at("e.txt", b"@echo off\r\nrem a script\r\n".to_vec()), None);
        // every tag a packed file can carry reads back from a cache
        for format in ["CX LH", "BLZ", "OBT", "BG4", "BG4 index"] {
            assert_eq!(known_format(format), Some(format));
        }
    }

    #[test]
    fn a_large_file_is_a_chain_only_by_its_full_check() {
        use citrustool_archive::{lz11, wrap::CHAIN_PROBE};
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path).map(|k| (k.category, k.describe()))
        };
        let mut x = 0x2545_f491u32;
        let noise: Vec<u8> = (0..1_300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        // a first stream inside the probe, then data past it that starts like a stream
        let mut junk = lz11::compress(b"a first stream, a first stream");
        junk.resize(junk.len().div_ceil(4) * 4, 0);
        junk.push(0x11);
        junk.extend(&noise);
        assert!(junk.len() as u64 > CHAIN_PROBE);
        let k = at("j.bin", &junk);
        assert!(
            k.as_ref().is_none_or(|(c, _)| *c != Category::Archive),
            "{k:?}"
        );
        // a real chain past the probe: told by its full check, with its count
        let mut chain = lz11::compress(b"a first stream, a first stream");
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(lz11::compress(&noise));
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        assert_eq!(
            at("c.bin", &chain),
            Some((Category::Archive, "LZ11 chain, 2 streams".to_string()))
        );
    }

    #[test]
    fn a_particle_set_is_no_model() {
        // a model with meshes and a particle set, as Model counts them
        let both = citrustool_model::testing::cgfx_model();
        let k = kind("a.bcres", &both).unwrap();
        assert_eq!(k.category, Category::Model);
        assert_eq!(k.describe(), "CGFX, 1 model, 1 particle set, 1 texture");
        // a dictionary past the head: counted as the header says
        let mut c = [0; 16];
        c[0] = 2;
        assert_eq!(
            kind("b.bcres", &cgfx_bytes(c)).unwrap().describe(),
            "CGFX, 2 models"
        );
        // and with emitters they are particle sets, next to their textures
        (c[1], c[15]) = (3, 1);
        let k = kind("c.bcres", &cgfx_bytes(c)).unwrap();
        assert_eq!(k.category, Category::Texture);
        assert_eq!(k.describe(), "CGFX, 2 particle sets, 3 textures");
        assert!(!holds_models(&k));
    }

    #[test]
    fn camelot_file_tagged_by_inner_kind() {
        use citrustool_archive::testing::{cpk_bytes, crilayla_literals, farc_bytes, rzpk_bytes};
        use citrustool_archive::{camelot, lz11, ndcf};
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path).map(|k| (k.category, k.describe()))
        };
        let cgfx = sound_cgfx();
        let mut bch = b"BCH\0".to_vec();
        bch.extend(b"a model in a BCH ".repeat(30));
        let model = |d: &str| Some((Category::Model, d.to_string()));
        assert_eq!(
            at("a.cam", camelot::compress(&bch).unwrap()),
            model("BCH, not readable yet, Camelot 0x60")
        );
        assert_eq!(
            at("b.bin", ndcf::compress(&cgfx).unwrap()),
            model("CGFX, NDCF")
        );
        // a loose CRILAYLA file: no tool unpacks it in place (only a CPK's table says
        // CRILAYLA), so it is no model to them; `decompress` unpacks it
        assert_eq!(
            at("c.bin", crilayla_literals(&cgfx)),
            Some((Category::Compressed, "CRILAYLA".to_string()))
        );
        // the containers name their members
        let archive = |d: &str| Some((Category::Archive, d.to_string()));
        let rzpk = rzpk_bytes(true, (1, 2), &[("m.bcres", &cgfx), ("n.bin", b"blob")]);
        assert_eq!(at("d.bin", rzpk), archive("RZPK, 2 members"));
        let farc = farc_bytes(5, true, &[("x.bcres", &cgfx)]);
        assert_eq!(at("e.bin", farc), archive("FARC, 1 member"));
        let cpk = cpk_bytes(0x20, &[(&cgfx, cgfx.len() as u64), (b"ab", 2)]);
        assert_eq!(at("f.cpk", cpk), archive("CPK, 2 members"));
        let mut chain = lz11::compress(&cgfx);
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(lz11::compress(&cgfx));
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        assert_eq!(at("g.bin", chain.clone()), archive("LZ11 chain, 2 streams"));
        // a chain whose streams hold nothing known is a chain all the same
        let mut blobs = lz11::compress(&[7; 300]);
        blobs.resize(blobs.len().div_ceil(4) * 4, 0);
        blobs.extend(lz11::compress(&[9; 200]));
        blobs.resize(blobs.len().div_ceil(4) * 4, 0);
        assert_eq!(at("k.bin", blobs), archive("LZ11 chain, 2 streams"));
        // one stream and data after it is no chain: no container to open
        let mut junk = lz11::compress(&cgfx);
        junk.resize(junk.len().div_ceil(4) * 4, 0);
        junk.extend([0x11, 0x20, 0, 0, 0x55, 0x55, 0x55, 0x55]);
        let k = at("h.bin", junk);
        assert!(
            k.as_ref().is_none_or(|(c, _)| *c != Category::Archive),
            "{k:?}"
        );
        // ACB/AWB inside a CPK and the codec marks read back from a cache
        // only inside a CPK: elsewhere an @UTF or AFS2 start tells nothing
        assert_eq!(detect_bytes("", b"AFS2\x01\x04\x02\x00", &[], 8), None);
        assert_eq!(at("l.acb", b"@UTF\x00\x00\x00\x20 a table".to_vec()), None);
        assert_eq!(cri_audio().describe(), "CRI audio");
        for format in [
            "RZPK",
            "LCPK",
            "GF model pack",
            "2D bundle",
            "FARC",
            "CPK",
            "CRI audio",
            "zlib",
            "NDCF",
            "CRILAYLA",
            "Camelot 0x60",
        ] {
            assert_eq!(known_format(format), Some(format));
        }
        // an empty-slot count goes before every codec's mark
        let k = FileKind {
            category: Category::Archive,
            format: "DARC",
            detail: Some("2 files, Camelot 0x60".into()),
        };
        assert_eq!(
            count_empty(k, 1).describe(),
            "DARC, 2 files, 1 empty, Camelot 0x60"
        );
    }

    #[test]
    fn a_cx_file_is_tagged_from_its_head_without_walking_its_stream() {
        use citrustool_archive::{lh, wrap};
        // past the head (64 KiB stored), within the first MiB: hard to pack
        let mut cgfx = cgfx_bytes([0; 16]);
        let mut x = 0x2545_f491u32;
        cgfx.extend((0..300_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let stored = lh::compress(&cgfx);
        assert!(stored.len() as u64 > HEAD && (stored.len() as u64) < wrap::CHAIN_PROBE);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.cx");
        std::fs::write(&path, &stored).unwrap();
        let (_, before) = wrap::decoded_so_far();
        let k = detect(&path).unwrap();
        let (_, after) = wrap::decoded_so_far();
        assert_eq!(k.format, "CGFX", "{}", k.describe());
        assert!(
            after - before < stored.len() as u64 / 2,
            "{} of {} stored bytes walked",
            after - before,
            stored.len()
        );
    }

    #[test]
    fn a_cx_file_is_tagged_from_its_cgfx_dictionary_only() {
        use citrustool_archive::{lh, wrap};
        // a model and a texture, then data past the head (64 KiB stored): hard to pack
        let mut counts = [0; 16];
        counts[0] = 1;
        counts[1] = 2;
        let mut cgfx = cgfx_bytes(counts);
        let mut x = 0x2545_f491u32;
        cgfx.extend((0..300_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let stored = lh::compress(&cgfx);
        assert!(stored.len() as u64 > HEAD);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.cx");
        std::fs::write(&path, &stored).unwrap();
        let (_, before) = wrap::decoded_so_far();
        let k = detect(&path).unwrap();
        let (_, after) = wrap::decoded_so_far();
        assert_eq!(
            k.describe(),
            "CGFX, 1 model, 2 textures, CX LH",
            "{}",
            k.describe()
        );
        // the header names where the DATA block's 16 dictionaries start: no more is needed, and
        // a CX LH round costs its trees (0x600) and 21/8 stored bytes per plain byte at most
        let need = u64::from(u16::from_le_bytes([cgfx[6], cgfx[7]])) + 8 + 16 * 8;
        let bound = 0x600 + need * 21 / 8 + 8;
        assert!(
            after - before <= bound,
            "{} stored bytes walked, {bound} allowed",
            after - before
        );
    }

    #[test]
    fn a_kept_kind_names_its_category_not_its_place_in_the_list() {
        let mut kind = FileKind::new(Category::Model, "CGFX");
        assert_eq!(encode_kind(Some(&kind)), b"\x01\x05model\x04CGFX\x00");
        kind.detail = Some("1 model".into());
        assert_eq!(decode_kind(&encode_kind(Some(&kind))), Some(Some(kind)));
        let names: std::collections::HashSet<_> =
            Category::ALL.iter().map(|c| c.verdict_name()).collect();
        assert_eq!(names.len(), Category::ALL.len());
        for c in Category::ALL {
            let kind = FileKind::new(c, "MSBT");
            assert_eq!(decode_kind(&encode_kind(Some(&kind))), Some(Some(kind)));
        }
        assert_eq!(decode_kind(b"\x01\x05mod3l\x04CGFX\x00"), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_kept_kind_is_given_without_walking_the_stream_again() {
        use citrustool_archive::verdicts::{self, Verdicts};
        use citrustool_archive::{lh, wrap};
        verdicts::trust_fresh_files(true);
        let dir = tempfile::tempdir().unwrap();
        let mut counts = [0; 16];
        counts[0] = 1;
        let mut cgfx = cgfx_bytes(counts);
        cgfx.extend([7; 0x400]);
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let files = [
            ("0000/romfs/m.cx", lh::compress(&cgfx)),
            ("0000/romfs/t.msbt", b"MsgStdBn".repeat(8)),
            ("0000/romfs/x.bin", vec![1, 2, 3]),
        ];
        for (rel, bytes) in &files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let listing = |v: &mut Verdicts| -> Vec<Option<String>> {
            files
                .iter()
                .map(|(rel, _)| detect_kept(dir.path(), rel, v).map(|k| k.describe()))
                .collect()
        };
        let cold_plain: Vec<_> = files
            .iter()
            .map(|(rel, _)| detect(&dir.path().join(rel)).map(|k| k.describe()))
            .collect();
        let mut v = Verdicts::open(dir.path(), VERDICT_TOOL, VERDICT_JUDGE);
        assert_eq!(listing(&mut v), cold_plain);
        v.save();
        let mut v = Verdicts::open(dir.path(), VERDICT_TOOL, VERDICT_JUDGE);
        let (before, _) = wrap::decoded_so_far();
        assert_eq!(listing(&mut v), cold_plain, "warm equals cold");
        let (after, _) = wrap::decoded_so_far();
        assert_eq!(after - before, 0, "stream walks on a warm listing");
        // a write between the listings is seen
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.path().join(files[2].0), b"MsgStdBn").unwrap();
        let warm = listing(&mut v);
        assert_eq!(warm[2].as_deref(), Some("MSBT"));
        verdicts::trust_fresh_files(false);
    }

    /// A BG4 of a text, a BLZ-packed text and an empty slot.
    fn bg4_file() -> Vec<u8> {
        let mut msbt = b"MsgStdBn".to_vec();
        msbt.extend(b"some text, some more text ".repeat(20));
        let packed = citrustool_archive::testing::blz_bytes(&msbt);
        citrustool_archive::testing::bg4_bytes(
            &[("a.msbt", false, &msbt), ("b.msbt", true, &packed)],
            1,
            &[],
        )
    }

    #[test]
    fn obt_and_bg4_are_archives() {
        use citrustool_archive::testing::{obt_bytes, obt_lz11};
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            detect(&path)
        };
        let lz = obt_lz11(&[7; 300]);
        let obt = obt_bytes(&[(0, b"abcd"), (1, &lz)]);
        let k = at("a.obt", &obt).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Archive, "OBT, 2 members".into())
        );
        // the one-member raw form only by its name
        let weak = obt_bytes(&[(0, b"abcdefgh")]);
        assert_eq!(at("w.obt", &weak).unwrap().describe(), "OBT, 1 member");
        assert_eq!(at("w.bin", &weak), None);
        let bg4 = bg4_file();
        let k = at("b.dat", &bg4).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (Category::Archive, "BG4, 2 members".into())
        );
        assert_eq!(bg4_hash_note(&k), None);
        // a name hash that does not match its name is kept, and said
        let mut bad = bg4.clone();
        bad[0x10 + 8] ^= 1;
        let k = at("c.dat", &bad).unwrap();
        assert_eq!(k.describe(), "BG4, 2 members, 1 name hash differs");
        assert!(bg4_hash_note(&k).unwrap().contains("kept as it is"));
        // an index: its data is in another file
        let mut index = bg4.clone();
        index[4..6].copy_from_slice(&0x0004u16.to_le_bytes());
        let h = u32::from_le_bytes(index[8..12].try_into().unwrap()) as usize;
        index.truncate(h);
        let k = at("i.dat", &index).unwrap();
        assert_eq!(
            (k.category, k.describe()),
            (
                Category::Archive,
                "BG4 index, 3 entries, data in another file".into()
            )
        );
        // a header longer than the head a listing reads, the last member BLZ-packed
        // (name offsets are 16 bits: many short names make the long header)
        let names: Vec<String> = (0..2400).map(|i| format!("{i:0>12}.msbt")).collect();
        let mut msbt = b"MsgStdBn".to_vec();
        msbt.extend(b"some text, some more text ".repeat(20));
        let packed = citrustool_archive::testing::blz_bytes(&msbt);
        let specs: Vec<citrustool_archive::testing::Bg4Spec> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                (
                    n.as_str(),
                    i == 2399,
                    if i == 2399 { &packed[..] } else { b"" },
                )
            })
            .collect();
        let long = citrustool_archive::testing::bg4_bytes(&specs, 0, &[]);
        assert!(citrustool_archive::bg4::head_len(&long).unwrap() as u64 > HEAD);
        assert_eq!(at("l.dat", &long).unwrap().describe(), "BG4, 2400 members");
    }

    #[test]
    fn detect_reads_head_and_tail_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.bclim");
        let mut bytes = vec![0u8; 100];
        bytes.extend(footer(b"CLIM", 140));
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(detect(&path).unwrap().format, "BCLIM");
        assert_eq!(detect(&dir.path().join("missing")), None);
    }
}
