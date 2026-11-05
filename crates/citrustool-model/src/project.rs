//! The models of an unpacked project: which files hold them, reading them, and finding their
//! textures, which often live in other files (found by name, the nearest file first).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use citrustool_texture::{cgfx as texture_cgfx, lz11, pica};
use serde::Deserialize;

use crate::ModelError;
use crate::cgfx;
use crate::export::{Options, export, safe_name};
use crate::render::{Texture, Textures};
use crate::scene::Model;

/// A file larger than this is not a model file of a 3DS game.
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// How much of a file is read to tell whether it holds models.
const HEAD: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    content: Vec<ManifestContent>,
}

#[derive(Deserialize)]
struct ManifestContent {
    folder: String,
}

/// Where a texture lives: a file, by path from the project's root.
#[derive(Debug, Clone, Default)]
pub struct TextureIndex {
    by_name: HashMap<String, Vec<String>>,
    /// The same for light tables, by "sampler/table".
    tables: HashMap<String, Vec<String>>,
}

/// One project's models.
pub struct ModelProject {
    root: PathBuf,
    folders: Vec<String>,
}

/// A CGFX file's bytes: as it is, or unpacked from LZ11 (Tomodachi Life's `_LZ.bin`).
pub fn cgfx_bytes(name: &str, bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.starts_with(b"CGFX") {
        return Some(bytes);
    }
    if name.contains("_LZ") && bytes.first() == Some(&0x11) {
        let out = lz11::decompress(&bytes).ok()?;
        return out.starts_with(b"CGFX").then_some(out);
    }
    None
}

/// Whether a file's name and first bytes say it may hold a CGFX file.
pub fn may_hold_cgfx(name: &str, head: &[u8]) -> bool {
    head.starts_with(b"CGFX") && name.to_ascii_lowercase().ends_with(".bcres")
        || (name.contains("_LZ") && head.first() == Some(&0x11))
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&entry.path(), &rel, out),
            Ok(t) if t.is_file() => out.push(rel),
            _ => {}
        }
    }
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, ModelError> {
    use std::io::Read;
    let io = |source| ModelError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(io)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(ModelError::format(
            "model file",
            format!("{} is larger than 64 MiB", path.display()),
        ));
    }
    Ok(bytes)
}

/// How many folders two paths share, counted from the root.
fn shared_folders(a: &str, b: &str) -> usize {
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(x, y)| x == y)
        .count()
}

/// The decoded mip levels of a file's textures, by name.
fn decode_textures(bytes: &[u8], names: &[String], out: &mut Textures) {
    let Ok(textures) = texture_cgfx::textures(bytes) else {
        return;
    };
    for t in textures {
        if !names.contains(&t.name) || out.map.contains_key(&t.name) {
            continue;
        }
        let mut at = t.offset;
        let mut levels = Vec::new();
        for level in 0..t.levels {
            let (w, h) = pica::level_size(t.width, t.height, level);
            let size = w * h * t.format.bits() / 8;
            let Some(data) = bytes.get(at..at + size) else {
                break;
            };
            let Ok(image) = pica::decode(t.format, data, w, h) else {
                break;
            };
            levels.push(image);
            at += size;
        }
        if !levels.is_empty() {
            out.map.insert(t.name, Texture { levels });
        }
    }
}

/// The light tables of a file that are wanted.
fn decode_tables(bytes: &[u8], keys: &[String], out: &mut Textures) {
    for (key, table) in cgfx::luts(bytes).unwrap_or_default() {
        if keys.contains(&key) {
            out.luts.entry(key).or_insert(table);
        }
    }
}

/// The names of the textures in a CGFX file.
fn texture_names(bytes: &[u8]) -> Vec<String> {
    texture_cgfx::textures(bytes)
        .map(|t| t.into_iter().map(|t| t.name).collect())
        .unwrap_or_default()
}

