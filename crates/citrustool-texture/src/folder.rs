//! A folder of PNG files for editing textures elsewhere: one PNG per texture at
//! `<file>/<image path in the archive>.png` or `<file>/<texture name>.png`, and `textures.toml`
//! naming each PNG's texture and the hash of its pixels as exported. An import takes the PNGs
//! whose pixels differ from that hash. A BCH cube texture is six PNGs, `<name>.+x.png` …
//! `<name>.-z.png` in register order 0x085–0x08A, each imported by itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use citrus_core::output::{Cancel, lies_inside};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::TextureError;
use crate::pica::{Format, Rgba};
use crate::project::{TextureEntry, TextureProject};

/// The manifest's file name in an export folder.
pub const MANIFEST: &str = "textures.toml";

/// Which textures an export takes.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Only files whose project-relative path starts with this.
    pub prefix: Option<String>,
    /// Only files changed since unpacking.
    pub only_changed: bool,
    /// Only files in this RomFS folder (RomFS-relative, e.g. "Fish" or "Layout/menu").
    pub romfs: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Record {
    png: String,
    file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inner: Option<String>,
    name: String,
    width: usize,
    height: usize,
    format: Format,
    hash: String,
    /// The face of a cube texture (0–5, [`crate::bch::FACES`]), None for a whole texture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    face: Option<usize>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    #[serde(default, rename = "texture")]
    textures: Vec<Record>,
}

/// What an export did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub files: usize,
    pub textures: usize,
    /// Files that could not be read, and why.
    pub skipped: Vec<(String, String)>,
}

/// What an import found, or did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportReport {
    /// PNG and the texture it replaces ("file: name").
    pub changes: Vec<(String, String)>,
    /// PNG and why it is not taken.
    pub refused: Vec<(String, String)>,
    pub unchanged: usize,
    /// Files written (with `apply`).
    pub written: Vec<String>,
}

