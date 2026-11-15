//! The layouts of a project: which archives hold them, reading one with its images and fonts, and
//! saving changes through the same backup and restore as the images.

use crate::bcfnt;
use crate::darc::{self, DarcFile};
use crate::layout::{self, Layout};
use crate::layout_anim::{self, LayoutAnim};
use crate::layout_draw::Assets;
use crate::layout_patch::{self, LayoutEdit};
use crate::pica::{Format, Rgba};
use crate::project::{
    Holder, MAX_FILE, ORIGINALS, TextureProject, head, lz11_again, read_bounded, walk, write,
};
use crate::{TextureError, clim};

/// A layout of an archive and its size (None when its header does not read).
pub type LayoutSize = (String, Option<[f32; 2]>);

/// An archive of the project with layouts in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutFile {
    /// Project-relative.
    pub path: String,
    pub holder: Holder,
    /// Changed since unpacking (an original is kept).
    pub changed: bool,
    /// The layouts' paths in the archive.
    pub layouts: Vec<String>,
}

/// An animation that belongs to a layout, or to no layout of the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimEntry {
    /// Its path in the archive.
    pub member: String,
    /// Its name without the layout's.
    pub name: String,
    /// Named after no layout of the archive.
    pub other: bool,
}

fn base(member: &str) -> String {
    let file = member.rsplit('/').next().unwrap_or(member);
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_ascii_lowercase()
}

fn has_end(path: &str, end: &str) -> bool {
    path.to_ascii_lowercase().ends_with(end)
}

/// Whether an animation of this name can belong to the layout at `member`.
fn named_after(anim: &str, member: &str) -> bool {
    anim.strip_prefix(base(member).as_str())
        .is_some_and(|rest| rest.starts_with('_'))
}

/// A BCLIM as the GPU reads it: an image of alpha alone has no colour in it, so black.
fn gpu_image(bytes: &[u8]) -> Result<Rgba, TextureError> {
    let mut image = clim::decode(bytes)?;
    if matches!(clim::read(bytes)?.format, Format::A4 | Format::A8) {
        for p in &mut image.pixels {
            *p = [0, 0, 0, p[3]];
        }
    }
    Ok(image)
}

impl TextureProject {
    fn darc_of(&self, path: &str) -> Result<(Holder, Vec<u8>, Vec<u8>), TextureError> {
        let (holder, bytes) = self.read(path)?;
        if holder.is_cgfx() {
            return Err(TextureError::NotTexture(format!("{path}: no layouts")));
        }
        let archive = Self::archive(holder, bytes.clone())?;
        Ok((holder, bytes, archive))
    }

