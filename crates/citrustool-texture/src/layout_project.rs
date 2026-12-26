//! The layouts of a project: which archives hold them (a DARC, or any other container at any
//! depth), reading one with its images and fonts, and saving changes through the same backup and
//! restore as the images.

use std::collections::{BTreeMap, BTreeSet};

use citrustool_archive::container::{Member, Stated};
use citrustool_archive::members::{self, Opened, Step};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{Kind, address, sarc};

use crate::bcfnt;
use crate::darc::{self, DarcFile};
use crate::layout::{self, Layout};
use crate::layout_anim::{self, LayoutAnim};
use crate::layout_draw::Assets;
use crate::layout_patch::{self, LayoutEdit};
use crate::pica::{Format, Rgba};
use crate::project::{Holder, TextureProject, lz_again, read_bounded, walk};
use crate::{TextureError, clim};

/// A layout of an archive and its size (None when its header does not read).
pub type LayoutSize = (String, Option<[f32; 2]>);

/// An archive of the project with layouts in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutFile {
    /// Project-relative; an archive inside another one by its address.
    pub path: String,
    /// A DARC's holder; None for any other container.
    pub holder: Option<Holder>,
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

pub(crate) fn has_end(path: &str, end: &str) -> bool {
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

/// The kinds of a layout archive's members, by their magic.
const LAYOUT: &[u8] = b"CLYT";
const ANIM: &[u8] = b"CLAN";

/// An opened archive of layouts.
enum Held {
    /// A DARC a texture tool opens: its bytes as they are in the file, and unpacked.
    Darc {
        holder: Holder,
        bytes: Vec<u8>,
        archive: Vec<u8>,
        files: Vec<DarcFile>,
    },
    /// Any other container, its members read one by one.
    Other(Box<Opened>),
}

/// The members of a DARC of the kind `magic`: named so, or starting so under another name, as a
/// walk of the archive tells them.
fn darc_of_kind(archive: &[u8], files: &[DarcFile], end: &str, magic: &[u8]) -> Vec<String> {
    files
        .iter()
        .filter(|f| {
            let bytes = archive.get(f.offset..f.offset + f.size);
            has_end(&f.path, end) || bytes.is_some_and(|b| b.starts_with(magic))
        })
        .map(|f| f.path.clone())
        .collect()
}

/// The layouts of a DARC.
pub(crate) fn darc_layouts(archive: &[u8], files: &[DarcFile]) -> Vec<String> {
    darc_of_kind(archive, files, ".bclyt", LAYOUT)
}

/// Whether the member `m` of a container is of the kind `magic`: by its bytes, unpacked when they
/// start as a packed stream or the container's table calls them packed.
fn starts_as(opened: &mut Opened, m: &Member, magic: &[u8]) -> bool {
    let Ok(head) = opened.stored_part(m, 0, 0x100) else {
        return false;
    };
    match m.stated {
        Stated::Plain => return head.starts_with(magic),
        Stated::Packed(_) => {}
        Stated::Unsaid => {
            if head.starts_with(magic) {
                return true;
            }
            let len = usize::try_from(m.len()).unwrap_or(usize::MAX);
            if let Some((_, plain)) = wrap::head(&head, len, magic.len()) {
                return plain.starts_with(magic);
            }
            // code tables come before any data, and may be longer than the head
            if !matches!(wrap::by_type(&head), Some(Wrap::Lh | Wrap::Ndcf)) {
                return false;
            }
        }
    }
    opened
        .plain(m)
        .is_ok_and(|(_, plain)| plain.starts_with(magic))
}

/// How far the archive `other` is from `own` beside it, by their names (`EUR_en_large.arc`): 0
/// for the same region and language, 1 for one all share, 2 for another language.
fn distance(own: &str, other: &str) -> u8 {
    let name = |p: &str| {
        let file = p.rsplit('/').next().unwrap_or(p);
        file.split_once('.').map_or(file, |(n, _)| n).to_string()
    };
    let (own, other) = (name(own), name(other));
    let language = |n: &str| n.rsplit_once('_').map(|(l, _)| l.to_string());
    let region = |n: &str| n.split('_').next().map(str::to_string);
    if language(&own) == language(&other) {
        0
    } else if region(&own) != region(&other) {
        1
    } else {
        2
    }
}

impl Held {
    /// Its members, in its table's order: places in the unpacked archive, sizes as stored.
    fn members(&self) -> Vec<DarcFile> {
        match self {
            Held::Darc { files, .. } => files.clone(),
            Held::Other(o) => o
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| m.is_addressable())
                .map(|(entry, m)| DarcFile {
                    path: m.segment.clone(),
                    offset: m.range.start as usize,
                    size: m.len() as usize,
                    entry,
                })
                .collect(),
        }
    }

    /// The paths of the members with this ending, and of those that start with `magic` under
    /// another name or none.
    fn of_kind(&mut self, end: &str, magic: &[u8]) -> Vec<String> {
        match self {
            Held::Darc { archive, files, .. } => darc_of_kind(archive, files, end, magic),
            Held::Other(o) => {
                let all: Vec<Member> = o
                    .members
                    .iter()
                    .filter(|m| m.is_addressable())
                    .cloned()
                    .collect();
                all.into_iter()
                    .filter(|m| {
                        m.name.as_deref().is_some_and(|n| has_end(n, end)) || starts_as(o, m, magic)
                    })
                    .map(|m| m.segment)
                    .collect()
            }
        }
    }

    /// The unpacked bytes of the member `inner` of the archive at `path`.
    fn member(&mut self, path: &str, inner: &str) -> Result<Vec<u8>, TextureError> {
        let missing = || TextureError::NotTexture(format!("{path}::{inner}"));
        match self {
            Held::Darc { archive, files, .. } => {
                let f = files.iter().find(|f| f.path == inner).ok_or_else(missing)?;
                Ok(archive[f.offset..f.offset + f.size].to_vec())
            }
            Held::Other(o) => {
                let m = o.members.iter().find(|m| m.segment == inner).cloned();
                Ok(o.plain(&m.ok_or_else(missing)?)?.1)
            }
        }
    }

    /// The images by the names the layouts call them, in lower case. A SARC that keeps no names
    /// tells them by the hash of the name, which its layouts have.
    fn images(&mut self, path: &str) -> Vec<(String, String)> {
        let file = |p: &str| p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
        let named: Vec<(String, String)> = self
            .members()
            .into_iter()
            .filter(|f| has_end(&f.path, ".bclim"))
            .map(|f| (file(&f.path), f.path))
            .collect();
        let hashed = match self {
            Held::Other(o) if o.kind == Kind::Sarc => o.members.iter().any(|m| m.name.is_none()),
            _ => false,
        };
        if !hashed {
            return named;
        }
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        for inner in self.of_kind(".bclyt", LAYOUT) {
            let Ok(l) = self.member(path, &inner).and_then(|b| layout::read(&b)) else {
                continue;
            };
            for name in l.images {
                let segment = sarc::hash_segment(sarc::hash(name.as_bytes(), sarc::MULTIPLIER));
                out.insert(name.to_ascii_lowercase(), segment);
            }
        }
        out.retain(|_, segment| match self {
            Held::Other(o) => o.members.iter().any(|m| m.segment == *segment),
            Held::Darc { .. } => false,
        });
        out.extend(named);
        out.into_iter().collect()
    }
}

