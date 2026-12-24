//! An unpacked project seen as textures: its texture files (CGFX `.bcres`, DARC `.arc` holding
//! BCLIM images, and LZ11-packed DARCs), the textures in them, and replacing them. The first
//! change of a file keeps the file as unpacked under [`ORIGINALS`], so it can be restored and a
//! build still finds every file.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use citrustool_archive::container::{self, Kind};
use citrustool_archive::verdicts::{Stamp, Verdicts};
use citrustool_archive::{blz, members, wrap};
use serde::Deserialize;

use crate::pica::{self, Format, Rgba};
use crate::{TextureError, bch, cgfx, clim, ctpk, flim, gftex, lz11};
use crate::{bcfnt, cbmd, pattern, ptcl, smdh};

/// Where the files as unpacked are kept, relative to the project.
pub const ORIGINALS: &str = ".citrus/texture/original";

/// The largest texture file read (the largest ACNL `.bcres` is a few MiB).
pub(crate) const MAX_FILE: u64 = 64 << 20;

/// How a file holds its textures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// A CGFX `.bcres`: textures by name.
    Cgfx,
    /// A DARC `.arc`: BCLIM images by path.
    Darc,
    /// An LZ10- or LZ11-packed DARC.
    PackedDarc,
    /// An LZ10- or LZ11-packed CGFX, as Tomodachi Life keeps its models.
    PackedCgfx,
    /// The title's icon in the ExeFS: two images, and its names for CitrusTool-Text.
    Icon,
    /// The title's banner in the ExeFS: packed CGFX files, one for all and some per language.
    Banner,
    /// A font (BCFNT): its glyph sheets.
    Font,
    /// A font packed sheet by sheet (BCFNA): read, not written.
    ArchiveFont,
    /// A file of particle effects (PTCL): their images.
    Ptcl,
    /// One image in a BCLIM of its own.
    Clim,
    /// One image in a 3DS BFLIM of its own.
    Flim,
    /// An LZ10- or LZ11-packed font (`.bcfnz`).
    PackedFont,
    /// An LZ10- or LZ11-packed BCFNA: read, not written.
    PackedArchiveFont,
    /// A `.ctpk` with no header: one square image of RGB565 and nothing else, as ACNL has them.
    RawImage,
    /// An LZ10- or LZ11-packed SMDH, as Tomodachi Life keeps its save data's icon.
    PackedIcon,
    /// An LZ10- or LZ11-packed square RGB565 image, as Tomodachi Life keeps a few icons.
    PackedRawImage,
    /// One of ACNL's patterns: 32 × 128 colours from the game's table.
    Pattern,
    /// A BCH: textures by name, written back in place at their size.
    Bch,
    /// A BCH behind a codec (LZ10, LZ11, BLZ, CX LH, Yaz0, NDCF, Camelot 0x60), packed again
    /// with it when written.
    PackedBch,
    /// A CTPK: textures by name, written back in place at their size.
    Ctpk,
    /// A CTPK behind a codec, packed again with it when written.
    PackedCtpk,
    /// A GF texture: one texture by name, written back in place at its size.
    GfTexture,
    /// A GF texture behind a codec, packed again with it when written.
    PackedGfTexture,
}

impl Holder {
    /// Every kind.
    const ALL: [Holder; 23] = [
        Holder::Cgfx,
        Holder::Darc,
        Holder::PackedDarc,
        Holder::PackedCgfx,
        Holder::Icon,
        Holder::Banner,
        Holder::Font,
        Holder::ArchiveFont,
        Holder::Ptcl,
        Holder::Clim,
        Holder::Flim,
        Holder::PackedFont,
        Holder::PackedArchiveFont,
        Holder::RawImage,
        Holder::PackedIcon,
        Holder::PackedRawImage,
        Holder::Pattern,
        Holder::Bch,
        Holder::PackedBch,
        Holder::Ctpk,
        Holder::PackedCtpk,
        Holder::GfTexture,
        Holder::PackedGfTexture,
    ];

    /// The name a kept verdict gives the kind: fixed, apart from the order of [`Self::ALL`].
    fn verdict_name(self) -> &'static str {
        match self {
            Holder::Cgfx => "cgfx",
            Holder::Darc => "darc",
            Holder::PackedDarc => "packed-darc",
            Holder::PackedCgfx => "packed-cgfx",
            Holder::Icon => "icon",
            Holder::Banner => "banner",
            Holder::Font => "font",
            Holder::ArchiveFont => "archive-font",
            Holder::Ptcl => "ptcl",
            Holder::Clim => "clim",
            Holder::Flim => "flim",
            Holder::PackedFont => "packed-font",
            Holder::PackedArchiveFont => "packed-archive-font",
            Holder::RawImage => "raw-image",
            Holder::PackedIcon => "packed-icon",
            Holder::PackedRawImage => "packed-raw-image",
            Holder::Pattern => "pattern",
            Holder::Bch => "bch",
            Holder::PackedBch => "packed-bch",
            Holder::Ctpk => "ctpk",
            Holder::PackedCtpk => "packed-ctpk",
            Holder::GfTexture => "gf-texture",
            Holder::PackedGfTexture => "packed-gf-texture",
        }
    }

    /// Whether a member of this kind is judged from its whole bytes: an archive's images, a
    /// packed image's whole stream. The others are judged from a head, a layout image from its
    /// footer and length.
    pub fn needs_whole(&self) -> bool {
        matches!(
            self,
            Holder::Darc | Holder::PackedDarc | Holder::PackedRawImage
        )
    }

    /// What the file of `bytes` (all of them) is; None for a file without textures.
    pub fn of(name: &str, bytes: &[u8]) -> Option<Holder> {
        let tail = || bytes[bytes.len().saturating_sub(CLIM_FOOTER)..].to_vec();
        Holder::by_content(name, bytes, bytes.len() as u64, tail)
    }

    /// What the file at `path` is, from its first bytes and its length, and its last bytes only
    /// when neither its magic nor a packed head tell (one open of the file).
    pub fn of_file(name: &str, path: &Path) -> Option<Holder> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path).ok()?;
        #[cfg(test)]
        READ.with(|r| {
            let (bytes, judged) = r.get();
            r.set((bytes, judged + 1));
        });
        let len = f.metadata().map_or(0, |m| m.len());
        let head = wrap::read_head(
            &mut f,
            0x40,
            usize::try_from(len).unwrap_or(usize::MAX),
            Some(name),
        )
        .ok()?;
        note_read(head.len());
        let tail = || {
            let mut tail = Vec::new();
            if len >= CLIM_FOOTER as u64
                && f.seek(SeekFrom::Start(len - CLIM_FOOTER as u64)).is_ok()
            {
                let _ = f.take(CLIM_FOOTER as u64).read_to_end(&mut tail);
            }
            note_read(tail.len());
            tail
        };
        let holder = Holder::by_content(name, &head, len, tail)?;
        if !holder.is_packed()
            || head.len() as u64 >= len
            || !wrap::by_type(&head).is_some_and(wrap::may_chain)
        {
            return Some(holder);
        }
        // the start unpacked to a known kind: the file must be that one stream. While listing
        // only a first LZ10 or LZ11 stream that ends inside the first MiB tells otherwise (no
        // other codec comes in chains); opening the file ([`Holder::of`] on all of it) checks
        // the whole stream
        let mut head = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(wrap::CHAIN_PROBE)
            .read_to_end(&mut head)
            .ok()?;
        note_read(head.len());
        (!wrap::ends_early(&head, len)).then_some(holder)
    }

    /// Whether it is a packed kind (stored LZ10-, LZ11- or Yaz0-packed).
    fn is_packed(self) -> bool {
        matches!(
            self,
            Holder::PackedIcon
                | Holder::PackedCgfx
                | Holder::PackedDarc
                | Holder::PackedFont
                | Holder::PackedArchiveFont
                | Holder::PackedRawImage
                | Holder::PackedBch
                | Holder::PackedCtpk
                | Holder::PackedGfTexture
        )
    }

    /// What a file is by its content: its magic (after unpacking LZ10 or LZ11) or a BCLIM footer
    /// whose size is the file's. `head` is its start, `len` its length, `tail` gives its last
    /// bytes when they are needed. The name only tells the formats without a magic: patterns, raw
    /// images.
    fn by_content(
        name: &str,
        head: &[u8],
        len: u64,
        tail: impl FnOnce() -> Vec<u8>,
    ) -> Option<Holder> {
        let lower = name.to_ascii_lowercase();
        let by_magic = |b: &[u8]| match b.get(..4)? {
            b"SPBD" => Some(Holder::Ptcl),
            b"CFNT" => Some(Holder::Font),
            b"CFNA" => Some(Holder::ArchiveFont),
            b"SMDH" => Some(Holder::Icon),
            b"CBMD" => Some(Holder::Banner),
            b"CGFX" => Some(Holder::Cgfx),
            b"BCH\0" => Some(Holder::Bch),
            b"CTPK" => Some(Holder::Ctpk),
            b"darc" if crate::darc::is_darc(b) => Some(Holder::Darc),
            _ if gftex::is_texture(b) == Some(true) => Some(Holder::GfTexture),
            _ => None,
        };
        if lower.starts_with("myd_") && lower.ends_with(".bin") {
            return Some(Holder::Pattern);
        }
        let size = usize::try_from(len).unwrap_or(usize::MAX);
        let probe = wrap::head(head, size, TELLS);
        // BLZ leaves the start raw: its magic shows, but the file is packed. A BLZ probe only
        // comes from a whole file, so a BCH's own header can say it is plain
        let blz = matches!(probe, Some((wrap::Wrap::Blz, _)))
            && !wrap::plain_sound(head, len)
            && !bch::plain_sound(head);
        if !blz && let Some(holder) = by_magic(head) {
            return Some(holder);
        }
        // some games name a raw image so
        let raw = lower.ends_with(".ctpk").then_some(Holder::RawImage);
        // packed first: a packed file's last bytes may look like a footer
        if let Some((w, inner)) = probe {
            let sound =
                wrap::unpacked_len(w, head).is_some_and(|n| wrap::inner_sound(w, &inner, n));
            let packed = match by_magic(&inner).filter(|_| sound) {
                Some(Holder::Icon) => Some(Holder::PackedIcon),
                Some(Holder::Cgfx) => Some(Holder::PackedCgfx),
                Some(Holder::Darc) => Some(Holder::PackedDarc),
                Some(Holder::Font) => Some(Holder::PackedFont),
                Some(Holder::ArchiveFont) => Some(Holder::PackedArchiveFont),
                Some(Holder::Bch) => Some(Holder::PackedBch),
                Some(Holder::Ctpk) => Some(Holder::PackedCtpk),
                Some(Holder::GfTexture) => Some(Holder::PackedGfTexture),
                _ => None,
            };
            // a whole file must be that one stream (a chain of streams is no packed file)
            if packed.is_some() {
                return packed.filter(|_| head.len() as u64 != len || wrap::detect(head).is_some());
            }
            if raw.is_some() {
                return raw;
            }
            // a raw image has no magic: its size, and a name that says packed image
            let claimed = head
                .get(1..4)
                .map_or(0, |s| u64::from(u32::from_le_bytes([s[0], s[1], s[2], 0])));
            if lz11::packed_name(&lower)
                && raw_side(claimed).is_some()
                // tables can have an image's size: the name has to say image too
                && (lower.contains("texture") || lower.contains("icon"))
            {
                // one whole stream, as for the kinds above
                return (head.len() as u64 != len || wrap::detect(head).is_some())
                    .then_some(Holder::PackedRawImage);
            }
            // a BLZ file whose content is no texture holder
            if blz {
                return None;
            }
        }
        if raw.is_some() {
            return raw;
        }
        match layout_footer(&tail(), len)? {
            b"CLIM" => Some(Holder::Clim),
            _ => Some(Holder::Flim),
        }
    }

    /// Whether it is a font of any kind.
    pub fn is_font(self) -> bool {
        matches!(self, Holder::Font | Holder::PackedFont) || self.is_archive_font()
    }

    /// Whether it is an archive font (BCFNA), plain or packed: read, not written.
    pub fn is_archive_font(self) -> bool {
        matches!(self, Holder::ArchiveFont | Holder::PackedArchiveFont)
    }

    /// Whether it holds textures by name in a CGFX.
    pub fn is_cgfx(self) -> bool {
        matches!(self, Holder::Cgfx | Holder::PackedCgfx)
    }

    /// Whether it is a BCH, plain or packed.
    pub fn is_bch(self) -> bool {
        matches!(self, Holder::Bch | Holder::PackedBch)
    }

    /// Whether it is a CTPK, plain or packed.
    pub fn is_ctpk(self) -> bool {
        matches!(self, Holder::Ctpk | Holder::PackedCtpk)
    }

    /// Whether it is a GF texture, plain or packed.
    pub fn is_gf(self) -> bool {
        matches!(self, Holder::GfTexture | Holder::PackedGfTexture)
    }

    /// Whether it holds textures by name (a model file, CGFX or BCH, a CTPK or a GF texture): no
    /// layouts, no images of their own.
    pub fn by_name(self) -> bool {
        self.is_cgfx() || self.is_bch() || self.is_ctpk() || self.is_gf()
    }
}

/// A texture file's bytes as the expert view inspects them, and where each image's pixels lie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    /// The file's bytes, unpacked when it is LZ11-packed.
    pub bytes: Vec<u8>,
    /// Whether the file on disk is LZ11-packed (`bytes` are then its unpacked content).
    pub packed: bool,
    /// Per image, in [`TextureProject::entries`]' order: where its pixels lie in `bytes`, or None
    /// when they are not stored as one stretch of PICA pixels (icons, fonts, particles, banners,
    /// patterns).
    pub images: Vec<Option<StoredImage>>,
}

/// Where one image's pixels lie: level 0 at `offset`, `width`×`height` as stored (whole tiles,
/// a BCLIM's padded size, a turned BFLIM's padded height × padded width), the smaller levels
/// right after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredImage {
    pub offset: usize,
    pub width: usize,
    pub height: usize,
    /// How a BFLIM's stored image is turned against the visible one (None for all others).
    pub swizzle: flim::Swizzle,
}

impl StoredImage {
    /// Where the visible pixel (x, y) lies in the stored image.
    pub fn stored_at(&self, x: usize, y: usize) -> (usize, usize) {
        self.swizzle.stored_at(self.width, x, y)
    }
}

/// One texture of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureEntry {
    /// The file, project-relative.
    pub file: String,
    /// The image's path inside an archive (None for a CGFX texture).
    pub inner: Option<String>,
    /// The texture's name (a CGFX texture's, or the image file's name without `.bclim`/`.bflim`).
    pub name: String,
    /// The texture's position in its file's texture list, a banner's in that of its part (0 where
    /// a file holds one picture or names are unique): tells apart two textures of one name.
    pub index: usize,
    pub width: usize,
    pub height: usize,
    pub format: Format,
    pub levels: u32,
}

impl TextureEntry {
    /// "wood · 64×64 · ETC1A4", or with mip levels "· 3 levels".
    pub fn facts(&self) -> String {
        let mut out = format!("{}×{} · {}", self.width, self.height, self.format.name());
        if self.levels > 1 {
            out.push_str(&format!(" · {} levels", self.levels));
        }
        out
    }

    /// [`TextureEntry::facts`] as a list with commas ("64×64, ETC1A4, 3 levels"), for the GUI.
    pub fn facts_list(&self) -> String {
        self.facts().replace(" · ", ", ")
    }
}

/// A texture, the face of a cube it is for (None for a whole texture) and its new pixels.
pub type FaceChange = (TextureEntry, Option<usize>, Rgba);

/// One texture file of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureFile {
    /// Project-relative.
    pub path: String,
    pub holder: Holder,
    /// Changed since unpacking (an original is kept).
    pub changed: bool,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    content: Vec<Content>,
}

#[derive(Deserialize)]
struct Content {
    folder: String,
}

/// An unpacked project seen as textures.
#[derive(Debug, Clone)]
pub struct TextureProject {
    pub root: PathBuf,
    pub(crate) folders: Vec<String>,
    /// What the lists found of each loose file judged so far, by its project path
    /// ([`Judgement`]): the texture and layout lists of one scan judge a file once. Valid while
    /// its size, time and state ([`Stamp::current`]) stay; shared by the clones of a project.
    judged: std::sync::Arc<std::sync::Mutex<HashMap<String, Judged>>>,
    /// The verdicts kept from earlier listings ([`citrustool_archive::verdicts`]), opened by
    /// the first file judged.
    verdicts: std::sync::Arc<std::sync::Mutex<Option<Verdicts>>>,
}

/// See [`TextureProject::judged`]: a file's size, time and full state ([`Stamp::current`]) when
/// judged, its state for the kept
/// verdicts, and what was found.
type Judged = (
    (u64, Option<std::time::SystemTime>, Option<Stamp>),
    Option<Stamp>,
    Judgement,
);

/// What the lists found of one loose file: its holder by its head ([`Holder::of_file`]),
/// whether it holds textures, and the layouts of an archive as [`TextureProject::layouts`]
/// gives them (`Some(None)` when that fails). Unknown parts are found when a list asks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Judgement {
    holder: Option<Holder>,
    has: Option<bool>,
    layouts: Option<Option<Vec<String>>>,
    /// The layouts an archive's unpacked bytes name, found by the texture list from the bytes
    /// it unpacked: the layout list takes them once the whole file is judged as an open judges
    /// it. Not kept between listings.
    named: Option<Vec<String>>,
}

impl Judgement {
    /// The bytes a kept verdict holds of it.
    fn encode(&self) -> Vec<u8> {
        let holder = self.holder.map_or("", Holder::verdict_name);
        let mut b = vec![holder.len() as u8];
        b.extend(holder.as_bytes());
        b.push(self.has.map_or(2, u8::from));
        match &self.layouts {
            None => b.push(0),
            Some(None) => b.push(1),
            Some(Some(names)) => {
                b.push(2);
                b.extend((names.len() as u32).to_le_bytes());
                for n in names {
                    b.extend((n.len() as u32).to_le_bytes());
                    b.extend(n.as_bytes());
                }
            }
        }
        b
    }

    /// What a kept verdict's bytes `b` say ([`Self::encode`]); None for bytes that are none.
    fn decode(b: &[u8]) -> Option<Judgement> {
        let n = usize::from(*b.first()?);
        let name = std::str::from_utf8(b.get(1..1 + n)?).ok()?;
        let holder = match name {
            "" => None,
            name => Some(Holder::ALL.into_iter().find(|h| h.verdict_name() == name)?),
        };
        let b = &b[1 + n..];
        let (&has, &layouts) = (b.first()?, b.get(1)?);
        let has = match has {
            0 => Some(false),
            1 => Some(true),
            2 => None,
            _ => return None,
        };
        let mut at = 2usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let s = b.get(at..at.checked_add(n)?)?;
            at += n;
            Some(s)
        };
        let u32_of = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap_or([0; 4])) as usize;
        let layouts = match layouts {
            0 => None,
            1 => Some(None),
            2 => {
                let n = u32_of(take(4)?);
                let mut names = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    let len = u32_of(take(4)?);
                    names.push(String::from_utf8(take(len)?.to_vec()).ok()?);
                }
                Some(Some(names))
            }
            _ => return None,
        };
        take(1).is_none().then_some(Judgement {
            holder,
            has,
            layouts,
            named: None,
        })
    }
}

/// How many plain bytes tell a kind: a GF texture's need the most (a DARC's byte-order mark and
/// header size and a CGFX's or CFNT's file size lie within them).
const TELLS: usize = gftex::TELLS;

/// The tool name of the texture lists' kept verdicts.
const VERDICT_TOOL: &str = "texture";

/// The version of the texture lists' judging code ([`Holder::of_file`], what holds textures,
/// the layouts an archive names) the kept verdicts are made by: bumped with any change to it, so
/// verdicts of the version before are dropped. 2: an NDCF file's head is
/// read as far as its deflate tables take ([`wrap::read_head`]). 3: BCH files hold textures.
/// 4: CTPK packages hold textures. 5: GF textures. 6: archive fonts.
const VERDICT_JUDGE: u32 = 7;

pub(crate) fn io(path: &Path) -> impl Fn(std::io::Error) -> TextureError + '_ {
    move |source| TextureError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