    /// The archives with layouts, by path. This unpacks every archive of the project.
    pub fn layout_files(&self) -> Vec<LayoutFile> {
        let mut out = Vec::new();
        for folder in &self.folders {
            let mut paths = Vec::new();
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut paths,
            );
            for path in paths {
                let name = path.rsplit('/').next().unwrap_or(&path);
                let Some(holder) = Holder::of(name, &head(&self.root.join(&path))) else {
                    continue;
                };
                if holder.is_cgfx() {
                    continue;
                }
                let Ok(layouts) = self.layouts(&path) else {
                    continue;
                };
                if !layouts.is_empty() {
                    out.push(LayoutFile {
                        changed: self.changed(&path),
                        path,
                        holder,
                        layouts,
                    });
                }
            }
        }
        out
    }

    /// The layouts in an archive, by their paths in it.
    pub fn layouts(&self, path: &str) -> Result<Vec<String>, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        Ok(darc::files(&archive)?
            .into_iter()
            .filter(|f| has_end(&f.path, ".bclyt"))
            .map(|f| f.path)
            .collect())
    }

    /// The layouts of the archive with their sizes, read from each layout's header only (None
    /// for one whose header does not read). The archive is read once.
    pub fn layout_sizes(&self, path: &str) -> Result<Vec<LayoutSize>, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        Ok(darc::files(&archive)?
            .into_iter()
            .filter(|f| has_end(&f.path, ".bclyt"))
            .map(|f| {
                let size = archive
                    .get(f.offset..f.offset + f.size)
                    .and_then(|b| layout::size(b).ok());
                (f.path, size)
            })
            .collect())
    }

    fn member(archive: &[u8], path: &str, inner: &str) -> Result<DarcFile, TextureError> {
        darc::files(archive)?
            .into_iter()
            .find(|f| f.path == inner)
            .ok_or_else(|| TextureError::NotTexture(format!("{path}::{inner}")))
    }

    /// The archive's members, in its table's order; a packed archive's as unpacked.
    pub fn layout_members(&self, path: &str) -> Result<Vec<darc::DarcFile>, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        darc::files(&archive)
    }

    /// The bytes of a member of the archive.
    pub fn layout_member(&self, path: &str, inner: &str) -> Result<Vec<u8>, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        let f = Self::member(&archive, path, inner)?;
        Ok(archive[f.offset..f.offset + f.size].to_vec())
    }

    /// The bytes of a layout.
    pub fn layout_bytes(&self, path: &str, inner: &str) -> Result<Vec<u8>, TextureError> {
        self.layout_member(path, inner)
    }

    /// A layout as read.
    pub fn layout(&self, path: &str, inner: &str) -> Result<Layout, TextureError> {
        layout::read(&self.layout_bytes(path, inner)?)
    }

    /// The images of the archive and the fonts of the project. An image or font that cannot be
    /// read is left out, and shows as missing.
    pub fn layout_assets(&self, path: &str) -> Result<Assets, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        let mut assets = Assets::default();
        for f in darc::files(&archive)? {
            if has_end(&f.path, ".bclim")
                && let Ok(image) = gpu_image(&archive[f.offset..f.offset + f.size])
            {
                let name = f.path.rsplit('/').next().unwrap_or(&f.path);
                assets.images.insert(name.to_ascii_lowercase(), image);
            }
        }
        for folder in &self.folders {
            let mut paths = Vec::new();
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut paths,
            );
            for rel in paths.iter().filter(|p| has_end(p, ".bcfnt")) {
                let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
                if assets.fonts.contains_key(&name) {
                    continue;
                }
                if let Ok(font) =
                    read_bounded(&self.root.join(rel)).and_then(|bytes| bcfnt::read(&bytes))
                {
                    assets.fonts.insert(name, font);
                }
            }
        }
        Ok(assets)
    }

    /// The animations of a layout, then those that belong to no layout of the archive.
    pub fn layout_anims(&self, path: &str, inner: &str) -> Result<Vec<AnimEntry>, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        let files = darc::files(&archive)?;
        let layouts: Vec<String> = files
            .iter()
            .filter(|f| has_end(&f.path, ".bclyt"))
            .map(|f| f.path.clone())
            .collect();
        let mut own = Vec::new();
        let mut others = Vec::new();
        for f in files.iter().filter(|f| has_end(&f.path, ".bclan")) {
            let anim = base(&f.path);
            // the longest fitting name; layouts of the same name share it
            let longest = layouts
                .iter()
                .filter(|l| named_after(&anim, l))
                .map(|l| base(l).len())
                .max();
            match longest {
                None => others.push(AnimEntry {
                    member: f.path.clone(),
                    name: anim,
                    other: true,
                }),
                Some(n) if named_after(&anim, inner) && base(inner).len() == n => {
                    own.push(AnimEntry {
                        member: f.path.clone(),
                        name: anim[n + 1..].to_string(),
                        other: false,
                    });
                }
                Some(_) => {}
            }
        }
        own.append(&mut others);
        Ok(own)
    }

    /// An animation as read.
    pub fn layout_anim(&self, path: &str, member: &str) -> Result<LayoutAnim, TextureError> {
        let (_, _, archive) = self.darc_of(path)?;
        let f = Self::member(&archive, path, member)?;
        layout_anim::read(&archive[f.offset..f.offset + f.size])
    }

    /// Writes `edits` to a layout, keeping the file's original. False when nothing changes.
    pub fn save_layout(
        &self,
        path: &str,
        inner: &str,
        edits: &[LayoutEdit],
    ) -> Result<bool, TextureError> {
        let (holder, bytes, archive) = self.darc_of(path)?;
        let f = Self::member(&archive, path, inner)?;
        let old = &archive[f.offset..f.offset + f.size];
        let new = layout_patch::apply(old, edits)?;
        if new == old {
            return Ok(false);
        }
        let out = lz11_again(holder, darc::replace(&archive, &f, &new)?);
        if out.len() as u64 > MAX_FILE {
            return Err(TextureError::format(
                "texture file",
                format!("{path} would be larger than 64 MiB"),
            ));
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        if !backup.is_file() {
            write(&backup, &bytes, false)?;
        }
        write(&self.inside(&self.root.join(path), path)?, &out, true)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_patch::PaneEdit;
    use crate::lz11;
    use crate::pica::Format;
    use crate::project::tests::project_with;
    use crate::testing::{
        TestKind, TestMaterial, TestPane, anim_bytes, clim_bytes, darc_bytes, font_bytes,
        layout_bytes,
    };

    const PLAIN: &str = "0000/romfs/Layout/menu.arc";
    const PACKED: &str = "0000/romfs/Layout/other_LZ.bin";

    fn layout(font: &[&str]) -> Vec<u8> {
        let mut root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
        root.children.push(TestPane::picture("pic", [4.0, 4.0]));
        layout_bytes(
            [20.0, 20.0],
            &["a.bclim"],
            font,
            &[TestMaterial::with_image("m", 0)],
            &root,
        )
    }

    fn archive() -> Vec<u8> {
        darc_bytes(&[
            ("anim/menu_in.bclan", anim_bytes(5, false, &[], &[])),
            ("anim/menu_sub_out.bclan", anim_bytes(6, false, &[], &[])),
            ("anim/lost.bclan", anim_bytes(7, false, &[], &[])),
            ("blyt/menu.bclyt", layout(&["f.bcfnt"])),
            ("blyt/menu_sub.bclyt", layout(&[])),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba8)),
            ("timg/alpha.bclim", clim_bytes(8, 8, Format::A8)),
        ])
    }

    fn sample() -> tempfile::TempDir {
        project_with(&[
            (PLAIN, archive()),
            (PACKED, lz11::compress(&archive())),
            (
                "0000/romfs/Layout/images.arc",
                darc_bytes(&[("timg/a.bclim", clim_bytes(8, 8, Format::Rgba8))]),
            ),
            ("0000/romfs/Font/F.BCFNT", font_bytes(0x41)),
        ])
    }

    fn moved(x: f32) -> LayoutEdit {
        LayoutEdit::Pane(PaneEdit {
            pane: "pic".into(),
            x: Some(x),
            ..PaneEdit::default()
        })
    }

    #[test]
    fn layout_members_lists_the_unpacked_archive() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let plain = p.layout_members(PLAIN).unwrap();
        let packed = p.layout_members(PACKED).unwrap();
        assert_eq!(plain, packed, "a packed archive lists what it holds");
        let paths: Vec<&str> = plain.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"blyt/menu.bclyt"), "{paths:?}");
        let archive = archive();
        for f in &plain {
            assert!(f.offset + f.size <= archive.len());
        }
        let layout = plain.iter().find(|f| f.path == "blyt/menu.bclyt").unwrap();
        assert_eq!(
            p.layout_member(PLAIN, "blyt/menu.bclyt").unwrap(),
            archive[layout.offset..layout.offset + layout.size]
        );
    }

    #[test]
    fn archives_with_layouts_are_found_packed_or_not() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let found = p.layout_files();
        let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, [PLAIN, PACKED]);
        assert_eq!(found[1].holder, Holder::PackedDarc);
        assert_eq!(found[0].layouts, ["blyt/menu.bclyt", "blyt/menu_sub.bclyt"]);
    }

    #[test]
    fn animations_go_to_the_layout_with_the_longest_fitting_name() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let of = |inner| {
            p.layout_anims(PLAIN, inner)
                .unwrap()
                .into_iter()
                .map(|e| (e.name, e.other))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of("blyt/menu.bclyt"),
            [("in".to_string(), false), ("lost".to_string(), true)]
        );
        assert_eq!(
            of("blyt/menu_sub.bclyt"),
            [("out".to_string(), false), ("lost".to_string(), true)]
        );
        assert_eq!(p.layout_anim(PLAIN, "anim/lost.bclan").unwrap().frames, 7);
    }

    #[test]
    fn assets_come_from_the_archive_and_the_whole_project() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let a = p.layout_assets(PLAIN).unwrap();
        assert!(a.images.contains_key("a.bclim"));
        assert!(a.fonts.contains_key("f.bcfnt"), "by a name in any case");
    }

    #[test]
    fn an_image_of_alpha_alone_has_no_colour() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let a = p.layout_assets(PLAIN).unwrap();
        assert!(
            a.images["alpha.bclim"]
                .pixels
                .iter()
                .all(|c| c[..3] == [0, 0, 0])
        );
    }

    #[test]
    fn a_saved_edit_keeps_the_original_and_restores_exactly() {
        for path in [PLAIN, PACKED] {
            let dir = sample();
            let p = TextureProject::open(dir.path()).unwrap();
            let before = std::fs::read(dir.path().join(path)).unwrap();
            assert!(
                p.save_layout(path, "blyt/menu.bclyt", &[moved(3.0)])
                    .unwrap()
            );
            assert!(p.changed(path));
            let l = p.layout(path, "blyt/menu.bclyt").unwrap();
            assert_eq!(l.panes[1].translate[0], 3.0);
            // the archive stays whole around it
            assert_eq!(
                p.layout(path, "blyt/menu_sub.bclyt").unwrap().panes[1].translate[0],
                0.0
            );
            assert!(
                p.layout_assets(path)
                    .unwrap()
                    .images
                    .contains_key("a.bclim")
            );
            assert!(p.restore(path).unwrap());
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
        }
    }

    #[test]
    fn an_edit_that_changes_nothing_writes_nothing() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(
            !p.save_layout(PLAIN, "blyt/menu.bclyt", &[moved(0.0)])
                .unwrap()
        );
        assert!(!dir.path().join(ORIGINALS).join(PLAIN).exists());
    }

    #[test]
    fn the_first_original_stays_through_later_edits() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        let before = std::fs::read(dir.path().join(PLAIN)).unwrap();
        p.save_layout(PLAIN, "blyt/menu.bclyt", &[moved(3.0)])
            .unwrap();
        p.save_layout(PLAIN, "blyt/menu.bclyt", &[moved(4.0)])
            .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join(ORIGINALS).join(PLAIN)).unwrap(),
            before
        );
    }

    #[test]
    fn paths_out_of_the_romfs_and_missing_members_are_refused() {
        let dir = sample();
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.layouts("../outside.arc").is_err());
        assert!(p.layouts("0000/exefs/x.arc").is_err());
        assert!(p.layout(PLAIN, "blyt/none.bclyt").is_err());
        assert!(
            p.layout(PLAIN, "timg/a.bclim").is_err(),
            "an image is no layout"
        );
    }

    #[test]
    fn a_broken_font_or_image_is_left_out() {
        let dir = project_with(&[
            (
                PLAIN,
                darc_bytes(&[
                    ("blyt/menu.bclyt", layout(&[])),
                    ("timg/a.bclim", vec![0; 16]),
                ]),
            ),
            ("0000/romfs/f.bcfnt", vec![1; 8]),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let a = p.layout_assets(PLAIN).unwrap();
        assert!(a.images.is_empty() && a.fonts.is_empty());
    }

    #[test]
    fn layouts_of_the_same_name_share_their_animations() {
        let dir = project_with(&[(
            PLAIN,
            darc_bytes(&[
                ("anim/menu_in.bclan", anim_bytes(5, false, &[], &[])),
                ("a/menu.bclyt", layout(&[])),
                ("b/menu.bclyt", layout(&[])),
            ]),
        )]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert_eq!(p.layout_anims(PLAIN, "a/menu.bclyt").unwrap().len(), 1);
        assert_eq!(p.layout_anims(PLAIN, "b/menu.bclyt").unwrap().len(), 1);
    }

    #[test]
    fn layout_sizes_lists_each_layout_with_its_size() {
        let dir = sample();
        let project = TextureProject::open(dir.path()).unwrap();
        assert_eq!(
            project.layout_sizes(PLAIN).unwrap(),
            vec![
                ("blyt/menu.bclyt".to_string(), Some([20.0, 20.0])),
                ("blyt/menu_sub.bclyt".to_string(), Some([20.0, 20.0])),
            ]
        );
    }
}