impl ModelProject {
    pub fn open(root: &Path) -> Result<ModelProject, ModelError> {
        let not_project = || {
            ModelError::Project(format!(
                "{} is not an unpacked project (no readable citrus.toml)",
                root.display()
            ))
        };
        let text = std::fs::read_to_string(root.join("citrus.toml")).map_err(|_| not_project())?;
        let manifest: Manifest = toml::from_str(&text).map_err(|_| not_project())?;
        Ok(ModelProject {
            root: root.to_path_buf(),
            folders: manifest.content.into_iter().map(|c| c.folder).collect(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for folder in &self.folders {
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut out,
            );
        }
        out
    }

    /// The bytes of the CGFX file at `path`.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, ModelError> {
        if path.split('/').any(|p| p == "..") || Path::new(path).is_absolute() {
            return Err(ModelError::NotModel(path.to_string()));
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        let bytes = read_bounded(&self.root.join(path))?;
        cgfx_bytes(name, bytes).ok_or_else(|| ModelError::NotModel(path.to_string()))
    }

    /// The project's files with models, by path. Only their first bytes are read, so this stays
    /// quick with thousands of files.
    pub fn files(&self) -> Vec<String> {
        self.paths()
            .into_iter()
            .filter(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                head_of(&self.root.join(path), name).is_some_and(|h| cgfx::may_hold_models(&h))
            })
            .collect()
    }

    /// The names of the models in the file at `path`.
    pub fn model_names(&self, path: &str) -> Result<Vec<String>, ModelError> {
        cgfx::model_names(&self.read(path)?)
    }

    /// The models of the file at `path`.
    pub fn models(&self, path: &str) -> Result<Vec<Model>, ModelError> {
        cgfx::models(&self.read(path)?)
    }

    /// Which files hold which textures (reads every texture file of the project).
    pub fn texture_index(&self) -> TextureIndex {
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        let mut tables: HashMap<String, Vec<String>> = HashMap::new();
        for path in self.paths() {
            let name = path.rsplit('/').next().unwrap_or(&path);
            if !path_may_hold(&self.root.join(&path), name) {
                continue;
            }
            let Ok(bytes) = self.read(&path) else {
                continue;
            };
            for texture in texture_names(&bytes) {
                by_name.entry(texture).or_default().push(path.clone());
            }
            for (key, _) in cgfx::luts(&bytes).unwrap_or_default() {
                tables.entry(key).or_default().push(path.clone());
            }
        }
        TextureIndex { by_name, tables }
    }

    /// The textures `model` in the file at `path` uses: from its own file, else from the nearest
    /// file that holds the name, in the index. Names found nowhere stay out (a game fills some at
    /// runtime).
    pub fn textures(
        &self,
        path: &str,
        models: &[&Model],
        index: Option<&TextureIndex>,
    ) -> Result<Textures, ModelError> {
        let mut names: Vec<String> = Vec::new();
        for m in models {
            for n in m.texture_names() {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        let mut keys: Vec<String> = Vec::new();
        for m in models {
            for k in m.table_keys() {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        let mut out = Textures::default();
        let own = self.read(path)?;
        decode_textures(&own, &names, &mut out);
        decode_tables(&own, &keys, &mut out);
        // nearby files first: most games keep a model's textures in a folder next to it
        let folder = path.rsplit_once('/').map_or("", |(f, _)| f);
        let missing: Vec<String> = names
            .iter()
            .filter(|n| !out.map.contains_key(*n))
            .cloned()
            .collect();
        if let Some(index) = index {
            let wanted: Vec<&String> = keys.iter().filter(|k| !out.luts.contains_key(*k)).collect();
            let mut table_files: Vec<&String> = wanted
                .iter()
                .filter_map(|k| {
                    index
                        .tables
                        .get(*k)?
                        .iter()
                        .max_by_key(|f| shared_folders(f, folder))
                })
                .collect();
            table_files.sort();
            table_files.dedup();
            for file in table_files {
                if let Ok(bytes) = self.read(file) {
                    decode_tables(&bytes, &keys, &mut out);
                }
            }
            let mut files: Vec<&String> = missing
                .iter()
                .filter_map(|n| {
                    index
                        .by_name
                        .get(n)?
                        .iter()
                        .max_by_key(|f| shared_folders(f, folder))
                })
                .collect();
            files.sort();
            files.dedup();
            for file in files {
                if let Ok(bytes) = self.read(file) {
                    decode_textures(&bytes, &missing, &mut out);
                }
            }
        }
        Ok(out)
    }
}

/// The first bytes of a CGFX file, unpacked if need be; `None` for any other file.
fn head_of(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    if !path_may_hold(path, name) {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.starts_with(b"CGFX") {
        return Some(bytes);
    }
    let out = lz11::decompress_prefix(&bytes, 4096).ok()?;
    out.starts_with(b"CGFX").then_some(out)
}

/// What a stapled export did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatchReport {
    pub models: usize,
    pub files: usize,
    /// Files that could not be read or written, with why.
    pub failed: Vec<(String, String)>,
    /// Texture names found nowhere, once each.
    pub missing: Vec<String>,
}

impl ModelProject {
    /// Exports every model of the files under `only` (all when `None`), each into its own folder
    /// under `out`, telling `progress` how far it is.
    pub fn export_all(
        &self,
        only: Option<&str>,
        options: &Options,
        out: &Path,
        cancel: &Cancel,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<BatchReport, ModelError> {
        let files: Vec<String> = self
            .files()
            .into_iter()
            .filter(|f| only.is_none_or(|p| romfs_path(f).starts_with(p) || f.starts_with(p)))
            .collect();
        let index = self.texture_index();
        let mut report = BatchReport::default();
        let mut folders: HashSet<String> = HashSet::new();
        for (done, file) in files.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(ModelError::Cancelled);
            }
            progress(done, files.len());
            let models = match self.models(file) {
                Ok(m) => m,
                Err(e) => {
                    report.failed.push((file.clone(), e.to_string()));
                    continue;
                }
            };
            for model in &models {
                let textures = match self.textures(file, &[model], Some(&index)) {
                    Ok(t) => t,
                    Err(e) => {
                        report.failed.push((file.clone(), e.to_string()));
                        continue;
                    }
                };
                // two files may hold models of one name: the later gets a number
                let name = safe_name(&model.name);
                let mut folder = name.clone();
                let mut count = 1;
                while !folders.insert(folder.to_ascii_lowercase()) {
                    count += 1;
                    folder = format!("{name}_{count}");
                }
                match export(model, &textures, options, &[], &out.join(folder)) {
                    Ok(done) => {
                        report.models += 1;
                        report.files += done.written.len();
                        for m in done.missing {
                            if !report.missing.contains(&m) {
                                report.missing.push(m);
                            }
                        }
                    }
                    // a model the options leave nothing of is not a failure of the batch
                    Err(ModelError::Export(_)) => {}
                    Err(e) => report.failed.push((file.clone(), e.to_string())),
                }
            }
        }
        progress(files.len(), files.len());
        Ok(report)
    }
}

/// A project path without its "0000/romfs/" part.
pub fn romfs_path(path: &str) -> &str {
    path.split_once("/romfs/").map_or(path, |(_, rest)| rest)
}

fn path_may_hold(path: &Path, name: &str) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && may_hold_cgfx(name, &head)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::testing::{cgfx_model, cgfx_textures_only, project};

    #[test]
    fn it_finds_model_files_also_packed() {
        let packed = lz11::compress(&cgfx_model());
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", cgfx_model()),
            ("0000/romfs/a/tex.bcres", cgfx_textures_only()),
            ("0000/romfs/b/thing_LZ.bin", packed),
            ("0000/romfs/b/other.bin", vec![0x11; 32]),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(
            p.files(),
            ["0000/romfs/a/thing.bcres", "0000/romfs/b/thing_LZ.bin"]
        );
        assert_eq!(
            p.model_names("0000/romfs/b/thing_LZ.bin").unwrap(),
            ["thing"]
        );
        assert!(p.read("0000/romfs/../../secret").is_err());
    }

    #[test]
    fn textures_and_tables_come_from_its_own_file_or_the_nearest_other() {
        // the same model with its texture renamed away: it finds the name in another file
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", cgfx_model()),
            ("0000/romfs/z/far.bcres", cgfx_textures_only()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let path = "0000/romfs/a/thing.bcres";
        let mut models = p.models(path).unwrap();
        let m = &models[0];
        let t = p.textures(path, &[m], None).unwrap();
        assert_eq!(t.map["skin"].levels[0].width, 8);
        assert!(t.luts.contains_key("Lut_set/glow"));
        let index = p.texture_index();
        models[0].materials[0].maps[0].as_mut().unwrap().texture = "elsewhere".into();
        let t = p.textures(path, &[&models[0]], Some(&index)).unwrap();
        assert!(t.map.is_empty(), "a name found nowhere stays out");
        assert_eq!(shared_folders("a/b/c", "a/b/d"), 2);
    }

    #[test]
    fn a_batch_gives_each_model_a_folder_and_can_be_cancelled() {
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", cgfx_model()),
            ("0000/romfs/b/thing.bcres", cgfx_model()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let mut seen = Vec::new();
        let report = p
            .export_all(
                None,
                &Options::default(),
                out.path(),
                &Cancel::default(),
                |a, b| {
                    seen.push((a, b));
                },
            )
            .unwrap();
        assert_eq!(report.models, 2);
        assert!(out.path().join("thing/thing.glb").is_file());
        assert!(out.path().join("thing_2/thing.glb").is_file());
        assert_eq!(seen.last(), Some(&(2, 2)));
        let only = p
            .export_all(
                Some("b/"),
                &Options::default(),
                out.path(),
                &Cancel::default(),
                |_, _| {},
            )
            .unwrap();
        assert_eq!(only.models, 1);
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(matches!(
            p.export_all(None, &Options::default(), out.path(), &cancel, |_, _| {}),
            Err(ModelError::Cancelled)
        ));
    }

    #[test]
    fn a_folder_without_a_manifest_is_no_project() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ModelProject::open(dir.path()).is_err());
    }
}