thread_local! {
    /// The bytes this thread's listings have read from files ([`note_read`]), and how often
    /// [`Holder::of_file`] judged a file.
    static READ: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Counts `n` bytes read from a file for the tests' read hook ([`read_so_far`]).
fn note_read(n: usize) {
    #[cfg(test)]
    READ.with(|r| {
        let (bytes, judged) = r.get();
        r.set((bytes + n as u64, judged));
    });
    #[cfg(not(test))]
    let _ = n;
}

/// How many bytes this thread has read from files while listing so far, and how many files
/// [`Holder::of_file`] has judged: the tests' counting hook (counts, not times).
#[cfg(test)]
pub(crate) fn read_so_far() -> (u64, u64) {
    READ.with(std::cell::Cell::get)
}

/// The files of the ExeFS that hold pictures, besides the RomFS.
pub const EXEFS_FILES: [&str; 2] = ["icon.bin", "banner.bin"];

pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, TextureError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(io(path))?;
    note_read(bytes.len());
    if bytes.len() as u64 > MAX_FILE {
        return Err(TextureError::format(
            "texture file",
            format!("{} is larger than 64 MiB", path.display()),
        ));
    }
    Ok(bytes)
}

pub(crate) fn write(target: &Path, bytes: &[u8], force: bool) -> Result<(), TextureError> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io(parent))?;
    }
    citrus_core::output::write_file_atomic(
        target,
        &[],
        citrus_core::output::WriteOptions {
            force,
            private: false,
        },
        |w| w.write_all(bytes),
    )?;
    Ok(())
}

/// Writes `head`, then the bytes of the file `from` past `skip`, to `target` (atomically), the
/// rest streamed: a BCH's tail is never held.
fn write_streamed(
    target: &Path,
    head: &[u8],
    from: &Path,
    skip: u64,
    force: bool,
) -> Result<(), TextureError> {
    let source = std::fs::File::open(from).map_err(io(from))?;
    copy_streamed(target, head, source, skip, force)
}

/// [`write_streamed`] from an open file: `head`, then `source` past `skip`, to `target`
/// (atomically), the rest streamed. Shared with the model project's BCH saves. Given the file
/// itself rather than a borrow, it is closed before the new file takes the target's place, which
/// Windows needs when `source` is the target.
pub fn copy_streamed<S: std::borrow::Borrow<std::fs::File>>(
    target: &Path,
    head: &[u8],
    source: S,
    skip: u64,
    force: bool,
) -> Result<(), TextureError> {
    use std::io::{Seek, SeekFrom};
    let mut file: &std::fs::File = source.borrow();
    file.seek(SeekFrom::Start(skip)).map_err(io(target))?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io(parent))?;
    }
    citrus_core::output::write_file_atomic(
        target,
        &[],
        citrus_core::output::WriteOptions {
            force,
            private: false,
        },
        move |w| {
            w.write_all(head)?;
            let mut file: &std::fs::File = source.borrow();
            std::io::copy(&mut file, w).map(|_| ())
        },
    )?;
    Ok(())
}

/// Whether the open file starts with `bytes`, compared in pieces.
pub fn starts_with(mut f: &std::fs::File, bytes: &[u8]) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    f.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; 1 << 16];
    for chunk in bytes.chunks(buf.len()) {
        let part = &mut buf[..chunk.len()];
        if f.read_exact(part).is_err() || part != chunk {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What followed the extent of the BCH member `raw`, read as `bytes` (its extent) and changed to
/// `out` of the same length: None when there is nothing to put back.
fn bch_tail<'a>(raw: &'a [u8], bytes: &[u8], out: &[u8]) -> Option<&'a [u8]> {
    let extent = citrustool_h3d::stated_extent(raw)? as usize;
    (citrustool_h3d::is_bch(raw)
        && extent == bytes.len()
        && out.len() == extent
        && raw.len() > extent
        && raw[..extent] == *bytes)
        .then(|| &raw[extent..])
}

/// The files below `dir` (project-relative paths), without following links.
pub(crate) fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        if kind.is_dir() {
            walk(&entry.path(), &rel, out);
        } else if kind.is_file() {
            out.push(rel);
        }
    }
}

/// Whether a file of `holder` holds a texture: a CGFX with a texture dictionary that is not
/// empty, an archive with a BCLIM. (Model-only CGFX files and archives of layouts alone are
/// left out.)
fn has_textures(path: &Path, holder: Holder) -> bool {
    match holder {
        Holder::Cgfx => cgfx_has(&head_of(path, 0x40)),
        // enough packed bytes for the first of the unpacked ones
        Holder::PackedCgfx => lz11::decompress_prefix(&packed_head(path, 0x100), 0x40)
            .is_ok_and(|head| cgfx_has(&head)),
        Holder::Icon | Holder::Banner | Holder::Font | Holder::ArchiveFont | Holder::Ptcl => true,
        Holder::Clim | Holder::Flim => read_bounded(path).is_ok_and(|b| layout_image(&b).is_ok()),
        Holder::RawImage => std::fs::metadata(path).is_ok_and(|m| raw_side(m.len()).is_some()),
        // the head said so already
        Holder::PackedIcon
        | Holder::PackedFont
        | Holder::PackedArchiveFont
        | Holder::GfTexture
        | Holder::PackedGfTexture => true,
        // the whole stream has to give the size the head promises
        Holder::PackedRawImage => read_bounded(path).is_ok_and(|b| holds_raw_image(&b)),
        Holder::Pattern => std::fs::metadata(path).is_ok_and(|m| m.len() == pattern::LEN as u64),
        Holder::Darc | Holder::PackedDarc => read_bounded(path)
            .and_then(|bytes| TextureProject::archive(holder, bytes))
            .and_then(|archive| darc_images(&archive))
            .is_ok_and(|images| !images.is_empty()),
        Holder::Bch => bch::has_textures(&head_of(path, bch::HEAD as u64)) == Some(true),
        // enough packed bytes for the unpacked head
        Holder::PackedBch => lz11::decompress_prefix(&packed_head(path, 0x200), bch::HEAD)
            .is_ok_and(|head| bch::has_textures(&head) == Some(true)),
        Holder::Ctpk => ctpk::has_textures(&head_of(path, 0x40)) == Some(true),
        Holder::PackedCtpk => lz11::decompress_prefix(&packed_head(path, 0x100), 0x40)
            .is_ok_and(|head| ctpk::has_textures(&head) == Some(true)),
    }
}

/// Whether `stored` is one whole packed stream of a square RGB565 image (a chain is none: a save
/// would keep its first stream alone).
fn holds_raw_image(stored: &[u8]) -> bool {
    wrap::detect(stored).is_some()
        && lz11::decompress(stored).is_ok_and(|d| raw_side(d.len() as u64).is_some())
}

/// A dictionary count that is not 0 in the first bytes of a CGFX.
fn cgfx_has(head: &[u8]) -> bool {
    cgfx_known(head) == Some(true)
}

/// [`cgfx_has`], or None when `head` is too short for the header and the DATA block's first
/// count: then it tells nothing.
fn cgfx_known(head: &[u8]) -> Option<bool> {
    let data = usize::from(u16::from_le_bytes([*head.get(6)?, *head.get(7)?]));
    let count = head.get(data + 16..data + 20)?;
    Some(
        &head[data..data + 4] == b"DATA"
            && u32::from_le_bytes([count[0], count[1], count[2], count[3]]) > 0,
    )
}

/// [`holds_textures`] for a member shown short from the walk cache (`head` its first plain bytes,
/// `len` of them in all), or None when those bytes cannot settle it.
fn holds_by_head(head: &[u8], len: usize, holder: Holder) -> Option<bool> {
    match holder {
        _ if holder.needs_whole() => None,
        Holder::Cgfx => cgfx_known(head),
        Holder::PackedCgfx => lz11::decompress_prefix(head, 0x40)
            .ok()
            .and_then(|h| cgfx_known(&h)),
        Holder::Bch => bch::has_textures(head),
        Holder::PackedBch => lz11::decompress_prefix(head, bch::HEAD)
            .ok()
            .and_then(|h| bch::has_textures(&h)),
        Holder::Ctpk => ctpk::has_textures(head),
        Holder::PackedCtpk => lz11::decompress_prefix(head, 0x40)
            .ok()
            .and_then(|h| ctpk::has_textures(&h)),
        _ => Some(holds_textures(head, len, holder)),
    }
}

/// [`has_textures`] for a file whose bytes are at hand (a member of a container), `len` long:
/// all of them for an image, an archive or a packed image, else at least its head.
fn holds_textures(bytes: &[u8], len: usize, holder: Holder) -> bool {
    match holder {
        Holder::Cgfx => cgfx_has(bytes),
        Holder::PackedCgfx => lz11::decompress_prefix(bytes, 0x40).is_ok_and(|h| cgfx_has(&h)),
        Holder::Bch => bch::has_textures(bytes) == Some(true),
        Holder::PackedBch => lz11::decompress_prefix(bytes, bch::HEAD)
            .is_ok_and(|h| bch::has_textures(&h) == Some(true)),
        Holder::Ctpk => ctpk::has_textures(bytes) == Some(true),
        Holder::PackedCtpk => {
            lz11::decompress_prefix(bytes, 0x40).is_ok_and(|h| ctpk::has_textures(&h) == Some(true))
        }
        Holder::Clim | Holder::Flim => layout_image(bytes).is_ok(),
        Holder::RawImage => raw_side(len as u64).is_some(),
        Holder::PackedRawImage => holds_raw_image(bytes),
        Holder::Pattern => len == pattern::LEN,
        Holder::Darc | Holder::PackedDarc => TextureProject::archive(holder, bytes.to_vec())
            .and_then(|archive| darc_images(&archive))
            .is_ok_and(|images| !images.is_empty()),
        _ => true,
    }
}

/// What a member of a container (named `name`, its plain bytes `bytes`) is, and its bytes as the
/// tool reads them: a CLIM in a pack without the pack's padding after it.
/// The name a member's last segment gives it for [`Holder::of`]: none for a numbered one (a
/// GARC sub-file, a pack member), which has no name to go by.
fn member_name(inner: &str) -> &str {
    let last = inner.rsplit("::").next().unwrap_or(inner);
    let numbered = last
        .split('.')
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if numbered { "" } else { last }
}

fn member_holder(name: &str, mut bytes: Vec<u8>) -> Option<(Holder, Vec<u8>)> {
    if let Some(end) = clim_end(&bytes) {
        bytes.truncate(end);
    }
    let holder = Holder::of(name, &bytes)?;
    if holder == Holder::Bch {
        bch::trim(&mut bytes);
    }
    Some((holder, bytes))
}

/// The first `len` bytes of a packed file at `path`, its whole bytes when it is BLZ (read from the
/// end: [`wrap::read_head`]).
fn packed_head(path: &Path, len: usize) -> Vec<u8> {
    std::fs::File::open(path)
        .and_then(|mut f| {
            let size = f.metadata()?.len();
            wrap::read_head(
                &mut f,
                len,
                usize::try_from(size).unwrap_or(usize::MAX),
                path.to_str(),
            )
        })
        .inspect(|head| note_read(head.len()))
        .unwrap_or_default()
}

fn head_of(path: &Path, len: u64) -> Vec<u8> {
    use std::io::Read;
    let mut head = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(len).read_to_end(&mut head);
    }
    note_read(head.len());
    head
}

/// The length of a BCLIM's or BFLIM's footer (its CLIM or FLIM header and its imag block).
const CLIM_FOOTER: usize = 0x28;

/// The magic (`CLIM` or `FLIM`) of `tail`, the last bytes of a file of `len`, when it is a
/// layout image's footer that gives the file's size.
/// `tail` may be longer than the footer: its last [`CLIM_FOOTER`] bytes are read.
fn layout_footer(tail: &[u8], len: u64) -> Option<&'static [u8; 4]> {
    let tail = &tail[tail.len().saturating_sub(CLIM_FOOTER)..];
    if tail.len() != CLIM_FOOTER
        || &tail[0x14..0x18] != b"imag"
        || u64::from(u32::from_le_bytes([tail[12], tail[13], tail[14], tail[15]])) != len
    {
        return None;
    }
    [b"CLIM", b"FLIM"]
        .into_iter()
        .find(|m| tail.starts_with(*m))
}

/// What the last bytes `tail` of a member of `len` bytes say of a layout image in it, as
/// [`clim_end`] would find it in all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TailImage {
    /// A CLIM or FLIM that ends at this length (before a pack's zeros).
    Image(Holder, u64),
    /// No layout image.
    No,
    /// Its zeros run on past `tail`: only the whole member tells.
    Unknown,
}

fn tail_image(tail: &[u8], len: u64) -> TailImage {
    let t = tail.len();
    for pad in (0..=0x80usize).step_by(4) {
        if (pad + CLIM_FOOTER) as u64 > len {
            return TailImage::No;
        }
        if !tail[t - pad.min(t)..].iter().all(|&c| c == 0) {
            return TailImage::No;
        }
        if pad + CLIM_FOOTER > t {
            return TailImage::Unknown;
        }
        let end = len - pad as u64;
        match layout_footer(&tail[t - pad - CLIM_FOOTER..t - pad], end) {
            Some(b"CLIM") => return TailImage::Image(Holder::Clim, end),
            Some(_) => return TailImage::Image(Holder::Flim, end),
            None => {}
        }
    }
    TailImage::No
}

/// Whether the layout image whose footer ends at `end` in a member of `len` bytes (`tail` its
/// last bytes) reads: [`layout_image`] needs only the footer and the image's length.
fn layout_tail_ok(tail: &[u8], len: u64, end: u64) -> bool {
    let cut = (len - end) as usize;
    let Some(at) = tail.len().checked_sub(cut + CLIM_FOOTER) else {
        return false;
    };
    let f = &tail[at..at + CLIM_FOOTER];
    let end = end as usize;
    if f.starts_with(b"FLIM") {
        flim::read_footer(f, end).is_ok()
    } else {
        clim::read_footer(f, end).is_ok()
    }
}

/// Where a CLIM or FLIM followed by zero padding (a pack member's) ends: its footer's file size
/// says so.
fn clim_end(b: &[u8]) -> Option<usize> {
    (0..=0x80)
        .step_by(4)
        .take_while(|&pad| {
            pad + CLIM_FOOTER <= b.len() && b[b.len() - pad..].iter().all(|&c| c == 0)
        })
        .map(|pad| b.len() - pad)
        .find(|&end| layout_footer(&b[end - CLIM_FOOTER..end], end as u64).is_some())
}

/// A layout image's facts: a BCLIM's or a BFLIM's, as its footer says.
struct LayoutImage {
    width: usize,
    height: usize,
    format: Format,
    stored_width: usize,
    stored_height: usize,
    swizzle: flim::Swizzle,
}

fn is_flim(b: &[u8]) -> bool {
    b.len() >= CLIM_FOOTER && b[b.len() - CLIM_FOOTER..].starts_with(b"FLIM")
}

fn layout_image(b: &[u8]) -> Result<LayoutImage, TextureError> {
    Ok(if is_flim(b) {
        let f = flim::read(b)?;
        LayoutImage {
            width: f.width,
            height: f.height,
            format: f.format,
            stored_width: f.stored_width,
            stored_height: f.stored_height,
            swizzle: f.swizzle,
        }
    } else {
        let c = clim::read(b)?;
        LayoutImage {
            width: c.width,
            height: c.height,
            format: c.format,
            stored_width: c.stored_width,
            stored_height: c.stored_height,
            swizzle: flim::Swizzle::None,
        }
    })
}

fn layout_decode(b: &[u8]) -> Result<Rgba, TextureError> {
    if is_flim(b) {
        flim::decode(b)
    } else {
        clim::decode(b)
    }
}

fn layout_replace(b: &[u8], image: &Rgba) -> Result<Vec<u8>, TextureError> {
    if is_flim(b) {
        flim::replace(b, image)
    } else {
        clim::replace(b, image)
    }
}

/// Why nothing goes into an archive font.
fn read_only_font(path: &str) -> TextureError {
    TextureError::Unsupported(format!("writing the archive font {path} (BCFNA)"))
}

/// The bytes for the disk of a file of `holder` stored as `original`: packed again with its codec
/// if it was packed.
pub(crate) fn lz_again(
    holder: Holder,
    original: &[u8],
    bytes: Vec<u8>,
) -> Result<Vec<u8>, TextureError> {
    Ok(match holder {
        Holder::PackedDarc
        | Holder::PackedCgfx
        | Holder::PackedIcon
        | Holder::PackedFont
        | Holder::PackedArchiveFont
        | Holder::PackedRawImage
        | Holder::PackedBch
        | Holder::PackedCtpk
        | Holder::PackedGfTexture => lz11::repack(original, bytes)?,
        _ => bytes,
    })
}

/// The textures by name of a CGFX, BCH, CTPK or GF texture file of `holder`, its plain bytes `bytes`.
fn named(holder: Holder, bytes: &[u8]) -> Result<Vec<cgfx::CgfxTexture>, TextureError> {
    if holder.is_bch() {
        bch::textures(bytes)
    } else if holder.is_ctpk() {
        ctpk::textures(bytes)
    } else if holder.is_gf() {
        gftex::textures(bytes)
    } else {
        cgfx::textures(bytes)
    }
}

/// A file's name without its extension.
fn stem_of(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(s, _)| s).to_string()
}

/// The side of a square RGB565 image of this many bytes, in whole tiles.
fn raw_side(len: u64) -> Option<usize> {
    let side = (1..=1024u64)
        .step_by(8)
        .map(|s| s + 7)
        .find(|s| s * s * 2 == len)?;
    usize::try_from(side).ok()
}

fn sheet_name(index: usize) -> String {
    format!("sheet_{index:03}")
}

/// A BCLIM or BFLIM image of a DARC: its path in the archive and where its bytes lie.
struct DarcImage {
    path: String,
    offset: usize,
    size: usize,
}

/// The BCLIM and BFLIM images of a DARC, as the archive crate lists the DARC's members.
fn darc_images(bytes: &[u8]) -> Result<Vec<DarcImage>, TextureError> {
    let len = bytes.len() as u64;
    if container::detect(bytes, len) != Some(Kind::Darc) {
        return Err(TextureError::format("DARC", "no darc header"));
    }
    let list = container::list(Kind::Darc, &mut std::io::Cursor::new(bytes), len)?;
    Ok(list
        .into_iter()
        .filter(|m| {
            let name = m.segment.to_ascii_lowercase();
            // a BFLIM Texture cannot read leaves the archive's other images readable
            name.ends_with(".bclim")
                || (name.ends_with(".bflim")
                    && bytes
                        .get(m.range.start as usize..m.range.end as usize)
                        .is_some_and(|b| flim::read(b).is_ok()))
        })
        .map(|m| DarcImage {
            path: m.segment.clone(),
            offset: m.range.start as usize,
            size: m.len() as usize,
        })
        .collect())
}

/// The DARC `archive` with its file `inner` holding `bytes`, rebuilt as the archive crate
/// rebuilds a DARC: every other byte stays.
fn darc_with(archive: &[u8], inner: &str, bytes: Vec<u8>) -> Result<Vec<u8>, TextureError> {
    let replace = BTreeMap::from([(inner.to_string(), bytes)]);
    let mut out = Vec::new();
    container::rebuild_within(
        Kind::Darc,
        &mut std::io::Cursor::new(archive),
        &replace,
        &mut out,
        MAX_FILE,
    )?;
    Ok(out)
}

fn image_name(inner: &str) -> String {
    let file = inner.rsplit('/').next().unwrap_or(inner);
    file.strip_suffix(".bclim")
        .or_else(|| file.strip_suffix(".bflim"))
        .unwrap_or(file)
        .to_string()
}

impl TextureProject {
    pub fn open(root: &Path) -> Result<TextureProject, TextureError> {
        let not_project = || {
            TextureError::Project(format!(
                "{} is not an unpacked project (no readable citrus.toml)",
                root.display()
            ))
        };
        let text = citrus_core::output::read_manifest(root).ok_or_else(not_project)?;
        let manifest: Manifest = toml::from_str(&text).map_err(|_| not_project())?;
        Ok(TextureProject {
            root: root.to_path_buf(),
            folders: manifest.content.into_iter().map(|c| c.folder).collect(),
            judged: Default::default(),
            verdicts: Default::default(),
        })
    }

    /// [`Holder::of_file`] of the loose file at the project path `rel` (at `full`), judged once
    /// while it stays as it is ([`Self::judged`]).
    pub(crate) fn holder_of(&self, rel: &str, full: &Path) -> Option<Holder> {
        self.judgement(rel, full).holder
    }