fn hash(image: &Rgba) -> String {
    let mut h = Sha256::new();
    h.update((image.width as u32).to_le_bytes());
    h.update((image.height as u32).to_le_bytes());
    for p in &image.pixels {
        h.update(p);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A path part safe on every system: letters, digits, `.`, `-` and `_`; the rest becomes `_`.
fn safe(part: &str) -> String {
    let out: String = part
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.chars().all(|c| c == '.') {
        "_".into()
    } else {
        out
    }
}

/// The PNG's path in the folder for `entry`.
fn png_path(entry: &TextureEntry) -> String {
    let mut parts: Vec<String> = entry.file.split('/').map(safe).collect();
    match &entry.inner {
        Some(inner) => {
            let inner = inner
                .strip_suffix(".bclim")
                .or_else(|| inner.strip_suffix(".bflim"))
                .unwrap_or(inner);
            parts.extend(inner.split('/').map(safe));
        }
        None => parts.push(safe(&entry.name)),
    }
    format!("{}.png", parts.join("/"))
}

/// Writes `image` as an 8-bit RGBA PNG; a link at `path` is refused, not followed.
pub fn write_png(path: &Path, image: &Rgba) -> Result<(), TextureError> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(TextureError::Png(format!(
            "{} is a link; not written through it",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| TextureError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width as u32, image.height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let png_error = |e: png::EncodingError| TextureError::Png(format!("{}: {e}", path.display()));
    let mut writer = encoder.write_header().map_err(png_error)?;
    let bytes: Vec<u8> = image.pixels.iter().flatten().copied().collect();
    writer.write_image_data(&bytes).map_err(png_error)?;
    writer.finish().map_err(png_error)?;
    write_whole(path, &out)
}

/// Writes a file in one go: a failure leaves what was there.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), TextureError> {
    citrus_core::output::write_file_atomic(
        path,
        &[],
        citrus_core::output::WriteOptions {
            force: true,
            private: false,
        },
        |w| w.write_all(bytes),
    )
    .map_err(|e| TextureError::Png(format!("{}: {e}", path.display())))
}

/// Reads a PNG of any colour type and depth as 8-bit RGBA.
pub fn read_png(path: &Path) -> Result<Rgba, TextureError> {
    let file = std::fs::File::open(path).map_err(|source| TextureError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let png_error = |e: png::DecodingError| TextureError::Png(format!("{}: {e}", path.display()));
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(png_error)?;
    let (width, height) = (reader.info().width as usize, reader.info().height as usize);
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(TextureError::Png(format!(
            "{}: {width}×{height} is not a texture size",
            path.display()
        )));
    }
    let mut buffer = vec![0; reader.output_buffer_size().unwrap_or(width * height * 4)];
    let info = reader.next_frame(&mut buffer).map_err(png_error)?;
    let bytes = &buffer[..info.buffer_size()];
    let pixels: Vec<[u8; 4]> = match info.color_type {
        png::ColorType::Rgba => bytes
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect(),
        png::ColorType::Rgb => bytes
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => bytes
            .chunks_exact(2)
            .map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => bytes.iter().map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => {
            return Err(TextureError::Png(format!(
                "{}: palette not expanded",
                path.display()
            )));
        }
    };
    if pixels.len() != width * height {
        return Err(TextureError::Png(format!(
            "{}: fewer pixels than its size",
            path.display()
        )));
    }
    Ok(Rgba {
        width,
        height,
        pixels,
    })
}

fn manifest_path(folder: &Path) -> PathBuf {
    folder.join(MANIFEST)
}

/// Whether `path` is `prefix` or below it, whole path parts only.
fn below(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    path == prefix || path.starts_with(&format!("{prefix}/"))
}

impl Filter {
    fn takes(&self, file: &crate::project::TextureFile) -> bool {
        let romfs = file.path.split_once("/romfs/").map_or("", |(_, r)| r);
        self.prefix.as_ref().is_none_or(|p| below(&file.path, p))
            && self.romfs.as_ref().is_none_or(|r| below(romfs, r))
            && (!self.only_changed || file.changed)
    }
}

/// Refuses an export folder inside the project (its PNGs would end up in a build).
fn outside_project(project: &TextureProject, out: &Path) -> Result<(), TextureError> {
    let inside = lies_inside(&project.root, out).map_err(|source| TextureError::Io {
        path: project.root.clone(),
        source,
    })?;
    if inside {
        return Err(TextureError::Png(format!(
            "{} is inside the project; export to a folder outside it",
            out.display()
        )));
    }
    Ok(())
}

/// Exports the project's textures (as `filter` chooses) to `out` as PNG files and a manifest.
pub fn export(
    project: &TextureProject,
    filter: &Filter,
    out: &Path,
    cancel: &Cancel,
) -> Result<ExportReport, TextureError> {
    outside_project(project, out)?;
    let mut report = ExportReport::default();
    let mut manifest = Manifest::default();
    let mut used = std::collections::HashSet::new();
    for file in project.files() {
        if cancel.is_cancelled() {
            return Err(TextureError::Cancelled);
        }
        if !filter.takes(&file) {
            continue;
        }
        let images = match project.images(&file.path) {
            Ok(images) => images,
            Err(err) => {
                report.skipped.push((file.path.clone(), err.to_string()));
                continue;
            }
        };
        // the faces of every cube from one read of the file
        let mut all = match project.all_cube_faces(&file.path) {
            Ok(all) => all,
            Err(err) => {
                report.skipped.push((file.path.clone(), err.to_string()));
                Vec::new()
            }
        };
        let cubes: Vec<Option<Vec<Rgba>>> = images
            .iter()
            .map(|(entry, _)| all.get_mut(entry.index).and_then(Option::take))
            .collect();
        report.files += 1;
        for ((entry, image), faces) in images.into_iter().zip(cubes) {
            // a cube texture is six PNGs, one per face; a plain one is one
            let parts: Vec<(Option<usize>, Rgba)> = match faces {
                Some(faces) => faces
                    .into_iter()
                    .enumerate()
                    .map(|(k, f)| (Some(k), f))
                    .collect(),
                None => vec![(None, image)],
            };
            // names that become the same safe path get a number, before the face's suffix
            let base = png_path(&entry);
            let base = base.trim_end_matches(".png").to_string();
            let names = |stem: &str| -> Vec<String> {
                parts
                    .iter()
                    .map(|(face, _)| match face {
                        Some(k) => format!("{stem}.{}.png", crate::bch::FACES[*k]),
                        None => format!("{stem}.png"),
                    })
                    .collect()
            };
            let mut stem = base.clone();
            let mut n = 2;
            while names(&stem)
                .iter()
                .any(|p| used.contains(&p.to_ascii_lowercase()))
            {
                stem = format!("{base}~{n}");
                n += 1;
            }
            for (png, (face, image)) in names(&stem).into_iter().zip(parts) {
                used.insert(png.to_ascii_lowercase());
                write_png(&out.join(&png), &image)?;
                manifest.textures.push(Record {
                    png,
                    file: entry.file.clone(),
                    inner: entry.inner.clone(),
                    name: entry.name.clone(),
                    width: entry.width,
                    height: entry.height,
                    format: entry.format,
                    hash: hash(&image),
                    face,
                });
            }
            report.textures += 1;
        }
    }
    let text = toml::to_string(&manifest).map_err(|e| TextureError::Png(e.to_string()))?;
    write_whole(&manifest_path(out), text.as_bytes())?;
    Ok(report)
}

/// One changed PNG: its record's place, its texture, the face of a cube (None for a whole
/// texture) and its pixels.
type Change = (usize, TextureEntry, Option<usize>, Rgba);

/// Finds the PNGs of `folder` that changed since the export; with `apply`, writes them into the
/// project's files and records their pixels in the manifest, so the same folder imports nothing
/// the next time.
pub fn import(
    project: &TextureProject,
    folder: &Path,
    apply: bool,
    cancel: &Cancel,
) -> Result<ImportReport, TextureError> {
    let text =
        std::fs::read_to_string(manifest_path(folder)).map_err(|source| TextureError::Io {
            path: manifest_path(folder),
            source,
        })?;
    let mut manifest: Manifest =
        toml::from_str(&text).map_err(|e| TextureError::Png(format!("{MANIFEST}: {e}")))?;
    let mut report = ImportReport::default();
    // per file: (record index, entry, image)
    let mut changes: BTreeMap<String, Vec<Change>> = BTreeMap::new();
    let mut entries: BTreeMap<String, Result<Vec<TextureEntry>, String>> = BTreeMap::new();
    for (k, record) in manifest.textures.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(TextureError::Cancelled);
        }
        // a manifest path never leaves the folder
        if record
            .png
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
            || record.png.starts_with('/')
        {
            report
                .refused
                .push((record.png.clone(), "not a path inside the folder".into()));
            continue;
        }
        let png = folder.join(&record.png);
        if !png.is_file() {
            report.unchanged += 1;
            continue;
        }
        let image = match read_png(&png) {
            Ok(image) => image,
            Err(err) => {
                report.refused.push((record.png.clone(), err.to_string()));
                continue;
            }
        };
        if hash(&image) == record.hash {
            report.unchanged += 1;
            continue;
        }
        if (image.width, image.height) != (record.width, record.height) {
            report.refused.push((
                record.png.clone(),
                format!(
                    "{}×{}, the texture is {}×{}",
                    image.width, image.height, record.width, record.height
                ),
            ));
            continue;
        }
        let list = entries
            .entry(record.file.clone())
            .or_insert_with(|| project.entries(&record.file).map_err(|e| e.to_string()));
        let entry = match list {
            Ok(list) => list
                .iter()
                .find(|e| e.name == record.name && e.inner == record.inner)
                .cloned(),
            Err(err) => {
                report.refused.push((record.png.clone(), err.clone()));
                continue;
            }
        };
        let Some(entry) = entry else {
            report.refused.push((
                record.png.clone(),
                format!("{} has no texture {}", record.file, record.name),
            ));
            continue;
        };
        if (entry.width, entry.height, entry.format) != (record.width, record.height, record.format)
        {
            report.refused.push((
                record.png.clone(),
                "the texture's size or format changed since the export".into(),
            ));
            continue;
        }
        report.changes.push((
            record.png.clone(),
            format!("{}: {}", record.file, record.name),
        ));
        changes
            .entry(record.file.clone())
            .or_default()
            .push((k, entry, record.face, image));
    }
    if apply {
        for (file, list) in changes {
            if cancel.is_cancelled() {
                return Err(TextureError::Cancelled);
            }
            let parts: Vec<(TextureEntry, Option<usize>, Rgba)> = list
                .iter()
                .map(|(_, e, f, i)| (e.clone(), *f, i.clone()))
                .collect();
            if let Err(err) = project.replace_faces(&file, &parts) {
                // what was written stays recorded, so the next import does not count it again
                save_manifest(folder, &manifest)?;
                return Err(err);
            }
            for (k, _, _, image) in &list {
                manifest.textures[*k].hash = hash(image);
            }
            report.written.push(file);
        }
        save_manifest(folder, &manifest)?;
    }
    Ok(report)
}

fn save_manifest(folder: &Path, manifest: &Manifest) -> Result<(), TextureError> {
    let text = toml::to_string(manifest).map_err(|e| TextureError::Png(e.to_string()))?;
    let target = manifest_path(folder);
    // a link would write somewhere else entirely
    if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(TextureError::Png(format!(
            "{} is a link; not written",
            target.display()
        )));
    }
    write_whole(&target, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pica::Format;
    use crate::project::tests::{LAYOUT, MODEL, sample};

    fn exported() -> (tempfile::TempDir, tempfile::TempDir, TextureProject) {
        let dir = sample();
        let project = TextureProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let report = export(&project, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        assert_eq!((report.files, report.textures), (3, 4));
        (dir, out, project)
    }

    #[test]
    fn export_writes_pngs_and_a_manifest() {
        let (_dir, out, _) = exported();
        assert!(
            out.path()
                .join("0000/romfs/Model/tree.bcres/bark.png")
                .is_file()
        );
        assert!(
            out.path()
                .join("0000/romfs/Layout/menu.arc/timg/button.png")
                .is_file()
        );
        let image = read_png(
            &out.path()
                .join("0000/romfs/Layout/menu.arc/timg/button.png"),
        )
        .unwrap();
        assert_eq!((image.width, image.height), (24, 8));
        assert!(
            std::fs::read_to_string(out.path().join(MANIFEST))
                .unwrap()
                .contains("format = \"Rgba4\"")
        );
    }

    #[test]
    fn importing_an_untouched_folder_changes_nothing() {
        let (dir, out, project) = exported();
        let before = std::fs::read(dir.path().join(MODEL)).unwrap();
        let report = import(&project, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!(
            (report.changes.len(), report.unchanged, report.written.len()),
            (0, 4, 0)
        );
        assert_eq!(std::fs::read(dir.path().join(MODEL)).unwrap(), before);
    }

    #[test]
    fn one_edited_png_changes_one_texture_and_only_once() {
        let (dir, out, project) = exported();
        let png = out
            .path()
            .join("0000/romfs/Layout/menu.arc/timg/button.png");
        let mut image = read_png(&png).unwrap();
        image.pixels.iter_mut().for_each(|p| *p = [255, 0, 0, 255]);
        write_png(&png, &image).unwrap();
        let dry = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!(dry.changes.len(), 1);
        assert!(dry.written.is_empty());
        assert!(
            !dir.path()
                .join(crate::project::ORIGINALS)
                .join(LAYOUT)
                .exists(),
            "a dry run writes nothing"
        );
        let done = import(&project, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!(done.written, vec![LAYOUT.to_string()]);
        let (_, now) = project.images(LAYOUT).unwrap().remove(0);
        assert_eq!(now.get(0, 0), [255, 0, 0, 255]);
        // the same folder again: nothing to do
        let again = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert!(again.changes.is_empty());
    }

    #[test]
    fn wrong_sizes_and_unreadable_pngs_are_refused() {
        let (_dir, out, project) = exported();
        write_png(
            &out.path().join("0000/romfs/Model/tree.bcres/bark.png"),
            &Rgba::new(8, 8),
        )
        .unwrap();
        std::fs::write(
            out.path().join("0000/romfs/Model/tree.bcres/leaf.png"),
            b"not a png",
        )
        .unwrap();
        let report = import(&project, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!(report.refused.len(), 2, "{report:?}");
        assert!(report.written.is_empty());
    }

    #[test]
    fn grey_and_rgb_pngs_are_read_as_rgba() {
        let dir = tempfile::tempdir().unwrap();
        for (colour, bytes) in [
            (png::ColorType::Grayscale, vec![10u8; 64]),
            (png::ColorType::Rgb, vec![20u8; 192]),
        ] {
            let path = dir.path().join("x.png");
            let file = std::fs::File::create(&path).unwrap();
            let mut e = png::Encoder::new(file, 8, 8);
            e.set_color(colour);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&bytes).unwrap();
            let image = read_png(&path).unwrap();
            assert_eq!(image.pixels[0][3], 255);
            assert_eq!(image.pixels.len(), 64);
        }
    }

    #[test]
    fn sixteen_bit_palette_and_one_bit_pngs_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.png");
        let write = |colour, depth, bytes: &[u8], palette: Option<Vec<u8>>| {
            let file = std::fs::File::create(&path).unwrap();
            let mut e = png::Encoder::new(file, 8, 8);
            e.set_color(colour);
            e.set_depth(depth);
            if let Some(palette) = palette {
                e.set_palette(palette);
            }
            e.write_header().unwrap().write_image_data(bytes).unwrap();
        };
        write(
            png::ColorType::Rgba,
            png::BitDepth::Sixteen,
            &[0xAB; 8 * 8 * 8],
            None,
        );
        assert_eq!(read_png(&path).unwrap().pixels[0], [0xAB; 4]);
        write(
            png::ColorType::Indexed,
            png::BitDepth::Eight,
            &[1; 64],
            Some(vec![0, 0, 0, 10, 20, 30]),
        );
        assert_eq!(read_png(&path).unwrap().pixels[0], [10, 20, 30, 255]);
        write(
            png::ColorType::Grayscale,
            png::BitDepth::One,
            &[0xFF; 8],
            None,
        );
        assert_eq!(read_png(&path).unwrap().pixels[0], [255, 255, 255, 255]);
    }

    #[test]
    fn names_that_clash_get_their_own_png() {
        let dir = crate::project::tests::project_with(&[(
            "0000/romfs/m.bcres",
            crate::testing::cgfx_bytes(
                &[("a b", 8, 8, Format::L8, 1), ("a_b", 16, 8, Format::L8, 1)],
                &[],
            ),
        )]);
        let project = TextureProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        export(&project, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        // untouched, the folder imports nothing: each texture kept its own PNG
        let report = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert!(
            report.changes.is_empty() && report.refused.is_empty(),
            "{report:?}"
        );
    }

    #[test]
    fn a_file_prefix_matches_whole_path_parts() {
        let (_dir, _, project) = exported();
        let out = tempfile::tempdir().unwrap();
        let filter = Filter {
            prefix: Some("0000/romfs/Model/tree.bc".into()),
            ..Filter::default()
        };
        let report = export(&project, &filter, out.path(), &Cancel::default()).unwrap();
        assert_eq!(report.files, 0);
        let filter = Filter {
            romfs: Some("Layout".into()),
            ..Filter::default()
        };
        let report = export(&project, &filter, out.path(), &Cancel::default()).unwrap();
        assert_eq!(report.files, 1);
    }

    #[test]
    #[cfg(unix)]
    fn exports_stay_out_of_the_project_and_do_not_follow_links() {
        let (dir, _, project) = exported();
        let inside = dir.path().join("0000/romfs/pngs");
        assert!(export(&project, &Filter::default(), &inside, &Cancel::default()).is_err());
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("elsewhere.txt");
        std::fs::write(&target, b"keep").unwrap();
        let link = out.path().join("0000/romfs/Model/tree.bcres/bark.png");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(export(&project, &Filter::default(), out.path(), &Cancel::default()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    #[cfg(unix)]
    fn an_apply_that_fails_midway_records_what_it_wrote() {
        let (dir, out, project) = exported();
        for png in [
            "0000/romfs/Layout/menu.arc/timg/button.png",
            "0000/romfs/Model/tree.bcres/bark.png",
        ] {
            let path = out.path().join(png);
            let mut image = read_png(&path).unwrap();
            image.pixels.iter_mut().for_each(|p| *p = [9, 9, 9, 255]);
            write_png(&path, &image).unwrap();
        }
        // the model's folder cannot be written: Layout (first) is written, Model fails
        let model_dir = dir.path().join("0000/romfs/Model");
        let mut perms = std::fs::metadata(&model_dir).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o555);
        std::fs::set_permissions(&model_dir, perms.clone()).unwrap();
        let result = import(&project, out.path(), true, &Cancel::default());
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&model_dir, perms).unwrap();
        assert!(result.is_err());
        // the written one is recorded: only the model's PNG is left to import
        let again = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!(again.changes.len(), 1, "{again:?}");
        assert!(again.changes[0].0.contains("tree.bcres"));
    }

    #[test]
    fn paths_stay_inside_the_folder() {
        assert_eq!(safe(".."), "_");
        assert_eq!(safe("a:b"), "a_b");
    }

    #[test]
    fn bflim_folder_round_trip_dry_run() {
        use crate::project::tests::{LONE, SZS, bflim_project};
        let dir = bflim_project();
        let project = TextureProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let report = export(&project, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        assert_eq!((report.files, report.textures), (2, 2));
        let member = format!("{SZS}::timg/i.bflim");
        let png = out
            .path()
            .join("0000/romfs/ui/menu.szs__timg/i.bflim/i.png");
        let lone_png = out.path().join("0000/romfs/ui/logo.bflim/logo.png");
        let listed: Vec<String> = std::fs::read_to_string(out.path().join(MANIFEST))
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix("png = ").map(str::to_string))
            .collect();
        assert!(png.is_file() && lone_png.is_file(), "{listed:?}");
        // untouched: nothing to do, the lossy one too
        let lone = std::fs::read(dir.path().join(LONE)).unwrap();
        let none = import(&project, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!((none.changes.len(), none.unchanged), (0, 2));
        assert_eq!(std::fs::read(dir.path().join(LONE)).unwrap(), lone);
        // one edited PNG: the dry run finds it and writes nothing
        let mut image = read_png(&png).unwrap();
        assert_eq!((image.width, image.height), (5, 20));
        image.pixels.swap(0, 99);
        write_png(&png, &image).unwrap();
        let dry = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!(dry.changes.len(), 1);
        assert!(dry.written.is_empty());
        assert!(!project.changed(&member), "a dry run writes nothing");
        let done = import(&project, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!(done.written, vec![member.clone()]);
        assert_eq!(project.images(&member).unwrap()[0].1, image);
        let again = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert!(again.changes.is_empty());
    }
}
