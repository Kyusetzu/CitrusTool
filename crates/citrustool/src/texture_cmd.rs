//! `citrustool texture`: list, export and import a project's textures, and restore files.

use std::io::Write;
use std::path::Path;

use anyhow::{Result, bail};
use citrus_core::output::Cancel;
use citrustool_texture::folder::{self, Filter};

use crate::front::text::count;
use crate::front::texture::{export_summary, holder_word, import_summary, open};

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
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
            for (name, why) in project.unread(file)? {
                out.push_str(&format!("Not read: {name}: {why}\n"));
            }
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
    let stop = crate::signals::after_writing();
    let report = folder::import(&project, folder_path, apply, &stop)?;
    Ok(import_summary(&report, apply))
}

pub fn run_import(dir: &Path, folder_path: &Path, apply: bool) -> Result<()> {
    print(import_textures(dir, folder_path, apply)?)
}

/// Puts a changed file back.
pub fn restore_texture(dir: &Path, file: &str) -> Result<String> {
    let project = open(dir)?;
    Ok(crate::front::restore_said_by(
        dir,
        file,
        "CitrusTool-Texture",
        || crate::front::texture::restore(&project, file),
    )?)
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
    project.writable(file)?;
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
    project.writable(file)?;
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

/// What `texture icon` changes: `REGION`s or "all", `BOARD=AGE`, `SWITCH=on|off`.
#[derive(Debug, Default)]
pub struct IconChanges {
    pub regions: Vec<String>,
    pub ratings: Vec<String>,
    pub switches: Vec<String>,
}

/// The settings in the project's icon file; with changes, what they do, written with `apply`.
pub fn icon(dir: &Path, changes: &IconChanges, apply: bool) -> Result<String> {
    use citrustool_texture::smdh::{
        BOARDS, EVERY_REGION, FLAGS_KNOWN, REGIONS, rating, rating_text,
    };
    let project = open(dir)?;
    let path = project
        .icon_path()
        .ok_or_else(|| anyhow::anyhow!("this project has no icon file"))?;
    let old = project.icon_settings(&path)?;
    let mut new = old;
    let named_regions = REGIONS.iter().fold(0, |bits, r| bits | r.0);
    if !changes.regions.is_empty() {
        // bits that are not named stay; "all" is more than the named ones
        new.regions = match old.regions {
            EVERY_REGION => 0,
            bits => bits & !named_regions,
        };
        for name in changes.regions.iter().map(|n| n.trim()) {
            new.regions |= if name.eq_ignore_ascii_case("all") {
                EVERY_REGION
            } else {
                let known = REGIONS.iter().find(|r| r.1.eq_ignore_ascii_case(name));
                known
                    .ok_or_else(|| {
                        let names = REGIONS.map(|r| r.1).join(", ");
                        anyhow::anyhow!("{name} is none of: {names}, all")
                    })?
                    .0
            };
        }
    }
    let pair = |text: &str| -> Result<(String, String)> {
        let (a, b) = text
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("{text} is not NAME=VALUE"))?;
        Ok((a.trim().to_string(), b.trim().to_string()))
    };
    for text in &changes.ratings {
        let (board, age) = pair(text)?;
        let known = BOARDS.iter().find(|b| b.1.eq_ignore_ascii_case(&board));
        let (at, ..) = known.ok_or_else(|| {
            let names = BOARDS.map(|b| b.1).join(", ");
            anyhow::anyhow!("{board} is none of: {names}")
        })?;
        new.ratings[*at] = rating(&age).ok_or_else(|| {
            anyhow::anyhow!("{age} is no rating: write an age, all, pending or none")
        })?;
    }
    for text in &changes.switches {
        let (key, on) = pair(text)?;
        let known = FLAGS_KNOWN
            .iter()
            .find(|f| f.key.eq_ignore_ascii_case(&key));
        let flag = known.ok_or_else(|| {
            let names = FLAGS_KNOWN.map(|f| f.key).join(", ");
            anyhow::anyhow!("{key} is none of: {names}")
        })?;
        match on.as_str() {
            "on" => new.flags |= flag.bit,
            "off" => new.flags &= !flag.bit,
            _ => anyhow::bail!("{key}={on}: write on or off"),
        }
    }
    let regions = match new.regions {
        EVERY_REGION => "all".to_string(),
        bits => REGIONS
            .iter()
            .filter(|r| bits & r.0 != 0)
            .map(|r| r.1)
            .collect::<Vec<_>>()
            .join(", "),
    };
    let mut out = format!("{path}\nregions: {regions}\n");
    if new.regions != EVERY_REGION && new.regions & !named_regions != 0 {
        let rest = new.regions & !named_regions;
        out.push_str(&format!("  not named: {rest:#x}\n"));
    }
    out.push_str("ratings:\n");
    for (at, board, place) in BOARDS {
        let text = rating_text(new.ratings[at]);
        out.push_str(&format!("  {board}={text} ({place})\n"));
    }
    out.push_str("switches:\n");
    let mut rest = new.flags;
    for f in FLAGS_KNOWN {
        let on = if new.flags & f.bit != 0 { "on" } else { "off" };
        out.push_str(&format!("  {}={on} ({})\n", f.key, f.label));
        rest &= !f.bit;
    }
    if rest != 0 {
        out.push_str(&format!("  not named: {rest:#x}\n"));
    }
    let (major, minor) = new.eula;
    out.push_str(&format!("user agreement: {major}.{minor}\n"));
    if new.streetpass != 0 {
        out.push_str(&format!("StreetPass ID: {:#x}\n", new.streetpass));
    }
    if new != old {
        if apply {
            project.save_icon_settings(&path, &new)?;
        }
        out.push_str(&changed_line("the settings change".into(), &path, apply));
    } else if !(changes.regions.is_empty()
        && changes.ratings.is_empty()
        && changes.switches.is_empty())
    {
        out.push_str("nothing changes\n");
    }
    Ok(out)
}