    /// What the lists found so far of the loose file at `rel`: from this project's memo, else
    /// from a kept verdict, else its holder judged anew.
    fn judgement(&self, rel: &str, full: &Path) -> Judgement {
        let key = std::fs::metadata(full)
            .ok()
            .map(|m| (m.len(), m.modified().ok(), Stamp::current(full)));
        let lock = || self.judged.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = key
            && let Some((_, _, j)) = lock().get(rel).filter(|(at, ..)| *at == key)
        {
            return j.clone();
        }
        let stamp = key.and_then(|_| Stamp::of(full));
        let kept = stamp.and_then(|stamp| {
            let mut verdicts = self.verdicts.lock().unwrap_or_else(|e| e.into_inner());
            let verdicts = verdicts
                .get_or_insert_with(|| Verdicts::open(&self.root, VERDICT_TOOL, VERDICT_JUDGE));
            verdicts.get(rel, &stamp).and_then(Judgement::decode)
        });
        let j = kept.unwrap_or_else(|| {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            let j = Judgement {
                holder: Holder::of_file(name, full),
                ..Judgement::default()
            };
            self.keep(rel, full, stamp, &j);
            j
        });
        if let Some(key) = key {
            lock().insert(rel.to_string(), (key, stamp, j.clone()));
        }
        j
    }

