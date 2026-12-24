//! `citrustool texture layout`: list, draw and change a project's layouts.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use citrus_core::output::{WriteOptions, lies_inside, write_file_atomic};
use citrustool_texture::apng::{encode_apng, encode_png};
use citrustool_texture::layout::{Layout, PaneKind};
use citrustool_texture::layout_draw::draw;
use citrustool_texture::layout_patch::{LayoutEdit, MaterialEdit, PaneEdit, apply as apply_edits};

use crate::front::text::count;
use crate::front::texture::open;

/// Frames a second the layouts run at on the console.
const FRAMES_PER_SECOND: u16 = 60;

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// `archive::path/in/it.bclyt` in its two parts; the archive may itself lie in another one.
fn split(layout: &str) -> Result<(&str, &str)> {
    layout
        .rsplit_once("::")
        .ok_or_else(|| anyhow!("{layout} names no layout: write archive::path/in/it.bclyt"))
}

pub fn list_layouts(dir: &Path, archive: Option<&str>) -> Result<String> {
    let project = open(dir)?;
    let mut out = String::new();
    match archive {
        Some(archive) => {
            let list = project.layouts(archive)?;
            for inner in &list {
                out.push_str(&format!("{archive}::{inner}\n"));
            }
            out.push_str(&format!("{}\n", count(list.len(), "layout", "layouts")));
        }
        None => {
            let files = project.layout_files();
            for f in &files {
                let changed = if f.changed { ", changed" } else { "" };
                out.push_str(&format!(
                    "{:<11} {}{changed}\n",
                    count(f.layouts.len(), "layout", "layouts"),
                    f.path
                ));
            }
            out.push_str(&format!("{}\n", count(files.len(), "archive", "archives")));
        }
    }
    Ok(out)
}

pub fn run_list(dir: &Path, archive: Option<&str>) -> Result<()> {
    print(list_layouts(dir, archive)?)
}

/// The panes, indented under their parents.
pub fn pane_lines(layout: &Layout) -> String {
    let mut out = format!("canvas {}×{}\n", layout.width, layout.height);
    let mut depth = vec![0usize; layout.panes.len()];
    for (i, p) in layout.panes.iter().enumerate() {
        depth[i] = p.parent.filter(|&q| q < i).map_or(0, |q| depth[q] + 1);
        let hidden = if p.visible { "" } else { ", hidden" };
        let extra = match &p.kind {
            PaneKind::Picture(s) => layout
                .materials
                .get(s.material)
                .and_then(|m| m.maps.first())
                .map_or(String::new(), |m| format!(", {}", m.image)),
            _ => String::new(),
        };
        out.push_str(&format!(
            "{:indent$}{} ({}, {}×{} at {},{}{hidden}{extra})\n",
            "",
            p.name,
            p.kind.word(),
            p.size[0],
            p.size[1],
            p.translate[0],
            p.translate[1],
            indent = depth[i] * 2,
        ));
    }
    out.push_str(&format!("{}\n", count(layout.panes.len(), "pane", "panes")));
    out
}

pub fn run_panes(dir: &Path, layout: &str) -> Result<()> {
    let (archive, inner) = split(layout)?;
    print(pane_lines(&open(dir)?.layout(archive, inner)?))
}

pub fn anim_lines(dir: &Path, layout: &str) -> Result<String> {
    let (archive, inner) = split(layout)?;
    let project = open(dir)?;
    let mut out = String::new();
    let list = project.layout_anims(archive, inner)?;
    for e in &list {
        let anim = project.layout_anim(archive, &e.member)?;
        let other = if e.other { ", of no layout" } else { "" };
        let looped = if anim.looped { ", loops" } else { "" };
        out.push_str(&format!(
            "{} ({}{looped}{other})\n",
            e.name,
            count(usize::from(anim.frames), "frame", "frames"),
        ));
    }
    out.push_str(&format!(
        "{}\n",
        count(list.len(), "animation", "animations")
    ));
    Ok(out)
}

pub fn run_anims(dir: &Path, layout: &str) -> Result<()> {
    print(anim_lines(dir, layout)?)
}