impl TextureProject {
    /// The archive at `path`, opened for its layouts.
    fn held(&self, path: &str) -> Result<Held, TextureError> {
        let not_darc = match self.read(path) {
            Ok((holder @ (Holder::Darc | Holder::PackedDarc), bytes)) => {
                let archive = Self::archive(holder, bytes.clone())?;
                let files = darc::files(&archive)?;
                return Ok(Held::Darc {
                    holder,
                    bytes,
                    archive,
                    files,
                });
            }
            Ok(_) => TextureError::NotTexture(format!("{path}: no layouts")),
            Err(e) => e,
        };
        // the way there is checked before anything else is opened
        self.garc_paths(path)?;
        match members::open_container(&self.root, path) {
            Ok(opened) => Ok(Held::Other(Box::new(opened))),
            Err(_) => Err(not_darc),
        }
    }

    /// The archives with layouts, those inside other containers too, by address. This unpacks
    /// every archive of the project, but GARCs: thousands of entries each, whose kinds the file
    /// list tells; [`Self::layouts`] opens one there too.
    pub fn layout_files(&self) -> Vec<LayoutFile> {
        self.layouts_listed(true)
    }

    /// The DARC files with layouts that are files of their own: what a front end lists when its
    /// file tree tells it what lies in containers (by its members' kinds) already.
    pub fn loose_layout_files(&self) -> Vec<LayoutFile> {
        self.layouts_listed(false)
    }