    /// Adds to what is known of the loose file at `rel` (judged before by [`Self::judgement`]).
    fn learn(&self, rel: &str, full: &Path, change: impl FnOnce(&mut Judgement)) {
        let mut memo = self.judged.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, stamp, j)) = memo.get_mut(rel) else {
            return;
        };
        change(j);
        let (stamp, j) = (*stamp, j.clone());
        drop(memo);
        self.keep(rel, full, stamp, &j);
    }

    /// Keeps `j` as the verdict of the file at `rel`, judged in the state `stamp`, while it is
    /// still in that state.
    fn keep(&self, rel: &str, full: &Path, stamp: Option<Stamp>, j: &Judgement) {
        let Some(stamp) = stamp.filter(|s| Stamp::of(full).as_ref() == Some(s)) else {
            return;
        };
        let mut verdicts = self.verdicts.lock().unwrap_or_else(|e| e.into_inner());
        verdicts
            .get_or_insert_with(|| Verdicts::open(&self.root, VERDICT_TOOL, VERDICT_JUDGE))
            .put(rel, stamp, j.encode());
    }

    /// Writes the verdicts after a whole listing; `prune` drops those of files no listing asked
    /// about (for a listing that asks about every file a verdict is kept for: the texture list,
    /// not the layout list, which leaves out the ExeFS).
    pub(crate) fn save_verdicts(&self, prune: bool) {
        if let Some(v) = self
            .verdicts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            if prune {
                v.save_listing();
            } else {
                v.save();
            }
        }
    }

    /// Whether the loose file at `rel` (whose holder by its head is `holder`) holds textures,
    /// from what is known of it; else found, from `bytes` (its whole bytes) when given. An
    /// archive's unpacked bytes tell the layouts it names too, kept for the layout list.
    ///
    /// `bytes` must be read after the file's judgement ([`Self::judgement`]) took its stamp:
    /// [`Self::keep`] checks only that the stamp still holds after judging, so bytes read before
    /// it (of a state the stamp never saw) would be kept as a verdict for the later state.
    fn has_judged(&self, rel: &str, full: &Path, holder: Holder, bytes: Option<&[u8]>) -> bool {
        let known = self.judgement(rel, full);
        if let Some(has) = known.has {
            return has;
        }
        let mut named = None;
        let has = match holder {
            Holder::Darc | Holder::PackedDarc => {
                let read;
                let bytes = match bytes {
                    Some(b) => Some(b),
                    None => {
                        read = read_bounded(full).ok();
                        read.as_deref()
                    }
                };
                let archive = bytes.and_then(|b| TextureProject::archive(holder, b.to_vec()).ok());
                if known.layouts.is_none()
                    && let Some(archive) = &archive
                {
                    named = (crate::darc::files(archive).ok())
                        .map(|files| crate::layout_project::darc_layouts(archive, &files));
                }
                archive
                    .and_then(|a| darc_images(&a).ok())
                    .is_some_and(|images| !images.is_empty())
            }
            _ => match bytes {
                Some(b) => holds_textures(b, b.len(), holder),
                None => has_textures(full, holder),
            },
        };
        self.learn(rel, full, |j| {
            j.has = Some(has);
            j.named = named;
        });
        has
    }

    /// The layouts of the loose archive at `rel` (not a CGFX by its head), as
    /// [`Self::layouts`] gives them: from what is known of it, else from the layouts its
    /// unpacked bytes named to the texture list once the whole file is judged as an open judges
    /// it, else read anew.
    pub(crate) fn layouts_judged(&self, rel: &str, full: &Path) -> Option<Vec<String>> {
        let known = self.judgement(rel, full);
        if let Some(layouts) = known.layouts {
            return layouts;
        }
        let shared = known.holder.zip(known.named).and_then(|(holder, named)| {
            // as [`Self::read`] judges it, without unpacking it again
            self.holder(rel).ok()?;
            let bytes = read_bounded(&self.inside(full, rel).ok()?).ok()?;
            let name = rel.rsplit('/').next().unwrap_or(rel);
            (Holder::of(name, &bytes) == Some(holder) && !holder.by_name()).then_some(named)
        });
        let layouts = shared.or_else(|| self.layouts(rel).ok());
        self.learn(rel, full, |j| j.layouts = Some(layouts.clone()));
        layouts
    }

    /// The project's texture files, by path.
    pub fn files(&self) -> Vec<TextureFile> {
        self.listed(true, &Cancel::default())
    }

    /// [`Self::files`], unless `cancel` stops it first.
    pub fn files_until(&self, cancel: &Cancel) -> Result<Vec<TextureFile>, TextureError> {
        let files = self.listed(true, cancel);
        if cancel.is_cancelled() {
            return Err(TextureError::Cancelled);
        }
        Ok(files)
    }

    /// The project's own texture files, without those inside containers: what a front end lists
    /// when its file tree tells it the members (by their kinds) already.
    pub fn loose_files(&self) -> Vec<TextureFile> {
        self.listed(false, &Cancel::default())
    }

    /// [`Self::files`], inside containers too when `inside` says so. Each file is read once.
    /// Cut short once `cancel` says so.
    fn listed(&self, inside: bool, cancel: &Cancel) -> Vec<TextureFile> {
        let mut out = Vec::new();
        let kept = members::kept_files(&self.root);
        for folder in &self.folders {
            let mut paths = Vec::new();
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut paths,
            );
            for file in EXEFS_FILES {
                paths.push(format!("{folder}/exefs/{file}"));
            }
            for path in paths {
                if cancel.is_cancelled() {
                    // what was judged so far stays known, and nothing not yet seen is forgotten
                    self.save_verdicts(false);
                    return out;
                }
                let full = self.root.join(&path);
                let known = self.judgement(&path, &full);
                let holder = known.holder;
                let walks = inside && members::may_walk(&full);
                // a DARC is read whole for its images: its members are walked from those bytes
                // (none read when what it holds is known: a readable one is one of at most
                // 64 MiB), after its judgement took its stamp ([`Self::has_judged`])
                let darc = matches!(holder, Some(Holder::Darc | Holder::PackedDarc));
                let bytes = (darc && walks && known.has.is_none())
                    .then(|| read_bounded(&full).ok())
                    .flatten();
                let whole = bytes.is_some()
                    || (darc
                        && walks
                        && known.has.is_some()
                        && std::fs::metadata(&full).is_ok_and(|m| m.len() <= MAX_FILE));
                if let Some(holder) =
                    holder.filter(|&h| self.has_judged(&path, &full, h, bytes.as_deref()))
                {
                    out.push(TextureFile {
                        changed: self.changed_given(&path, kept.as_ref()),
                        path: path.clone(),
                        holder,
                    });
                }
                if walks {
                    self.files_inside(&path, whole, cancel, &mut out);
                }
            }
        }
        self.save_verdicts(true);
        out
    }

    /// The texture files inside the project's GARCs that `enters` takes (given a GARC's path and
    /// whether it changed), by address, and how many GARCs it left out. [`Self::files`] leaves
    /// all of them out: a front end's file tree tells their members.
    pub(crate) fn garc_files(
        &self,
        enters: &dyn Fn(&str, &dyn Fn() -> bool) -> bool,
        cancel: &Cancel,
    ) -> Result<(Vec<TextureFile>, usize), TextureError> {
        let (mut out, mut left) = (Vec::new(), 0);
        let kept = members::kept_files(&self.root);
        for folder in &self.folders {
            let mut paths = Vec::new();
            let romfs = format!("{folder}/romfs");
            walk(&self.root.join(&romfs), &romfs, &mut paths);
            for path in paths {
                if !head_of(&self.root.join(&path), 4).starts_with(b"CRAG") {
                    continue;
                }
                if enters(&path, &|| self.changed_given(&path, kept.as_ref())) {
                    self.files_inside(&path, false, cancel, &mut out);
                } else {
                    left += 1;
                }
                if cancel.is_cancelled() {
                    return Err(TextureError::Cancelled);
                }
            }
        }
        Ok((out, left))
    }

    /// The texture files inside the container `path` (a DARC read whole when `darc`), at any
    /// depth, by address: tables and heads read, a member whole only when its kind needs it. A
    /// DARC's own images are its entries and a DARC inside is one file: neither is gone into.
    /// Whether a member changed is asked once for the container. Nothing more is read once
    /// `cancel` says so.
    fn files_inside(&self, path: &str, darc: bool, cancel: &Cancel, out: &mut Vec<TextureFile>) {
        let mut found = Vec::new();
        let mut visit = |m: &members::Seen| {
            let inner = &m.address[path.len() + 2..];
            let name = member_name(inner);
            let holder = Holder::by_content(name, m.head, m.len, || m.tail.to_vec());
            // a layout image by its footer, also one before a pack's zeros, as the whole member
            // would show it
            let image = match holder {
                None | Some(Holder::Clim | Holder::Flim) if !m.whole => tail_image(m.tail, m.len),
                _ => TailImage::No,
            };
            let (holder, end) = match image {
                TailImage::Image(h, end) => (Some(h), end),
                _ => (holder, m.len),
            };
            // a BLZ stream by its end: it matters for a holder, for a name that says packed (a
            // packed image is told by its name and its whole stream), or when the raw prefix is
            // too short for the unpacked bytes a kind is told by (with a longer one they are the
            // head's, which shows no holder)
            let blz_end = (m.head.len() as u64) < m.len
                && blz::footer(m.tail, m.len).is_some_and(|f| {
                    holder.is_some() || f.prefix < TELLS || lz11::packed_name(name)
                });
            // plain bytes that start as a packed stream where the short head cannot show it (CX
            // LH's trees past the head): the whole member may unpack to a kind
            let lh_short = m.probes && wrap::head(m.head, m.len as usize, TELLS).is_none();
            // what a head and tail cannot settle: an archive's images, a packed image unpacked,
            // zeros that may follow a CLIM, a BLZ stream
            let unsure = match holder {
                None => image == TailImage::Unknown || blz_end,
                Some(h) => h.needs_whole(),
            };
            let by_view = |h: Holder| match h {
                Holder::Clim | Holder::Flim => Some(layout_tail_ok(m.tail, m.len, end)),
                _ => holds_by_head(m.head, m.len as usize, h),
            };
            // shown from the walk cache, cut short: one whose head and tail cannot settle it (or
            // whose bytes are packed again: a packed kind, whose whole stream must check out,
            // BLZ by its end, a packed start the head cannot show) is shown as without the cache, and
            // judged as then. A start that only looks like a codec's type byte (an image's
            // pixels) is judged as shown: the whole member would show the same head

            if m.short
                && !m.whole
                && (unsure
                    || holder.is_some_and(Holder::is_packed)
                    || blz_end
                    || lh_short
                    || holder.is_some_and(|h| by_view(h).is_none()))
            {
                return members::Step::More;
            }
            if unsure && !m.whole {
                return members::Step::Whole;
            }
            let holder = if m.whole {
                member_holder(name, m.head.to_vec())
                    .map(|(h, b)| (h, holds_textures(&b, b.len(), h)))
            } else {
                holder.map(|h| (h, by_view(h) == Some(true)))
            };
            if let Some((h, true)) = holder {
                found.push((m.address.to_string(), h, !inner.contains("::")));
            }
            match holder {
                Some((Holder::Darc | Holder::PackedDarc, _)) => members::Step::Skip,
                _ => members::Step::Enter,
            }
        };
        // through the walk cache, a DARC read whole for its images too: its packed members are
        // then unpacked once, not on every scan
        let hooks = &mut members::Hooks {
            admit: &mut |_, _| !cancel.is_cancelled(),
            listed: &mut |_, _, _, _| {},
            whole: false,
        };
        let walked = members::walk_admitted(&self.root, path, true, hooks, &mut visit);
        if walked.is_err() || cancel.is_cancelled() {
            return;
        }
        found.retain(|(_, h, direct)| {
            !(darc && *direct && matches!(h, Holder::Clim | Holder::Flim))
        });
        if found.is_empty() {
            return;
        }
        let changed = members::changed_addresses_until(&self.root, path, &|| cancel.is_cancelled())
            .ok()
            .flatten()
            .unwrap_or_default();
        out.extend(found.into_iter().map(|(at, holder, _)| TextureFile {
            changed: changed.contains(&at),
            path: at,
            holder,
        }));
    }

    /// [`Self::changed`] of a loose file of a listing, given every path an original is kept
    /// for ([`members::kept_files`], looked up once a listing): a file without one is
    /// unchanged, nothing more is read for it.
    pub(crate) fn changed_given(
        &self,
        path: &str,
        kept: Option<&std::collections::HashSet<String>>,
    ) -> bool {
        if kept.is_some_and(|k| !k.contains(path)) && !members::is_member(&self.root, path) {
            return false;
        }
        self.changed(path)
    }

    /// Whether the file at `path` was changed since unpacking (its original is kept).
    pub fn changed(&self, path: &str) -> bool {
        if members::is_member(&self.root, path) {
            return self.garc_paths(path).is_ok()
                && members::changed(&self.root, path).unwrap_or(false);
        }
        // an archive changed through its members, compared in pieces
        if members::archive_changed(&self.root, path).unwrap_or(false) {
            return true;
        }
        // this tool's own original, else the one another tool keeps
        let own = self.root.join(ORIGINALS).join(path);
        let backup = if own.is_file() {
            Some(own)
        } else {
            members::tool_original(&self.root, path).ok().flatten()
        };
        backup.is_some_and(|b| std::fs::read(&b).ok() != std::fs::read(self.root.join(path)).ok())
    }

    /// How the file at `path` holds its textures, if it is one of the project's texture files.
    pub fn holder(&self, path: &str) -> Result<Holder, TextureError> {
        if members::is_member(&self.root, path) {
            return Ok(self.read_member(path)?.0);
        }
        let full = self.checked_path(path)?;
        self.holder_of(path, &full)
            .ok_or_else(|| TextureError::NotTexture(path.to_string()))
    }

    /// Refuses a file whose textures are only read.
    pub fn writable(&self, path: &str) -> Result<(), TextureError> {
        match self.holder(path)? {
            h if h.is_archive_font() => Err(read_only_font(path)),
            _ => Ok(()),
        }
    }

    /// The file at `path`, if the path is one of the RomFS and stays in the project.
    pub(crate) fn checked_path(&self, path: &str) -> Result<PathBuf, TextureError> {
        let refuse = || TextureError::NotTexture(path.to_string());
        if path.contains('\\')
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
            || !self.folders.iter().any(|f| {
                path.strip_prefix(f.as_str()).is_some_and(|r| {
                    r.starts_with("/romfs/")
                        || r.strip_prefix("/exefs/")
                            .is_some_and(|name| EXEFS_FILES.contains(&name))
                })
            })
        {
            return Err(refuse());
        }
        self.inside(&self.root.join(path), path)
    }

    /// `full`, refused unless it stays inside the project: no link on the way out of it.
    pub(crate) fn inside(&self, full: &Path, path: &str) -> Result<PathBuf, TextureError> {
        let refuse = || TextureError::NotTexture(path.to_string());
        if std::fs::symlink_metadata(full).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse());
        }
        let root = std::fs::canonicalize(&self.root).map_err(|_| refuse())?;
        let existing = full.ancestors().find(|a| a.exists()).ok_or_else(refuse)?;
        let real = std::fs::canonicalize(existing).map_err(|_| refuse())?;
        if real.starts_with(&root) {
            Ok(full.to_path_buf())
        } else {
            Err(refuse())
        }
    }

    pub(crate) fn read(&self, path: &str) -> Result<(Holder, Vec<u8>), TextureError> {
        if members::is_member(&self.root, path) {
            return self.read_member(path);
        }
        self.holder(path)?;
        let full = self.inside(&self.root.join(path), path)?;
        // a plain BCH by its extent: its tail is neither read nor held
        let bytes = match bch::read_plain(&full, MAX_FILE).map_err(io(&full))? {
            bch::Plain::Bch(bytes, read) => {
                note_read(read as usize);
                bytes
            }
            bch::Plain::TooLarge(_) => {
                return Err(TextureError::format(
                    "texture file",
                    format!("the BCH of {} is larger than 64 MiB", full.display()),
                ));
            }
            bch::Plain::Other => read_bounded(&full)?,
        };
        // judged again on all of it: a packed file must be one whole stream
        let name = path.rsplit('/').next().unwrap_or(path);
        let holder =
            Holder::of(name, &bytes).ok_or_else(|| TextureError::NotTexture(path.to_string()))?;
        Ok((holder, bytes))
    }

    /// Checks the top file of the member at `path` and where its original is kept as plain paths.
    pub(crate) fn garc_paths(&self, path: &str) -> Result<(), TextureError> {
        let file = path.split_once("::").map_or(path, |(f, _)| f);
        self.checked_path(file)?;
        self.inside(&self.root.join(members::ORIGINALS).join(file), path)?;
        Ok(())
    }

    /// A member's holder and plain bytes, at any depth of any container: its content (and, for
    /// the formats without a magic, its name) tells what it is; a CLIM in a pack comes without
    /// the pack's padding after it.
    fn read_member(&self, path: &str) -> Result<(Holder, Vec<u8>), TextureError> {
        self.garc_paths(path)?;
        let name = member_name(path);
        member_holder(name, members::read(&self.root, path)?)
            .ok_or_else(|| TextureError::NotTexture(path.to_string()))
    }

    /// The DARC bytes of a file (unpacked when it is LZ11-packed).
    pub(crate) fn archive(holder: Holder, bytes: Vec<u8>) -> Result<Vec<u8>, TextureError> {
        match holder {
            Holder::PackedDarc
            | Holder::PackedCgfx
            | Holder::PackedIcon
            | Holder::PackedFont
            | Holder::PackedArchiveFont
            | Holder::PackedRawImage
            | Holder::PackedBch
            | Holder::PackedCtpk
            | Holder::PackedGfTexture => {
                let mut out = lz11::decompress(&bytes)?;
                if holder == Holder::PackedBch {
                    bch::trim(&mut out);
                }
                Ok(out)
            }
            _ => Ok(bytes),
        }
    }

    /// A packed icon or image as what it holds.
    fn unpacked(holder: Holder, bytes: Vec<u8>) -> Result<(Holder, Vec<u8>), TextureError> {
        Ok(match holder {
            Holder::PackedIcon => (Holder::Icon, lz11::decompress(&bytes)?),
            Holder::PackedFont => (Holder::Font, lz11::decompress(&bytes)?),
            Holder::ArchiveFont => (Holder::Font, bcfnt::plain(&bytes)?),
            Holder::PackedArchiveFont => (Holder::Font, bcfnt::plain(&lz11::decompress(&bytes)?)?),
            Holder::PackedRawImage => (Holder::RawImage, lz11::decompress(&bytes)?),
            _ => (holder, bytes),
        })
    }

    /// The textures of the BCH at `path` that do not read, by name with why; none for other
    /// files.
    pub fn unread(&self, path: &str) -> Result<Vec<(String, String)>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        if !holder.is_bch() {
            return Ok(Vec::new());
        }
        Ok(bch::read(&Self::archive(holder, bytes)?)?.failed)
    }

    /// The textures of the file at `path`.
    pub fn entries(&self, path: &str) -> Result<Vec<TextureEntry>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        let (holder, bytes) = Self::unpacked(holder, bytes)?;
        match holder {
            Holder::Icon => {
                return Ok(smdh::read_icons(&bytes)?
                    .into_iter()
                    .map(|(name, image)| TextureEntry {
                        index: 0,
                        file: path.to_string(),
                        inner: Some(name.to_string()),
                        name: name.to_string(),
                        width: image.width,
                        height: image.height,
                        format: Format::Rgb565,
                        levels: 1,
                    })
                    .collect());
            }
            Holder::Pattern => {
                return Ok(vec![TextureEntry {
                    index: 0,
                    file: path.to_string(),
                    inner: None,
                    name: stem_of(path),
                    width: 32,
                    height: 128,
                    format: Format::L4,
                    levels: 1,
                }]);
            }
            Holder::Clim | Holder::Flim => {
                let c = layout_image(&bytes)?;
                return Ok(vec![TextureEntry {
                    index: 0,
                    file: path.to_string(),
                    inner: None,
                    name: stem_of(path),
                    width: c.width,
                    height: c.height,
                    format: c.format,
                    levels: 1,
                }]);
            }
            Holder::RawImage => {
                let side = raw_side(bytes.len() as u64).ok_or_else(|| {
                    TextureError::format("image", "not the size of a square image")
                })?;
                return Ok(vec![TextureEntry {
                    index: 0,
                    file: path.to_string(),
                    inner: None,
                    name: stem_of(path),
                    width: side,
                    height: side,
                    format: Format::Rgb565,
                    levels: 1,
                }]);
            }
            Holder::Ptcl => {
                return Ok(ptcl::images(&bytes)?
                    .into_iter()
                    .map(|(name, i)| TextureEntry {
                        index: 0,
                        file: path.to_string(),
                        inner: Some(name.clone()),
                        name,
                        width: i.width,
                        height: i.height,
                        format: i.format,
                        levels: 1,
                    })
                    .collect());
            }
            Holder::Font => {
                let s = bcfnt::sheets(&bytes)?;
                return Ok((0..s.count)
                    .map(|i| {
                        let name = sheet_name(i);
                        TextureEntry {
                            index: 0,
                            file: path.to_string(),
                            inner: Some(name.clone()),
                            name,
                            width: s.width,
                            height: s.height,
                            format: s.format,
                            levels: 1,
                        }
                    })
                    .collect());
            }
            Holder::Banner => {
                let mut out = Vec::new();
                for part in cbmd::read(&bytes)?.parts {
                    let unpacked = lz11::decompress(&part.bytes)?;
                    for (index, t) in cgfx::textures(&unpacked)?.into_iter().enumerate() {
                        let name = format!("{}/{}", part.label(), t.name);
                        out.push(TextureEntry {
                            index,
                            file: path.to_string(),
                            inner: Some(name.clone()),
                            name,
                            width: t.width,
                            height: t.height,
                            format: t.format,
                            levels: t.levels,
                        });
                    }
                }
                return Ok(out);
            }
            _ => {}
        }
        let bytes = Self::archive(holder, bytes)?;
        if holder.by_name() {
            return Ok(named(holder, &bytes)?
                .into_iter()
                .enumerate()
                .map(|(index, t)| TextureEntry {
                    file: path.to_string(),
                    inner: None,
                    name: t.name,
                    index,
                    width: t.width,
                    height: t.height,
                    format: t.format,
                    levels: t.levels,
                })
                .collect());
        }
        let archive = bytes;
        darc_images(&archive)?
            .into_iter()
            .map(|f| {
                let c = layout_image(&archive[f.offset..f.offset + f.size])?;
                Ok(TextureEntry {
                    index: 0,
                    file: path.to_string(),
                    name: image_name(&f.path),
                    inner: Some(f.path),
                    width: c.width,
                    height: c.height,
                    format: c.format,
                    levels: 1,
                })
            })
            .collect()
    }

    /// The images of the file at `path`, level 0, in [`TextureProject::entries`]' order.
    pub fn images(&self, path: &str) -> Result<Vec<(TextureEntry, Rgba)>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        let (holder, bytes) = Self::unpacked(holder, bytes)?;
        let entries = self.entries(path)?;
        match holder {
            Holder::Icon => {
                return Ok(entries
                    .into_iter()
                    .zip(smdh::read_icons(&bytes)?)
                    .map(|(e, (_, image))| (e, image))
                    .collect());
            }
            Holder::Pattern => {
                let image = pattern::decode(&bytes, &self.picker(path)?)?;
                return Ok(entries.into_iter().map(|e| (e, image.clone())).collect());
            }
            Holder::Clim | Holder::Flim => {
                let image = layout_decode(&bytes)?;
                return Ok(entries.into_iter().map(|e| (e, image.clone())).collect());
            }
            Holder::RawImage => {
                return entries
                    .into_iter()
                    .map(|e| {
                        let image = pica::decode(e.format, &bytes, e.width, e.height)?;
                        Ok((e, image))
                    })
                    .collect();
            }
            Holder::Ptcl => {
                return ptcl::images(&bytes)?
                    .into_iter()
                    .zip(entries)
                    .map(|((_, i), e)| Ok((e, ptcl::picture(&bytes, &i)?)))
                    .collect();
            }
            Holder::Font => {
                return entries
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| Ok((e, bcfnt::sheet_image(&bytes, i)?)))
                    .collect();
            }
            Holder::Banner => {
                let mut images = Vec::new();
                for part in cbmd::read(&bytes)?.parts {
                    let unpacked = lz11::decompress(&part.bytes)?;
                    for t in cgfx::textures(&unpacked)? {
                        images.push(pica::decode(
                            t.format,
                            &unpacked[t.offset..t.offset + t.size],
                            t.width,
                            t.height,
                        )?);
                    }
                }
                return Ok(entries.into_iter().zip(images).collect());
            }
            _ => {}
        }
        let bytes = Self::archive(holder, bytes)?;
        if holder.by_name() {
            let textures = named(holder, &bytes)?;
            return entries
                .into_iter()
                .zip(textures)
                .map(|(e, t)| {
                    let image = pica::decode(
                        t.format,
                        &bytes[t.offset..t.offset + t.size],
                        t.width,
                        t.height,
                    )?;
                    Ok((e, image))
                })
                .collect();
        }
        let archive = bytes;
        let files = darc_images(&archive)?;
        entries
            .into_iter()
            .zip(files)
            .map(|(e, f)| Ok((e, layout_decode(&archive[f.offset..f.offset + f.size])?)))
            .collect()
    }

    /// The file at `path` as stored: its (unpacked) bytes and where each image's pixels lie.
    pub fn stored(&self, path: &str) -> Result<StoredFile, TextureError> {
        let (holder, bytes) = self.read(path)?;
        let packed = matches!(
            holder,
            Holder::PackedDarc
                | Holder::PackedCgfx
                | Holder::PackedIcon
                | Holder::PackedFont
                | Holder::ArchiveFont
                | Holder::PackedArchiveFont
                | Holder::PackedRawImage
                | Holder::PackedBch
                | Holder::PackedCtpk
                | Holder::PackedGfTexture
        );
        let (holder, bytes) = Self::unpacked(holder, bytes)?;
        let bytes = Self::archive(holder, bytes)?;
        let count = self.entries(path)?.len();
        let images = match holder {
            Holder::Clim | Holder::Flim => {
                let c = layout_image(&bytes)?;
                vec![Some(StoredImage {
                    offset: 0,
                    width: c.stored_width,
                    height: c.stored_height,
                    swizzle: c.swizzle,
                })]
            }
            Holder::RawImage => {
                let side = raw_side(bytes.len() as u64).unwrap_or(0);
                vec![Some(StoredImage {
                    offset: 0,
                    width: side,
                    height: side,
                    swizzle: flim::Swizzle::None,
                })]
            }
            _ if holder.by_name() => named(holder, &bytes)?
                .into_iter()
                .map(|t| {
                    Some(StoredImage {
                        offset: t.offset,
                        width: t.width,
                        height: t.height,
                        swizzle: flim::Swizzle::None,
                    })
                })
                .collect(),
            Holder::Darc | Holder::PackedDarc => darc_images(&bytes)?
                .into_iter()
                .map(|f| {
                    let c = layout_image(&bytes[f.offset..f.offset + f.size]).ok()?;
                    Some(StoredImage {
                        offset: f.offset,
                        width: c.stored_width,
                        height: c.stored_height,
                        swizzle: c.swizzle,
                    })
                })
                .collect(),
            _ => vec![None; count],
        };
        Ok(StoredFile {
            bytes,
            packed,
            images,
        })
    }

    /// Every mip level of the CGFX texture `name` in the file at `path`, largest first (a BCLIM
    /// has one).
    pub fn levels(&self, path: &str, name: &str) -> Result<Vec<Rgba>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        let bytes = Self::archive(holder, bytes)?;
        if !holder.by_name() {
            // pictures of one level; a banner's are read by the name with their part
            let (_, image) = self
                .images(path)?
                .into_iter()
                .find(|(e, _)| e.name == name)
                .ok_or_else(|| TextureError::NotTexture(format!("{path}: {name}")))?;
            return Ok(vec![image]);
        }
        let t = named(holder, &bytes)?
            .into_iter()
            .find(|t| t.name == name)
            .ok_or_else(|| TextureError::NotTexture(format!("{path}: {name}")))?;
        // a BCH counts its levels by halving alone, levels under a whole tile included
        if holder.is_bch() {
            return bch::decode_levels(&bytes, &t, t.offset);
        }
        let mut at = t.offset;
        (0..t.levels)
            .map(|level| {
                let (w, h) = pica::level_size(t.width, t.height, level);
                let size = w * h * t.format.bits() / 8;
                let image = pica::decode(t.format, &bytes[at..(at + size).min(bytes.len())], w, h)?;
                at += size;
                Ok(image)
            })
            .collect()
    }

    /// Replaces textures of the file at `path` with images of their size, keeping the file as
    /// unpacked before its first change. Every other byte of the file stays.
    pub fn replace(
        &self,
        path: &str,
        changes: &[(TextureEntry, Rgba)],
    ) -> Result<(), TextureError> {
        self.replace_with(path, changes, &vec![None; changes.len()])
    }

    /// [`TextureProject::replace`] for faces of cube textures too: a face (0–5, register order
    /// +X … −Z, [`bch::FACES`]) or None for a whole texture. Faces are a BCH's alone.
    pub fn replace_faces(&self, path: &str, changes: &[FaceChange]) -> Result<(), TextureError> {
        let (plain, faces): (Vec<_>, Vec<_>) = changes
            .iter()
            .map(|(e, f, i)| ((e.clone(), i.clone()), *f))
            .unzip();
        self.replace_with(path, &plain, &faces)
    }

    /// [`TextureProject::replace_faces`] for the first of `files`, several inside one top file,
    /// which is written once: as many as are held in memory at a time. Says how many those are;
    /// `cancel` stops it before anything is written.
    pub(crate) fn replace_in(
        &self,
        files: &[(String, Vec<FaceChange>)],
        cancel: &Cancel,
    ) -> Result<usize, TextureError> {
        let mut writes = BTreeMap::new();
        let (mut done, mut held) = (0, 0);
        for (path, changes) in files {
            if cancel.is_cancelled() {
                return Err(TextureError::Cancelled);
            }
            if held >= MAX_FILE {
                break;
            }
            done += 1;
            let (plain, faces): (Vec<_>, Vec<_>) = changes
                .iter()
                .map(|(e, f, i)| ((e.clone(), i.clone()), *f))
                .unzip();
            let (bytes, out) = self.replaced(path, &plain, &faces)?;
            if out != bytes {
                let new = self.member_bytes(path, &bytes, &out)?;
                held += new.len() as u64;
                writes.insert(path.clone(), new);
            }
        }
        let on = |_, _| !cancel.is_cancelled();
        match members::write_all(&self.root, &writes, members::Keep::Original, &on) {
            Err(citrustool_archive::ArchiveError::Cancelled) => Err(TextureError::Cancelled),
            // refused together (a big container inside another holds them all at once), before
            // anything was written: each alone
            Err(_) if done > 1 => {
                for (k, (path, changes)) in files[..done].iter().enumerate() {
                    if cancel.is_cancelled() && k > 0 {
                        return Ok(k);
                    }
                    match self.replace_faces(path, changes) {
                        Err(e) if k == 0 => return Err(e),
                        // the next call begins with it, and says why
                        Err(_) => return Ok(k),
                        Ok(()) => {}
                    }
                }
                Ok(done)
            }
            other => Ok(other.map(|_| done)?),
        }
    }

    /// The level 0 of each face of the cube texture `index` of the BCH at `path`, in register
    /// order; None when it is no cube (or the file no BCH).
    pub fn cube_faces(&self, path: &str, index: usize) -> Result<Option<Vec<Rgba>>, TextureError> {
        let mut all = self.all_cube_faces(path)?;
        if !all.is_empty() && index >= all.len() {
            return Err(TextureError::NotTexture(format!("{path}: {index}")));
        }
        Ok(all.get_mut(index).and_then(Option::take))
    }

    /// The faces of every cube texture of `path` from one read, by texture index (None for a
    /// plain texture); empty for a file that is no BCH.
    pub fn all_cube_faces(&self, path: &str) -> Result<Vec<Option<Vec<Rgba>>>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        if !holder.is_bch() {
            return Ok(Vec::new());
        }
        let bytes = Self::archive(holder, bytes)?;
        named(holder, &bytes)?
            .iter()
            .map(|t| {
                let Some(faces) = bch::faces(&bytes, t)? else {
                    return Ok(None);
                };
                let size = t.width * t.height * t.format.bits() / 8;
                faces
                    .iter()
                    .map(|&at| {
                        let data = bytes.get(at..at + size).ok_or_else(|| {
                            TextureError::format(
                                "BCH",
                                format!("a face of {} runs past the file", t.name),
                            )
                        })?;
                        pica::decode(t.format, data, t.width, t.height)
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some)
            })
            .collect()
    }

    fn replace_with(
        &self,
        path: &str,
        changes: &[(TextureEntry, Rgba)],
        faces: &[Option<usize>],
    ) -> Result<(), TextureError> {
        let (bytes, out) = self.replaced(path, changes, faces)?;
        self.store(path, &bytes, &out).map(|_| ())
    }

    /// The file at `path` as it was read, and with `changes` in it.
    fn replaced(
        &self,
        path: &str,
        changes: &[(TextureEntry, Rgba)],
        faces: &[Option<usize>],
    ) -> Result<(Vec<u8>, Vec<u8>), TextureError> {
        let (holder, bytes) = self.read(path)?;
        if holder.is_archive_font() {
            return Err(read_only_font(path));
        }
        if !holder.is_bch() && faces.iter().any(Option::is_some) {
            return Err(TextureError::NotTexture(format!(
                "{path}: faces are a BCH cube texture's"
            )));
        }
        for (entry, image) in changes {
            if entry.file != path {
                return Err(TextureError::NotTexture(entry.file.clone()));
            }
            if (image.width, image.height) != (entry.width, entry.height) {
                return Err(TextureError::format(
                    "image",
                    format!(
                        "{} is {}×{}, the texture {}×{}",
                        entry.name, image.width, image.height, entry.width, entry.height
                    ),
                ));
            }
        }
        let packed = holder;
        let (holder, plain) = Self::unpacked(holder, bytes.clone())?;
        let out = match holder {
            // unpacked above
            Holder::PackedIcon
            | Holder::PackedFont
            | Holder::ArchiveFont
            | Holder::PackedArchiveFont
            | Holder::PackedRawImage => {
                return Err(TextureError::NotTexture(path.to_string()));
            }
            Holder::Bch | Holder::PackedBch => {
                // all of it, a tail after the extent included: it goes back as it was
                let full = if holder == Holder::PackedBch {
                    lz11::decompress(&bytes)?
                } else {
                    bytes.clone()
                };
                let extent = citrustool_h3d::stated_extent(&full)
                    .map_or(full.len(), |e| (e as usize).min(full.len()));
                let textures = bch::textures(&full[..extent])?;
                let mut out = full;
                for ((entry, image), face) in changes.iter().zip(faces) {
                    // by its place in the list: two textures may share a name
                    let t = textures
                        .get(entry.index)
                        .filter(|t| t.name == entry.name)
                        .ok_or_else(|| {
                            TextureError::NotTexture(format!("{path}: {}", entry.name))
                        })?;
                    let data = match face {
                        Some(k) => bch::face_pixels(&out, t, *k, image)?,
                        None => bch::pixels(&out, t, image)?,
                    };
                    out = bch::write(&out, &[(t, *face, data)])?;
                }
                if holder == Holder::PackedBch {
                    lz11::repack(&bytes, out)?
                } else {
                    out
                }
            }
            Holder::Icon => {
                let mut out = plain.clone();
                for (entry, image) in changes {
                    smdh::set_icon(&mut out, &entry.name, image)?;
                }
                out
            }
            Holder::Pattern => match changes.last() {
                Some((_, image)) => pattern::encode(&plain, &self.picker(path)?, image)?,
                None => plain.clone(),
            },
            Holder::Clim | Holder::Flim => match changes.last() {
                Some((_, image)) => layout_replace(&bytes, image)?,
                None => bytes.clone(),
            },
            Holder::RawImage => match changes.last() {
                Some((_, image)) => pica::encode(Format::Rgb565, image)?,
                None => plain.clone(),
            },
            Holder::Ptcl => {
                let mut out = bytes.clone();
                let images = ptcl::images(&bytes)?;
                for (entry, image) in changes {
                    let (_, place) = images
                        .iter()
                        .find(|(name, _)| *name == entry.name)
                        .ok_or_else(|| TextureError::NotTexture(entry.name.clone()))?;
                    ptcl::set_picture(&mut out, place, image)?;
                }
                out
            }
            Holder::Font => {
                // a packed font's, unpacked above
                let mut out = plain.clone();
                for (entry, image) in changes {
                    let index = (0..bcfnt::sheets(&out)?.count)
                        .find(|&i| sheet_name(i) == entry.name)
                        .ok_or_else(|| TextureError::NotTexture(entry.name.clone()))?;
                    bcfnt::set_sheet(&mut out, index, image)?;
                }
                out
            }
            Holder::Banner => {
                let mut banner = cbmd::read(&bytes)?;
                for part in &mut banner.parts {
                    let label = part.label();
                    let mine: Vec<_> = changes
                        .iter()
                        .filter_map(|(e, image)| {
                            let (from, name) = e.name.split_once('/')?;
                            (from == label).then_some((e.index, name, image))
                        })
                        .collect();
                    if mine.is_empty() {
                        continue;
                    }
                    let mut unpacked = lz11::decompress(&part.bytes)?;
                    let textures = cgfx::textures(&unpacked)?;
                    for (index, name, image) in mine {
                        let t = textures.get(index).filter(|t| t.name == name);
                        let t = t.ok_or_else(|| {
                            TextureError::NotTexture(format!("{path}: {label}/{name}"))
                        })?;
                        let data = pica::encode_levels(t.format, image, t.levels)?;
                        unpacked = cgfx::replace(&unpacked, t, &data)?;
                    }
                    part.bytes = lz11::compress(&unpacked);
                }
                banner.write()?
            }
            Holder::Ctpk | Holder::PackedCtpk | Holder::GfTexture | Holder::PackedGfTexture => {
                let mut out = Self::archive(holder, bytes.clone())?;
                let textures = named(holder, &out)?;
                for (entry, image) in changes {
                    let t = textures
                        .get(entry.index)
                        .filter(|t| t.name == entry.name)
                        .ok_or_else(|| {
                            TextureError::NotTexture(format!("{path}: {}", entry.name))
                        })?;
                    out = if holder.is_gf() {
                        gftex::replace(&out, t, image)?
                    } else {
                        ctpk::replace(&out, t, image)?
                    };
                }
                if holder.is_packed() {
                    lz11::repack(&bytes, out)?
                } else {
                    out
                }
            }
            Holder::Cgfx | Holder::PackedCgfx => {
                let unpacked = Self::archive(holder, bytes.clone())?;
                let textures = cgfx::textures(&unpacked)?;
                let mut out = unpacked;
                for (entry, image) in changes {
                    let t = textures
                        .get(entry.index)
                        .filter(|t| t.name == entry.name)
                        .ok_or_else(|| {
                            TextureError::NotTexture(format!("{path}: {}", entry.name))
                        })?;
                    let data = pica::encode_levels(t.format, image, t.levels)?;
                    out = cgfx::replace(&out, t, &data)?;
                }
                if holder == Holder::PackedCgfx {
                    lz11::repack(&bytes, out)?
                } else {
                    out
                }
            }
            Holder::Darc | Holder::PackedDarc => {
                let mut archive = Self::archive(holder, bytes.clone())?;
                let files = darc_images(&archive)?;
                for (entry, image) in changes {
                    let f = files
                        .iter()
                        .find(|f| Some(&f.path) == entry.inner.as_ref())
                        .ok_or_else(|| {
                            TextureError::NotTexture(format!("{path}: {}", entry.name))
                        })?;
                    let new = layout_replace(&archive[f.offset..f.offset + f.size], image)?;
                    archive = darc_with(&archive, &f.path, new)?;
                }
                if holder == Holder::PackedDarc {
                    lz11::repack(&bytes, archive)?
                } else {
                    archive
                }
            }
        };
        let out = match packed {
            Holder::PackedIcon | Holder::PackedFont | Holder::PackedRawImage => {
                lz11::repack(&bytes, out)?
            }
            _ => out,
        };
        if out.len() as u64 > MAX_FILE {
            return Err(TextureError::format(
                "texture file",
                format!("{path} would be larger than 64 MiB"),
            ));
        }
        Ok((bytes, out))
    }

    /// The bytes that go into the member `path` for `out`, which was `bytes` when it was read:
    /// with what the member holds behind them.
    fn member_bytes(&self, path: &str, bytes: &[u8], out: &[u8]) -> Result<Vec<u8>, TextureError> {
        self.garc_paths(path)?;
        // a CLIM or FLIM was read without the zeros after it: they go back with it
        let raw = members::read(&self.root, path)?;
        let mut out = out.to_vec();
        if let Some(end) = clim_end(&raw).filter(|_| layout_image(&out).is_ok()) {
            out.extend(&raw[end..]);
        }
        // a BCH was read without what follows its extent: it goes back after it
        if let Some(tail) = bch_tail(&raw, bytes, &out) {
            out.extend(tail);
        }
        Ok(out)
    }

    /// The colour table of the content that holds the pattern at `path`.
    fn picker(&self, path: &str) -> Result<[[u8; 4]; 256], TextureError> {
        let content = path.split_once("/romfs/").map_or(path, |(c, _)| c);
        let table = format!("{content}/romfs/{}", pattern::PICKER);
        pattern::picker(&read_bounded(
            &self.inside(&self.root.join(&table), &table)?,
        )?)
    }

    /// The project's icon file, if it has one.
    pub fn icon_path(&self) -> Option<String> {
        self.folders
            .iter()
            .map(|f| format!("{f}/exefs/icon.bin"))
            .find(|p| self.holder(p).is_ok_and(|h| h == Holder::Icon))
    }

    /// The names in the icon file at `path`, per language of `smdh::LANGUAGES`.
    pub fn titles(&self, path: &str) -> Result<Vec<smdh::Title>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        let (holder, bytes) = Self::unpacked(holder, bytes)?;
        if holder != Holder::Icon {
            return Err(TextureError::NotTexture(path.to_string()));
        }
        smdh::titles(&bytes)
    }

    /// The settings in the icon file at `path`.
    pub fn icon_settings(&self, path: &str) -> Result<smdh::Settings, TextureError> {
        let (holder, bytes) = self.read(path)?;
        let (holder, bytes) = Self::unpacked(holder, bytes)?;
        if holder != Holder::Icon {
            return Err(TextureError::NotTexture(path.to_string()));
        }
        smdh::settings(&bytes)
    }

    /// Writes settings to the icon file at `path`, keeping its original. False when nothing
    /// changes.
    pub fn save_icon_settings(
        &self,
        path: &str,
        settings: &smdh::Settings,
    ) -> Result<bool, TextureError> {
        self.save_icon(path, |out| smdh::set_settings(out, settings))
    }

    /// Writes names to the icon file at `path`, keeping its original. False when nothing changes.
    pub fn save_titles(
        &self,
        path: &str,
        changes: &[(usize, smdh::Title)],
    ) -> Result<bool, TextureError> {
        self.save_icon(path, |out| {
            changes
                .iter()
                .try_for_each(|(language, title)| smdh::set_title(out, *language, title))
        })
    }

    /// Changes the icon file at `path`, keeping its original. False when nothing changes.
    fn save_icon(
        &self,
        path: &str,
        change: impl FnOnce(&mut [u8]) -> Result<(), TextureError>,
    ) -> Result<bool, TextureError> {
        let (packed, bytes) = self.read(path)?;
        let (holder, plain) = Self::unpacked(packed, bytes.clone())?;
        if holder != Holder::Icon {
            return Err(TextureError::NotTexture(path.to_string()));
        }
        let plain_before = plain.clone();
        let mut out = plain;
        change(&mut out)?;
        // packing again may give other bytes for the same names
        if out == plain_before {
            return Ok(false);
        }
        let out = lz_again(packed, &bytes, out)?;
        self.store(path, &bytes, &out)
    }

    /// Writes `out` over `bytes`, keeping the first original. False when they are the same.
    pub(crate) fn store(&self, path: &str, bytes: &[u8], out: &[u8]) -> Result<bool, TextureError> {
        if out == bytes {
            return Ok(false);
        }
        if out.len() as u64 > MAX_FILE {
            return Err(TextureError::format(
                "texture file",
                format!("{path} would be larger than 64 MiB"),
            ));
        }
        if members::is_member(&self.root, path) {
            let out = self.member_bytes(path, bytes, out)?;
            return Ok(members::write(&self.root, path, &out)?);
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        let target = self.inside(&self.root.join(path), path)?;
        // a plain BCH was read by its extent: the file's tail is copied from one open handle,
        // never held, and only while the file still starts as it was read
        let plain_bch = bch::plain_sound(bytes)
            && citrustool_h3d::stated_extent(bytes).is_some_and(|e| e as usize == bytes.len());
        let source = if plain_bch {
            std::fs::File::open(&target).ok()
        } else {
            None
        };
        let len = source
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        let tailed = plain_bch && len > bytes.len() as u64;
        if plain_bch && len != bytes.len() as u64 {
            let source = source.as_ref().ok_or_else(|| {
                TextureError::format("BCH", format!("{path} could not be opened again"))
            })?;
            if !starts_with(source, bytes).map_err(io(&target))? {
                return Err(TextureError::format(
                    "BCH",
                    format!("{path} changed since it was read: not written"),
                ));
            }
        }
        if tailed && out.len() != bytes.len() {
            return Err(TextureError::format(
                "BCH",
                format!("{path} would lose what follows its extent"),
            ));
        }
        // one original per file, whichever tool changed it first
        if members::first_original(&self.root, path)?.is_none() {
            match (&source, tailed) {
                (Some(source), true) => copy_streamed(&backup, &[], source, 0, false)?,
                _ => write(&backup, bytes, false)?,
            }
        }
        // the handle is closed before the new file replaces the target (Windows refuses otherwise)
        match (source, tailed) {
            (Some(source), true) => copy_streamed(&target, out, source, bytes.len() as u64, true)?,
            (source, _) => {
                drop(source);
                write(&target, out, true)?;
            }
        }
        Ok(true)
    }

    /// The font at `path`, unpacked when it is packed.
    fn font(&self, path: &str) -> Result<Vec<u8>, TextureError> {
        match self.read(path)? {
            (Holder::Font, bytes) => Ok(bytes),
            (Holder::PackedFont, bytes) => lz11::decompress(&bytes),
            (Holder::ArchiveFont, bytes) => bcfnt::plain(&bytes),
            (Holder::PackedArchiveFont, bytes) => bcfnt::plain(&lz11::decompress(&bytes)?),
            _ => Err(TextureError::NotTexture(path.to_string())),
        }
    }

    /// The characters of the font at `path`: (character, glyph, widths).
    pub fn font_characters(
        &self,
        path: &str,
    ) -> Result<Vec<(u16, u16, bcfnt::Widths)>, TextureError> {
        bcfnt::characters(&self.font(path)?)
    }

    /// The font at `path` as it would be with a glyph's widths changed.
    pub fn font_with_widths(
        &self,
        path: &str,
        glyph: u16,
        widths: bcfnt::Widths,
    ) -> Result<(Vec<u8>, Vec<u8>), TextureError> {
        let bytes = self.font(path)?;
        let mut out = bytes.clone();
        bcfnt::set_widths(&mut out, glyph, widths)?;
        Ok((bytes, out))
    }

    /// The font at `path` as it would be with a new character.
    pub fn font_with_character(
        &self,
        path: &str,
        code: u16,
        cell: &Rgba,
        widths: bcfnt::Widths,
    ) -> Result<(Vec<u8>, Vec<u8>), TextureError> {
        let bytes = self.font(path)?;
        let out = bcfnt::add_character(&bytes, code, cell, widths)?;
        Ok((bytes, out))
    }

    /// Writes what `font_with_widths` or `font_with_character` made.
    pub fn save_font(&self, path: &str, old: &[u8], new: &[u8]) -> Result<bool, TextureError> {
        match self.read(path)? {
            (h, _) if h.is_archive_font() => Err(read_only_font(path)),
            (Holder::PackedFont, stored) => {
                if lz11::decompress(&stored)? != old {
                    return Err(TextureError::format(
                        "font",
                        format!("{path} changed meanwhile"),
                    ));
                }
                self.store(path, &stored, &lz11::repack(&stored, new.to_vec())?)
            }
            _ => self.store(path, old, new),
        }
    }

    /// The emitters of the PTCL at `path`, with their words.
    pub fn emitters(&self, path: &str) -> Result<Vec<(ptcl::Emitter, Vec<u32>)>, TextureError> {
        let (holder, bytes) = self.read(path)?;
        if holder != Holder::Ptcl {
            return Err(TextureError::NotTexture(path.to_string()));
        }
        ptcl::emitters(&bytes)?
            .into_iter()
            .map(|e| {
                let words = ptcl::words(&bytes, &e)?;
                Ok((e, words))
            })
            .collect()
    }

    /// Writes one word of an emitter of the PTCL at `path`. False when it holds that already.
    pub fn set_emitter_word(
        &self,
        path: &str,
        emitter: usize,
        word: usize,
        value: u32,
    ) -> Result<bool, TextureError> {
        let (holder, bytes) = self.read(path)?;
        if holder != Holder::Ptcl {
            return Err(TextureError::NotTexture(path.to_string()));
        }
        let list = ptcl::emitters(&bytes)?;
        let e = list
            .get(emitter)
            .ok_or_else(|| TextureError::NotTexture(format!("{path}: emitter {emitter}")))?;
        let mut out = bytes.clone();
        ptcl::set_word(&mut out, e, word, value)?;
        self.store(path, &bytes, &out)
    }

    /// Puts the file at `path` back as unpacked; false when it was not changed.
    pub fn restore(&self, path: &str) -> Result<bool, TextureError> {
        self.restore_with(path, &[])
    }

    /// [`Self::restore`], and with a member those at `beside`, in the same step
    /// ([`members::restore_with`]).
    pub fn restore_with(&self, path: &str, beside: &[String]) -> Result<bool, TextureError> {
        // whatever has become of the file: only the way there counts
        self.checked_path(path)?;
        if members::is_member(&self.root, path) {
            self.garc_paths(path)?;
            return Ok(members::restore_with(&self.root, path, beside)?);
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        self.inside(&self.root.join(members::ORIGINALS).join(path), path)?;
        // this tool's own original is the later one (made from the file as it was then), the
        // archive's original from member changes the earlier one: both go, the earlier last
        let own = backup.is_file();
        if own {
            // streamed: a BCH's original may hold a tail of any size
            let target = self.inside(&self.root.join(path), path)?;
            write_streamed(&target, &[], &backup, 0, true)?;
            std::fs::remove_file(&backup).map_err(io(&backup))?;
        } else if let Some(other) = members::tool_original(&self.root, path)? {
            // another tool kept the one original: putting it back undoes its changes too
            members::put_back(&self.root, path, &other)?;
            return Ok(true);
        }
        Ok(members::restore_archive(&self.root, path)? || own)
    }

    /// Which `.bcres` files use each texture name in their materials (read from every file).
    pub fn references(&self) -> HashMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for file in self.files().into_iter().filter(|f| f.holder.is_cgfx()) {
            let Ok(bytes) = read_bounded(&self.root.join(&file.path))
                .and_then(|bytes| Self::archive(file.holder, bytes))
            else {
                continue;
            };
            for name in cgfx::references(&bytes) {
                out.entry(name).or_default().push(file.path.clone());
            }
        }
        out.into_iter().collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::darc;
    use crate::testing::{cgfx_bytes, clim_bytes, darc_bytes};

    /// What the texture verdicts judge of a BCH ([`bch::has_textures`]): the gate table's
    /// texture row and each compat value's header length, which places the texture slot's
    /// count. A change to either changes what lists, so it must come with a bump of
    /// [`VERDICT_JUDGE`].
    #[test]
    fn the_verdict_version_pins_the_bch_texture_gate() {
        use citrustool_h3d::{self as h3d, Slot, Support};
        let read: Vec<String> = (0..=0xFFu8)
            .filter_map(|c| {
                let len = h3d::header_len(c).map(|l| format!("/{l:#x}"));
                let reads = h3d::support(c, Slot::Textures) == Support::Read;
                (reads || len.is_some()).then(|| {
                    format!(
                        "{c:02x}{}{}",
                        if reads { ":read" } else { "" },
                        len.unwrap_or_default()
                    )
                })
            })
            .collect();
        assert_eq!(
            (VERDICT_JUDGE, read.join(" ").as_str()),
            (
                7,
                "04:read/0x38 07:read/0x38 08:read/0x3c 20:read/0x3c 21:read/0x44 22:read/0x44"
            ),
            "the texture gate changed: bump VERDICT_JUDGE with it"
        );
    }

    #[test]
    fn a_kept_judgement_names_its_holder_not_its_place_in_the_list() {
        let j = Judgement {
            holder: Some(Holder::PackedDarc),
            has: Some(true),
            layouts: Some(Some(vec!["a.bclyt".into()])),
            named: None,
        };
        assert_eq!(
            j.encode(),
            b"\x0bpacked-darc\x01\x02\x01\0\0\0\x07\0\0\0a.bclyt"
        );
        assert_eq!(Judgement::decode(&j.encode()), Some(j));
        let names: std::collections::HashSet<_> =
            Holder::ALL.iter().map(|h| h.verdict_name()).collect();
        assert_eq!(names.len(), Holder::ALL.len());
        for holder in Holder::ALL.into_iter().map(Some).chain([None]) {
            let j = Judgement {
                holder,
                ..Judgement::default()
            };
            assert_eq!(Judgement::decode(&j.encode()), Some(j));
        }
        assert_eq!(Judgement::decode(b"\x04darx\x02\x00"), None);
    }

    #[test]
    fn a_chain_of_packed_darcs_is_no_packed_darc() {
        let darc = darc_bytes(&[("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4))]);
        let mut chain = lz11::compress(&darc);
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(lz11::compress(&darc));
        assert_eq!(Holder::of("UI_bin.bin", &chain), None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("UI_bin.bin");
        std::fs::write(&path, &chain).unwrap();
        assert_eq!(Holder::of_file("UI_bin.bin", &path), None);
        std::fs::write(&path, lz11::compress(&darc)).unwrap();
        assert_eq!(
            Holder::of_file("UI_bin.bin", &path),
            Some(Holder::PackedDarc)
        );
    }

    #[test]
    fn a_large_packed_file_is_listed_by_its_head_alone() {
        let mut x = 0x2545_f491u32;
        let noise: Vec<u8> = (0..1_300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let mut cgfx = b"CGFX".to_vec();
        cgfx.extend(&noise);
        // the header's file size, as real ones state it
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let mut stored = lz11::compress(&cgfx);
        assert!(stored.len() as u64 > wrap::CHAIN_PROBE + 0x10000);
        // what lies past the head is never read while listing: spoiling it changes nothing
        stored[wrap::CHAIN_PROBE as usize + 0x1000..].fill(0x55);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a_LZ.bin");
        std::fs::write(&path, &stored).unwrap();
        assert_eq!(Holder::of_file("a_LZ.bin", &path), Some(Holder::PackedCgfx));
        // opening reads it whole, and the stream does not hold
        assert_eq!(Holder::of("a_LZ.bin", &stored), None);
    }

    #[test]
    fn a_darc_header_needs_its_size_0x1c() {
        let mut darc = darc_bytes(&[("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4))]);
        assert_eq!(Holder::of("a.arc", &darc), Some(Holder::Darc));
        darc[6..8].copy_from_slice(&0x111Cu16.to_le_bytes());
        assert_eq!(Holder::of("a.arz", &darc), None);
    }

    pub(crate) fn project_with(files: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        for (rel, bytes) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        dir
    }

    pub(crate) const MODEL: &str = "0000/romfs/Model/tree.bcres";
    pub(crate) const LAYOUT: &str = "0000/romfs/Layout/menu.arc";
    pub(crate) const ICONS: &str = "0000/romfs/Icon/face_icon_LZ.bin";

    pub(crate) fn sample() -> tempfile::TempDir {
        let model = cgfx_bytes(
            &[
                ("bark", 16, 8, Format::Rgb565, 2),
                ("leaf", 8, 8, Format::Etc1A4, 1),
            ],
            &["leaf", "far"],
        );
        let layout = darc_bytes(&[
            ("blyt/menu.bclyt", vec![0; 12]),
            ("timg/button.bclim", clim_bytes(24, 8, Format::Rgba4)),
        ]);
        let icons = lz11::compress(&darc_bytes(&[(
            "face.bclim",
            clim_bytes(8, 8, Format::La4),
        )]));
        // files without textures: a model-only CGFX, an archive without images
        let bare = cgfx_bytes(&[], &["bark"]);
        let plain = darc_bytes(&[("blyt/a.bclyt", vec![0; 8])]);
        project_with(&[
            (MODEL, model),
            (LAYOUT, layout),
            (ICONS, icons),
            ("0000/romfs/a.txt", b"x".to_vec()),
            ("0000/romfs/Model/bare.bcres", bare),
            ("0000/romfs/Layout/plain.arc", plain),
        ])
    }

    #[test]
    fn stored_locates_each_images_pixels() {
        let dir = sample();
        let textures = TextureProject::open(dir.path()).unwrap();
        // a CGFX: the file as it is, each texture's pixels where `cgfx` finds them
        let model = textures.stored(MODEL).unwrap();
        assert!(!model.packed);
        let cgfx = cgfx::textures(&model.bytes).unwrap();
        assert_eq!(model.images.len(), 2);
        let bark = model.images[0].unwrap();
        assert_eq!(
            (bark.offset, bark.width, bark.height),
            (cgfx[0].offset, 16, 8)
        );
        // a packed archive: unpacked, the BCLIM's pixels at the file's start, padded to 32×8
        let icons = textures.stored(ICONS).unwrap();
        assert!(icons.packed);
        assert!(icons.bytes.starts_with(b"darc"));
        let face = icons.images[0].unwrap();
        assert_eq!((face.width, face.height), (8, 8));
        let layout = textures.stored(LAYOUT).unwrap();
        let button = layout.images[0].unwrap();
        assert_eq!((button.width, button.height), (32, 8));
        let f = darc::files(&layout.bytes).unwrap();
        let file = f.iter().find(|f| f.path.ends_with("button.bclim")).unwrap();
        assert_eq!(button.offset, file.offset);
    }

    #[test]
    fn files_and_entries() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(
            files,
            vec![
                (ICONS.to_string(), Holder::PackedDarc),
                (LAYOUT.to_string(), Holder::Darc),
                (MODEL.to_string(), Holder::Cgfx),
            ]
        );
        let model = p.entries(MODEL).unwrap();
        assert_eq!(model[0].facts(), "16×8 · RGB565 · 2 levels");
        assert_eq!(model[0].facts_list(), "16×8, RGB565, 2 levels");
        let layout = p.entries(LAYOUT).unwrap();
        assert_eq!(
            (layout[0].name.as_str(), layout[0].inner.as_deref()),
            ("button", Some("timg/button.bclim"))
        );
        assert_eq!((layout[0].width, layout[0].height), (24, 8));
        assert_eq!(p.entries(ICONS).unwrap()[0].format, Format::La4);
        assert!(p.entries("0000/romfs/a.txt").is_err());
        assert!(p.entries("0000/romfs/../citrus.toml").is_err());
    }

    #[test]
    fn replace_keeps_an_original_and_restore_brings_it_back() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        for path in [MODEL, LAYOUT, ICONS] {
            let before = std::fs::read(dir.path().join(path)).unwrap();
            let (entry, image) = p.images(path).unwrap().remove(0);
            let mut white = image.clone();
            white
                .pixels
                .iter_mut()
                .for_each(|px| *px = [255, 255, 255, 255]);
            p.replace(path, &[(entry.clone(), white.clone())]).unwrap();
            let (_, after) = p.images(path).unwrap().remove(0);
            assert_eq!(after.get(0, 0), [255, 255, 255, 255], "{path}");
            assert!(p.files().iter().any(|f| f.path == path && f.changed));
            // a second change keeps the first original
            p.replace(path, &[(entry, image)]).unwrap();
            assert_eq!(
                std::fs::read(dir.path().join(ORIGINALS).join(path)).unwrap(),
                before
            );
            assert!(p.restore(path).unwrap());
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
            assert!(!p.restore(path).unwrap());
        }
    }

    #[test]
    fn nested_archive_folders_name_their_images() {
        let nested = darc_bytes(&[
            ("a/b/deep.bclim", clim_bytes(8, 8, Format::L8)),
            ("a/top.bclim", clim_bytes(8, 8, Format::A8)),
        ]);
        let dir = project_with(&[("0000/romfs/n.arc", nested)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let inner: Vec<Option<String>> = p
            .entries("0000/romfs/n.arc")
            .unwrap()
            .into_iter()
            .map(|e| e.inner)
            .collect();
        assert_eq!(
            inner,
            vec![Some("a/b/deep.bclim".into()), Some("a/top.bclim".into())]
        );
    }

    #[test]
    fn levels_get_smaller() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let sizes: Vec<(usize, usize)> = p
            .levels(MODEL, "bark")
            .unwrap()
            .iter()
            .map(|l| (l.width, l.height))
            .collect();
        assert_eq!(sizes, vec![(16, 8), (8, 8)]);
        assert_eq!(p.levels(LAYOUT, "button").unwrap().len(), 1);
        assert!(p.levels(MODEL, "nope").is_err());
    }

    #[test]
    fn replace_refuses_another_size() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let entry = p.entries(MODEL).unwrap().remove(0);
        assert!(p.replace(MODEL, &[(entry, Rgba::new(8, 8))]).is_err());
        assert!(!dir.path().join(ORIGINALS).join(MODEL).exists());
    }

    #[test]
    fn references_name_the_files_that_use_a_texture() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let refs = p.references();
        assert_eq!(refs.get("far"), Some(&vec![MODEL.to_string()]));
    }

    #[test]
    fn textures_in_a_packed_model_are_found_replaced_and_stay_packed() {
        let raw = crate::testing::cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 1)], &[]);
        let packed = lz11::compress(&raw);
        let file = "0000/romfs/model/thing_LZ.bin";
        let dir = crate::testing::project_with(&[(file, packed.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let found = p.files();
        assert_eq!(found[0].holder, Holder::PackedCgfx);
        let entries = p.entries(file).unwrap();
        assert_eq!(entries[0].name, "skin");
        assert_eq!(p.images(file).unwrap().len(), 1);
        assert_eq!(p.levels(file, "skin").unwrap().len(), 1);
        let mut image = Rgba::new(8, 8);
        image.pixels[0] = [1, 2, 3, 4];
        p.replace(file, &[(entries[0].clone(), image.clone())])
            .unwrap();
        let on_disk = std::fs::read(dir.path().join(file)).unwrap();
        assert_eq!(on_disk[0], 0x11, "still packed");
        assert_eq!(p.images(file).unwrap()[0].1.pixels[0], [1, 2, 3, 4]);
        assert!(p.restore(file).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), packed);
    }

    #[test]
    fn a_blz_packed_model_opens_and_saves_as_blz() {
        use citrustool_archive::{blz, wrap};
        // a `.bctez`: BLZ leaves its start raw, so the CGFX magic shows
        let raw = crate::testing::cgfx_bytes(&[("skin", 32, 32, Format::Rgba8, 1)], &[]);
        let packed = blz::compress(&raw).unwrap();
        assert!(
            packed.starts_with(b"CGFX"),
            "the test needs the magic to show"
        );
        let file = "0000/romfs/model/thing.bctez";
        let dir = crate::testing::project_with(&[(file, packed.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.files()[0].holder, Holder::PackedCgfx);
        assert_eq!(Holder::of("thing.bctez", &packed), Some(Holder::PackedCgfx));
        let entries = p.entries(file).unwrap();
        assert_eq!(entries[0].name, "skin");
        let mut image = Rgba::new(32, 32);
        image.pixels[0] = [1, 2, 3, 4];
        p.replace(file, &[(entries[0].clone(), image)]).unwrap();
        let on_disk = std::fs::read(dir.path().join(file)).unwrap();
        assert_eq!(wrap::detect(&on_disk), Some(wrap::Wrap::Blz), "still BLZ");
        assert_eq!(p.images(file).unwrap()[0].1.pixels[0], [1, 2, 3, 4]);
        assert!(p.restore(file).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), packed);
        // a BLZ stream whose start only looks like a CGFX (its size is not the plain length)
        let mut fake = raw.clone();
        fake[12..16].copy_from_slice(&7u32.to_le_bytes());
        let fake = blz::compress(&fake).unwrap();
        assert_eq!(Holder::of("fake.bin", &fake), None);
    }

    #[test]
    fn a_packed_file_of_something_else_has_no_textures() {
        let packed = lz11::compress(&vec![7u8; 500]);
        let dir = crate::testing::project_with(&[("0000/romfs/a/data_LZ.bin", packed)]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.files().is_empty());
    }

    #[test]
    fn a_damaged_file_still_goes_back_and_the_same_bytes_are_not_a_change() {
        let raw = crate::testing::cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 1)], &[]);
        let file = "0000/romfs/model/thing.bcres";
        let dir = crate::testing::project_with(&[(file, raw.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let backup = dir.path().join(ORIGINALS).join(file);
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        std::fs::write(&backup, &raw).unwrap();
        assert!(!p.changed(file), "the same bytes");
        std::fs::write(dir.path().join(file), b"garbage").unwrap();
        assert!(p.changed(file));
        assert!(p.restore(file).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), raw);
    }

    #[test]
    fn a_giant_manifest_is_not_read_whole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("citrus.toml"), vec![b'#'; (2 << 20) + 1]).unwrap();
        assert!(TextureProject::open(dir.path()).is_err());
    }

    #[test]
    fn the_icon_and_banner_are_texture_files_of_the_exefs() {
        let packed = lz11::compress(&cgfx_bytes(&[("logo", 16, 8, Format::Rgba8, 1)], &[]));
        let banner = crate::testing::cbmd_bytes(&[(0, packed.clone()), (2, packed)], &[9; 32]);
        let dir = project_with(&[
            ("0000/exefs/icon.bin", crate::testing::smdh_bytes()),
            ("0000/exefs/banner.bin", banner.clone()),
            ("0000/exefs/code.bin", vec![0; 16]),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let holders: Vec<Holder> = p.files().iter().map(|f| f.holder).collect();
        assert_eq!(holders, [Holder::Icon, Holder::Banner]);
        assert!(p.entries("0000/exefs/code.bin").is_err());
        assert_eq!(p.icon_path().as_deref(), Some("0000/exefs/icon.bin"));

        let icon = "0000/exefs/icon.bin";
        let (entry, mut image) = p.images(icon).unwrap().remove(1);
        assert_eq!((entry.name.as_str(), entry.width), ("icon_large", 48));
        image.pixels[0] = [255, 0, 0, 255];
        p.replace(icon, &[(entry, image.clone())]).unwrap();
        assert_eq!(p.images(icon).unwrap()[1].1, image);
        assert!(p.changed(icon));
        assert!(p.restore(icon).unwrap());

        let path = "0000/exefs/banner.bin";
        let images = p.images(path).unwrap();
        let names: Vec<&str> = images.iter().map(|(e, _)| e.name.as_str()).collect();
        assert_eq!(names, ["common/logo", "part_2/logo"]);
        let (entry, mut image) = images[1].clone();
        image.pixels[0] = [1, 2, 3, 255];
        p.replace(path, &[(entry, image.clone())]).unwrap();
        let now = p.images(path).unwrap();
        assert_eq!(now[1].1, image);
        assert_ne!(now[0].1, image, "the other part stays");
        assert_eq!(p.levels(path, "part_2/logo").unwrap()[0], image);
        assert!(p.restore(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), banner);
    }

    #[test]
    fn names_are_saved_with_an_original_and_restored() {
        let icon = "0000/exefs/icon.bin";
        let before = crate::testing::smdh_bytes();
        let dir = project_with(&[(icon, before.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let t = smdh::Title {
            short: "A".into(),
            long: "B".into(),
            publisher: "C".into(),
        };
        assert!(p.save_titles(icon, &[(1, t.clone())]).unwrap());
        assert_eq!(p.titles(icon).unwrap()[1], t);
        assert!(!p.save_titles(icon, &[(1, t)]).unwrap(), "the same again");
        assert!(p.restore(icon).unwrap());
        assert_eq!(std::fs::read(dir.path().join(icon)).unwrap(), before);
    }

    #[test]
    fn a_fonts_sheets_are_textures_and_its_characters_can_change() {
        let path = "0000/romfs/font/f.bcfnt";
        let before = crate::testing::font_bytes(0x41);
        let dir = project_with(&[(path, before.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.files()[0].holder, Holder::Font);
        let (entry, mut image) = p.images(path).unwrap().remove(0);
        assert_eq!((entry.name.as_str(), entry.width), ("sheet_000", 16));
        image.pixels[0] = [255, 255, 255, 0];
        p.replace(path, &[(entry, image.clone())]).unwrap();
        assert_eq!(p.images(path).unwrap()[0].1, image);
        let w = bcfnt::Widths {
            left: 0,
            glyph: 3,
            advance: 4,
        };
        let (old, new) = p.font_with_widths(path, 1, w).unwrap();
        assert!(p.save_font(path, &old, &new).unwrap());
        assert_eq!(p.font_characters(path).unwrap()[1].2, w);
        let (old, new) = p
            .font_with_character(path, 0x3042, &Rgba::new(7, 7), w)
            .unwrap();
        assert!(p.save_font(path, &old, &new).unwrap());
        assert_eq!(p.font_characters(path).unwrap().len(), 5);
        assert_eq!(p.images(path).unwrap().len(), 2);
        assert!(p.restore(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
    }

    #[test]
    fn an_archive_font_is_read_and_never_written() {
        let path = "0000/romfs/font/f.bcfna";
        let font = crate::testing::font_bytes(0x41);
        let before = crate::testing::archive_font_bytes(&font);
        let dir = project_with(&[(path, before.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.files()[0].holder, Holder::ArchiveFont);
        let (entry, image) = p.images(path).unwrap().remove(0);
        assert_eq!((entry.name.as_str(), entry.width), ("sheet_000", 16));
        assert_eq!(image, bcfnt::sheet_image(&font, 0).unwrap());
        assert_eq!(p.font_characters(path).unwrap().len(), 4);
        assert!(p.stored(path).unwrap().packed);
        let mut new = image.clone();
        new.pixels[0] = [255, 255, 255, 0];
        let why = p.replace(path, &[(entry, new)]).unwrap_err().to_string();
        assert!(why.contains("writing the archive font"), "{why}");
        assert!(p.writable(path).is_err());
        let w = bcfnt::Widths {
            left: 0,
            glyph: 3,
            advance: 4,
        };
        let (old, new) = p.font_with_widths(path, 1, w).unwrap();
        assert!(p.save_font(path, &old, &new).is_err());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
    }

    #[test]
    fn a_lone_bclim_and_a_raw_image_are_texture_files() {
        let raw = "0000/romfs/GameIcon/icon_40.ctpk";
        let lone = "0000/romfs/ui/a.bclim";
        let dir = project_with(&[
            (raw, vec![0x55; 40 * 40 * 2]),
            ("0000/romfs/GameIcon/odd.ctpk", vec![0; 31]),
            (lone, clim_bytes(8, 8, Format::Rgba8)),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let holders: Vec<Holder> = p.files().iter().map(|f| f.holder).collect();
        assert_eq!(
            holders,
            [Holder::RawImage, Holder::Clim],
            "the odd one has no image"
        );
        for path in [raw, lone] {
            let before = std::fs::read(dir.path().join(path)).unwrap();
            let (entry, mut image) = p.images(path).unwrap().remove(0);
            image.pixels[0] = [255, 0, 0, 255];
            p.replace(path, &[(entry, image.clone())]).unwrap();
            assert_eq!(p.images(path).unwrap()[0].1, image, "{path}");
            assert_eq!(
                std::fs::read(dir.path().join(path)).unwrap().len(),
                before.len()
            );
            assert!(p.restore(path).unwrap());
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
        }
    }

    #[test]
    fn a_chain_of_packed_raw_images_is_no_texture_file() {
        // a save would pack the first stream alone and drop the others
        let one = lz11::compress(&[0x55; 48 * 48 * 2]);
        let mut chain = one.clone();
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(&one);
        assert_eq!(Holder::of("texture_box_LZ.bin", &chain), None);
        let raw = "0000/romfs/texture/texture_box_LZ.bin";
        let dir = project_with(&[(raw, chain.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.files().is_empty());
        assert!(p.images(raw).is_err());
        // inside a container too
        let sarc =
            citrustool_archive::testing::sarc_bytes(false, 4, &[("texture_box_LZ.bin", &chain)]);
        let dir = project_with(&[("0000/romfs/s.sarc", sarc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.files().is_empty(), "{:?}", p.files());
    }

    #[test]
    fn a_packed_icon_and_a_packed_raw_image_are_texture_files() {
        let icon = "0000/romfs/icon/icon_extSave_LZ.bin";
        let raw = "0000/romfs/texture/texture_box_LZ.bin";
        let mut smdh = crate::testing::smdh_bytes();
        smdh[0x2040] = 7;
        let dir = project_with(&[
            (icon, lz11::compress(&smdh)),
            (raw, lz11::compress(&[0x55; 48 * 48 * 2])),
            ("0000/romfs/other_LZ.bin", lz11::compress(&[1; 100])),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let holders: Vec<Holder> = p.files().iter().map(|f| f.holder).collect();
        assert_eq!(holders, [Holder::PackedIcon, Holder::PackedRawImage]);
        for path in [icon, raw] {
            let before = std::fs::read(dir.path().join(path)).unwrap();
            let (entry, mut image) = p.images(path).unwrap().pop().unwrap();
            image.pixels[0] = [255, 0, 0, 255];
            p.replace(path, &[(entry, image.clone())]).unwrap();
            assert_eq!(p.images(path).unwrap().pop().unwrap().1, image, "{path}");
            assert_eq!(
                std::fs::read(dir.path().join(path)).unwrap()[0],
                0x11,
                "packed again"
            );
            assert!(p.restore(path).unwrap());
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
        }
        let t = smdh::Title {
            short: "A".into(),
            ..smdh::Title::default()
        };
        assert!(p.save_titles(icon, &[(1, t.clone())]).unwrap());
        assert_eq!(p.titles(icon).unwrap()[1], t);
    }

    #[test]
    fn a_pattern_is_a_texture_file_through_the_games_colours() {
        let mut table = vec![0u8; 512];
        table[2..4].copy_from_slice(&0xF000u16.to_le_bytes());
        let mut b = vec![0u8; pattern::LEN];
        // colour 0 is table entry 0, colour 1 entry 1
        b[2049] = 1;
        let path = "0000/romfs/MyDesign/tex/myD_00.bin";
        let dir = project_with(&[
            (path, b.clone()),
            ("0000/romfs/MyDesign/plt/picker.bin", table),
            ("0000/romfs/MyDesign/tex/myD_99.bin", vec![0; 10]),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let holders: Vec<Holder> = p.files().iter().map(|f| f.holder).collect();
        assert_eq!(holders, [Holder::Pattern], "the odd size is no pattern");
        let (entry, mut image) = p.images(path).unwrap().remove(0);
        assert_eq!((entry.width, entry.height), (32, 128));
        assert_eq!(image.get(0, 0), [0, 0, 0, 255]);
        image.pixels[0] = [255, 0, 0, 255];
        p.replace(path, &[(entry, image)]).unwrap();
        assert_eq!(p.images(path).unwrap()[0].1.get(0, 0), [255, 0, 0, 255]);
        assert!(p.restore(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), b);
    }

    #[test]
    fn a_packed_table_of_an_image_s_size_is_no_image() {
        let dir = project_with(&[
            // named as data, of a 32 × 32 image's size
            ("0000/romfs/param/table_LZ.bin", lz11::compress(&[7; 2048])),
            // named as an image, but its stream holds less than its head says
            ("0000/romfs/texture/texture_short_LZ.bin", {
                let mut b = lz11::compress(&[7; 100]);
                b[1..4].copy_from_slice(&2048u32.to_le_bytes()[..3]);
                b
            }),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.files().is_empty(), "{:?}", p.files());
    }

    #[test]
    fn saving_a_packed_icon_s_names_unchanged_writes_nothing() {
        let icon = "0000/romfs/icon/icon_extSave_LZ.bin";
        let dir = project_with(&[(icon, lz11::compress(&crate::testing::smdh_bytes()))]);
        let p = TextureProject::open(dir.path()).unwrap();
        let now = p.titles(icon).unwrap();
        assert!(!p.save_titles(icon, &[(1, now[1].clone())]).unwrap());
        assert!(!p.changed(icon));
    }

    const GARC: &str = "0000/romfs/a/0/0/0";

    /// A GARC with a CGFX in entry 0 and, LZ11-packed, a pack with a CLIM in entry 1.
    fn garc_project() -> tempfile::TempDir {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        let cgfx = cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 0)], &[]);
        let pack = pack_bytes(b"PK", 0x80, &[b"other", &clim_bytes(8, 8, Format::Rgba4)]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[vec![(0, cgfx, 0)], vec![(0, lz11::compress(&pack), 0)]],
        );
        project_with(&[(GARC, garc)])
    }

    fn white(p: &TextureProject, path: &str) -> (TextureEntry, Rgba) {
        let (entry, mut image) = p.images(path).unwrap().remove(0);
        image.pixels.iter_mut().for_each(|px| *px = [255; 4]);
        (entry, image)
    }

    #[test]
    fn texture_reads_a_member() {
        let dir = garc_project();
        let p = TextureProject::open(dir.path()).unwrap();
        let (model, clim) = (format!("{GARC}::0000"), format!("{GARC}::0001::1"));
        assert_eq!(p.holder(&model).unwrap(), Holder::Cgfx);
        assert_eq!(p.holder(&clim).unwrap(), Holder::Clim);
        assert_eq!(p.entries(&model).unwrap()[0].name, "skin");
        assert_eq!(p.images(&clim).unwrap()[0].1.width, 8);
        assert!(p.holder(&format!("{GARC}::0001::0")).is_err(), "no texture");
        assert!(p.holder("0000/exefs/x::0000").is_err());
    }

    #[test]
    fn texture_saves_a_member_and_the_archive_rebuilds() {
        let dir = garc_project();
        let before = std::fs::read(dir.path().join(GARC)).unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        for path in [format!("{GARC}::0000"), format!("{GARC}::0001::1")] {
            let change = white(&p, &path);
            p.replace(&path, &[change]).unwrap();
            let (_, after) = p.images(&path).unwrap().remove(0);
            assert_eq!(after.get(0, 0), [255; 4], "{path}");
        }
        assert_eq!(
            std::fs::read(
                dir.path()
                    .join(citrustool_archive::members::ORIGINALS)
                    .join(GARC)
            )
            .unwrap(),
            before,
            "one original for both members"
        );
    }

    #[test]
    fn texture_restores_a_member() {
        let dir = garc_project();
        let before = std::fs::read(dir.path().join(GARC)).unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0001::1");
        assert!(!p.restore(&path).unwrap());
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), before);
        assert!(
            !dir.path()
                .join(citrustool_archive::members::ORIGINALS)
                .join(GARC)
                .exists()
        );
        // the whole archive, as the file list's undo asks for it
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        assert!(p.restore(GARC).unwrap());
        assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), before);
    }

    #[test]
    fn texture_tells_a_changed_member_and_archive() {
        let dir = garc_project();
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0001::1");
        assert!(!p.changed(&path));
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        assert!(p.changed(&path));
        assert!(!p.changed(&format!("{GARC}::0000")));
        assert!(p.changed(GARC), "the archive as a whole");
        assert!(p.restore(&path).unwrap());
        assert!(!p.changed(&path));
        assert!(!p.changed(GARC));
    }

    #[test]
    fn a_clim_entry_with_zeros_after_it_keeps_its_length() {
        use citrustool_archive::testing::garc_bytes;
        let mut clim = clim_bytes(8, 8, Format::Rgba4);
        clim.extend([0u8; 8]);
        let garc = garc_bytes(0x0400, 4, &[vec![(0, clim.clone(), 0)]]);
        let dir = project_with(&[(GARC, garc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000");
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        let now = citrustool_archive::members::read(dir.path(), &path).unwrap();
        assert_eq!(now.len(), clim.len());
        assert_eq!(&now[clim.len() - 8..], [0u8; 8]);
    }

    const NARC: &str = "0000/romfs/n.narc";

    /// A nameless NARC: an unknown file as member 0, a Yaz0-packed SARC as member 1 with an
    /// image and a file of no texture in it.
    fn nested_project() -> tempfile::TempDir {
        use citrustool_archive::testing::{narc_bytes, sarc_bytes};
        let clim = clim_bytes(8, 8, Format::Rgba4);
        let sarc = sarc_bytes(false, 0x10, &[("timg/i.bclim", &clim), ("x.bin", b"plain")]);
        let packed = citrustool_archive::yaz0::compress(&sarc);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("0", b"unknown data".as_slice()), ("1", &packed)],
        );
        project_with(&[(NARC, narc)])
    }

    #[test]
    fn texture_lists_images_in_an_lh_packed_sarc() {
        // every byte value, so the trees take more than a probe's first 0x40 bytes
        let all: Vec<u8> = (0..=255).collect();
        let clim = clim_bytes(8, 8, Format::Rgba4);
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x10,
            &[("timg/i.bclim", &clim), ("x.bin", &all)],
        );
        let file = "0000/romfs/a.cx";
        let dir = project_with(&[(file, citrustool_archive::lh::compress(&sarc))]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(files, [(format!("{file}::timg/i.bclim"), Holder::Clim)]);
    }

    #[test]
    fn texture_lists_images_in_sarc() {
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x10,
            &[
                ("timg/i.bclim", &clim_bytes(8, 8, Format::Rgba4)),
                ("x.bin", b"plain"),
            ],
        );
        let file = "0000/romfs/a.szs";
        let dir = project_with(&[(file, citrustool_archive::yaz0::compress(&sarc))]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(files, [(format!("{file}::timg/i.bclim"), Holder::Clim)]);
        let dir = nested_project();
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<String> = p.files().into_iter().map(|f| f.path).collect();
        assert_eq!(
            files,
            [format!("{NARC}::1::timg/i.bclim")],
            "nested at any depth"
        );
    }

    #[test]
    fn texture_reads_a_nested_member() {
        let dir = nested_project();
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::timg/i.bclim");
        assert_eq!(p.holder(&path).unwrap(), Holder::Clim);
        assert_eq!(p.images(&path).unwrap()[0].1.width, 8);
        assert!(
            matches!(
                p.holder(&format!("{NARC}::0")),
                Err(TextureError::NotTexture(_))
            ),
            "a file of no texture"
        );
        assert!(matches!(
            p.holder(&format!("{NARC}::1::x.bin")),
            Err(TextureError::NotTexture(_))
        ));
    }

    #[test]
    fn texture_saves_two_levels_deep() {
        let dir = nested_project();
        let before = std::fs::read(dir.path().join(NARC)).unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::timg/i.bclim");
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        let again = TextureProject::open(dir.path()).unwrap();
        assert_eq!(again.images(&path).unwrap()[0].1.get(0, 0), [255; 4]);
        let read = |at: &str| citrustool_archive::members::read(dir.path(), at).unwrap();
        assert_eq!(read(&format!("{NARC}::0")), b"unknown data");
        assert_eq!(read(&format!("{NARC}::1::x.bin")), b"plain");
        let kept = dir
            .path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(NARC);
        assert_eq!(
            std::fs::read(kept).unwrap(),
            before,
            "one original, kept whole"
        );
        assert!(!dir.path().join(ORIGINALS).join(NARC).exists());
        assert!(again.changed(&path));
    }

    #[test]
    fn texture_restores_a_nested_member() {
        let dir = nested_project();
        let before = std::fs::read(dir.path().join(NARC)).unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::timg/i.bclim");
        assert!(!p.restore(&path).unwrap(), "nothing kept yet");
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(NARC)).unwrap(), before);
        assert!(!p.changed(&path));
    }

    #[test]
    fn a_darc_image_goes_in_as_the_archive_crate_rebuilds_it() {
        // the bytes the DARC walk of this crate made (darc::replace) and those of the shared
        // container rebuild are the same
        let darc = darc_bytes(&[
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
            ("timg/b.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        let f = darc::files(&darc).unwrap().remove(1);
        let new = vec![7u8; f.size];
        let old_way = darc::replace(&darc, &f, &new).unwrap();
        assert_eq!(darc_with(&darc, &f.path, new).unwrap(), old_way);
    }

    #[test]
    fn a_second_tool_tells_and_restores_a_file_another_tool_kept() {
        let file = "0000/romfs/a.arc";
        let dir = project_with(&[(file, image_darc())]);
        let p = TextureProject::open(dir.path()).unwrap();
        // another tool (Text) kept the original and changed the file
        let other = dir.path().join(".citrus/text/original").join(file);
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, image_darc()).unwrap();
        let change = white(&p, file);
        p.replace(file, &[change]).unwrap();
        assert!(
            !dir.path().join(ORIGINALS).join(file).exists(),
            "one original"
        );
        assert!(p.changed(file), "marked changed here too");
        assert!(p.files().iter().any(|f| f.path == file && f.changed));
        assert!(
            p.restore(file).unwrap(),
            "restored through the other tool's original"
        );
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), image_darc());
        assert!(!other.exists());
        assert!(
            !dir.path().join(".citrus/text/original/0000").exists(),
            "no empty folders"
        );
        assert!(!p.changed(file));
    }

    #[test]
    fn loose_files_leave_members_to_the_file_tree() {
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x10,
            &[("timg/i.bclim", &clim_bytes(8, 8, Format::Rgba4))],
        );
        let dir = project_with(&[("0000/romfs/a.sarc", sarc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.loose_files().is_empty());
        assert_eq!(p.files().len(), 1);
    }

    #[test]
    fn a_darc_inside_a_sarc_opens_changes_and_restores() {
        let file = "0000/romfs/a.szs";
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[("ui/x.arc", &image_darc()), ("y.bin", b"other")],
        );
        let stored = citrustool_archive::yaz0::compress(&sarc);
        let dir = project_with(&[(file, stored.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{file}::ui/x.arc");
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(
            files,
            [(path.clone(), Holder::Darc)],
            "one file, its image an entry"
        );
        assert_eq!(p.entries(&path).unwrap()[0].name, "x");
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        assert_eq!(p.images(&path).unwrap()[0].1.get(0, 0), [255; 4]);
        assert!(p.changed(&path));
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), stored);
    }

    #[test]
    fn an_lz11_image_in_a_pack_in_a_garc_changes_and_restores() {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        let clim = lz11::compress(&clim_bytes(8, 8, Format::Rgba4));
        let pack = pack_bytes(b"PK", 4, &[b"other", &clim]);
        let garc = garc_bytes(0x0400, 4, &[vec![(0, pack, 0)]]);
        let dir = project_with(&[(GARC, garc.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000::1");
        assert_eq!(p.holder(&path).unwrap(), Holder::Clim);
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        assert_eq!(p.images(&path).unwrap()[0].1.get(0, 0), [255; 4]);
        let (_, list) =
            citrustool_archive::members::list(dir.path(), &format!("{GARC}::0000")).unwrap();
        assert_eq!(list.len(), 2);
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), garc);
    }

    /// A project with one file at `path`, and what the tool makes of it: its holder and textures.
    fn opens(path: &str, bytes: Vec<u8>) -> (Holder, Vec<TextureEntry>) {
        let dir = project_with(&[(path, bytes)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files = p.files();
        assert_eq!(files.len(), 1, "{path} listed: {files:?}");
        assert_eq!(files[0].path, path);
        let entries = p.entries(path).unwrap();
        assert!(!entries.is_empty(), "{path} has textures");
        assert!(p.images(path).is_ok(), "{path} decodes");
        (files[0].holder, entries)
    }

    #[test]
    fn cgfx_as_bctex_opens_in_texture() {
        let cgfx = cgfx_bytes(&[("tex", 16, 8, Format::Rgba8, 1)], &[]);
        let (holder, entries) = opens("0000/romfs/a/b.bctex", cgfx.clone());
        assert_eq!((holder, entries[0].name.as_str()), (Holder::Cgfx, "tex"));
        // packed with either codec, under any name
        for packed in [
            lz11::compress(&cgfx),
            citrustool_archive::lz10::compress(&cgfx),
        ] {
            assert_eq!(opens("0000/romfs/a/b.bin", packed).0, Holder::PackedCgfx);
        }
    }

    fn image_darc() -> Vec<u8> {
        darc_bytes(&[("timg/x.bclim", clim_bytes(8, 8, Format::Rgba4))])
    }

    #[test]
    fn darc_as_bcma_opens() {
        let (holder, entries) = opens("0000/romfs/a.bcma", image_darc());
        assert_eq!((holder, entries[0].name.as_str()), (Holder::Darc, "x"));
    }

    #[test]
    fn darc_as_arz_opens() {
        let packed = citrustool_archive::lz10::compress(&image_darc());
        assert_eq!(opens("0000/romfs/a.arz", packed).0, Holder::PackedDarc);
        let packed = lz11::compress(&image_darc());
        assert_eq!(opens("0000/romfs/b.arz", packed).0, Holder::PackedDarc);
    }

    #[test]
    fn darc_packed_with_cx_lh_opens_whatever_its_trees_take() {
        // every byte value, so the trees take more than a probe's first 0x40 bytes
        let all: Vec<u8> = (0..=255).collect();
        let darc = darc_bytes(&[
            ("timg/x.bclim", clim_bytes(8, 8, Format::Rgba4)),
            ("x.bin", all),
        ]);
        let packed = citrustool_archive::lh::compress(&darc);
        assert!(citrustool_archive::lh::trees_end(&packed).unwrap() > 0x40);
        assert_eq!(opens("0000/romfs/a.cx", packed).0, Holder::PackedDarc);
    }

    /// A CX LH-packed CGFX with a texture whose stored stream runs past 64 KiB: random bytes
    /// after the CGFX do not pack.
    fn big_cx_cgfx() -> Vec<u8> {
        let mut cgfx = cgfx_bytes(&[("tex", 16, 8, Format::Rgba8, 1)], &[]);
        let mut x = 0x2545_f491u32;
        cgfx.extend((0..300_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let stored = citrustool_archive::lh::compress(&cgfx);
        assert!(stored.len() > 64 * 1024);
        stored
    }

    #[test]
    fn a_cx_texture_check_reads_no_chain_probe() {
        let dir = project_with(&[("0000/romfs/m.cx", big_cx_cgfx())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (before, _) = read_so_far();
        let found = p.loose_files();
        let (after, _) = read_so_far();
        let found: Vec<_> = found.iter().map(|f| (f.path.as_str(), f.holder)).collect();
        assert_eq!(found, [("0000/romfs/m.cx", Holder::PackedCgfx)]);
        // CX LH comes in no chains: no MiB is read to look for a second stream
        assert!(
            after - before <= 64 * 1024,
            "{} bytes read for one file",
            after - before
        );
    }

    #[test]
    fn the_layout_list_reuses_the_texture_file_judgement() {
        let layout = darc_bytes(&[
            ("blyt/a.bclyt", vec![0; 8]),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        let files = [
            ("0000/romfs/m.cx", big_cx_cgfx()),
            ("0000/romfs/ui/a.arc", layout.clone()),
            ("0000/romfs/ui/b.arc", lz11::compress(&layout)),
        ];
        let dir = project_with(&files);
        let p = TextureProject::open(dir.path()).unwrap();
        let (_, before) = read_so_far();
        let textures = p.loose_files();
        let layouts = p.layout_files();
        let (_, after) = read_so_far();
        assert_eq!(textures.len(), 3);
        let paths: Vec<&str> = layouts.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["0000/romfs/ui/a.arc", "0000/romfs/ui/b.arc"]);
        assert_eq!(
            after - before,
            files.len() as u64,
            "files judged by their heads"
        );
    }

    /// A project with an LH-packed and a plain archive of a layout and an image, an LH-packed
    /// CGFX and a plain BCLIM.
    fn lists_project() -> (tempfile::TempDir, Vec<String>) {
        use citrustool_archive::lh;
        let layout = darc_bytes(&[
            ("blyt/a.bclyt", vec![0; 8]),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        let files = vec![
            ("0000/romfs/m.cx", big_cx_cgfx()),
            ("0000/romfs/ui/a.arc", layout.clone()),
            ("0000/romfs/ui/b.arc.cx", lh::compress(&layout)),
            ("0000/romfs/ui/c.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ];
        let names = files.iter().map(|(n, _)| n.to_string()).collect();
        (project_with(&files), names)
    }

    fn both_lists(p: &TextureProject) -> Vec<String> {
        let mut out: Vec<String> = p
            .loose_files()
            .into_iter()
            .map(|f| format!("{} {:?} {}", f.path, f.holder, f.changed))
            .collect();
        out.extend(
            p.loose_layout_files()
                .into_iter()
                .map(|f| format!("{} {:?} {:?}", f.path, f.holder, f.layouts)),
        );
        out
    }

    #[test]
    fn an_lh_packed_archive_is_unpacked_once_for_both_lists() {
        use citrustool_archive::{lh, wrap};
        let layout = darc_bytes(&[
            ("blyt/a.bclyt", vec![0; 8]),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        let packed = lh::compress(&layout);
        let dir = project_with(&[("0000/romfs/ui/b.arc.cx", packed.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        // what judging the whole file takes, as an open does: the layout list's own check
        let start = wrap::decoded_so_far().0;
        assert_eq!(Holder::of("b.arc.cx", &packed), Some(Holder::PackedDarc));
        let check = wrap::decoded_so_far().0 - start;
        let before = wrap::decoded_so_far().0;
        assert_eq!(p.loose_files().len(), 1);
        let textures = wrap::decoded_so_far().0 - before;
        assert_eq!(p.loose_layout_files().len(), 1);
        let layouts = wrap::decoded_so_far().0 - before - textures;
        // the layout list judges the whole file once more, as an open does, but does not
        // unpack it again
        assert_eq!(
            layouts, check,
            "stream walks of the layout list after the texture list"
        );
    }

    #[test]
    fn a_listing_looks_for_kept_originals_once() {
        let (dir, _) = lists_project();
        // one file has an original kept by this tool, and differs from it
        let kept = dir.path().join(ORIGINALS).join("0000/romfs/ui/c.bclim");
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, b"before").unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let before = members::original_lookups_so_far();
        let listed = both_lists(&p);
        let lookups = members::original_lookups_so_far() - before;
        assert!(
            listed.contains(&"0000/romfs/ui/c.bclim Clim true".to_string()),
            "{listed:?}"
        );
        assert_eq!(
            listed.iter().filter(|l| l.ends_with(" true")).count(),
            1,
            "{listed:?}"
        );
        assert_eq!(lookups, 2, "looks through .citrus, one per list");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_warm_listing_takes_the_kept_verdicts() {
        use citrustool_archive::{verdicts, wrap};
        verdicts::trust_fresh_files(true);
        let (dir, _) = lists_project();
        let cold = both_lists(&TextureProject::open(dir.path()).unwrap());
        let p = TextureProject::open(dir.path()).unwrap();
        let (unpacked, decoded) = (wrap::unpacked_so_far().0, wrap::decoded_so_far().0);
        let warm = both_lists(&p);
        assert_eq!(warm, cold, "warm equals cold");
        assert_eq!(
            (
                wrap::unpacked_so_far().0 - unpacked,
                wrap::decoded_so_far().0 - decoded
            ),
            (0, 0),
            "unpacks and stream walks on a warm listing"
        );
        // a write between the listings is seen
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.path().join("0000/romfs/ui/a.arc"), b"not an archive").unwrap();
        let after = both_lists(&TextureProject::open(dir.path()).unwrap());
        assert!(
            !after.iter().any(|l| l.starts_with("0000/romfs/ui/a.arc ")),
            "{after:?}"
        );
        verdicts::trust_fresh_files(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_layout_list_keeps_the_verdicts_the_texture_list_made_of_the_exefs() {
        use citrustool_archive::verdicts::{self, Stamp, Verdicts};
        verdicts::trust_fresh_files(true);
        let icon = "0000/exefs/icon.bin";
        let dir = project_with(&[
            (icon, b"not an icon".to_vec()),
            (
                "0000/romfs/ui/a.arc",
                darc_bytes(&[("blyt/a.bclyt", vec![0; 8])]),
            ),
        ]);
        TextureProject::open(dir.path()).unwrap().loose_files();
        TextureProject::open(dir.path()).unwrap().layout_files();
        let stamp = Stamp::of(&dir.path().join(icon)).unwrap();
        let mut v = Verdicts::open(dir.path(), VERDICT_TOOL, VERDICT_JUDGE);
        assert!(v.get(icon, &stamp).is_some(), "the icon's verdict dropped");
        verdicts::trust_fresh_files(false);
    }

    #[test]
    #[cfg(unix)]
    fn a_same_size_write_keeping_its_time_between_the_lists_is_seen() {
        let darc = |layout: &str| {
            darc_bytes(&[
                (layout, vec![0; 8]),
                ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
            ])
        };
        let file = "0000/romfs/ui/a.arc";
        let dir = project_with(&[(file, darc("blyt/a.bclyt"))]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.loose_files().len(), 1);
        // as `cp -p` writes it: same size, the old modified time
        let path = dir.path().join(file);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let other = darc("blyt/b.bclyt");
        assert_eq!(other.len(), darc("blyt/a.bclyt").len());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, &other).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let layouts = |p: &TextureProject| -> Vec<Vec<String>> {
            p.layout_files().into_iter().map(|f| f.layouts).collect()
        };
        let cold = layouts(&TextureProject::open(dir.path()).unwrap());
        assert_eq!(cold, [["blyt/b.bclyt"]]);
        assert_eq!(layouts(&p), cold);
    }

    #[test]
    fn a_file_written_between_the_lists_is_judged_again() {
        let layout = darc_bytes(&[
            ("blyt/a.bclyt", vec![0; 8]),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        let file = "0000/romfs/ui/a.arc";
        let dir = project_with(&[(file, cgfx_bytes(&[("tex", 16, 8, Format::Rgba8, 1)], &[]))]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.loose_files()[0].holder, Holder::Cgfx);
        assert!(p.layout_files().is_empty());
        std::fs::write(dir.path().join(file), &layout).unwrap();
        let paths: Vec<String> = p.layout_files().into_iter().map(|f| f.path).collect();
        assert_eq!(paths, [file]);
    }

    #[test]
    fn bcfnz_lz_packed_font_opens() {
        let font = crate::testing::font_bytes(0x41);
        for packed in [
            lz11::compress(&font),
            citrustool_archive::lz10::compress(&font),
        ] {
            let path = "0000/romfs/font/a.bcfnz";
            let (holder, entries) = opens(path, packed.clone());
            assert_eq!(holder, Holder::PackedFont);
            assert_eq!(entries[0].name, sheet_name(0));
            // a sheet replaced: packed again with its codec, and it reads back
            let dir = project_with(&[(path, packed.clone())]);
            let p = TextureProject::open(dir.path()).unwrap();
            let (entry, mut image) = p.images(path).unwrap().remove(0);
            p.replace(path, &[]).unwrap();
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), packed);
            image.pixels[0] = [255, 255, 255, 255];
            p.replace(path, &[(entry, image.clone())]).unwrap();
            let now = std::fs::read(dir.path().join(path)).unwrap();
            assert_eq!(now[0], packed[0]);
            assert_eq!(p.holder(path).unwrap(), Holder::PackedFont);
            assert_eq!(p.images(path).unwrap()[0].1, image);
        }
        assert_eq!(opens("0000/romfs/font/a.dat", font.clone()).0, Holder::Font);
        // a packed archive font opens too, and stays as it is
        let path = "0000/romfs/font/b_LZ.bin";
        let packed = lz11::compress(&crate::testing::archive_font_bytes(&font));
        let dir = project_with(&[(path, packed.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.files()[0].holder, Holder::PackedArchiveFont);
        let (entry, mut image) = p.images(path).unwrap().remove(0);
        assert_eq!(image, bcfnt::sheet_image(&font, 0).unwrap());
        assert!(p.stored(path).unwrap().bytes.starts_with(b"CFNT"));
        assert_eq!(
            p.font_characters(path).unwrap(),
            bcfnt::characters(&font).unwrap()
        );
        image.pixels[0] = [255, 255, 255, 0];
        assert!(p.writable(path).is_err());
        assert!(p.replace(path, &[(entry, image)]).is_err());
        assert!(p.save_font(path, &font, &font).is_err());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), packed);
    }

    #[test]
    fn ptcl_as_ptc_opens() {
        let (holder, _) = opens("0000/romfs/effect/a.ptc", crate::testing::ptcl_bytes());
        assert_eq!(holder, Holder::Ptcl);
    }

    #[test]
    fn bclim_by_footer_any_name() {
        let clim = clim_bytes(8, 8, Format::Rgba4);
        let (holder, _) = opens("0000/romfs/ui/a.bin", clim.clone());
        assert_eq!(holder, Holder::Clim);
        // a footer whose size does not match the file is no BCLIM
        let mut longer = clim;
        longer.extend([1, 2, 3, 4]);
        let dir = project_with(&[("0000/romfs/ui/a.bin", longer)]);
        assert!(TextureProject::open(dir.path()).unwrap().files().is_empty());
    }

    #[test]
    fn smdh_as_icn_opens() {
        let (holder, entries) = opens("0000/romfs/icon/a.icn", crate::testing::smdh_bytes());
        assert_eq!(holder, Holder::Icon);
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn a_packed_file_written_back_keeps_its_codec() {
        let path = "0000/romfs/a.arz";
        let packed = citrustool_archive::lz10::compress(&image_darc());
        let dir = project_with(&[(path, packed.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, mut image) = p.images(path).unwrap().remove(0);
        // the same picture again changes nothing on disk
        p.replace(path, &[(entry.clone(), image.clone())]).unwrap();
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), packed);
        image.pixels[0] = [255, 0, 0, 255];
        p.replace(path, &[(entry, image.clone())]).unwrap();
        let now = std::fs::read(dir.path().join(path)).unwrap();
        assert_eq!(
            citrustool_archive::wrap::detect(&now),
            Some(citrustool_archive::wrap::Wrap::Lz10)
        );
        assert_eq!(p.images(path).unwrap()[0].1, image);
    }

    pub(crate) const SZS: &str = "0000/romfs/ui/menu.szs";
    pub(crate) const LONE: &str = "0000/romfs/ui/logo.bflim";

    /// A Yaz0-packed SARC with a rotated BFLIM and a file of no texture, and a transposed ETC1
    /// BFLIM of its own.
    pub(crate) fn bflim_project() -> tempfile::TempDir {
        use crate::testing::flim_bytes;
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x10,
            &[
                ("timg/i.bflim", &flim_bytes(5, 20, Format::Rgba4, 4)),
                ("x.bin", b"plain"),
            ],
        );
        project_with(&[
            (SZS, citrustool_archive::yaz0::compress(&sarc)),
            (LONE, flim_bytes(20, 12, Format::Etc1, 8)),
        ])
    }

    #[test]
    fn bflim_in_sarc_opens() {
        use crate::flim;
        let dir = bflim_project();
        let p = TextureProject::open(dir.path()).unwrap();
        let member = format!("{SZS}::timg/i.bflim");
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(
            files,
            [
                (LONE.to_string(), Holder::Flim),
                (member.clone(), Holder::Flim)
            ]
        );
        let raw = citrustool_archive::members::read(dir.path(), &member).unwrap();
        let entries = p.entries(&member).unwrap();
        assert_eq!(
            (
                entries.len(),
                &entries[0].name[..],
                entries[0].width,
                entries[0].height
            ),
            (1, "i", 5, 20)
        );
        assert_eq!(entries[0].format, Format::Rgba4);
        let (_, image) = p.images(&member).unwrap().remove(0);
        assert_eq!(image, flim::decode(&raw).unwrap());
        let stored = p.stored(&member).unwrap();
        assert_eq!(
            stored.images,
            [Some(StoredImage {
                offset: 0,
                width: 32,
                height: 8,
                swizzle: flim::Swizzle::Rotate,
            })]
        );
        // the same image writes nothing; a lossy one keeps its bytes too
        let lone = std::fs::read(dir.path().join(LONE)).unwrap();
        let (entry, same) = p.images(LONE).unwrap().remove(0);
        p.replace(LONE, &[(entry, same)]).unwrap();
        assert_eq!(std::fs::read(dir.path().join(LONE)).unwrap(), lone);
        assert!(!p.changed(LONE));
        // a changed member is written back into the SARC, the other member kept
        let mut edited = image.clone();
        edited.pixels.swap(0, 99);
        p.replace(&member, &[(entries[0].clone(), edited.clone())])
            .unwrap();
        assert_eq!(p.images(&member).unwrap()[0].1, edited);
        let now = citrustool_archive::members::read(dir.path(), &member).unwrap();
        assert_eq!(&now[now.len() - 0x28..], &raw[raw.len() - 0x28..]);
        assert_eq!(
            citrustool_archive::members::read(dir.path(), &format!("{SZS}::x.bin")).unwrap(),
            b"plain"
        );
        assert!(p.changed(&member));
    }

    #[test]
    fn a_flim_entry_with_zeros_after_it_keeps_its_length() {
        use citrustool_archive::testing::garc_bytes;
        let mut flim = crate::testing::flim_bytes(8, 8, Format::Rgba4, 4);
        flim.extend([0u8; 8]);
        let garc = garc_bytes(0x0400, 4, &[vec![(0, flim.clone(), 0)]]);
        let dir = project_with(&[(GARC, garc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000");
        assert_eq!(p.holder(&path).unwrap(), Holder::Flim);
        let change = white(&p, &path);
        p.replace(&path, &[change]).unwrap();
        let now = citrustool_archive::members::read(dir.path(), &path).unwrap();
        assert_eq!(now.len(), flim.len());
        assert_eq!(&now[flim.len() - 8..], [0u8; 8]);
    }

    #[test]
    fn a_darc_lists_its_bflim_images() {
        let darc = darc_bytes(&[
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
            (
                "timg/b.bflim",
                crate::testing::flim_bytes(5, 20, Format::La8, 4),
            ),
        ]);
        let file = "0000/romfs/ui/both.arc";
        let dir = project_with(&[(file, darc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(files, [(file.to_string(), Holder::Darc)]);
        let names: Vec<(String, usize)> = p
            .images(file)
            .unwrap()
            .into_iter()
            .map(|(e, i)| (e.name, i.height))
            .collect();
        assert_eq!(names, [("a".to_string(), 8), ("b".to_string(), 20)]);
        let mut edited = p.images(file).unwrap().remove(1);
        edited.1.pixels.swap(0, 99);
        p.replace(file, &[edited.clone()]).unwrap();
        assert_eq!(p.images(file).unwrap()[1].1, edited.1);
    }

    #[test]
    fn a_refused_bflim_leaves_the_rest_of_its_darc() {
        let mut bad = crate::testing::flim_bytes(5, 20, Format::La8, 4);
        let at = bad.len() - 0x14 + 15;
        bad[at] = 1;
        let darc = darc_bytes(&[
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
            ("timg/b.bflim", bad),
        ]);
        let file = "0000/romfs/ui/both.arc";
        let dir = project_with(&[(file, darc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<String> = p.files().into_iter().map(|f| f.path).collect();
        assert_eq!(files, [file.to_string()]);
        let entries = p.entries(file).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "a");
        let change = white(&p, file);
        p.replace(file, std::slice::from_ref(&change)).unwrap();
        assert_eq!(p.images(file).unwrap()[0].1, change.1);
        assert_eq!(p.stored(file).unwrap().images.len(), 1);
    }

    /// A BG4 of BLZ-packed members `members` in the romfs of a fresh project.
    fn packed_bg4_project(members: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes};
        let packed: Vec<(String, Vec<u8>)> = members
            .iter()
            .map(|(name, plain)| (name.to_string(), blz_bytes(plain)))
            .collect();
        let specs: Vec<(&str, bool, &[u8])> = packed
            .iter()
            .map(|(name, b)| (name.as_str(), true, b.as_slice()))
            .collect();
        project_with(&[("0000/romfs/t.dat", bg4_bytes(&specs, 0, &[]))])
    }

    fn listing(p: &TextureProject) -> Vec<String> {
        p.files()
            .into_iter()
            .map(|f| format!("{} {:?} {}", f.path, f.holder, f.changed))
            .collect()
    }

    #[test]
    fn a_cached_texture_scan_unpacks_no_cgfx_or_icon_member() {
        use citrustool_archive::wrap;
        let cgfx = cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 0)], &[]);
        let dir = packed_bg4_project(&[
            ("m.bcres", cgfx),
            ("icon.bin", crate::testing::smdh_bytes()),
            ("f.bcfnt", crate::testing::font_bytes(0x41)),
            ("banner.bin", crate::testing::cbmd_bytes(&[], &[0; 0x40])),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold.len(), 4, "{cold:?}");
        let (before, _) = wrap::unpacked_so_far();
        let warm = listing(&p);
        let unpacks = wrap::unpacked_so_far().0 - before;
        assert_eq!(warm, cold);
        assert_eq!(unpacks, 0, "judged from the cached heads");
    }

    #[test]
    fn a_short_cgfx_head_still_asks_for_more() {
        // a header of 0x60 bytes: DATA lies past the cached head of 0x40
        let cgfx = cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 0)], &[]);
        let mut wide = cgfx[..0x14].to_vec();
        wide[6..8].copy_from_slice(&0x60u16.to_le_bytes());
        wide.resize(0x60, 0);
        wide.extend(&cgfx[0x14..]);
        let size = wide.len() as u32;
        wide[0x0C..0x10].copy_from_slice(&size.to_le_bytes());
        assert!(cgfx_has(&wide));
        let dir = packed_bg4_project(&[("m.bcres", wide)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold, ["0000/romfs/t.dat::m.bcres Cgfx false"]);
        assert_eq!(
            listing(&p),
            cold,
            "a head too short is read again, never dropped"
        );
    }

    #[test]
    fn a_cached_member_packed_again_as_blz_is_judged_as_without_the_cache() {
        use citrustool_archive::{blz, testing::blz_bytes};
        // a BLZ stream of a CGFX that leaves its first 0x40 bytes raw: the cached head shows a
        // whole CGFX header with a texture count
        let mut cgfx = cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 0)], &[]);
        cgfx.extend(std::iter::repeat_n(0u8, 0x400));
        let size = cgfx.len() as u32;
        cgfx[0x0C..0x10].copy_from_slice(&size.to_le_bytes());
        let mut inner = cgfx[..0x40].to_vec();
        inner.extend(blz_bytes(&cgfx[0x40..]));
        assert_eq!(blz::decompress(&inner).unwrap(), cgfx);
        assert_eq!(cgfx_known(&inner[..0x40]), Some(true));
        let dir = packed_bg4_project(&[("m.bcres", inner)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold, ["0000/romfs/t.dat::m.bcres PackedCgfx false"]);
        assert_eq!(
            listing(&p),
            cold,
            "the BLZ inside is seen as without the cache"
        );
    }

    #[test]
    fn a_cached_nested_scan_lists_each_member_once() {
        use citrustool_archive::testing::sarc_bytes;
        let cgfx = cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 0)], &[]);
        let clim = clim_bytes(8, 8, Format::Rgba4);
        let mut tail = b"0123456789abcdef".repeat(8);
        tail.push(1);
        for order in [[0, 1, 2], [1, 0, 2], [2, 1, 0]] {
            let files = [
                ("a.bcres", cgfx.as_slice()),
                ("b.bclim", clim.as_slice()),
                ("c.bin", tail.as_slice()),
            ];
            let sarc = sarc_bytes(false, 4, &order.map(|i| files[i]));
            let dir = packed_bg4_project(&[("s.sarc", sarc)]);
            let p = TextureProject::open(dir.path()).unwrap();
            let cold = listing(&p);
            assert_eq!(cold.len(), 2, "{cold:?}");
            let warm = listing(&p);
            assert_eq!(warm, cold, "{order:?}");
        }
    }

    #[test]
    fn a_layout_footer_is_found_in_a_longer_tail() {
        let clim = clim_bytes(64, 64, Format::Rgba4);
        let flim = crate::testing::flim_bytes(64, 64, Format::Rgba4, 4);
        for (b, want) in [(clim, Holder::Clim), (flim, Holder::Flim)] {
            let head = &b[..0x40];
            let tail = b[b.len() - 0x100..].to_vec();
            let got = Holder::by_content("", head, b.len() as u64, || tail.clone());
            assert_eq!(got, Some(want));
        }
    }

    #[test]
    fn a_cached_texture_scan_reads_no_layout_image_whole() {
        use citrustool_archive::testing::sarc_bytes;
        use citrustool_archive::wrap;
        let clim = clim_bytes(32, 32, Format::Rgba4);
        let flim = crate::testing::flim_bytes(32, 32, Format::Rgba4, 4);
        let cgfx = cgfx_bytes(&[("skin", 8, 8, Format::Rgba8, 0)], &[]);
        // a sibling that is no image and ends in zeros
        let mut blob = b"0123456789abcdef".repeat(16);
        blob.extend([0u8; 0x10]);
        let sarc = sarc_bytes(
            false,
            4,
            &[("a.bclim", &clim), ("b.bin", &blob), ("c.bcres", &cgfx)],
        );
        let dir = packed_bg4_project(&[
            ("a.bclim", clim.clone()),
            ("b.bflim", flim),
            ("s.sarc", sarc),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold.len(), 4, "{cold:?}");
        let (before, _) = wrap::unpacked_so_far();
        let warm = listing(&p);
        let unpacks = wrap::unpacked_so_far().0 - before;
        assert_eq!(warm, cold);
        assert_eq!(
            unpacks, 0,
            "images judged from the cached footer and length"
        );
    }

    #[test]
    fn a_cached_image_whose_pixels_start_like_a_codec_is_not_read_whole() {
        use citrustool_archive::wrap;
        let mut members = Vec::new();
        for first in [0x10u8, 0x11, 0x40] {
            let mut clim = clim_bytes(32, 32, Format::Rgba4);
            clim[0] = first;
            members.push((format!("{first:x}.bclim"), clim));
        }
        let members: Vec<(&str, Vec<u8>)> = members
            .iter()
            .map(|(n, b)| (n.as_str(), b.clone()))
            .collect();
        let dir = packed_bg4_project(&members);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold.len(), 3, "{cold:?}");
        let (before, _) = wrap::unpacked_so_far();
        let warm = listing(&p);
        let unpacks = wrap::unpacked_so_far().0 - before;
        assert_eq!(warm, cold);
        assert_eq!(unpacks, 0, "judged from the cached footer and length");
    }

    #[test]
    fn a_cached_scan_reads_no_member_whole_for_zeros_at_its_end() {
        use citrustool_archive::testing::{pack_bytes, sarc_bytes};
        use citrustool_archive::wrap;
        // a CLIM followed by a pack's zeros (up to 0x80 of them), and a blob that ends in zeros
        let clim = clim_bytes(32, 32, Format::Rgba4);
        let pack = pack_bytes(b"PK", 0x80, &[&clim, b"other"]);
        let mut blob = b"0123456789abcdef".repeat(16);
        blob.extend([0u8; 0x100]);
        let sarc = sarc_bytes(false, 4, &[("pk.bin", &pack), ("z.bin", &blob)]);
        let dir = packed_bg4_project(&[("s.sarc", sarc), ("z.bin", blob.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold.len(), 1, "{cold:?}");
        let (before, _) = wrap::unpacked_so_far();
        let warm = listing(&p);
        let unpacks = wrap::unpacked_so_far().0 - before;
        assert_eq!(warm, cold);
        assert_eq!(unpacks, 0, "the cached tail reaches past a pack's zeros");
    }

    #[test]
    fn a_cached_container_whose_end_looks_like_blz_is_not_read_whole() {
        use citrustool_archive::testing::sarc_bytes;
        use citrustool_archive::{blz, wrap};
        let clim = clim_bytes(32, 32, Format::Rgba4);
        // a last member whose last 8 bytes read as a BLZ footer with a raw prefix of more than
        // 16 bytes: unpacked, its first bytes would be the ones the head shows
        let mut odd = b"0123456789abcdef".repeat(8);
        odd.extend(((8u32 << 24) | 0x40).to_le_bytes());
        odd.extend(0x10u32.to_le_bytes());
        let sarc = sarc_bytes(false, 4, &[("a.bclim", &clim), ("z.bin", &odd)]);
        assert!(blz::footer_of(&sarc).is_some_and(|f| f.prefix >= 16));
        let dir = packed_bg4_project(&[("s.sarc", sarc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold.len(), 1, "{cold:?}");
        let (before, _) = wrap::unpacked_so_far();
        let warm = listing(&p);
        let unpacks = wrap::unpacked_so_far().0 - before;
        assert_eq!(warm, cold);
        assert_eq!(unpacks, 0, "a BLZ end that cannot make a holder");
    }

    #[test]
    fn a_cached_scan_of_a_darc_unpacks_none_of_its_packed_members() {
        use citrustool_archive::wrap;
        let blob = b"0123456789abcdef".repeat(64);
        let darc = darc_bytes(&[
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4)),
            ("x/b.bin", lz11::compress(&blob)),
        ]);
        let file = "0000/romfs/ui/a.arc";
        let dir = project_with(&[(file, darc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold, [format!("{file} Darc false")]);
        let (before, _) = wrap::unpacked_so_far();
        let warm = listing(&p);
        let unpacks = wrap::unpacked_so_far().0 - before;
        assert_eq!(warm, cold);
        assert_eq!(unpacks, 0, "the DARC's walk is cached too");
    }

    #[test]
    fn a_cached_member_packed_again_as_cx_lh_is_judged_as_without_the_cache() {
        use citrustool_archive::lh;
        let font = crate::testing::font_bytes(0x41);
        let smdh = crate::testing::smdh_bytes();
        let darc = darc_bytes(&[("timg/a.bclim", clim_bytes(8, 8, Format::Rgba4))]);
        let mut smdh = smdh;
        smdh.iter_mut()
            .enumerate()
            .skip(4)
            .for_each(|(i, b)| *b = (i * 7 % 251) as u8);
        let packed: Vec<(String, Vec<u8>)> = [("f.bin", font), ("i.bin", smdh), ("d.bin", darc)]
            .into_iter()
            .map(|(n, b)| (n.to_string(), lh::compress(&b)))
            .collect();
        for (_, b) in &packed {
            // longer than the cached head, and the trees reach past it
            assert!(b.len() > 0x40 && lh::head_need(b, b.len()).is_some_and(|n| n > 0x40));
        }
        // stored LZ11-packed: the walk unpacks that, the CX LH stream inside stays as it is
        let packed: Vec<(String, Vec<u8>)> = packed
            .into_iter()
            .map(|(n, b)| (n, citrustool_archive::lz11::compress(&b)))
            .collect();
        // in a SARC with room to pack: the LH streams themselves do not shrink
        let fill = vec![0u8; 0x4000];
        let mut files: Vec<(&str, &[u8])> = packed
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        files.push(("fill.bin", &fill));
        let sarc = citrustool_archive::testing::sarc_bytes(false, 4, &files);
        let dir = packed_bg4_project(&[("s.sarc", sarc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        assert_eq!(cold.len(), 3, "{cold:?}");
        assert_eq!(listing(&p), cold);
    }

    #[test]
    fn a_cached_texture_named_packed_with_a_blz_end_is_judged_as_without_the_cache() {
        use citrustool_archive::{blz, testing::blz_bytes, wrap};
        // a BLZ stream with a raw prefix of 0x40 bytes, named as a packed texture: the name-based
        // packed image check reads the whole member
        let plain = b"0123456789abcdef".repeat(64);
        let mut inner = plain[..0x40].to_vec();
        inner.extend(blz_bytes(&plain[0x40..]));
        assert!(blz::footer_of(&inner).is_some_and(|f| f.prefix >= 16));
        let dir = packed_bg4_project(&[("a_texture.lz", inner)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let cold = listing(&p);
        let (before, _) = wrap::unpacked_so_far();
        assert_eq!(listing(&p), cold);
        assert_eq!(
            wrap::unpacked_so_far().0 - before,
            1,
            "shown as without the cache"
        );
    }
}