/// Draws a layout to `out`, refused inside the project.
pub fn render_layout(
    dir: &Path,
    layout: &str,
    out: &Path,
    anim: Option<&str>,
    frame: Option<f32>,
    all_frames: bool,
) -> Result<String> {
    if lies_inside(dir, out)? {
        bail!(
            "{} lies inside the project: write it elsewhere",
            out.display()
        );
    }
    if frame.is_some() && anim.is_none() {
        bail!("--frame needs --anim");
    }
    let (archive, inner) = split(layout)?;
    let project = open(dir)?;
    let base = project.layout(archive, inner)?;
    let assets = project.layout_assets(archive)?;
    let playing = match anim {
        Some(name) => {
            let list = project.layout_anims(archive, inner)?;
            let entry = list
                .iter()
                .find(|e| e.name == name)
                .ok_or_else(|| anyhow!("{layout} has no animation {name}"))?;
            Some(project.layout_anim(archive, &entry.member)?)
        }
        None => None,
    };
    let at = |frame: f32| {
        let mut posed = base.clone();
        if let Some(a) = &playing {
            a.apply(&mut posed, frame);
        }
        draw(&posed, &assets).image
    };
    let first = at(frame.unwrap_or(0.0));
    let cut_short = draw(&base, &assets).cut_short;
    let (bytes, what) = match (&playing, all_frames) {
        (Some(a), true) => {
            let frames = usize::from(a.frames).max(1);
            (
                encode_apng(
                    (first.width, first.height),
                    frames,
                    FRAMES_PER_SECOND,
                    |i| at(i as f32).pixels,
                )?,
                count(frames, "frame", "frames"),
            )
        }
        _ => (
            encode_png(first.width, first.height, &first.pixels)?,
            format!("{}×{}", first.width, first.height),
        ),
    };
    write_file_atomic(
        out,
        &[],
        WriteOptions {
            force: true,
            private: false,
        },
        |w| w.write_all(&bytes),
    )
    .with_context(|| format!("writing {}", out.display()))?;
    let mut report = format!("{layout}: {what} drawn to {}\n", out.display());
    if cut_short {
        report.push_str("drawn approximately: it takes too much work to draw it all\n");
    }
    for line in base.approximations(&assets) {
        report.push_str(&format!("drawn approximately: {line}\n"));
    }
    Ok(report)
}

pub fn run_render(
    dir: &Path,
    layout: &str,
    out: &Path,
    anim: Option<&str>,
    frame: Option<f32>,
    all_frames: bool,
) -> Result<()> {
    print(render_layout(dir, layout, out, anim, frame, all_frames)?)
}

/// The flags of `layout edit`.
#[derive(Debug, Default)]
pub struct EditFlags {
    pub pane: Option<String>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub turn: Option<f32>,
    pub scale_x: Option<f32>,
    pub scale_y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub alpha: Option<u8>,
    pub visible: Option<bool>,
    pub color: Option<String>,
    pub material: Option<String>,
    pub slot: Option<String>,
}

fn parse_color(text: &str) -> Result<[u8; 4]> {
    let bad = || anyhow!("{text} is no colour: write RRGGBBAA");
    if text.len() != 8 || !text.is_ascii() {
        return Err(bad());
    }
    let mut out = [0; 4];
    for (i, v) in out.iter_mut().enumerate() {
        *v = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(out)
}

fn edit_of(flags: EditFlags) -> Result<LayoutEdit> {
    if flags.slot.is_some() && flags.material.is_none() {
        bail!("--slot goes with --material");
    }
    let color = flags.color.as_deref().map(parse_color).transpose()?;
    if let Some(material) = flags.material {
        let slot = match flags.slot.as_deref().unwrap_or_default() {
            "black" => 0,
            "white" => 1,
            n => match n.parse::<usize>() {
                Ok(n @ 2..=6) => n,
                _ => bail!("--slot takes black, white or 2 to 6"),
            },
        };
        return Ok(LayoutEdit::Material(MaterialEdit {
            material,
            slot,
            color: color.ok_or_else(|| anyhow!("--slot needs --color"))?,
        }));
    }
    Ok(LayoutEdit::Pane(PaneEdit {
        pane: flags.pane.ok_or_else(|| anyhow!("--pane or --material"))?,
        x: flags.x,
        y: flags.y,
        turn: flags.turn,
        scale_x: flags.scale_x,
        scale_y: flags.scale_y,
        width: flags.width,
        height: flags.height,
        alpha: flags.alpha,
        visible: flags.visible,
        colors: [color; 4],
    }))
}

/// A change to a layout: shown, and with `apply` written.
pub fn edit_layout(dir: &Path, layout: &str, flags: EditFlags, apply: bool) -> Result<String> {
    let (archive, inner) = split(layout)?;
    let project = open(dir)?;
    let edit = edit_of(flags)?;
    let edits = [edit];
    let old = project.layout_bytes(archive, inner)?;
    let new = apply_edits(&old, &edits)?;
    let changed = old.iter().zip(&new).filter(|(a, b)| a != b).count();
    if changed == 0 {
        return Ok(format!("{layout}: nothing changes\n"));
    }
    if !apply {
        return Ok(format!(
            "{layout}: {} would change. Nothing written; --apply writes it\n",
            count(changed, "byte", "bytes")
        ));
    }
    project.save_layout(archive, inner, &edits)?;
    Ok(format!(
        "{layout}: {} changed. `citrustool texture restore` brings the file back\n",
        count(changed, "byte", "bytes")
    ))
}

pub fn run_edit(dir: &Path, layout: &str, flags: EditFlags, apply: bool) -> Result<()> {
    print(edit_layout(dir, layout, flags, apply)?)
}
