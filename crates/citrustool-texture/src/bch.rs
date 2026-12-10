//! BCH textures (read only): the textures of a BCH as CGFX textures, through `citrustool-h3d`.
//! Only the compat values whose texture slot `citrustool-h3d` reads ([`h3d::support`]) give
//! textures; changing them is not supported yet.

use citrustool_h3d::{self as h3d, Bch, Slot, Support};

use crate::TextureError;
use crate::cgfx::CgfxTexture;
use crate::pica::Format;

/// The bytes of a BCH's start that tell whether it has textures: the longest header (0x44) and
/// the content header up to the texture slot's count.
pub const HEAD: usize = 0x80;

/// The textures of the BCH that `bytes` start with, in the order of its texture slot; their
/// offsets count from the start of `bytes`. A texture item that does not read is left out (one
/// bad item fails only itself), and so is any past a decoded size of
/// [`h3d::texture::DECODED_PER_BYTE`] bytes per byte of `bytes`: items naming one image over
/// and over decode no more than the file could hold.
/// The textures of a BCH file that read, and those that do not (by name, with why): one
/// broken texture fails only itself.
#[derive(Debug, Clone, Default)]
pub struct BchTextures {
    pub textures: Vec<CgfxTexture>,
    pub failed: Vec<(String, String)>,
}

/// The textures of a BCH file that read ([`read`] says which do not).
pub fn textures(bytes: &[u8]) -> Result<Vec<CgfxTexture>, TextureError> {
    Ok(read(bytes)?.textures)
}

/// The textures of a BCH file. An error means its texture slot cannot be read at all.
pub fn read(bytes: &[u8]) -> Result<BchTextures, TextureError> {
    let bch = Bch::parse(bytes)?;
    let compat = bch.header().compat;
    if h3d::support(compat, Slot::Textures) != Support::Read {
        return Err(TextureError::Unsupported(format!(
            "textures of BCH compat {compat:#04x}"
        )));
    }
    let mut left = (bytes.len() as u64).saturating_mul(h3d::texture::DECODED_PER_BYTE);
    let mut out = BchTextures::default();
    for (name, t) in h3d::textures(&bch)? {
        let t = match t {
            Ok(t) => t,
            Err(e) => {
                out.failed.push((name, e.to_string()));
                continue;
            }
        };
        let Some(format) = Format::from_pica(u32::from(t.format)) else {
            let why = format!("its format {:#x} is not known", t.format);
            out.failed.push((t.name, why));
            continue;
        };
        let Some(rest) = left.checked_sub(h3d::texture::decoded_size(&t)) else {
            let why = "the textures decode to more than 8 bytes per byte of the file";
            out.failed.push((t.name, why.to_string()));
            continue;
        };
        left = rest;
        out.textures.push(CgfxTexture {
            name: t.name,
            width: usize::from(t.width),
            height: usize::from(t.height),
            format,
            levels: u32::from(t.levels),
            offset: t.offset as usize,
            size: t.size as usize,
        });
    }
    Ok(out)
}

/// Whether a BCH has textures this crate reads, from its first bytes (at least [`HEAD`] of
/// them tell): None when `head` is too short to tell.
pub fn has_textures(head: &[u8]) -> Option<bool> {
    if !h3d::is_bch(head) {
        return Some(false);
    }
    let compat = *head.get(4)?;
    let Some(len) = h3d::header_len(compat) else {
        return Some(false);
    };
    if h3d::support(compat, Slot::Textures) != Support::Read {
        return Some(false);
    }
    // the texture slot's count, at 3 × 12 + 4 into main
    if head.len() < len as usize + 3 * 12 + 8 {
        return None;
    }
    // header flag bit 1: relocated by a loader, its items cannot be read
    if len >= 0x3C && head[len as usize - 4] & 2 != 0 {
        return Some(false);
    }
    Some(h3d::head_count(head, Slot::Textures).is_some_and(|n| n > 0))
}

/// Whether `bytes` are a whole plain BCH by its own header: no BLZ, whatever its last bytes
/// look like. When they also end in a BLZ footer, the BCH must lie within its raw prefix:
/// a BCH reaching into the packed stream is packed.
pub fn plain_sound(bytes: &[u8]) -> bool {
    h3d::header(bytes).is_ok_and(|h| {
        citrustool_archive::blz::footer_of(bytes).is_none_or(|f| h.extent() as usize <= f.prefix)
    })
}

