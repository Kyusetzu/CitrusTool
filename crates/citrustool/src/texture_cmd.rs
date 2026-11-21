//! `citrustool texture`: list, export and import a project's textures, and restore files.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, bail};
use citrus_core::output::Cancel;
use citrustool_texture::folder::{self, Filter};

use crate::front::restore_line;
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

/// Puts a changed file back.
pub fn restore_texture(dir: &Path, file: &str) -> Result<String> {
    let project = open(dir)?;
    let restored = project.restore(file)?;
    // asked after the restore, which may have put that tool's original back too
    let also = crate::front::other_original(dir, file, "CitrusTool-Texture");
    Ok(restore_line(file, restored, also))
}

pub fn run_restore(dir: &Path, file: &str) -> Result<()> {
    print(restore_texture(dir, file)?)
}

fn unit(c: char) -> Result<u16> {
    u16::try_from(u32::from(c)).map_err(|_| anyhow::anyhow!("{c} lies beyond what a font can map"))
}

pub fn run_font_list(dir: &Path, file: &str) -> Result<()> {
    let list = open(dir)?.font_characters(file)?;
    let mut out = String::new();
    for (code, glyph, w) in &list {
        let shown = char::from_u32(u32::from(*code))
            .filter(|c| !c.is_control())
            .map_or("".to_string(), |c| c.to_string());
        out.push_str(&format!(
            "U+{code:04X} {shown:<2} glyph {glyph:<5} left {} width {} advance {}\n",
            w.left, w.glyph, w.advance
        ));
    }
    out.push_str(&format!(
        "{}\n",
        count(list.len(), "character", "characters")
    ));
    print(out)
}

fn changed_line(what: String, file: &str, apply: bool) -> String {
    if apply {
        format!("{what}. `citrustool texture restore` brings {file} back\n")
    } else {
        format!("{what}: not written; --apply writes it\n")
    }
}

pub fn run_font_width(
    dir: &Path,
    file: &str,
    c: char,
    (left, glyph, advance): (Option<i8>, Option<u8>, Option<u8>),
    apply: bool,
) -> Result<()> {
    let project = open(dir)?;
    let code = unit(c)?;
    let (_, index, now) = project
        .font_characters(file)?
        .into_iter()
        .find(|e| e.0 == code)
        .ok_or_else(|| anyhow::anyhow!("{file} does not have {c}"))?;
    let new = citrustool_texture::bcfnt::Widths {
        left: left.unwrap_or(now.left),
        glyph: glyph.unwrap_or(now.glyph),
        advance: advance.unwrap_or(now.advance),
    };
    let (old, out) = project.font_with_widths(file, index, new)?;
    if old == out {
        return print(format!("{c}: nothing changes\n"));
    }
    if apply {
        project.save_font(file, &old, &out)?;
    }
    print(changed_line(format!("{c}: widths changed"), file, apply))
}

pub fn run_font_add(
    dir: &Path,
    file: &str,
    c: char,
    png: &Path,
    (left, glyph, advance): (i8, Option<u8>, u8),
    apply: bool,
) -> Result<()> {
    let project = open(dir)?;
    let cell = folder::read_png(png)?;
    let widths = citrustool_texture::bcfnt::Widths {
        left,
        glyph: glyph.unwrap_or(u8::try_from(cell.width).unwrap_or(u8::MAX)),
        advance,
    };
    let (old, out) = project.font_with_character(file, unit(c)?, &cell, widths)?;
    if apply {
        project.save_font(file, &old, &out)?;
    }
    print(changed_line(format!("{c}: added"), file, apply))
}