pub fn run_icon(dir: &Path, changes: &IconChanges, apply: bool) -> Result<()> {
    print(icon(dir, changes, apply)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icons_settings_show_and_change() {
        let mut icon_file = citrustool_texture::testing::smdh_bytes();
        icon_file[0x2028] = 1;
        icon_file[0x2029] = 2;
        let files = [("0000/exefs/icon.bin", icon_file.clone())];
        let dir = citrustool_model::testing::project(&files.into());
        let changes = |r: &[&str], a: &[&str], s: &[&str]| {
            let list = |l: &[&str]| l.iter().map(|t| t.to_string()).collect();
            IconChanges {
                regions: list(r),
                ratings: list(a),
                switches: list(s),
            }
        };
        let text = icon(dir.path(), &IconChanges::default(), false).unwrap();
        assert!(
            text.contains("  visible=on (Shown on the HOME Menu)\n"),
            "{text}"
        );
        assert!(text.contains("  not named: 0x200\n"), "{text}");
        assert!(!text.contains("change"), "{text}");
        let new = changes(&["japan", "Korea"], &["esrb=10"], &["visible=off", "3d=on"]);
        let text = icon(dir.path(), &new, false).unwrap();
        assert!(text.contains("regions: Japan, Korea\n"), "{text}");
        assert!(text.contains("not written; --apply"), "{text}");
        let file = dir.path().join("0000/exefs/icon.bin");
        assert_eq!(std::fs::read(&file).unwrap(), icon_file);
        icon(dir.path(), &new, true).unwrap();
        let now = citrustool_texture::smdh::settings(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            (now.regions, now.flags, now.ratings[1]),
            (0x21, 0x204, 0x8A)
        );
        let text = icon(dir.path(), &new, true).unwrap();
        assert!(text.ends_with("nothing changes\n"), "{text}");
        for bad in [
            changes(&["Mars"], &[], &[]),
            changes(&[], &["ESRB"], &[]),
            changes(&[], &["ESRB=40"], &[]),
            changes(&[], &[], &["visible=maybe"]),
            changes(&[], &[], &["fast=on"]),
        ] {
            assert!(icon(dir.path(), &bad, true).is_err(), "{bad:?}");
        }
        assert!(
            citrustool_texture::project::TextureProject::open(dir.path())
                .unwrap()
                .restore("0000/exefs/icon.bin")
                .unwrap()
        );
        assert_eq!(std::fs::read(&file).unwrap(), icon_file);
    }

    #[test]
    fn texture_list_names_a_bch_texture_that_does_not_read() {
        use citrustool_h3d::testing::{bch_model, break_item};
        let b = break_item(&bch_model(), 3, 0);
        let dir = citrustool_model::testing::project(&std::collections::BTreeMap::from([(
            "0000/romfs/a/plain.bch",
            b,
        )]));
        let text = list_textures(dir.path(), Some("0000/romfs/a/plain.bch")).unwrap();
        assert_eq!(text.matches("Not read: ").count(), 1, "{text}");
    }

    #[test]
    fn texture_list_shows_bch_textures() {
        use citrustool_archive::camelot;
        use citrustool_archive::testing::narc_bytes;
        use citrustool_h3d::testing::bch_model;
        let cam = camelot::compress(&bch_model()).unwrap();
        let dir = citrustool_model::testing::project(&std::collections::BTreeMap::from([
            ("0000/romfs/a/plain.bch", bch_model()),
            ("0000/romfs/a/b.cam", cam.clone()),
            (
                "0000/romfs/a/d.narc",
                narc_bytes(false, true, 4, &[("p.bch", &cam)]),
            ),
        ]));
        let text = list_textures(dir.path(), None).unwrap();
        for file in [
            "0000/romfs/a/plain.bch",
            "0000/romfs/a/b.cam",
            "0000/romfs/a/d.narc::p.bch",
        ] {
            assert!(text.contains(file), "{file}: {text}");
        }
        assert!(text.contains("3 texture files\n"), "{text}");
        // a file's textures by name, with their sizes and formats
        let one = list_textures(dir.path(), Some("0000/romfs/a/b.cam")).unwrap();
        assert!(one.starts_with("tex "), "{one}");
        assert!(one.ends_with("1 texture\n"), "{one}");
        // a packed BCH reads as its plain bytes, with nothing unread
        assert!(!one.contains("Not read"), "{one}");
    }

    #[test]
    fn the_texture_list_no_longer_says_read_only() {
        use citrustool_archive::camelot;
        use citrustool_archive::testing::narc_bytes;
        use citrustool_h3d::testing::bch_model;
        use citrustool_texture::folder::{read_png, write_png};
        let cam = camelot::compress(&bch_model()).unwrap();
        let dir = citrustool_model::testing::project(&std::collections::BTreeMap::from([
            ("0000/romfs/a/plain.bch", bch_model()),
            (
                "0000/romfs/a/d.narc",
                narc_bytes(false, true, 4, &[("p.bch", &cam)]),
            ),
        ]));
        let before = |f: &str| std::fs::read(dir.path().join(f)).unwrap();
        let (plain, narc) = (
            before("0000/romfs/a/plain.bch"),
            before("0000/romfs/a/d.narc"),
        );
        let text = list_textures(dir.path(), None).unwrap();
        assert!(!text.contains("read-only"), "{text}");
        let out = tempfile::tempdir().unwrap();
        export_textures(dir.path(), out.path(), None, false, true).unwrap();
        let mut todo = vec![out.path().to_path_buf()];
        let mut pngs = 0;
        while let Some(at) = todo.pop() {
            for e in std::fs::read_dir(at).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    todo.push(path);
                } else if path.extension().is_some_and(|x| x == "png") {
                    let mut image = read_png(&path).unwrap();
                    image.pixels.iter_mut().for_each(|p| *p = [0, 255, 0, 255]);
                    write_png(&path, &image).unwrap();
                    pngs += 1;
                }
            }
        }
        assert!(pngs >= 2, "{pngs}");
        let dry = import_textures(dir.path(), out.path(), false).unwrap();
        assert!(
            !dry.contains("read-only") && !dry.contains("refused:"),
            "{dry}"
        );
        let done = import_textures(dir.path(), out.path(), true).unwrap();
        assert!(done.contains("wrote 2 files"), "{done}");
        assert_ne!(before("0000/romfs/a/plain.bch"), plain);
        let listed = list_textures(dir.path(), None).unwrap();
        assert!(listed.contains("plain.bch, changed"), "{listed}");
        for (file, original) in [
            ("0000/romfs/a/plain.bch", &plain),
            ("0000/romfs/a/d.narc::p.bch", &narc),
        ] {
            let said = restore_texture(dir.path(), file).unwrap();
            assert!(!said.contains("read-only"), "{said}");
            let top = file.split("::").next().unwrap();
            assert_eq!(&before(top), original, "{file}");
        }
    }

    fn icon_with_regions(regions: u8) -> tempfile::TempDir {
        let mut b = citrustool_texture::testing::smdh_bytes();
        b[0x2018] = regions;
        let files = [("0000/exefs/icon.bin", b)];
        citrustool_model::testing::project(&files.into())
    }

    #[test]
    fn the_regions_as_printed_are_taken() {
        let dir = icon_with_regions(0x21);
        let text = icon(dir.path(), &IconChanges::default(), false).unwrap();
        let line = text.lines().find(|l| l.starts_with("regions: ")).unwrap();
        // as the command line hands it over: split at each comma
        let regions = line["regions: ".len()..].split(',').map(String::from);
        let changes = IconChanges {
            regions: regions.collect(),
            ..IconChanges::default()
        };
        let text = icon(dir.path(), &changes, false).unwrap();
        assert!(text.contains("nothing changes"), "{text}");
    }

    #[test]
    fn region_bits_without_a_name_show_and_stay() {
        let dir = icon_with_regions(0x84);
        let text = icon(dir.path(), &IconChanges::default(), false).unwrap();
        assert!(text.contains("Europe\n  not named: 0x80\n"), "{text}");
        let changes = IconChanges {
            regions: vec!["Japan".into()],
            ..IconChanges::default()
        };
        icon(dir.path(), &changes, true).unwrap();
        let now = std::fs::read(dir.path().join("0000/exefs/icon.bin")).unwrap();
        assert_eq!(now[0x2018], 0x81);
    }
}
