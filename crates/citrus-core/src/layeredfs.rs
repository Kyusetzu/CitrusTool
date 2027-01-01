//! Exporting a project's changes as a Luma3DS game-patching folder
//! (`luma/titles/<TitleID>/`).
//!
//! Luma names the folder after the ACI program ID of the running ExHeader (offset 0x200), which
//! an update shares with its base game, and reads `code.bin` (decompressed), `code.bps`,
//! `code.ips`, `exheader.bin` and `romfs/` from it.

use std::path::Path;

use crate::build::BuildError;
use crate::build::modified::code_bytes;
use crate::error::ReadError;
use crate::formats::exheader::ExHeader;
use crate::io::{FileSource, ReadAt, copy_range};
use crate::output::{Cancel, DirWriter, Replaceable};
use crate::project::{ContentPart, LoadedProject};

/// An earlier export: exactly the shape `export_layeredfs` writes, `luma/titles/<16 hex digits>/`,
/// with real folders (no symlinks) and nothing else, so `--force` never replaces a Luma folder
/// that holds a configuration, payloads or other mods.
pub const EXPORT: Replaceable = Replaceable {
    what: "an earlier LayeredFS export (only luma/titles/<TitleID>/)",
    is: is_earlier_export,
};

fn is_earlier_export(target: &Path) -> bool {
    /// The entries of `dir` if it is a real folder.
    fn entries(dir: &Path) -> Option<Vec<(String, std::fs::FileType)>> {
        if !std::fs::symlink_metadata(dir).ok()?.is_dir() {
            return None;
        }
        std::fs::read_dir(dir)
            .ok()?
            .map(|entry| {
                let entry = entry.ok()?;
                Some((
                    entry.file_name().into_string().ok()?,
                    entry.file_type().ok()?,
                ))
            })
            .collect()
    }
    let only_dir = |dir: &Path, name: &str| {
        entries(dir).is_some_and(|e| e.len() == 1 && e[0].0 == name && e[0].1.is_dir())
    };
    only_dir(target, "luma")
        && only_dir(&target.join("luma"), "titles")
        && entries(&target.join("luma/titles")).is_some_and(|titles| {
            titles.len() == 1
                && titles.iter().all(|(name, kind)| {
                    kind.is_dir() && name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
                })
        })
}

/// How the code goes into the export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeExport {
    /// The single patch of the project, copied under Luma's name (`code.ips` or `code.bps`).
    Patch { name: String, source: String },
    /// The edited and patched, decompressed `code.bin`.
    Bin,
}

/// What [`export_layeredfs`] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayeredFsPlan {
    pub title_id: u64,
    /// Changed and added RomFS files, '/'-joined, sorted.
    pub romfs: Vec<String>,
    pub code: Option<CodeExport>,
    pub exheader: bool,
    /// Changes LayeredFS cannot carry: project-relative paths with a reason in parentheses.
    pub not_exported: Vec<String>,
}

/// What [`export_layeredfs`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayeredFsSummary {
    pub files: usize,
    pub bytes: u64,
    /// `luma/titles/<TitleID>`, relative to the target.
    pub title_dir: String,
}

/// The patches of `project` as (name, bytes), in byte order of their names.
pub(crate) fn read_patches(project: &LoadedProject) -> Result<Vec<(String, Vec<u8>)>, BuildError> {
    project
        .patches
        .iter()
        .map(|name| {
            let rel = format!("patches/{name}");
            let source = FileSource::open(&project.root.join(&rel)).map_err(|source| {
                BuildError::Unreadable {
                    path: rel.clone(),
                    source,
                }
            })?;
            let bytes = crate::io::read_bounded(
                &source,
                0,
                source.len(),
                crate::build::MAX_PATCH,
                "patch",
            )?;
            Ok((name.clone(), bytes))
        })
        .collect()
}

/// The content whose ExeFS holds `.code`, with its manifest position.
pub(crate) fn code_content(project: &LoadedProject) -> Option<(usize, &ContentPart)> {
    project
        .manifest
        .content
        .iter()
        .enumerate()
        .find(|(_, content)| {
            content
                .ncch
                .exefs
                .iter()
                .flat_map(|exefs| &exefs.files)
                .any(|file| file.name == ".code")
        })
}

/// Every change of content `i`, as project-relative paths.
fn all_changes(project: &LoadedProject, i: usize) -> Vec<String> {
    let (content, changes) = (&project.manifest.content[i], &project.changes[i]);
    let folder = &content.folder;
    let mut out = Vec::new();
    for (changed, name) in [
        (changes.exheader, "exheader.bin"),
        (changes.logo, "logo.bin"),
        (changes.plain, "plain.bin"),
    ] {
        if changed {
            out.push(format!("{folder}/{name}"));
        }
    }
    out.extend(exefs_paths(content, &changes.exefs));
    if let Some(romfs) = &changes.romfs {
        for path in romfs
            .changed
            .iter()
            .chain(&romfs.added)
            .chain(&romfs.removed)
        {
            out.push(format!("{folder}/romfs/{path}"));
        }
    }
    out
}