/// The bytes [`read_plain`] read of a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Plain {
    /// A plain BCH: the bytes up to its extent, and how many were read in all (its head and
    /// the last bytes of the file, which tell a BLZ stream, included).
    Bch(Vec<u8>, u64),
    /// A plain BCH whose extent is larger than the limit.
    TooLarge(u32),
    /// No plain BCH by its head: read the file as any other.
    Other,
}

/// Reads the plain BCH at the start of the file at `path` by the extent its header states: its
/// head, the file's last bytes (a BLZ footer whose raw prefix the BCH reaches past makes it a
/// packed file), then the rest of the extent. Whatever follows the extent is never read or
/// held, so `max` bounds the BCH, not the file. A file that is no BCH, or whose extent runs past
/// its end, is [`Plain::Other`].
pub fn read_plain(path: &std::path::Path, max: u64) -> std::io::Result<Plain> {
    use citrustool_archive::blz;
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = Vec::with_capacity(0x44);
    (&mut f).take(0x44).read_to_end(&mut head)?;
    let Some(extent) = h3d::is_bch(&head)
        .then(|| h3d::stated_extent(&head))
        .flatten()
    else {
        return Ok(Plain::Other);
    };
    if u64::from(extent) > len {
        return Ok(Plain::Other);
    }
    let mut tail = vec![0u8; blz::TAIL.min(len as usize)];
    f.seek(SeekFrom::Start(len - tail.len() as u64))?;
    f.read_exact(&mut tail)?;
    if blz::footer(&tail, len).is_some_and(|b| extent as usize > b.prefix) {
        return Ok(Plain::Other);
    }
    if u64::from(extent) > max {
        return Ok(Plain::TooLarge(extent));
    }
    let mut bytes = Vec::with_capacity(extent as usize);
    f.seek(SeekFrom::Start(0))?;
    f.take(u64::from(extent)).read_to_end(&mut bytes)?;
    if bytes.len() != extent as usize {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    let read = (head.len() + tail.len() + bytes.len()) as u64;
    Ok(Plain::Bch(bytes, read))
}

/// Drops whatever follows the extent of the BCH that `bytes` start with: a tail is not held.
pub fn trim(bytes: &mut Vec<u8>) {
    if h3d::is_bch(bytes)
        && let Some(extent) = h3d::stated_extent(bytes)
        && (extent as usize) < bytes.len()
    {
        bytes.truncate(extent as usize);
        bytes.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{self, Filter};
    use crate::pica::{self, Format};
    use crate::project::{Holder, TextureProject};
    use crate::testing::project_with;
    use citrus_core::output::Cancel;
    use citrustool_h3d::testing::bch;

    fn fixture(compat: u8) -> Vec<u8> {
        bch(
            compat,
            &[
                ("grass", 32, 16, 12, 2),
                ("sky", 8, 64, 0, 1),
                ("dirt", 16, 16, 4, 1),
            ],
        )
    }

    #[test]
    fn bch_textures_decode_like_cgfx() {
        for compat in [0x07, 0x21, 0x22] {
            let b = fixture(compat);
            let list = textures(&b).unwrap();
            let names: Vec<_> = list.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(names, ["grass", "sky", "dirt"]);
            let t = &list[0];
            assert_eq!(
                (t.width, t.height, t.format, t.levels),
                (32, 16, Format::Etc1, 2)
            );
            assert_eq!(t.size, pica::data_size(Format::Etc1, 32, 16, 2));
            let dir = project_with(&[("0000/romfs/m.bch", b.clone())]);
            let p = TextureProject::open(dir.path()).unwrap();
            let images = p.images("0000/romfs/m.bch").unwrap();
            for ((entry, image), t) in images.iter().zip(&list) {
                let level0 = t.width * t.height * t.format.bits() / 8;
                let want =
                    pica::decode(t.format, &b[t.offset..t.offset + level0], t.width, t.height)
                        .unwrap();
                assert_eq!((entry.name.as_str(), image), (t.name.as_str(), &want));
            }
            let levels = p.levels("0000/romfs/m.bch", "grass").unwrap();
            assert_eq!(levels.len(), 2);
            assert_eq!((levels[1].width, levels[1].height), (16, 8));
        }
    }

    #[test]
    fn import_into_a_bch_is_refused() {
        let dir = project_with(&[("0000/romfs/m.bch", fixture(0x22))]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, image) = p.images("0000/romfs/m.bch").unwrap().remove(1);
        let err = p
            .replace("0000/romfs/m.bch", &[(entry, image)])
            .unwrap_err();
        assert_eq!(err.to_string(), "BCH is read-only for now");
        let err = p.restore("0000/romfs/m.bch").unwrap_err();
        assert_eq!(err.to_string(), "BCH is read-only for now");
        assert_eq!(
            std::fs::read(dir.path().join("0000/romfs/m.bch")).unwrap(),
            fixture(0x22)
        );
    }

    #[test]
    fn aliased_bch_textures_decode_within_the_budget() {
        for shared_item in [true, false] {
            let b = citrustool_h3d::testing::aliased_textures(512, shared_item);
            let budget = h3d::texture::DECODED_PER_BYTE * b.len() as u64;
            let listed = textures(&b).unwrap();
            let decoded: u64 = listed
                .iter()
                .map(|t| {
                    (0..t.levels)
                        .map(|l| ((t.width * t.height) >> (2 * l)) as u64 * 4)
                        .sum::<u64>()
                })
                .sum();
            assert!(decoded <= budget, "{shared_item}: {decoded} of {budget}");
            assert!(listed.len() < 64, "{shared_item}: {} listed", listed.len());
            let dir = project_with(&[("0000/romfs/m.bch", b.clone())]);
            let p = TextureProject::open(dir.path()).unwrap();
            let images = p.images("0000/romfs/m.bch").unwrap();
            let pixels: u64 = images
                .iter()
                .map(|(_, i)| (i.width * i.height) as u64 * 4)
                .sum();
            assert!(pixels <= budget, "{shared_item}: {pixels} of {budget}");
        }
    }

    #[test]
    fn a_bch_is_read_by_its_extent_not_its_tail() {
        let plain = fixture(0x22);
        let mut short = plain.clone();
        short.extend([0u8; 1000]);
        let dir = project_with(&[
            ("0000/romfs/s.bch", short),
            ("0000/romfs/big.bch", plain.clone()),
        ]);
        // a tail past 64 MiB, sparse: the BCH itself is small
        let big = dir.path().join("0000/romfs/big.bch");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&big)
            .unwrap()
            .set_len(65 << 20)
            .unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let (before, _) = crate::project::read_so_far();
        assert_eq!(p.entries("0000/romfs/big.bch").unwrap().len(), 3);
        assert_eq!(p.images("0000/romfs/big.bch").unwrap().len(), 3);
        let stored = p.stored("0000/romfs/big.bch").unwrap();
        assert_eq!(stored.bytes, plain, "the extent only");
        let (after, _) = crate::project::read_so_far();
        assert!(after - before < 1 << 20, "{} bytes read", after - before);
        // a short tail is not held either
        assert_eq!(p.stored("0000/romfs/s.bch").unwrap().bytes, plain);
    }

    #[test]
    fn a_bch_texture_lists_and_exports_as_png() {
        let plain = fixture(0x21);
        let packed = citrustool_archive::lz11::compress(&plain);
        let camelot = citrustool_archive::camelot::compress(&plain).unwrap();
        let empty = bch(0x22, &[]);
        let dir = project_with(&[
            ("0000/romfs/a/m.bch", plain.clone()),
            ("0000/romfs/a/p.bin", packed),
            ("0000/romfs/a/c.bin", camelot),
            ("0000/romfs/a/none.bch", empty),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<_> = p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(
            files,
            [
                ("0000/romfs/a/c.bin".to_string(), Holder::PackedBch),
                ("0000/romfs/a/m.bch".to_string(), Holder::Bch),
                ("0000/romfs/a/p.bin".to_string(), Holder::PackedBch),
            ]
        );
        for (path, _) in &files {
            assert_eq!(p.entries(path).unwrap().len(), 3, "{path}");
            let stored = p.stored(path).unwrap();
            assert_eq!(stored.bytes, plain);
            assert_eq!(
                stored.images[1].unwrap().offset,
                textures(&plain).unwrap()[1].offset
            );
        }
        let out = tempfile::tempdir().unwrap();
        let report =
            folder::export(&p, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        assert_eq!((report.files, report.textures), (3, 9));
        let mut pngs = Vec::new();
        crate::project::walk(out.path(), "", &mut pngs);
        assert_eq!(pngs.iter().filter(|p| p.ends_with(".png")).count(), 9);
    }

    #[test]
    fn bch_members_of_a_container_list_and_decode() {
        let plain = fixture(0x21);
        let camelot = citrustool_archive::camelot::compress(&plain).unwrap();
        let narc = citrustool_archive::testing::narc_bytes(
            false,
            false,
            4,
            &[("a", &plain), ("b", &camelot)],
        );
        let dir = project_with(&[("0000/romfs/m.narc", narc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files = p.files();
        // a container unpacks its members' codecs as it reads them: both are plain BCH here
        let holders: Vec<_> = files.iter().map(|f| f.holder).collect();
        assert_eq!(holders, [Holder::Bch, Holder::Bch]);
        for f in &files {
            assert!(f.path.starts_with("0000/romfs/m.narc::"), "{}", f.path);
            let images = p.images(&f.path).unwrap();
            assert_eq!(images.len(), 3);
            let t = &textures(&plain).unwrap()[2];
            let level0 = t.width * t.height * t.format.bits() / 8;
            let direct = pica::decode(
                t.format,
                &plain[t.offset..t.offset + level0],
                t.width,
                t.height,
            )
            .unwrap();
            assert_eq!(images[2].1, direct);
        }
    }

    #[test]
    fn a_bch_reaching_into_a_blz_stream_is_no_plain_bch() {
        // a BLZ footer after the BCH whose raw prefix ends 16 bytes before the BCH's extent
        let b = fixture(0x22);
        let n = b.len() + 8;
        let prefix = b.len() - 16;
        let mut packed = b.clone();
        packed.extend((8u32 << 24 | (n - prefix) as u32).to_le_bytes());
        packed.extend(4u32.to_le_bytes());
        assert!(citrustool_archive::blz::footer_of(&packed).is_some());
        assert!(!plain_sound(&packed));
        // a footer whose raw prefix holds the whole BCH leaves it plain
        let mut b = fixture(0x22);
        b.extend(citrustool_archive::blz::compress(&[0; 0x400]).unwrap());
        assert!(plain_sound(&b));
    }

    #[test]
    fn a_relocated_bch_is_not_listed() {
        let mut b = fixture(0x22);
        b[0x40] |= 2;
        assert_eq!(has_textures(&b[..HEAD]), Some(false));
        let dir = project_with(&[("0000/romfs/m.bch", b)]);
        assert!(TextureProject::open(dir.path()).unwrap().files().is_empty());
    }

    #[test]
    fn restoring_reads_only_a_head() {
        let big = crate::testing::cgfx_bytes(&[("big", 512, 512, Format::Rgba8, 1)], &[]);
        assert!(big.len() > 1 << 20);
        let dir = project_with(&[("0000/romfs/m.bcres", big)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (before, _) = crate::project::read_so_far();
        assert!(!p.restore("0000/romfs/m.bcres").unwrap());
        let (after, _) = crate::project::read_so_far();
        assert!(after - before < 64 << 10, "{} bytes read", after - before);
    }

    #[test]
    fn a_plain_bch_with_a_blz_looking_end_stays_a_bch() {
        // a BCH in front of packed zeros: BLZ of the BCH and the zeros, the BCH its raw prefix
        let plain = fixture(0x22);
        let mut b = plain.clone();
        b.extend(citrustool_archive::blz::compress(&[0; 0x400]).unwrap());
        assert!(citrustool_archive::blz::is_blz(&b));
        // the probe takes it for BLZ, the BCH's own header for a plain BCH: its bytes are the
        // same either way
        let probe = citrustool_archive::wrap::head(&b, b.len(), 16);
        assert!(matches!(
            probe,
            Some((citrustool_archive::wrap::Wrap::Blz, _))
        ));
        assert_eq!(Holder::of("m.bch", &b), Some(Holder::Bch));
        assert_eq!(textures(&b).unwrap(), textures(&plain).unwrap());
    }
}