    fn layouts_listed(&self, inside: bool) -> Vec<LayoutFile> {
        let mut out = Vec::new();
        let kept = citrustool_archive::members::kept_files(&self.root);
        for folder in &self.folders {
            let mut paths = Vec::new();
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut paths,
            );
            for path in paths {
                let full = self.root.join(&path);
                let holder = self.holder_of(&path, &full);
                let darc = matches!(holder, Some(Holder::Darc | Holder::PackedDarc));
                if darc
                    && let Some(layouts) = self.layouts_judged(&path, &full)
                    && !layouts.is_empty()
                {
                    out.push(LayoutFile {
                        changed: self.changed_given(&path, kept.as_ref()),
                        path: path.clone(),
                        holder,
                        layouts,
                    });
                }
                // a model, an image or a font is no container
                if inside && (darc || holder.is_none()) && members::may_walk(&full) {
                    self.layouts_inside(&path, darc, &mut out);
                }
            }
        }
        self.save_verdicts(false);
        out
    }

    /// The archives with layouts in the container `path`, itself among them unless its own
    /// layouts are `listed` already: told by the layouts' magic, at any depth.
    fn layouts_inside(&self, path: &str, listed: bool, out: &mut Vec<LayoutFile>) {
        let mut found: Vec<(String, Vec<String>)> = Vec::new();
        let mut visit = |m: &members::Seen| {
            if !m.head.starts_with(LAYOUT) {
                return Step::Enter;
            }
            if let Some(archive) = address::parent(m.address)
                && !(listed && archive == path)
            {
                let inner = m.address[archive.len() + address::JOIN.len()..].to_string();
                match found.iter_mut().find(|(a, _)| a == archive) {
                    Some((_, layouts)) => layouts.push(inner),
                    None => found.push((archive.to_string(), vec![inner])),
                }
            }
            Step::Skip
        };
        if members::walk(&self.root, path, &mut visit).is_err() || found.is_empty() {
            return;
        }
        let changed = members::changed_addresses_until(&self.root, path, &|| false)
            .ok()
            .flatten()
            .unwrap_or_default();
        out.extend(found.into_iter().map(|(at, layouts)| LayoutFile {
            changed: if at == path {
                !changed.is_empty()
            } else {
                changed.contains(&at)
            },
            path: at,
            holder: None,
            layouts,
        }));
    }

    /// The layouts in an archive, by their paths in it.
    pub fn layouts(&self, path: &str) -> Result<Vec<String>, TextureError> {
        Ok(self.held(path)?.of_kind(".bclyt", LAYOUT))
    }

    /// The layouts of the archive with their sizes, read from each layout's header only (None
    /// for one whose header does not read). The archive is read once.
    pub fn layout_sizes(&self, path: &str) -> Result<Vec<LayoutSize>, TextureError> {
        let mut held = self.held(path)?;
        let layouts = held.of_kind(".bclyt", LAYOUT);
        Ok(layouts
            .into_iter()
            .map(|inner| {
                let bytes = held.member(path, &inner);
                let size = bytes.ok().and_then(|b| layout::size(&b).ok());
                (inner, size)
            })
            .collect())
    }

    /// The archive's members, in its table's order; a packed archive's as unpacked.
    pub fn layout_members(&self, path: &str) -> Result<Vec<DarcFile>, TextureError> {
        Ok(self.held(path)?.members())
    }

    /// The bytes of a member of the archive.
    pub fn layout_member(&self, path: &str, inner: &str) -> Result<Vec<u8>, TextureError> {
        self.held(path)?.member(path, inner)
    }

    /// The bytes of a layout.
    pub fn layout_bytes(&self, path: &str, inner: &str) -> Result<Vec<u8>, TextureError> {
        self.layout_member(path, inner)
    }

    /// A layout as read.
    pub fn layout(&self, path: &str, inner: &str) -> Result<Layout, TextureError> {
        layout::read(&self.layout_bytes(path, inner)?)
    }

    /// The images of the archive (what its layouts miss there, from the archives beside it) and
    /// the fonts of the project. An image or font that cannot be read is left out, and shows as
    /// missing.
    pub fn layout_assets(&self, path: &str) -> Result<Assets, TextureError> {
        let mut held = self.held(path)?;
        let mut assets = Assets::default();
        for (name, inner) in held.images(path) {
            if let Ok(image) = held.member(path, &inner).and_then(|b| gpu_image(&b)) {
                let place = match &held {
                    Held::Darc { .. } => path.to_string(),
                    Held::Other(_) => format!("{path}{}{inner}", address::JOIN),
                };
                assets.places.insert(name.clone(), place);
                assets.images.insert(name, image);
            }
        }
        self.images_beside(path, &mut held, &mut assets);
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

    /// Adds the images the layouts of the archive at `path` name but the archive has not: an
    /// e-manual keeps its pages, their images per language and the shared images in DARCs side by
    /// side; Mario Party: Island Tour keeps a pack's images with words in them in an LCPK per
    /// language beside the pack.
    fn images_beside(&self, path: &str, held: &mut Held, assets: &mut Assets) {
        let Some((around, _)) = path.rsplit_once(address::JOIN) else {
            return;
        };
        let mut wanted = BTreeSet::new();
        for inner in held.of_kind(".bclyt", LAYOUT) {
            if let Ok(l) = held.member(path, &inner).and_then(|b| layout::read(&b)) {
                wanted.extend(l.images.iter().map(|n| n.to_ascii_lowercase()));
            }
        }
        wanted.retain(|n| !assets.images.contains_key(n));
        if wanted.is_empty() {
            return;
        }
        let mut packs = self.packs_beside(around);
        packs.insert(0, around.to_string());
        // an archive of the same name belongs to this one, wherever it lies: only what none of
        // those has comes from an archive of another name
        for same in [true, false] {
            for pack in &packs {
                if wanted.is_empty() {
                    return;
                }
                self.images_in(pack, path, same, &mut wanted, assets);
            }
        }
    }

    /// Moves the images `wanted` from the named DARCs of the container `up` to `assets`: from
    /// those named as the archive `path` (which is itself left out) with `same`, else from the
    /// others, by how near the names are.
    fn images_in(
        &self,
        up: &str,
        path: &str,
        same: bool,
        wanted: &mut BTreeSet<String>,
        assets: &mut Assets,
    ) {
        let at = |m: &Member| format!("{up}{}{}", address::JOIN, m.segment);
        let own = path.rsplit_once(address::JOIN).map_or(path, |(_, o)| o);
        let Ok(mut around) = members::open_container(&self.root, up) else {
            return;
        };
        // without names nothing says which archives belong together
        let mut beside: Vec<Member> = around
            .members
            .iter()
            .filter(|m| m.is_addressable() && m.name.is_some() && at(m) != path)
            .filter(|m| (m.segment == own) == same)
            .cloned()
            .collect();
        beside.sort_by_key(|m| distance(own, &m.segment));
        for m in beside {
            if wanted.is_empty() {
                return;
            }
            if !starts_as(&mut around, &m, b"darc") {
                continue;
            }
            let Ok((_, archive)) = around.plain(&m) else {
                continue;
            };
            for f in darc::files(&archive).unwrap_or_default() {
                let name = f.path.rsplit('/').next().unwrap_or(&f.path);
                let name = name.to_ascii_lowercase();
                if wanted.contains(&name)
                    && let Ok(image) = gpu_image(&archive[f.offset..f.offset + f.size])
                {
                    wanted.remove(&name);
                    assets.places.insert(name.clone(), at(&m));
                    assets.images.insert(name, image);
                }
            }
        }
    }

    /// The files that go with the pack `up`, a file of its own: `<pack>.zdat` with its language
    /// packs `<pack>_<region>_<language>.lcdt` (English first, so that every pack shows in one
    /// language), and a language pack with its pack.
    fn packs_beside(&self, up: &str) -> Vec<String> {
        let (folder, file) = up.rsplit_once('/').unwrap_or(("", up));
        let Some((stem, end)) = file
            .rsplit_once('.')
            .filter(|_| !up.contains(address::JOIN))
        else {
            return Vec::new();
        };
        // the pack a language pack is named after
        let pack_of = |stem: &str| -> Option<String> {
            let (rest, _) = stem.rsplit_once('_')?;
            rest.rsplit_once('_').map(|(pack, _)| pack.to_string())
        };
        if end == "lcdt" {
            let pack = pack_of(stem).map(|p| format!("{folder}/{p}.zdat"));
            return pack.into_iter().collect();
        }
        let Ok(files) = std::fs::read_dir(self.root.join(folder)) else {
            return Vec::new();
        };
        let mut packs: Vec<String> = files
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                n.strip_suffix(".lcdt")
                    .is_some_and(|n| pack_of(n).as_deref() == Some(stem))
            })
            .collect();
        packs.sort_by_key(|n| (!n.ends_with("_English.lcdt"), n.clone()));
        packs.iter().map(|n| format!("{folder}/{n}")).collect()
    }

    /// The animations of a layout, then those that belong to no layout of the archive.
    pub fn layout_anims(&self, path: &str, inner: &str) -> Result<Vec<AnimEntry>, TextureError> {
        let mut held = self.held(path)?;
        let layouts = held.of_kind(".bclyt", LAYOUT);
        let mut own = Vec::new();
        let mut others = Vec::new();
        for member in held.of_kind(".bclan", ANIM) {
            let anim = base(&member);
            // the longest fitting name; layouts of the same name share it
            let longest = layouts
                .iter()
                .filter(|l| named_after(&anim, l))
                .map(|l| base(l).len())
                .max();
            match longest {
                None => others.push(AnimEntry {
                    member,
                    name: anim,
                    other: true,
                }),
                Some(n) if named_after(&anim, inner) && base(inner).len() == n => {
                    own.push(AnimEntry {
                        member,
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
        layout_anim::read(&self.layout_member(path, member)?)
    }

    /// Writes `edits` to a layout, keeping the file's original. False when nothing changes.
    pub fn save_layout(
        &self,
        path: &str,
        inner: &str,
        edits: &[LayoutEdit],
    ) -> Result<bool, TextureError> {
        let mut held = self.held(path)?;
        let old = held.member(path, inner)?;
        let new = layout_patch::apply(&old, edits)?;
        if new == old {
            return Ok(false);
        }
        match held {
            Held::Darc {
                holder,
                bytes,
                archive,
                files,
            } => {
                let f = files.iter().find(|f| f.path == inner);
                let f = f.ok_or_else(|| TextureError::NotTexture(format!("{path}::{inner}")))?;
                let out = lz_again(holder, &bytes, darc::replace(&archive, f, &new)?)?;
                self.store(path, &bytes, &out)
            }
            Held::Other(_) => {
                let at = format!("{path}{}{inner}", address::JOIN);
                Ok(members::write(&self.root, &at, &new)?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_patch::PaneEdit;
    use crate::lz11;
    use crate::pica::Format;
    use crate::project::ORIGINALS;
    use crate::project::tests::project_with;
    use crate::testing::{
        TestKind, TestMaterial, TestPane, anim_bytes, clim_bytes, darc_bytes, font_bytes,
        layout_bytes,
    };
    use citrustool_archive::sarc;
    use citrustool_archive::testing::{narc_bytes, sarc_bytes};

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
        assert_eq!(found[1].holder, Some(Holder::PackedDarc));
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

    const NARC: &str = "0000/romfs/LayoutData/wipe.szs";
    const SARC: &str = "0000/romfs/UI/menu.sarc";

    /// The members of [`archive`] as another container packs them.
    fn members() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("anim/menu_in.bclan", anim_bytes(5, false, &[], &[])),
            ("blyt/menu.bclyt", layout(&["f.bcfnt"])),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba8)),
        ]
    }

    fn borrowed<'a>(files: &'a [(&'a str, Vec<u8>)]) -> Vec<(&'a str, &'a [u8])> {
        files.iter().map(|(n, b)| (*n, b.as_slice())).collect()
    }

    /// A project with layouts in a Yaz0-packed NARC and in a SARC without names, as Super Mario 3D
    /// Land and Mario Kart 7 keep theirs.
    fn containers() -> tempfile::TempDir {
        let narc = narc_bytes(false, true, 4, &borrowed(&members()));
        project_with(&[
            (NARC, citrustool_archive::yaz0::compress(&narc)),
            (
                SARC,
                sarc_bytes(
                    false,
                    0x80,
                    &[
                        ("#a.bclim", &clim_bytes(8, 8, Format::Rgba8)),
                        ("#menu.bclyt", &layout(&["f.bcfnt"])),
                        ("#menu_in.bclan", &anim_bytes(5, false, &[], &[])),
                    ],
                ),
            ),
            ("0000/romfs/Font/F.BCFNT", font_bytes(0x41)),
        ])
    }

    fn hashed(name: &str) -> String {
        sarc::hash_segment(sarc::hash(name.as_bytes(), 101))
    }

    #[test]
    fn layouts_in_a_packed_narc_and_a_nameless_sarc_are_found() {
        let dir = containers();
        let p = TextureProject::open(dir.path()).unwrap();
        let found: Vec<(String, Vec<String>)> = p
            .layout_files()
            .into_iter()
            .map(|f| (f.path, f.layouts))
            .collect();
        assert_eq!(
            found,
            [
                (NARC.to_string(), vec!["blyt/menu.bclyt".to_string()]),
                (SARC.to_string(), vec![hashed("menu.bclyt")]),
            ]
        );
        assert_eq!(p.layouts(NARC).unwrap(), ["blyt/menu.bclyt"]);
        assert_eq!(p.layouts(SARC).unwrap(), [hashed("menu.bclyt")]);
        assert_eq!(
            p.layout_sizes(SARC).unwrap(),
            [(hashed("menu.bclyt"), Some([20.0, 20.0]))]
        );
    }

    /// What the list says an archive holds, its opening finds: whatever the member is called and
    /// however it is packed.
    #[test]
    fn an_archive_opens_with_the_layouts_it_is_listed_with() {
        use citrustool_archive::testing::{cpk_bytes, crilayla_literals};
        let mut one = layout(&[]);
        one.resize(one.len().max(0x140), 0);
        let odd = [("blyt/menu.bin", one.as_slice())];
        // bytes of every value make the code tables longer than a head
        let mut noise = 1u32;
        let mut long = one.clone();
        long.extend((0..4096).map(|_| {
            noise = noise.wrapping_mul(0x19_660D).wrapping_add(0x3C6E_F35F);
            (noise >> 24) as u8
        }));
        let packed = citrustool_archive::lh::compress(&long);
        assert!(
            wrap::head(&packed[..0x100], packed.len(), 4).is_none(),
            "long code tables"
        );
        let dir = project_with(&[
            ("0000/romfs/a.narc", narc_bytes(false, true, 4, &odd)),
            (
                "0000/romfs/b.arc",
                darc_bytes(&[("in.arc", darc_bytes(&[("blyt/menu.bin", one.clone())]))]),
            ),
            (
                "0000/romfs/c.cpk",
                cpk_bytes(0x20, &[(&crilayla_literals(&one), one.len() as u64)]),
            ),
            (
                "0000/romfs/d.sarc",
                sarc_bytes(false, 0x80, &[("#menu.bclyt", &packed)]),
            ),
            (
                "0000/romfs/e.arc",
                darc_bytes(&[("blyt/menu.bin", one.clone())]),
            ),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let found = p.layout_files();
        let paths: Vec<_> = found.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "0000/romfs/a.narc",
                "0000/romfs/b.arc::in.arc",
                "0000/romfs/c.cpk",
                "0000/romfs/d.sarc",
                "0000/romfs/e.arc"
            ]
        );
        for f in &found {
            assert_eq!(p.layouts(&f.path).unwrap(), f.layouts, "{}", f.path);
            assert_eq!(f.layouts.len(), 1, "{}", f.path);
            let size = &p.layout_sizes(&f.path).unwrap()[0].1;
            assert_eq!(*size, Some([20.0, 20.0]), "{}", f.path);
        }
    }

    #[test]
    fn a_layout_inside_another_archive_is_found_at_its_address() {
        let outer = narc_bytes(false, true, 4, &[("in/menu.arc", &archive())]);
        let dir = project_with(&[("0000/romfs/ui.narc", outer)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let found = p.layout_files();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "0000/romfs/ui.narc::in/menu.arc");
        assert_eq!(found[0].layouts, ["blyt/menu.bclyt", "blyt/menu_sub.bclyt"]);
        assert!(p.loose_layout_files().is_empty());
        let l = p.layout(&found[0].path, "blyt/menu.bclyt").unwrap();
        assert_eq!(l.width, 20.0);
    }

    /// An e-manual keeps its pages, their images per language and the shared images in archives
    /// side by side.
    #[test]
    fn a_manuals_pages_find_their_images_in_the_archives_beside() {
        let root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
        let names = ["a.bclim", "b.bclim", "c.bclim", "gone.bclim"];
        let page = layout_bytes([20.0, 20.0], &names, &[], &[], &root);
        let images = |list: &[(&str, u16)]| {
            let files: Vec<(String, Vec<u8>)> = list
                .iter()
                .map(|(n, side)| (format!("timg/{n}"), clim_bytes(*side, 8, Format::Rgba8)))
                .collect();
            let files: Vec<(&str, Vec<u8>)> =
                files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
            darc_bytes(&files)
        };
        let manual = darc_bytes(&[
            (
                "EUR_de_texture.arc",
                images(&[("a.bclim", 64), ("b.bclim", 64), ("c.bclim", 64)]),
            ),
            ("EUR_en_large.arc", darc_bytes(&[("blyt/p.bclyt", page)])),
            ("EUR_en_texture.arc", images(&[("a.bclim", 8)])),
            (
                "Common_texture.arc",
                images(&[("a.bclim", 32), ("b.bclim", 16)]),
            ),
            ("notes.txt", b"no archive".to_vec()),
        ]);
        let dir = project_with(&[("0000/romfs/Manual.bcma", manual)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let at = "0000/romfs/Manual.bcma::EUR_en_large.arc";
        let found = p.layout_assets(at).unwrap().images;
        let widths: Vec<_> = names
            .iter()
            .map(|n| found.get(*n).map(|i| i.width))
            .collect();
        // its own language's, then the shared ones, another language's last
        assert_eq!(widths, [Some(8), Some(16), Some(64), None]);
        // each with the file it lies in, to change it there
        let places = p.layout_assets(at).unwrap().places;
        let beside = |n: &str| format!("0000/romfs/Manual.bcma::{n}");
        assert_eq!(places["a.bclim"], beside("EUR_en_texture.arc"));
        assert_eq!(places["b.bclim"], beside("Common_texture.arc"));
        assert!(!places.contains_key("gone.bclim"));
        // an archive that lies in no other has no archives beside it
        let alone = project_with(&[(
            "0000/romfs/a.arc",
            darc_bytes(&[(
                "blyt/p.bclyt",
                layout_bytes([20.0, 20.0], &names, &[], &[], &root),
            )]),
        )]);
        let p = TextureProject::open(alone.path()).unwrap();
        assert!(
            p.layout_assets("0000/romfs/a.arc")
                .unwrap()
                .images
                .is_empty()
        );
    }

    /// Mario Party: Island Tour keeps a pack's images with words, and the layouts that differ, in
    /// an LCPK per language beside the pack, in archives of the same names.
    #[test]
    fn a_pack_and_its_language_packs_find_each_others_images() {
        use citrustool_archive::testing::{lcpk_bytes, rzpk_bytes};
        let root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
        let names = ["a.bclim", "b.bclim", "gone.bclim"];
        let page = layout_bytes([20.0, 20.0], &names, &[], &[], &root);
        let image = |n: &str, side| (format!("timg/{n}"), clim_bytes(side, 8, Format::Rgba8));
        let darc = |files: &[(String, Vec<u8>)]| {
            let files: Vec<_> = files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
            darc_bytes(&files)
        };
        let page = ("blyt/p.bclyt".to_string(), page);
        let zdat = rzpk_bytes(
            true,
            (1, 2),
            &[
                (
                    "l_near.arc",
                    &darc(&[image("a.bclim", 32), image("b.bclim", 32)]),
                ),
                ("l_top.arc", &darc(&[page.clone(), image("a.bclim", 8)])),
            ],
        );
        let words = |side| {
            let top = darc(&[page.clone(), image("b.bclim", side)]);
            lcpk_bytes(&[("t.txt", b"words"), ("l_top.arc", &top)])
        };
        let dir = project_with(&[
            ("0000/romfs/m/x_pack.zdat", zdat),
            ("0000/romfs/m/x_pack_EN_Dutch.lcdt", words(64)),
            ("0000/romfs/m/x_pack_EN_English.lcdt", words(16)),
            // another pack's
            ("0000/romfs/m/x_pack2_EN_English.lcdt", words(128)),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let widths = |at: &str| {
            let assets = p.layout_assets(at).unwrap();
            names.map(|n| assets.images.get(n).map(|i| i.width))
        };
        let zdat = "0000/romfs/m/x_pack.zdat::l_top.arc";
        // from the archive of its name in the language pack, not another one of the pack
        assert_eq!(widths(zdat), [Some(8), Some(16), None]);
        assert_eq!(
            p.layout_assets(zdat).unwrap().places["b.bclim"],
            "0000/romfs/m/x_pack_EN_English.lcdt::l_top.arc"
        );
        // and back: from the archive of its name in the pack, not the one before it
        assert_eq!(
            widths("0000/romfs/m/x_pack_EN_Dutch.lcdt::l_top.arc"),
            [Some(8), Some(64), None]
        );
    }

    #[test]
    fn a_nameless_sarc_gives_its_images_the_names_its_layouts_use() {
        let dir = containers();
        let p = TextureProject::open(dir.path()).unwrap();
        for path in [NARC, SARC] {
            let a = p.layout_assets(path).unwrap();
            assert!(a.images.contains_key("a.bclim"), "{path}");
            assert!(a.fonts.contains_key("f.bcfnt"), "{path}");
            // the member is a texture file of its own
            assert_eq!(p.entries(&a.places["a.bclim"]).unwrap().len(), 1, "{path}");
        }
        assert_eq!(p.layout_assets(NARC).unwrap().places.len(), 1);
    }

    #[test]
    fn animations_in_other_containers_are_listed_and_read() {
        let dir = containers();
        let p = TextureProject::open(dir.path()).unwrap();
        let named = p.layout_anims(NARC, "blyt/menu.bclyt").unwrap();
        assert_eq!((named[0].name.as_str(), named[0].other), ("in", false));
        assert_eq!(p.layout_anim(NARC, &named[0].member).unwrap().frames, 5);
        // without a name nothing says whose animation it is
        let hash = hashed("menu_in.bclan");
        let found = p.layout_anims(SARC, &hashed("menu.bclyt")).unwrap();
        assert_eq!(
            found,
            [AnimEntry {
                member: hash.clone(),
                name: hash.clone(),
                other: true
            }]
        );
        assert_eq!(p.layout_anim(SARC, &hash).unwrap().frames, 5);
    }

    #[test]
    fn an_edit_in_other_containers_is_saved_and_restores_exactly() {
        for (path, inner) in [
            (NARC, "blyt/menu.bclyt".to_string()),
            (SARC, hashed("menu.bclyt")),
        ] {
            let dir = containers();
            let p = TextureProject::open(dir.path()).unwrap();
            let before = std::fs::read(dir.path().join(path)).unwrap();
            assert!(!p.save_layout(path, &inner, &[moved(0.0)]).unwrap());
            assert!(!p.changed(path));
            assert!(p.save_layout(path, &inner, &[moved(3.0)]).unwrap());
            assert!(p.changed(path), "{path}");
            assert!(p.layout_files().iter().any(|f| f.path == path && f.changed));
            assert_eq!(
                p.layout(path, &inner).unwrap().panes[1].translate[0],
                3.0,
                "{path}"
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
    fn a_container_without_layouts_and_paths_outside_are_refused() {
        let narc = narc_bytes(false, true, 4, &[("a.bin", b"nothing here")]);
        let dir = project_with(&[("0000/romfs/data.narc", narc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        assert!(p.layout_files().is_empty());
        assert!(p.layouts("0000/romfs/data.narc").unwrap().is_empty());
        assert!(p.layout("0000/romfs/data.narc", "a.bin").is_err());
        assert!(p.layout("0000/romfs/data.narc", "none.bclyt").is_err());
        assert!(p.layouts("../data.narc").is_err());
        assert!(p.layouts("0000/romfs/../../data.narc::x").is_err());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_second_list_unpacks_no_container_again() {
        use citrustool_archive::{verdicts, wrap};
        verdicts::trust_fresh_files(true);
        let dir = containers();
        let list = || {
            TextureProject::open(dir.path())
                .unwrap()
                .layout_files()
                .into_iter()
                .map(|f| (f.path, f.layouts))
                .collect::<Vec<_>>()
        };
        let cold = list();
        let before = wrap::unpacked_so_far().0;
        assert_eq!(list(), cold);
        assert_eq!(wrap::unpacked_so_far().0 - before, 0);
        verdicts::trust_fresh_files(false);
    }
}