/// The project files of the ExeFS entries `names`.
fn exefs_paths<'a>(
    content: &'a ContentPart,
    names: &'a [String],
) -> impl Iterator<Item = String> + 'a {
    content
        .ncch
        .exefs
        .iter()
        .flat_map(|exefs| &exefs.files)
        .filter(move |file| names.contains(&file.name))
        .map(|file| file.file.file.clone())
}

/// Plans the export: what goes into `luma/titles/<ID>/` and what LayeredFS cannot carry.
pub fn plan_layeredfs(project: &LoadedProject) -> Result<LayeredFsPlan, BuildError> {
    let (code_index, content) = code_content(project).ok_or_else(|| {
        BuildError::Invalid("no content of the project holds code; LayeredFS needs a game".into())
    })?;
    let exheader =
        content.ncch.exheader.as_ref().ok_or_else(|| {
            BuildError::Invalid(format!("{} has no exheader.bin", content.folder))
        })?;
    let bytes =
        crate::build::read_all(&project.root, &exheader.file, 0x800).map_err(|err| match err {
            BuildError::Read(err) => BuildError::Invalid(format!("{}: {err}", exheader.file)),
            other => other,
        })?;
    let mut plan = LayeredFsPlan {
        title_id: ExHeader::parse(&bytes)?.program_id,
        romfs: Vec::new(),
        code: None,
        exheader: false,
        not_exported: Vec::new(),
    };
    for i in 0..project.manifest.content.len() {
        if i == code_index {
            continue;
        }
        for path in all_changes(project, i) {
            plan.not_exported.push(format!(
                "{path} (content {:04x} is not the game program)",
                project.manifest.content[i].index
            ));
        }
    }
    let changes = &project.changes[code_index];
    let folder = &content.folder;
    plan.exheader = changes.exheader;
    for (changed, name) in [(changes.logo, "logo.bin"), (changes.plain, "plain.bin")] {
        if changed {
            plan.not_exported
                .push(format!("{folder}/{name} (LayeredFS cannot replace it)"));
        }
    }
    let others: Vec<String> = changes
        .exefs
        .iter()
        .filter(|name| *name != ".code")
        .cloned()
        .collect();
    for path in exefs_paths(content, &others) {
        plan.not_exported.push(format!(
            "{path} (LayeredFS cannot replace ExeFS files other than the code)"
        ));
    }
    if let Some(romfs) = &changes.romfs {
        plan.romfs = romfs.changed.iter().chain(&romfs.added).cloned().collect();
        plan.romfs.sort();
        for path in &romfs.removed {
            plan.not_exported
                .push(format!("{folder}/romfs/{path} (removed)"));
        }
    }
    let code_edited = changes.exefs.iter().any(|name| name == ".code");
    plan.code = match project.patches.as_slice() {
        [single] if !code_edited => {
            let extension = single
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase());
            match extension.as_deref() {
                Some(ext @ ("ips" | "bps")) => Some(CodeExport::Patch {
                    name: format!("code.{ext}"),
                    source: format!("patches/{single}"),
                }),
                _ => Some(CodeExport::Bin),
            }
        }
        [] if !code_edited => None,
        _ => Some(CodeExport::Bin),
    };
    // A copied patch must apply as `build` would apply it, or it would only fail on the console.
    if let Some(CodeExport::Patch { .. }) = &plan.code {
        code_bytes(project, content, changes, &read_patches(project)?)?;
    }
    if plan.romfs.is_empty() && plan.code.is_none() && !plan.exheader {
        return Err(BuildError::NothingForAMod {
            title_id: plan.title_id,
            not_exported: plan.not_exported,
        });
    }
    Ok(plan)
}

