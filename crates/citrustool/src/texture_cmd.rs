//! `citrustool texture`: list, export and import a project's textures, and restore files.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, bail};
use citrus_core::output::Cancel;
use citrustool_texture::folder::{self, Filter};

use crate::front::text::count;
use crate::front::texture::{export_summary, holder_word, import_summary, open};

fn print(text: String) -> Result<()> {
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// The texture files, or with `file` its textures.
pub fn list_textures(dir: &Path, file: Option<&str>) -> Result<String> {
    let project = open(dir)?;
    let mut out = String::new();
    match file {
        Some(file) => {
            let entries = project.entries(file)?;
            for e in &entries {
                out.push_str(&format!(
                    "{:<32} {}\n",
                    e.inner.as_deref().unwrap_or(&e.name),
                    e.facts()
                ));
            }
            out.push_str(&format!(
                "{}\n",
                count(entries.len(), "texture", "textures")
            ));
        }
        None => {
            let files = project.files();
            for f in &files {
                let changed = if f.changed { ", changed" } else { "" };
                out.push_str(&format!(
                    "{:<15} {}{changed}\n",
                    holder_word(f.holder),
                    f.path
                ));
            }
            out.push_str(&format!(
                "{}\n",
                count(files.len(), "texture file", "texture files")
            ));
        }
    }
    Ok(out)
}

pub fn run_list(dir: &Path, file: Option<&str>) -> Result<()> {
    print(list_textures(dir, file)?)
}

/// Exports to `out`, which must be new or empty unless `force`.
pub fn export_textures(
    dir: &Path,
    out: &Path,
    prefix: Option<&str>,
    changed: bool,
    force: bool,
) -> Result<String> {
    let project = open(dir)?;
    if out.exists() && std::fs::read_dir(out)?.next().is_some() && !force {
        bail!(
            "{} is not empty (--force exports into it anyway)",
            out.display()
        );
    }
    let filter = Filter {
        prefix: prefix.map(str::to_string),
        only_changed: changed,
        romfs: None,
    };
    let report = folder::export(&project, &filter, out, &Cancel::default())?;
    Ok(export_summary(&report, out))
}

pub fn run_export(
    dir: &Path,
    out: &Path,
    prefix: Option<&str>,
    changed: bool,
    force: bool,
) -> Result<()> {
    print(export_textures(dir, out, prefix, changed, force)?)
}

pub fn import_textures(dir: &Path, folder_path: &Path, apply: bool) -> Result<String> {
    let project = open(dir)?;
    let report = folder::import(&project, folder_path, apply, &Cancel::default())?;
    Ok(import_summary(&report, apply))
}

pub fn run_import(dir: &Path, folder_path: &Path, apply: bool) -> Result<()> {
    print(import_textures(dir, folder_path, apply)?)
}

pub fn run_restore(dir: &Path, file: &str) -> Result<()> {
    let project = open(dir)?;
    let model_changed = dir
        .join(citrustool_model::project::ORIGINALS)
        .join(file)
        .is_file();
    print(if project.restore(file)? {
        let note = if model_changed {
            "Its model was changed too: that tool's original is as it was, and `model restore` \
             would bring it back.\n"
        } else {
            ""
        };
        format!("restored {file} as unpacked\n{note}")
    } else {
        format!("{file} is as unpacked already\n")
    })
}