pub fn export_layeredfs(
    project: &LoadedProject,
    plan: &LayeredFsPlan,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<LayeredFsSummary, BuildError> {
    if crate::build::is_inside(&project.root, target) {
        return Err(BuildError::TargetInsideProject {
            target: target.to_path_buf(),
        });
    }
    let title_dir = format!("luma/titles/{:016X}", plan.title_id);
    let (code_index, content) = code_content(project).expect("planned from this project");
    let writer = DirWriter::create_replacing(target, inputs, force, &EXPORT)?;
    let mut summary = LayeredFsSummary {
        files: 0,
        bytes: 0,
        title_dir: title_dir.clone(),
    };
    let cancelled = |err: crate::output::OutputError| {
        if cancel.is_cancelled() {
            BuildError::Cancelled
        } else {
            BuildError::Output(err)
        }
    };
    let copy = |summary: &mut LayeredFsSummary, from: &str, to: &str| -> Result<(), BuildError> {
        let source = FileSource::open(&project.root.join(from)).map_err(|source| {
            BuildError::Read(ReadError::Io {
                what: "project file",
                source,
            })
        })?;
        writer
            .write_file(Path::new(&format!("{title_dir}/{to}")), |w| {
                copy_range(&source, 0, source.len(), w, cancel).map(|_| ())
            })
            .map_err(cancelled)?;
        summary.files += 1;
        summary.bytes += source.len();
        Ok(())
    };
    for path in &plan.romfs {
        copy(
            &mut summary,
            &format!("{}/romfs/{path}", content.folder),
            &format!("romfs/{path}"),
        )?;
    }
    if plan.exheader {
        let exheader = content
            .ncch
            .exheader
            .as_ref()
            .expect("planned from this project");
        copy(&mut summary, &exheader.file, "exheader.bin")?;
    }
    match &plan.code {
        None => {}
        Some(CodeExport::Patch { name, source }) => copy(&mut summary, source, name)?,
        Some(CodeExport::Bin) => {
            let patches = read_patches(project)?;
            let code = code_bytes(project, content, &project.changes[code_index], &patches)?
                .expect("the plan saw a code change");
            writer
                .write_file(Path::new(&format!("{title_dir}/code.bin")), |w| {
                    w.write_all(&code.bytes)
                })
                .map_err(cancelled)?;
            summary.files += 1;
            summary.bytes += code.bytes.len() as u64;
        }
    }
    if cancel.is_cancelled() {
        return Err(BuildError::Cancelled);
    }
    if let Some(path) = project.changed_since_load() {
        return Err(BuildError::ChangedDuringBuild { path });
    }
    writer.commit()?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::extract::extract_cia;
    use crate::reader::CiaReader;
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::{NcchSpec, build_exheader, build_ncch_spec, dummy_keys};

    const ID: u64 = 0x0004_0000_00AB_C000;

    fn extracted_spec(spec: CiaSpec) -> (tempfile::TempDir, PathBuf) {
        let keys = dummy_keys();
        let cia = build_cia(&spec, &keys);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        extract_cia(
            &CiaReader::open(&cia[..]).unwrap(),
            &keys,
            "sample.cia",
            &root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        (dir, root)
    }

    fn extracted() -> (tempfile::TempDir, PathBuf) {
        extracted_spec(CiaSpec::sample_with_romfs(&dummy_keys(), false))
    }

    fn load(root: &Path) -> LoadedProject {
        LoadedProject::load(root, &Cancel::default()).unwrap()
    }

    /// Exports `root` into `<dir>/out` and returns the title folder.
    fn export(dir: &Path, root: &Path) -> PathBuf {
        let project = load(root);
        let plan = plan_layeredfs(&project).unwrap();
        let target = dir.join("out");
        let summary =
            export_layeredfs(&project, &plan, &target, &[], false, &Cancel::default()).unwrap();
        target.join(summary.title_dir)
    }

    /// Relative paths of the files below `dir`, sorted.
    fn files(dir: &Path) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    out.push(
                        path.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    fn ips(offset: u32, data: &[u8]) -> Vec<u8> {
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(&offset.to_be_bytes()[1..]);
        patch.extend_from_slice(&(data.len() as u16).to_be_bytes());
        patch.extend_from_slice(data);
        patch.extend_from_slice(b"EOF");
        patch
    }

    #[test]
    fn romfs_edit_and_add_are_exported() {
        let (dir, root) = extracted();
        std::fs::write(root.join("0000/romfs/a.txt"), b"new text").unwrap();
        std::fs::write(root.join("0000/romfs/Dir/n.bin"), b"added").unwrap();
        let plan = plan_layeredfs(&load(&root)).unwrap();
        assert_eq!(plan.romfs, ["Dir/n.bin", "a.txt"]);
        assert_eq!((plan.code.clone(), plan.exheader), (None, false));
        assert_eq!(plan.title_id, ID);
        let title = export(dir.path(), &root);
        assert!(title.ends_with("luma/titles/0004000000ABC000"));
        assert_eq!(files(&title), ["romfs/Dir/n.bin", "romfs/a.txt"]);
        assert_eq!(
            std::fs::read(title.join("romfs/a.txt")).unwrap(),
            b"new text"
        );
    }

    #[test]
    fn nested_romfs_paths_keep_their_folders() {
        let (dir, root) = extracted();
        std::fs::create_dir_all(root.join("0000/romfs/Dir/Sub")).unwrap();
        std::fs::write(root.join("0000/romfs/Dir/Sub/deep.bin"), b"deep").unwrap();
        let title = export(dir.path(), &root);
        assert_eq!(
            std::fs::read(title.join("romfs/Dir/Sub/deep.bin")).unwrap(),
            b"deep"
        );
    }

    #[test]
    fn single_patch_is_copied_by_luma_name() {
        let (dir, root) = extracted();
        let patch = ips(0x10, &[0xEE]);
        std::fs::write(root.join("patches/fix.IPS"), &patch).unwrap();
        let plan = plan_layeredfs(&load(&root)).unwrap();
        assert_eq!(
            plan.code,
            Some(CodeExport::Patch {
                name: "code.ips".into(),
                source: "patches/fix.IPS".into()
            })
        );
        let title = export(dir.path(), &root);
        assert_eq!(files(&title), ["code.ips"]);
        assert_eq!(std::fs::read(title.join("code.ips")).unwrap(), patch);
    }

    #[test]
    fn edited_code_exports_patched_code_bin() {
        let (dir, root) = extracted();
        let path = root.join("0000/exefs/code.bin");
        let mut code = std::fs::read(&path).unwrap();
        code[0x10] ^= 0xFF;
        std::fs::write(&path, &code).unwrap();
        std::fs::write(root.join("patches/fix.ips"), ips(0x20, &[0xEE])).unwrap();
        let plan = plan_layeredfs(&load(&root)).unwrap();
        assert_eq!(plan.code, Some(CodeExport::Bin));
        let title = export(dir.path(), &root);
        code[0x20] = 0xEE;
        assert_eq!(std::fs::read(title.join("code.bin")).unwrap(), code);
    }

    #[test]
    fn exheader_change_is_exported() {
        let (dir, root) = extracted();
        let path = root.join("0000/exheader.bin");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0x1C8] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        let title = export(dir.path(), &root);
        assert_eq!(std::fs::read(title.join("exheader.bin")).unwrap(), bytes);
    }

    #[test]
    fn exheader_grown_after_load_is_refused() {
        let (_dir, root) = extracted();
        let project = load(&root);
        let path = root.join("0000/exheader.bin");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.resize(0x10_0000, 0);
        std::fs::write(&path, &bytes).unwrap();
        let err = plan_layeredfs(&project).unwrap_err();
        assert!(err.to_string().contains("exheader.bin"), "{err}");
    }

    #[test]
    fn unsupported_changes_are_listed() {
        let (dir, root) = extracted();
        std::fs::remove_file(root.join("0000/romfs/Z.bin")).unwrap();
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![1u8; 0x36C0]).unwrap();
        let project = load(&root);
        let manual = &project.romfs[1].as_ref().unwrap().files[0].path;
        std::fs::write(root.join("0001/romfs").join(manual), b"manual").unwrap();
        std::fs::write(root.join("0000/romfs/a.txt"), b"supported").unwrap();
        let plan = plan_layeredfs(&load(&root)).unwrap();
        let listed = plan.not_exported.join("\n");
        assert!(listed.contains("0000/romfs/Z.bin (removed)"), "{listed}");
        assert!(listed.contains("0000/exefs/icon.bin"), "{listed}");
        assert!(listed.contains(&format!("0001/romfs/{manual}")), "{listed}");
        export(dir.path(), &root);
    }

    #[test]
    fn nothing_to_export_is_an_error() {
        let (dir, root) = extracted();
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![1u8; 0x36C0]).unwrap();
        let project = load(&root);
        let err = plan_layeredfs(&project).unwrap_err();
        assert!(
            err.to_string()
                .contains("not exported: 0000/exefs/icon.bin"),
            "{err}"
        );
        assert!(matches!(
            err,
            BuildError::NothingForAMod { title_id, .. } if title_id == ID
        ));
        let (_dir, root) = extracted();
        let err = plan_layeredfs(&load(&root)).unwrap_err().to_string();
        assert_eq!(err, "the project has no changes to export as a mod");
        assert!(!dir.path().join("out").exists());
    }

    #[test]
    fn update_project_uses_the_aci_id() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.program_id = 0x0004_000E_00AB_C000;
        cxi.exheader = Some(build_exheader("citrus", false, ID));
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let (dir, root) = extracted_spec(spec);
        std::fs::write(root.join("0000/romfs/a.txt"), b"update").unwrap();
        assert_eq!(plan_layeredfs(&load(&root)).unwrap().title_id, ID);
        let title = export(dir.path(), &root);
        assert!(title.ends_with("luma/titles/0004000000ABC000"));
    }
}
