//! `citrustool model`: list a project's models, look into them, draw them and export them.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use citrus_core::output::{Cancel, WriteOptions, write_file_atomic};
use citrustool_model::anim::Animation;
use citrustool_model::bch_write;
use citrustool_model::export::{AlphaOut, Format, Options, Target, Up, export, export_with};
use citrustool_model::gltf_in;
use citrustool_model::import::{ImportOptions, import};
use citrustool_model::light;
use citrustool_model::patch::{self, ColorEdit, ColorSlot, Edits, MapEdit};
use citrustool_model::pose;
use citrustool_model::project::{
    AnimationIndex, AnimationInfo, ModelProject, Near, SceneKind, romfs_path,
};
use citrustool_model::render::{
    Background, Camera, Projection, Settings, Shading, Viewpoint, render,
};
use citrustool_model::scene::Model;

use crate::front::model::{
    batch_summary, describe, export_summary, facts, import_summary, missing_textures,
};
use crate::front::text::count;

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// How to export, as typed: a target's defaults and what is said on top of them.
#[derive(Debug, Clone, Default)]
pub struct ExportFlags {
    pub target: Option<Target>,
    pub format: Option<Format>,
    pub up: Option<Up>,
    pub scale: Option<f32>,
    pub flip_v: bool,
    pub no_skeleton: bool,
    pub no_normals: bool,
    pub no_colors: bool,
    pub no_textures: bool,
    pub alpha: Option<AlphaOut>,
    pub hidden: bool,
}

impl ExportFlags {
    /// The options these flags ask for.
    pub fn options(&self) -> Options {
        let mut o = self.target.map_or_else(Options::default, Target::options);
        if let Some(format) = self.format {
            o.format = format;
        }
        if let Some(up) = self.up {
            o.up = up;
        }
        if let Some(scale) = self.scale {
            o.scale = scale;
        }
        if let Some(alpha) = self.alpha {
            o.alpha = alpha;
        }
        o.flip_v |= self.flip_v;
        o.skeleton &= !self.no_skeleton;
        o.normals &= !self.no_normals;
        o.tangents &= !self.no_normals;
        o.vertex_colors &= !self.no_colors;
        o.textures &= !self.no_textures;
        o.hidden_meshes |= self.hidden;
        o
    }
}

/// How to draw, as typed.
#[derive(Debug, Clone)]
pub struct RenderFlags {
    pub model: Option<String>,
    pub size: (usize, usize),
    pub shading: Option<Shading>,
    pub view: Option<Viewpoint>,
    pub wireframe: bool,
    pub skeleton: bool,
    pub no_grid: bool,
    pub background: Option<Background>,
    pub antialias: usize,
    /// An animation of `model anims`, and the frame to draw.
    pub animation: Option<String>,
    pub frame: f32,
    /// Instead of one picture: every frame of the animation into this folder.
    pub sequence: bool,
    /// Instead of one picture: all frames in one animated PNG.
    pub animated: bool,
    /// Light it with the lights of this file instead of the viewer's.
    pub light_from: Option<String>,
    /// Draw it in this fog of the project.
    pub fog: Option<String>,
    /// Look through this camera of the project.
    pub camera: Option<String>,
}

/// The files with models and the models in them.
pub fn list_models(dir: &Path, only: Option<&str>) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let mut out = String::new();
    let (mut files, mut models) = (0, 0);
    for file in project.files() {
        let short = romfs_path(&file);
        if only.is_some_and(|p| !short.starts_with(p) && !file.starts_with(p)) {
            continue;
        }
        let names = project.model_names(&file).unwrap_or_default();
        if names.is_empty() {
            continue;
        }
        files += 1;
        models += names.len();
        out.push_str(&format!("{file}: {}\n", names.join(", ")));
    }
    out.push_str(&format!(
        "{} in {}\n",
        count(models, "model", "models"),
        count(files, "file", "files")
    ));
    // what models use from files of their own
    let support: Vec<String> = project
        .support_files()
        .into_iter()
        .filter(|f| only.is_none_or(|p| romfs_path(f).starts_with(p) || f.starts_with(p)))
        .collect();
    if !support.is_empty() {
        out.push_str("\nwithout a model, for models to use:\n");
        for f in &support {
            let what = project
                .support(f)
                .map_or_else(|e| e.to_string(), |s| s.summary());
            out.push_str(&format!("{f}: {what}\n"));
        }
    }
    Ok(out)
}

pub fn run_list(dir: &Path, only: Option<&str>) -> Result<()> {
    print(list_models(dir, only)?)
}

/// The models of `file` the name asks for.
fn chosen(project: &ModelProject, file: &str, name: Option<&str>) -> Result<Vec<Model>> {
    let models = project
        .models(file)
        .with_context(|| format!("cannot read {file}"))?;
    if models.is_empty() {
        bail!("{file} holds no model");
    }
    match name {
        None => Ok(models),
        // a whole file as one model
        Some("all") if !models.iter().any(|m| m.name == "all") => {
            Ok(vec![Model::joined("all", &models)])
        }
        Some(name) => {
            let known: Vec<String> = models.iter().map(|m| m.name.clone()).collect();
            let found: Vec<Model> = models.into_iter().filter(|m| m.name == name).collect();
            if found.is_empty() {
                bail!(
                    "{file} holds no model {name}: it holds {}",
                    known.join(", ")
                );
            }
            Ok(found)
        }
    }
}

/// What `model info` prints.
pub fn model_info(dir: &Path, file: &str, name: Option<&str>) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let index = project.texture_index();
    let mut out = String::new();
    for model in chosen(&project, file, name)? {
        let textures = project.textures(file, &[&model], Some(&index))?;
        out.push_str(&describe(&model, &textures));
    }
    if name.is_none() {
        for (what, why) in project.unread(file)? {
            out.push_str(&format!("Not read: {what}: {why}\n"));
        }
    }
    Ok(out)
}

pub fn run_info(dir: &Path, file: &str, name: Option<&str>) -> Result<()> {
    print(model_info(dir, file, name)?)
}

/// Which animations go into an export.
#[derive(Debug, Clone, Default)]
pub struct ExportAnimation {
    /// Names as `model anims` shows them, or `all` for all that fit.
    pub names: Vec<String>,
    /// Instead of moving: the model held at this frame of the first one.
    pub still: Option<f32>,
}

/// Exports the models of `file`; several go into a folder each.
pub fn export_models(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    out: &Path,
    flags: &ExportFlags,
    animation: &ExportAnimation,
) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let index = project.texture_index();
    let options = flags.options();
    project.check_outside(out)?;
    let models = chosen(&project, file, name)?;
    let several = models.len() > 1;
    let mut text = String::new();
    // it reads the whole project, so only when asked, and once
    let everything = if animation.names.is_empty() {
        AnimationIndex::default()
    } else {
        project.animation_index()
    };
    let near = if animation.names.is_empty() {
        Near::default()
    } else {
        project.animations_near(file)
    };
    for model in &models {
        let textures = project.textures(file, &[model], Some(&index))?;
        let folder = if several {
            out.join(citrustool_model::export::safe_name(&model.name))
        } else {
            out.to_path_buf()
        };
        let mut chosen_ones = Vec::new();
        if !animation.names.is_empty() {
            let choices = everything.for_model(model, file, &near);
            for wanted in &animation.names {
                if wanted == "all" {
                    chosen_ones.extend(choices.iter().cloned());
                    continue;
                }
                let found = choices
                    .iter()
                    .find(|c| is_named(c, wanted))
                    .ok_or_else(|| anyhow!("no animation {wanted} fits {}", model.name))?;
                chosen_ones.push(found.clone());
            }
        }
        let clips = project.clips(&chosen_ones)?;
        let report = match (animation.still, clips.first()) {
            (Some(frame), Some(clip)) => {
                let playing: Vec<&Animation> = clip.animations.iter().collect();
                let held = pose::apply(model, &playing, frame);
                export(&held, &textures, &options, &[], &folder)?
            }
            _ => export_with(model, &textures, &options, &[], &folder, &clips)?,
        };
        text.push_str(&export_summary(&report, &folder));
    }
    Ok(text)
}

pub fn run_export(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    out: &Path,
    flags: &ExportFlags,
    animation: &ExportAnimation,
) -> Result<()> {
    print(export_models(dir, file, name, out, flags, animation)?)
}

pub fn run_export_all(
    dir: &Path,
    only: Option<&str>,
    out: &Path,
    flags: &ExportFlags,
) -> Result<()> {
    let project = ModelProject::open(dir)?;
    let report = project.export_all(only, &flags.options(), out, &Cancel::default(), |_, _| {})?;
    print(batch_summary(&report, out))
}

/// Whether `wanted` names the animation: by its name, or as `NAME@FILE` where several files have
/// one of that name.
fn is_named(info: &AnimationInfo, wanted: &str) -> bool {
    let of = |(name, file): (&str, &str)| {
        let rest = info.file.strip_suffix(file);
        info.name == name && rest.is_some_and(|r| r.is_empty() || r.ends_with(['/', ':']))
    };
    info.name == wanted || wanted.rsplit_once('@').is_some_and(of)
}

/// The animation a name asks for, among what can play on the model.
fn chosen_animation(
    project: &ModelProject,
    index: &AnimationIndex,
    model: &Model,
    file: &str,
    name: &str,
) -> Result<(AnimationInfo, Vec<Animation>)> {
    let choices = index.for_model(model, file, &project.animations_near(file));
    let info = choices
        .iter()
        .find(|c| is_named(c, name))
        .cloned()
        .ok_or_else(|| anyhow!("no animation {name} fits {}: see `model anims`", model.name))?;
    let list = project
        .animations(&info.file, &info.name)
        .with_context(|| format!("cannot read {}", info.file))?;
    Ok((info, list))
}

/// The names there are instead of one that was not found: the first few, those nearest first.
fn others<'a>(names: impl Iterator<Item = &'a String>) -> String {
    let mut list: Vec<&str> = Vec::new();
    for name in names {
        if !list.contains(&name.as_str()) {
            list.push(name);
        }
    }
    match list.len() {
        0 => " here, nor any other".to_string(),
        1..=8 => format!(" here; there are: {}", list.join(", ")),
        n => format!(
            " here; there are {n}, the nearest: {}",
            list[..8].join(", ")
        ),
    }
}

fn write_png(out: &Path, png: &[u8]) -> Result<()> {
    write_file_atomic(
        out,
        &[],
        WriteOptions {
            force: true,
            private: false,
        },
        |w| w.write_all(png),
    )?;
    Ok(())
}

/// `MATERIAL.SLOT=RRGGBBAA` for `model edit`.
pub fn parse_color_edit(text: &str) -> Result<ColorEdit, String> {
    let (target, hex) = text
        .split_once('=')
        .ok_or("expected MATERIAL.SLOT=RRGGBBAA")?;
    let (material, slot) = target
        .rsplit_once('.')
        .ok_or("expected MATERIAL.SLOT=RRGGBBAA")?;
    let slot = ColorSlot::parse(slot).ok_or(format!(
        "{slot} is no colour: emission, ambient, diffuse, specular0, specular1, constant0 to 5 or blend"
    ))?;
    if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("a colour is eight hex digits, RRGGBBAA".to_string());
    }
    let channel = |i: usize| {
        u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_or(0.0, |v| f32::from(v) / 255.0)
    };
    Ok(ColorEdit {
        material: material.to_string(),
        slot,
        rgba: [channel(0), channel(1), channel(2), channel(3)],
    })
}

/// `MATERIAL.UNIT=SX,SY,R,TX,TY` for `model edit`.
pub fn parse_map_edit(text: &str) -> Result<MapEdit, String> {
    let wrong = "expected MATERIAL.UNIT=SX,SY,R,TX,TY";
    let (target, values) = text.split_once('=').ok_or(wrong)?;
    let (material, unit) = target.rsplit_once('.').ok_or(wrong)?;
    let unit: usize = unit.parse().map_err(|_| wrong)?;
    let v: Vec<f32> = values
        .split(',')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| wrong)?;
    let [sx, sy, r, tx, ty] = v[..] else {
        return Err(wrong.to_string());
    };
    Ok(MapEdit {
        material: material.to_string(),
        unit,
        scale: [sx, sy],
        rotation: r,
        translation: [tx, ty],
    })
}

/// Changes a model of `file`; with `dry_run` only says what would change.
pub fn edit_model(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    edits: &Edits,
    dry_run: bool,
) -> Result<String> {
    if edits.is_empty() {
        bail!("nothing to change: give --color, --uv, --show or --hide");
    }
    let project = ModelProject::open(dir)?;
    let models = project
        .model_names(file)
        .with_context(|| format!("cannot read {file}"))?;
    let name = match name {
        Some(name) => name.to_string(),
        None => models
            .first()
            .cloned()
            .ok_or_else(|| anyhow!("{file} holds no model"))?,
    };
    let bytes = project.read(file)?;
    let (new, notes) = match SceneKind::of(&bytes) {
        Some(SceneKind::Bch) => {
            let done = bch_write::edit_noted(&bytes, &name, edits)?;
            (done.bytes, done.notes)
        }
        Some(kind) if kind.only_read().is_some() => {
            bail!("{file}: {}", kind.only_read().unwrap_or_default())
        }
        _ => (patch::edit(&bytes, &name, edits)?, Vec::new()),
    };
    let mut what = format!(
        "{name}: {}, {}, {}",
        count(edits.colors.len(), "colour", "colours"),
        count(edits.maps.len(), "texture transform", "texture transforms"),
        count(
            edits.shown.len(),
            "mesh shown or hidden",
            "meshes shown or hidden"
        ),
    );
    for note in notes {
        what.push_str(&format!("\n  {note}"));
    }
    if dry_run {
        return Ok(format!(
            "{what}\nWould change {file}; nothing written; --apply writes it.\n"
        ));
    }
    project.save(file, &new)?;
    Ok(format!(
        "{what}\nChanged {file}; `model restore` puts it back.\n"
    ))
}

pub fn run_edit(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    edits: &Edits,
    dry_run: bool,
) -> Result<()> {
    print(edit_model(dir, file, name, edits, dry_run)?)
}

/// How `model import` was asked.
#[derive(Debug, Clone, Default)]
pub struct ImportFlags {
    pub up: Option<Up>,
    pub scale: Option<f32>,
    pub flip_v: bool,
    pub dry_run: bool,
    /// Go on without the meshes that are refused.
    pub skip_refused: bool,
}

/// Brings a glTF's meshes into a model of `file`.
pub fn import_model(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    gltf: &Path,
    flags: &ImportFlags,
) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let name = match name {
        Some(name) => name.to_string(),
        None => project
            .model_names(file)
            .with_context(|| format!("cannot read {file}"))?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("{file} holds no model"))?,
    };
    let bytes = project.read(file)?;
    let read =
        gltf_in::read_file(gltf).with_context(|| format!("cannot read {}", gltf.display()))?;
    let options = ImportOptions {
        up_z: flags.up.map(|u| u == Up::Z),
        scale: flags.scale,
        flip_v: flags.flip_v.then_some(true),
    };
    let done = match SceneKind::of(&bytes) {
        Some(SceneKind::Bch) => bch_write::import(&bytes, &name, &read, &options)?,
        Some(kind) if kind.only_read().is_some() => {
            bail!("{file}: {}", kind.only_read().unwrap_or_default())
        }
        _ => import(&bytes, &name, &read, &options)?,
    };
    let mut text = import_summary(&done.report);
    if flags.dry_run {
        text.push_str("Nothing written; --apply writes it.\n");
        return Ok(text);
    }
    if !done.report.refused.is_empty() && !flags.skip_refused {
        bail!("{text}Nothing written: --skip-refused goes on without those meshes");
    }
    if done.report.done.is_empty() {
        bail!("{text}Nothing to write");
    }
    if let Some(div) = project.save(file, &done.bytes)? {
        text.push_str(&format!("{}\n", citrustool_model::div::followed(&div)));
    }
    text.push_str(&format!("Changed {file}; `model restore` puts it back.\n"));
    Ok(text)
}

pub fn run_import(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    gltf: &Path,
    flags: &ImportFlags,
) -> Result<()> {
    print(import_model(dir, file, name, gltf, flags)?)
}

/// Puts a changed file back.
pub fn restore_model(dir: &Path, file: &str) -> Result<String> {
    let project = ModelProject::open(dir)?;
    Ok(crate::front::restore_said_by(
        dir,
        file,
        "CitrusTool-Model",
        || project.restore(file),
    )?)
}

pub fn run_restore(dir: &Path, file: &str) -> Result<()> {
    print(restore_model(dir, file)?)
}

/// The BCH bytes of `file`, or why its animations are not written.
fn bch_bytes(project: &ModelProject, file: &str) -> Result<Vec<u8>> {
    let bytes = project.read(file)?;
    if SceneKind::of(&bytes) != Some(SceneKind::Bch) {
        bail!("{file}: only a BCH's animation keys are written");
    }
    Ok(bytes)
}

/// What `model anim curves` prints: each curve that can be written, by its animation, target
/// and channel, with its key count and formats.
pub fn list_curves(dir: &Path, file: &str, animation: Option<&str>) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let bytes = bch_bytes(&project, file)?;
    let lines = bch_write::anim::curves(&bytes)?;
    let lines: Vec<_> = lines
        .iter()
        .filter(|c| animation.is_none_or(|a| c.animation == a))
        .collect();
    let mut out = format!("{}\n", count(lines.len(), "curve", "curves"));
    let mut last = None;
    for c in lines {
        if last != Some((&c.animation, c.kind)) {
            out.push_str(&format!("{} ({}):\n", c.animation, c.kind.word()));
            last = Some((&c.animation, c.kind));
        }
        let formats: Vec<String> = c.formats.iter().map(u8::to_string).collect();
        out.push_str(&format!(
            "  {} {}: {}, format {}\n",
            c.target,
            c.channel,
            count(c.keys, "key", "keys"),
            formats.join("/")
        ));
    }
    Ok(out)
}

pub fn run_curves(dir: &Path, file: &str, animation: Option<&str>) -> Result<()> {
    print(list_curves(dir, file, animation)?)
}

/// How `model anim set` was asked.
#[derive(Debug, Clone)]
pub struct KeyFlags {
    pub animation: String,
    pub kind: Option<citrustool_model::anim::Kind>,
    pub target: String,
    pub curve: String,
    pub key: usize,
    pub value: f32,
    pub frame: Option<f32>,
    pub dry_run: bool,
}

/// Changes one key of a BCH animation curve; with `dry_run` only says what would change.
pub fn set_key(dir: &Path, file: &str, flags: &KeyFlags) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let bytes = bch_bytes(&project, file)?;
    let curve = bch_write::anim::find(
        &bytes,
        &flags.animation,
        flags.kind,
        &flags.target,
        &flags.curve,
    )?;
    if flags.key >= curve.keys {
        bail!(
            "{} {} has {}: give --key 0 to {}",
            curve.target,
            curve.channel,
            count(curve.keys, "key", "keys"),
            curve.keys.saturating_sub(1)
        );
    }
    let done = bch_write::anim::set_keys(
        &bytes,
        &[bch_write::anim::KeyChange {
            origin: curve.origin,
            key: flags.key,
            value: Some(flags.value),
            frame: flags.frame,
        }],
    )?;
    let mut text = format!(
        "{} ({}), {} {}:\n",
        curve.animation,
        curve.kind.word(),
        curve.target,
        curve.channel
    );
    for note in &done.notes {
        text.push_str(&format!("  {note}\n"));
    }
    if flags.dry_run {
        text.push_str(&format!(
            "Would change {file}; nothing written; --apply writes it.\n"
        ));
        return Ok(text);
    }
    project.save(file, &done.bytes)?;
    text.push_str(&format!("Changed {file}; `model restore` puts it back.\n"));
    Ok(text)
}

pub fn run_set_key(dir: &Path, file: &str, flags: &KeyFlags) -> Result<()> {
    print(set_key(dir, file, flags)?)
}

/// What `model anims` prints.
pub fn list_animations(dir: &Path, file: &str, name: Option<&str>) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let index = project.animation_index();
    let near = project.animations_near(file);
    let mut out = String::new();
    if let Some(note) = near.note() {
        out.push_str(&format!("Note: {note}\n"));
    }
    for model in chosen(&project, file, name)? {
        let choices = index.for_model(&model, file, &near);
        out.push_str(&format!(
            "{}: {}\n",
            model.name,
            count(choices.len(), "animation", "animations")
        ));
        for c in &choices {
            let kinds: Vec<&str> = c.kinds.iter().map(|k| k.word()).collect();
            out.push_str(&format!(
                "  {}: {} frames{}, {}{}\n",
                c.name,
                c.frames,
                if c.looping { ", loops" } else { "" },
                kinds.join(" + "),
                if c.file == file {
                    String::new()
                } else {
                    format!(" (in {})", romfs_path(&c.file))
                }
            ));
        }
    }
    Ok(out)
}

pub fn run_anims(dir: &Path, file: &str, name: Option<&str>) -> Result<()> {
    print(list_animations(dir, file, name)?)
}

/// Draws a model into a PNG file; returns what it says about it.
pub fn render_model(dir: &Path, file: &str, out: &Path, flags: &RenderFlags) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let index = project.texture_index();
    let model = chosen(&project, file, flags.model.as_deref())?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("{file} holds no model"))?;
    // it reads the whole project, so only when asked, and once
    let wanted = [&flags.animation, &flags.camera, &flags.fog];
    let everything = if wanted.iter().any(|w| w.is_some()) {
        project.animation_index()
    } else {
        AnimationIndex::default()
    };
    let animation = flags
        .animation
        .as_deref()
        .map(|name| chosen_animation(&project, &everything, &model, file, name))
        .transpose()?;
    let playing: Vec<&Animation> = animation.iter().flat_map(|(_, list)| list).collect();
    let more = pose::texture_names(&playing);
    let textures = project.textures_and(file, &[&model], &more, Some(&index))?;
    let mut without = missing_textures(&model, &textures);
    for name in &more {
        if !textures.map.contains_key(name) && !without.contains(name) {
            without.push(name.clone());
        }
    }
    let without = match without.is_empty() {
        true => String::new(),
        false => format!("Textures found nowhere: {}\n", without.join(", ")),
    };
    let mut settings = Settings {
        antialias: flags.antialias.clamp(1, 4),
        wireframe: flags.wireframe,
        skeleton: flags.skeleton,
        grid: !flags.no_grid,
        ..Settings::default()
    };
    if let Some(shading) = flags.shading {
        settings.shading = shading;
    }
    if let Some(background) = flags.background {
        settings.background = background;
    }
    let posed = pose::apply(&model, &playing, flags.frame);
    if let Some(lights) = &flags.light_from {
        let found = citrustool_model::project::lights_of(&project.read(lights)?)?;
        if found.is_empty() {
            if SceneKind::of(&project.read(lights)?) == Some(SceneKind::Bch) {
                bail!(
                    "{lights} holds no light the viewer can show (BCH lights are applied only where the game's code proves them)"
                );
            }
            bail!("{lights} holds no light that is on");
        }
        let found: Vec<_> = found.into_iter().map(|(_, l)| l).collect();
        light::apply(&found, &mut settings);
    }
    if let Some(name) = &flags.fog {
        let fogs = everything.fogs(file, &project.animations_near(file));
        let found = (fogs.iter().find(|f| &f.name == name))
            .ok_or_else(|| anyhow!("no fog {name}{}", others(fogs.iter().map(|f| &f.name))))?;
        settings.fog = Some(found.fog);
    }
    let camera = Camera::framing(&posed);
    let camera = flags.view.map_or(camera, |v| camera.from(v));
    let camera = match &flags.camera {
        Some(name) => {
            let cameras = everything.cameras(file, &project.animations_near(file));
            let found = cameras.iter().find(|c| &c.name == name).ok_or_else(|| {
                anyhow!(
                    "no camera {name}{}",
                    others(cameras.iter().map(|c| &c.name))
                )
            })?;
            settings.projection = Projection::Perspective(found.fov.to_degrees().clamp(5.0, 120.0));
            found.camera
        }
        None => camera,
    };
    let draw = |model: &Model| {
        render(
            model,
            &textures,
            &camera,
            &settings,
            flags.size.0,
            flags.size.1,
        )
        .png()
    };
    if flags.animated {
        let (info, _) = animation
            .as_ref()
            .ok_or_else(|| anyhow!("--animated-png needs --animation"))?;
        let frames = citrustool_model::image::picture_frames(info.frames)?;
        let png = citrustool_model::image::encode_apng(flags.size, frames, 30, |frame| {
            let posed = pose::apply(&model, &playing, frame as f32);
            render(
                &posed,
                &textures,
                &camera,
                &settings,
                flags.size.0,
                flags.size.1,
            )
        })?;
        write_png(out, &png)?;
        return Ok(format!(
            "{}: {} of {} drawn to {}\n{without}",
            model.name,
            count(frames, "frame", "frames"),
            info.name,
            out.display()
        ));
    }
    if flags.sequence {
        let (info, _) = animation
            .as_ref()
            .ok_or_else(|| anyhow!("--sequence needs --animation"))?;
        let frames = citrustool_model::image::picture_frames(info.frames)?;
        std::fs::create_dir_all(out).with_context(|| format!("cannot create {}", out.display()))?;
        for frame in 0..frames {
            let posed = pose::apply(&model, &playing, frame as f32);
            write_png(&out.join(format!("frame_{frame:04}.png")), &draw(&posed)?)?;
        }
        return Ok(format!(
            "{}: {} of {} drawn to {}\n{without}",
            model.name,
            count(frames, "frame", "frames"),
            info.name,
            out.display()
        ));
    }
    write_png(out, &draw(&posed)?)?;
    Ok(format!(
        "{}: {}\n{without}Drawn to {}\n",
        model.name,
        facts(&model),
        out.display()
    ))
}

pub fn run_render(dir: &Path, file: &str, out: &Path, flags: &RenderFlags) -> Result<()> {
    print(render_model(dir, file, out, flags)?)
}

fn program_of<'a>(
    programs: &'a [citrustool_model::shader::Program],
    file: &str,
    index: usize,
) -> Result<&'a citrustool_model::shader::Program> {
    programs
        .get(index)
        .ok_or_else(|| anyhow!("{file} has no program {index}: it has {}", programs.len()))
}

/// The loose shader files, or a file's programs.
pub fn shader_lines(dir: &Path, file: Option<&str>) -> Result<String> {
    use citrustool_model::shader;
    let project = ModelProject::open(dir)?;
    let mut out = String::new();
    match file {
        Some(file) => {
            let bytes = project.shader_bytes(file)?;
            let programs = shader::programs(&bytes);
            for (i, p) in programs.iter().enumerate() {
                out.push_str(&format!(
                    "{i}: {} instructions, {} descriptors, {} entries\n",
                    p.words, p.descriptor_count, p.entries
                ));
            }
            out.push_str(&format!("{} programs\n", programs.len()));
        }
        None => {
            let mut files = project.shader_files();
            files.extend(project.cgfx_with_shaders());
            for f in &files {
                out.push_str(f);
                out.push('\n');
            }
            out.push_str(&format!("{} shader files\n", files.len()));
        }
    }
    Ok(out)
}

pub fn run_shader_list(dir: &Path, file: Option<&str>) -> Result<()> {
    crate::stdout().write_all(shader_lines(dir, file)?.as_bytes())?;
    Ok(())
}

pub fn run_shader_show(dir: &Path, file: &str, program: usize) -> Result<()> {
    use citrustool_model::shader;
    let bytes = ModelProject::open(dir)?.shader_bytes(file)?;
    let programs = shader::programs(&bytes);
    let p = program_of(&programs, file, program)?;
    crate::stdout().write_all(shader::listing(&bytes, p).as_bytes())?;
    Ok(())
}

pub fn run_shader_import(
    dir: &Path,
    file: &str,
    text: &Path,
    program: usize,
    apply: bool,
) -> Result<()> {
    use citrustool_model::shader;
    let project = ModelProject::open(dir)?;
    let bytes = project.shader_bytes(file)?;
    let programs = shader::programs(&bytes);
    let p = program_of(&programs, file, program)?;
    let listing =
        std::fs::read_to_string(text).with_context(|| format!("reading {}", text.display()))?;
    let mut new = bytes.clone();
    shader::write_listing(&mut new, p, &listing)?;
    let changed = bytes.iter().zip(&new).filter(|(a, b)| a != b).count();
    let mut out = crate::stdout();
    if changed == 0 {
        writeln!(out, "{file}: nothing changes")?;
    } else if apply {
        project.save_shader(file, &new)?;
        writeln!(
            out,
            "{file}: {changed} bytes changed. `citrustool model restore` brings it back"
        )?;
    } else {
        writeln!(
            out,
            "{file}: {changed} bytes would change. Nothing written; --apply writes it"
        )?;
    }
    Ok(())
}

pub fn run_emitter_list(dir: &Path, file: &str, emitter: Option<usize>) -> Result<()> {
    // a CGFX names its particle sets; nothing here reads what they hold
    if let Ok(bytes) = ModelProject::open(dir)?.read(file) {
        let names = citrustool_model::cgfx::particle_names(&bytes)?;
        let mut out = String::new();
        for name in &names {
            out.push_str(name);
            out.push('\n');
        }
        out.push_str(&if names.len() == 1 {
            "1 particle set and its emitters; only their names are read\n".to_string()
        } else {
            format!(
                "{} particle sets and their emitters; only their names are read\n",
                names.len()
            )
        });
        crate::stdout().write_all(out.as_bytes())?;
        return Ok(());
    }
    let project = citrustool_texture::project::TextureProject::open(dir)?;
    let list = project.emitters(file)?;
    let mut out = String::new();
    match emitter {
        Some(n) => {
            let (e, words) = list
                .get(n)
                .ok_or_else(|| anyhow!("{file} has no emitter {n}"))?;
            out.push_str(&format!("{}/{}\n", e.set, e.name));
            for (i, w) in words.iter().enumerate() {
                out.push_str(&format!("{i:>3} 0x{w:08x} {}\n", f32::from_bits(*w)));
            }
            out.push_str("what these mean is not known; words 5 to 9 place the image\n");
        }
        None => {
            for (i, (e, _)) in list.iter().enumerate() {
                let image = e.image.as_ref().map_or("no image".to_string(), |im| {
                    format!("{}×{} {}", im.width, im.height, im.format.name())
                });
                out.push_str(&format!("{i:>4} {}/{}: {image}\n", e.set, e.name));
            }
            out.push_str(&format!("{} emitters\n", list.len()));
        }
    }
    crate::stdout().write_all(out.as_bytes())?;
    Ok(())
}

fn word_value(text: &str) -> Result<u32> {
    if let Some(digits) = text.strip_prefix("0x") {
        return u32::from_str_radix(digits, 16).map_err(|_| anyhow!("{text} is no word"));
    }
    if text.contains('.') {
        let v: f32 = text.parse().map_err(|_| anyhow!("{text} is no number"))?;
        return Ok(v.to_bits());
    }
    text.parse()
        .map_err(|_| anyhow!("{text}: write 0x… for bits, or a number with a point for a float"))
}

pub fn run_emitter_set(
    dir: &Path,
    file: &str,
    emitter: usize,
    word: usize,
    value: &str,
    apply: bool,
) -> Result<()> {
    let project = citrustool_texture::project::TextureProject::open(dir)?;
    let value = word_value(value)?;
    let list = project.emitters(file)?;
    let (_, words) = list
        .get(emitter)
        .ok_or_else(|| anyhow!("{file} has no emitter {emitter}"))?;
    let now = *words
        .get(word)
        .ok_or_else(|| anyhow!("an emitter has {} words", words.len()))?;
    let mut out = crate::stdout();
    if now == value {
        writeln!(out, "word {word}: nothing changes")?;
    } else if apply {
        project.set_emitter_word(file, emitter, word, value)?;
        writeln!(
            out,
            "word {word}: 0x{now:08x} -> 0x{value:08x}. `citrustool texture restore` brings it back"
        )?;
    } else {
        if citrustool_texture::ptcl::IMAGE_WORDS.contains(&word) {
            anyhow::bail!("word {word} places the emitter's image");
        }
        writeln!(
            out,
            "word {word}: 0x{now:08x} -> 0x{value:08x} would change. Nothing written; --apply writes it"
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use citrustool_model::testing::{cgfx_model, project};

    const FILE: &str = "0000/romfs/a/thing.bcres";

    fn fixture() -> tempfile::TempDir {
        project(&BTreeMap::from([(FILE, cgfx_model())]))
    }

    #[test]
    fn a_name_can_say_which_file_it_is_of() {
        let mut info = AnimationInfo::default();
        info.file = "0000/romfs/a/0/9/4::0005::3".into();
        info.name = "Motion 3".into();
        for good in [
            "Motion 3",
            "Motion 3@3",
            "Motion 3@0005::3",
            "Motion 3@a/0/9/4::0005::3",
            "Motion 3@0000/romfs/a/0/9/4::0005::3",
        ] {
            assert!(is_named(&info, good), "{good}");
        }
        for bad in [
            "Motion 4",
            "Motion 4@3",
            "Motion 3@0006::3",
            "Motion 3@5::3",
        ] {
            assert!(!is_named(&info, bad), "{bad}");
        }
    }

    #[test]
    fn a_pokemon_plays_the_motions_beside_it_and_is_not_changed() {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        use citrustool_model::testing::{GfCurve, gf_anim, gf_anim_bones, gf_model, gf_shader};
        let mut arm = [const { GfCurve::Rest }; 9];
        arm[7] = GfCurve::Is(5.0);
        let bones = [("Arm", false, arm)];
        let moves = |frames| gf_anim(frames, true, &[gf_anim_bones(frames, &bones)]);
        let entries = [
            pack_bytes(
                b"PC",
                4,
                &[&gf_model("Fs", "skin"), &gf_shader("Fs", true, 0)],
            ),
            pack_bytes(b"PB", 4, &[&moves(4)]),
            pack_bytes(b"PK", 4, &[&moves(9)]),
        ];
        let entries: Vec<_> = entries.into_iter().map(|b| vec![(0, b, 0)]).collect();
        let garc = garc_bytes(0x0400, 4, &entries);
        let dir = project(&BTreeMap::from([("0000/romfs/a/0/0/1", garc)]));
        let path = "0000/romfs/a/0/0/1::0000::0";
        let text = list_animations(dir.path(), path, None).unwrap();
        assert!(text.contains("Root: 2 animations"), "{text}");
        assert!(
            text.contains("Motion 0: 9 frames, loops, skeleton (in a/0/0/1::0002::0)"),
            "{text}"
        );
        let models = ModelProject::open(dir.path()).unwrap();
        let model = &models.models(path).unwrap()[0];
        let chosen = |name| {
            let index = models.animation_index();
            chosen_animation(&models, &index, model, path, name).map(|c| c.0.frames)
        };
        assert_eq!(chosen("Motion 0").unwrap(), 4.0);
        assert_eq!(chosen("Motion 0@0002::0").unwrap(), 9.0);
        assert!(chosen("Motion 0@0003::0").is_err());
        let edits = Edits {
            shown: vec![("Body".to_string(), false)],
            ..Edits::default()
        };
        let why = edit_model(dir.path(), path, None, &edits, true).unwrap_err();
        let only = citrustool_model::gfmodel::ONLY_READ;
        assert!(why.to_string().contains(only), "{why}");
    }

    #[test]
    fn a_collision_file_is_listed_and_not_changed() {
        let path = "0000/romfs/Boo.kcl";
        let ground = citrustool_model::testing::kcl_bytes(true);
        let files = std::collections::BTreeMap::from([(path, ground)]);
        let dir = citrustool_model::testing::project(&files);
        let list = list_models(dir.path(), None).unwrap();
        assert!(list.contains("Boo.kcl: Boo"), "{list}");
        let edits = Edits {
            shown: vec![("Ground 0x0100".to_string(), false)],
            ..Edits::default()
        };
        let why = edit_model(dir.path(), path, None, &edits, true).unwrap_err();
        assert!(
            why.to_string().contains(citrustool_model::kcl::ONLY_READ),
            "{why}"
        );
    }

    #[test]
    fn a_bch_is_no_shader_file_and_takes_no_shader_import() {
        use citrustool_archive::testing::rzpk_bytes;
        use citrustool_h3d::testing::bch_lit;
        let member = "0000/romfs/a/c.rzpk::m.bch";
        let archive = rzpk_bytes(true, (1, 2), &[("m.bch", &bch_lit())]);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/l.bch", bch_lit()),
            ("0000/romfs/a/c.rzpk", archive.clone()),
        ]));
        let list = shader_lines(dir.path(), None).unwrap();
        assert!(!list.contains(".bch"), "{list}");
        // its programs' listing, as the file holds it
        let lit = bch_lit();
        let programs = citrustool_model::shader::programs(&lit);
        let text = dir.path().join("prog.txt");
        std::fs::write(&text, citrustool_model::shader::listing(&lit, &programs[0])).unwrap();
        for file in [member, "0000/romfs/a/l.bch"] {
            let err = run_shader_import(dir.path(), file, &text, 0, true).unwrap_err();
            assert!(
                format!("{err:#}").contains("a BCH's shaders are read-only for now"),
                "{file}: {err:#}"
            );
        }
        // a changed shader is not written into the archive either
        let p = ModelProject::open(dir.path()).unwrap();
        let mut changed = bch_lit();
        let at = lit.windows(4).position(|w| w == b"DVLB").unwrap();
        changed[at + 0x40] ^= 1;
        let err = p.save_shader(member, &changed).unwrap_err();
        assert!(
            err.to_string()
                .contains("a BCH's shaders are read-only for now"),
            "{err}"
        );
        assert_eq!(
            std::fs::read(dir.path().join("0000/romfs/a/c.rzpk")).unwrap(),
            archive
        );
    }

    #[test]
    fn import_into_a_bch_goes_in_place_and_restores() {
        use citrustool_h3d::testing::bch_model;
        let file = "0000/romfs/a/m.bch";
        let dir = project(&BTreeMap::from([(file, bch_model())]));
        let out = tempfile::tempdir().unwrap();
        let flags = ExportFlags {
            target: None,
            format: Some(Format::Glb),
            up: None,
            scale: None,
            flip_v: false,
            no_skeleton: false,
            no_normals: false,
            no_colors: false,
            no_textures: true,
            alpha: None,
            hidden: true,
        };
        export_models(
            dir.path(),
            file,
            None,
            out.path(),
            &flags,
            &ExportAnimation::default(),
        )
        .unwrap();
        let glb = out.path().join("thing.glb");
        // the arm goes in place; the body is a strip, whose mode is not written
        let dry = ImportFlags {
            dry_run: true,
            ..ImportFlags::default()
        };
        let text = import_model(dir.path(), file, None, &glb, &dry).unwrap();
        assert!(text.contains("arm: 3 to 3 vertices"), "{text}");
        assert!(text.contains("primitive mode"), "{text}");
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bch_model());
        // read as exported at twice the size: the arm comes back at half its size
        let skip = ImportFlags {
            skip_refused: true,
            scale: Some(2.0),
            ..ImportFlags::default()
        };
        let text = import_model(dir.path(), file, None, &glb, &skip).unwrap();
        assert!(text.contains("Changed"), "{text}");
        let read = citrustool_model::gltf_in::read_file(&glb).unwrap();
        let expect = citrustool_model::bch_write::import(
            &bch_model(),
            "thing",
            &read,
            &citrustool_model::import::ImportOptions {
                scale: Some(2.0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_ne!(expect.bytes, bch_model());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), expect.bytes);
        let said = restore_model(dir.path(), file).unwrap();
        assert!(said.contains("restored"), "{said}");
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bch_model());
    }

    #[test]
    fn model_edit_changes_a_bch_colour() {
        use citrustool_h3d::testing::{placed_scene, scene};
        let bch_model = || scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &placed_scene());
        let file = "0000/romfs/a/m.bch";
        let dir = project(&BTreeMap::from([(file, bch_model())]));
        let edits = Edits {
            colors: vec![parse_color_edit("skin.diffuse=FF800040").unwrap()],
            ..Edits::default()
        };
        let text = edit_model(dir.path(), file, None, &edits, true).unwrap();
        assert!(text.contains("Would change"), "{text}");
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bch_model());
        let text = edit_model(dir.path(), file, None, &edits, false).unwrap();
        assert!(text.contains("Changed"), "{text}");
        let project = ModelProject::open(dir.path()).unwrap();
        let model = project.models(file).unwrap().remove(0);
        let want = [0xFFu8, 0x80, 0x00, 0x40].map(|b| f32::from(b) / 255.0);
        assert_eq!(model.materials[0].diffuse, want);
        let blend = Edits {
            colors: vec![parse_color_edit("skin.blend=00FF00FF").unwrap()],
            ..Edits::default()
        };
        edit_model(dir.path(), file, None, &blend, false).unwrap();
        let maps = Edits {
            maps: vec![parse_map_edit("skin.0=2,1,0,0.5,0").unwrap()],
            ..Edits::default()
        };
        edit_model(dir.path(), file, None, &maps, false).unwrap();
        let model = project.models(file).unwrap().remove(0);
        let map = model.materials[0].maps[0].as_ref().unwrap();
        assert_eq!((map.scale, map.translation), ([2.0, 1.0], [0.5, 0.0]));
        assert!(project.restore(file).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bch_model());
    }

    #[test]
    fn model_edit_names_what_it_left() {
        use citrustool_h3d::testing::{model_scene, scene};
        let file = "0000/romfs/a/m.bch";
        let mut s = model_scene();
        s.models[0].materials[0].selector = 0;
        let mut b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        // stage 1's constant no longer holds constant 0
        let old = s.models[0].materials[0].constants[0].to_le_bytes();
        let stage1 = b
            .windows(8)
            .enumerate()
            .filter(|(_, w)| w[..4] == old)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        assert!(stage1.len() >= 3, "item, stage 0 and stage 1 and on");
        b[stage1[2]..stage1[2] + 4].copy_from_slice(&[1, 2, 3, 4]);
        let dir = project(&BTreeMap::from([(file, b)]));
        let edits = Edits {
            colors: vec![parse_color_edit("skin.constant0=0000FFFF").unwrap()],
            ..Edits::default()
        };
        let text = edit_model(dir.path(), file, None, &edits, true).unwrap();
        assert!(text.contains("left as it was"), "{text}");
    }

    #[test]
    fn it_lists_files_and_models() {
        let dir = fixture();
        let text = list_models(dir.path(), None).unwrap();
        assert!(text.contains("thing.bcres: thing\n"));
        assert!(text.ends_with("1 model in 1 file\n"));
        assert!(
            list_models(dir.path(), Some("z/"))
                .unwrap()
                .starts_with("0 models")
        );
    }

    #[test]
    fn info_names_each_bch_item_that_does_not_read() {
        use citrustool_h3d::testing::{break_item, lit_scene, scene, triangle_scene};
        let mut sc = triangle_scene();
        let lit = lit_scene();
        (sc.lights, sc.fogs) = (lit.lights, lit.fogs);
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &sc);
        // light 1, the fog and the texture each broken; the model still reads
        let b = break_item(&break_item(&break_item(&b, 5, 1), 7, 0), 3, 0);
        let dir = project(&BTreeMap::from([("0000/romfs/a/l.bch", b)]));
        let text = model_info(dir.path(), "0000/romfs/a/l.bch", None).unwrap();
        for what in ["light sun", "fog ", "texture tex"] {
            assert!(
                text.contains(&format!("Not read: {what}")),
                "{what}: {text}"
            );
        }
        assert_eq!(text.matches("Not read: ").count(), 3, "{text}");
    }

    #[test]
    fn model_list_shows_bch_models() {
        use citrustool_archive::camelot;
        use citrustool_archive::testing::{narc_bytes, rzpk_bytes};
        use citrustool_h3d::testing::{bch_animated, bch_model, model_scene};
        let name = model_scene().models[0].name.clone();
        let cam = camelot::compress(&bch_model()).unwrap();
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/plain.bch", bch_animated()),
            ("0000/romfs/a/b.cam", cam.clone()),
            (
                "0000/romfs/a/c.rzpk",
                rzpk_bytes(true, (1, 2), &[("m.bch", &bch_model())]),
            ),
            (
                "0000/romfs/a/d.narc",
                narc_bytes(false, true, 4, &[("p.bch", &cam)]),
            ),
        ]));
        let text = list_models(dir.path(), None).unwrap();
        for file in [
            "0000/romfs/a/plain.bch",
            "0000/romfs/a/b.cam",
            "0000/romfs/a/c.rzpk::m.bch",
            "0000/romfs/a/d.narc::p.bch",
        ] {
            assert!(
                text.contains(&format!("{file}: {name}\n")),
                "{file}: {text}"
            );
        }
        assert!(text.contains("4 models in 4 files\n"), "{text}");
    }

    #[test]
    fn info_says_what_each_material_holds() {
        let dir = fixture();
        let text = model_info(dir.path(), FILE, None).unwrap();
        assert!(text.contains("mesh arm: 3 vertices, 1 triangle"));
        assert!(text.contains("hidden by the game"));
        assert!(
            text.contains("Base colour: skin · UV set 0 · mirror × clamp · linear · scale 2 × 1")
        );
        assert!(text.contains("lit through 1 table"));
        let err = model_info(dir.path(), FILE, Some("none")).unwrap_err();
        assert!(err.to_string().contains("it holds thing"));
    }

    #[test]
    fn a_target_sets_the_options_and_flags_go_on_top() {
        let flags = ExportFlags {
            target: Some(Target::Unreal),
            format: Some(Format::Dae),
            no_textures: true,
            ..ExportFlags::default()
        };
        let o = flags.options();
        assert_eq!(
            (o.format, o.up, o.scale, o.textures),
            (Format::Dae, Up::Z, 10.0, false)
        );
    }

    #[test]
    fn export_writes_the_format_asked_for() {
        let dir = fixture();
        let out = tempfile::tempdir().unwrap();
        let flags = ExportFlags {
            format: Some(Format::Obj),
            ..ExportFlags::default()
        };
        let text = export_models(
            dir.path(),
            FILE,
            None,
            out.path(),
            &flags,
            &ExportAnimation::default(),
        )
        .unwrap();
        assert!(text.starts_with("Exported 3 files to"));
        assert!(out.path().join("thing.obj").is_file());
        assert!(out.path().join("textures/skin.png").is_file());
    }

    #[test]
    fn render_writes_a_png() {
        let dir = fixture();
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("thing.png");
        let flags = RenderFlags {
            model: None,
            size: (64, 48),
            shading: Some(Shading::Clay),
            view: Some(Viewpoint::Front),
            wireframe: true,
            skeleton: true,
            no_grid: true,
            background: Some(Background::Transparent),
            antialias: 1,
            animation: None,
            frame: 0.0,
            sequence: false,
            animated: false,
            light_from: None,
            fog: None,
            camera: None,
        };
        let text = render_model(dir.path(), FILE, &target, &flags).unwrap();
        assert!(text.contains("thing: 3 meshes"));
        let bytes = std::fs::read(&target).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
    }

    fn animated_fixture() -> tempfile::TempDir {
        project(&BTreeMap::from([(
            FILE,
            citrustool_model::testing::cgfx_animated(),
        )]))
    }

    fn flags(animation: Option<&str>, frame: f32, sequence: bool) -> RenderFlags {
        RenderFlags {
            model: None,
            size: (32, 24),
            shading: None,
            view: None,
            wireframe: false,
            skeleton: false,
            no_grid: true,
            background: None,
            antialias: 1,
            animation: animation.map(str::to_string),
            frame,
            sequence,
            animated: false,
            light_from: None,
            fog: None,
            camera: None,
        }
    }

    #[test]
    fn anims_lists_what_can_play() {
        let dir = animated_fixture();
        let text = list_animations(dir.path(), FILE, None).unwrap();
        assert!(text.contains("thing: 3 animations"), "{text}");
        assert!(text.contains("wave: 10 frames, loops, skeleton"), "{text}");
        assert!(text.contains("shine: 4 frames, material"), "{text}");
    }

    #[test]
    fn a_frame_of_an_animation_draws_differently() {
        let dir = animated_fixture();
        let out = tempfile::tempdir().unwrap();
        let (still, moved) = (out.path().join("a.png"), out.path().join("b.png"));
        render_model(dir.path(), FILE, &still, &flags(None, 0.0, false)).unwrap();
        render_model(dir.path(), FILE, &moved, &flags(Some("wave"), 9.0, false)).unwrap();
        assert_ne!(
            std::fs::read(&still).unwrap(),
            std::fs::read(&moved).unwrap()
        );
    }

    #[test]
    fn a_sequence_writes_every_frame_and_an_unknown_name_says_so() {
        let dir = animated_fixture();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("frames");
        let text =
            render_model(dir.path(), FILE, &folder, &flags(Some("shine"), 0.0, true)).unwrap();
        assert!(text.contains("4 frames of shine"), "{text}");
        assert!(folder.join("frame_0003.png").exists());
        let e =
            render_model(dir.path(), FILE, &folder, &flags(Some("nope"), 0.0, false)).unwrap_err();
        assert!(e.to_string().contains("no animation nope"));
        let e = render_model(dir.path(), FILE, &folder, &flags(None, 0.0, true)).unwrap_err();
        assert!(e.to_string().contains("--sequence needs"));
    }

    #[test]
    fn an_animation_goes_into_the_export_or_holds_it_still() {
        let dir = animated_fixture();
        let flags = ExportFlags {
            target: None,
            format: Some(Format::Gltf),
            up: None,
            scale: None,
            flip_v: false,
            no_skeleton: false,
            no_normals: false,
            no_colors: false,
            no_textures: true,
            alpha: None,
            hidden: false,
        };
        let moving = tempfile::tempdir().unwrap();
        let animation = ExportAnimation {
            names: vec!["wave".into()],
            still: None,
        };
        export_models(dir.path(), FILE, None, moving.path(), &flags, &animation).unwrap();
        let read = |d: &Path| std::fs::read_to_string(d.join("thing.gltf")).unwrap();
        assert!(read(moving.path()).contains("\"animations\""));
        let still = tempfile::tempdir().unwrap();
        let held = ExportAnimation {
            still: Some(5.0),
            ..animation.clone()
        };
        export_models(dir.path(), FILE, None, still.path(), &flags, &held).unwrap();
        assert!(!read(still.path()).contains("\"animations\""));
        let nope = ExportAnimation {
            names: vec!["nope".into()],
            still: None,
        };
        let e = export_models(dir.path(), FILE, None, still.path(), &flags, &nope).unwrap_err();
        assert!(e.to_string().contains("no animation nope"));
    }

    #[test]
    fn pictures_of_more_than_65536_frames_are_refused_before_any_is_written() {
        // a CGFX animation stops at 65,536 frames; a BCH material animation may last longer
        let mut scene = citrustool_h3d::testing::animated_scene();
        for a in scene.animations.iter_mut().filter(|a| a.name == "glow") {
            a.frames = 70_000.0;
        }
        let bch = citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene);
        let dir = project(&BTreeMap::from([("0000/romfs/a/thing.bch", bch)]));
        let out = tempfile::tempdir().unwrap();
        let mut moving = flags(Some("glow"), 0.0, false);
        moving.animated = true;
        let target = out.path().join("moving.png");
        let file = "0000/romfs/a/thing.bch";
        let e = render_model(dir.path(), file, &target, &moving).unwrap_err();
        assert!(e.to_string().contains("65,536"), "{e}");
        assert!(!target.exists());
        let folder = out.path().join("frames");
        let e =
            render_model(dir.path(), file, &folder, &flags(Some("glow"), 0.0, true)).unwrap_err();
        assert!(e.to_string().contains("65,536"), "{e}");
        assert!(!folder.exists());
    }

    #[test]
    fn an_animated_png_holds_every_frame() {
        let dir = animated_fixture();
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("moving.png");
        let mut asked = flags(Some("shine"), 0.0, false);
        asked.animated = true;
        let text = render_model(dir.path(), FILE, &target, &asked).unwrap();
        assert!(text.contains("4 frames of shine"), "{text}");
        let bytes = std::fs::read(&target).unwrap();
        assert!(bytes.windows(4).any(|w| w == b"acTL"));
        asked.animation = None;
        let e = render_model(dir.path(), FILE, &target, &asked).unwrap_err();
        assert!(e.to_string().contains("--animated-png needs"));
    }

    #[test]
    fn a_files_lights_and_camera_change_the_picture() {
        let dir = project(&BTreeMap::from([
            (FILE, cgfx_model()),
            (
                "0000/romfs/a/lit.bcres",
                citrustool_model::testing::cgfx_lit(),
            ),
        ]));
        let out = tempfile::tempdir().unwrap();
        let (plain, lit) = (out.path().join("a.png"), out.path().join("b.png"));
        render_model(dir.path(), FILE, &plain, &flags(None, 0.0, false)).unwrap();
        let mut asked = flags(None, 0.0, false);
        asked.light_from = Some("0000/romfs/a/lit.bcres".into());
        asked.camera = Some("shot".into());
        render_model(dir.path(), FILE, &lit, &asked).unwrap();
        assert_ne!(std::fs::read(&plain).unwrap(), std::fs::read(&lit).unwrap());
        asked.camera = Some("nope".into());
        let e = render_model(dir.path(), FILE, &lit, &asked).unwrap_err();
        assert!(e.to_string().contains("no camera nope"));
        asked.camera = None;
        asked.light_from = Some(FILE.into());
        let e = render_model(dir.path(), FILE, &lit, &asked).unwrap_err();
        assert!(e.to_string().contains("no light"));
        asked.light_from = None;
        // the fog starts behind the camera and the material asks for it
        let model = dir.path().join(FILE);
        let mut foggy = std::fs::read(&model).unwrap();
        citrustool_model::testing::ask_for_fog(&mut foggy);
        std::fs::write(&model, foggy).unwrap();
        render_model(dir.path(), FILE, &plain, &asked).unwrap();
        asked.fog = Some("haze".into());
        render_model(dir.path(), FILE, &lit, &asked).unwrap();
        assert_ne!(std::fs::read(&plain).unwrap(), std::fs::read(&lit).unwrap());
        asked.fog = Some("smoke".into());
        let e = render_model(dir.path(), FILE, &lit, &asked).unwrap_err();
        assert!(e.to_string().contains("no fog smoke here; there are: haze"));
    }

    #[test]
    fn all_models_works_for_a_file_of_one() {
        let dir = fixture();
        let found = list_animations(dir.path(), FILE, Some("all")).unwrap();
        assert!(found.starts_with("all:"), "{found}");
    }

    #[test]
    fn edit_and_restore_change_the_file_and_put_it_back() {
        let dir = fixture();
        let path = dir.path().join(FILE);
        let before = std::fs::read(&path).unwrap();
        let edits = Edits {
            colors: vec![parse_color_edit("skin_material.diffuse=FF800040").unwrap()],
            maps: vec![parse_map_edit("skin_material.0=2,1,0,0.5,0").unwrap()],
            shown: vec![("arm".into(), false)],
        };
        let text = edit_model(dir.path(), FILE, None, &edits, true).unwrap();
        assert!(text.contains("nothing written"), "{text}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let text = edit_model(dir.path(), FILE, Some("thing"), &edits, false).unwrap();
        assert!(text.contains("1 colour"), "{text}");
        assert_ne!(std::fs::read(&path).unwrap(), before);
        let text = restore_model(dir.path(), FILE).unwrap();
        assert!(text.contains("restored"), "{text}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(
            restore_model(dir.path(), FILE)
                .unwrap()
                .contains("as unpacked already")
        );
        let empty = edit_model(dir.path(), FILE, None, &Edits::default(), false);
        assert!(empty.unwrap_err().to_string().contains("nothing to change"));
    }

    #[test]
    fn anim_set_changes_a_bch_key_and_restore_puts_it_back() {
        use citrustool_h3d::testing::bch_animated;
        let file = "0000/romfs/a/m.bch";
        let dir = project(&BTreeMap::from([(file, bch_animated())]));
        let listed = list_curves(dir.path(), file, None).unwrap();
        assert!(
            listed.contains("wave (skeleton):\n  arm rotate Z: 2 keys, format 0"),
            "{listed}"
        );
        assert!(
            listed.contains("glow (material):\n  skin constant0 R"),
            "{listed}"
        );
        let mut flags = KeyFlags {
            animation: "wave".into(),
            kind: None,
            target: "arm".into(),
            curve: "rotate Z".into(),
            key: 1,
            value: 1.0,
            frame: None,
            dry_run: true,
        };
        let text = set_key(dir.path(), file, &flags).unwrap();
        assert!(
            text.contains("value 1.5707964 → frame 20 value 1"),
            "{text}"
        );
        assert!(text.contains("nothing written"), "{text}");
        assert_eq!(
            std::fs::read(dir.path().join(file)).unwrap(),
            bch_animated()
        );
        flags.dry_run = false;
        let text = set_key(dir.path(), file, &flags).unwrap();
        assert!(text.contains("`model restore` puts it back"), "{text}");
        let now = std::fs::read(dir.path().join(file)).unwrap();
        assert_ne!(now, bch_animated());
        let played = citrustool_model::bch::animations(&now).unwrap();
        assert!(format!("{:?}", played[0]).contains("value: 1.0"));
        let said = restore_model(dir.path(), file).unwrap();
        assert!(said.contains("restored"), "{said}");
        assert_eq!(
            std::fs::read(dir.path().join(file)).unwrap(),
            bch_animated()
        );
        // what is not there says what is
        flags.curve = "rotate X".into();
        let why = set_key(dir.path(), file, &flags).unwrap_err().to_string();
        assert!(why.contains("it has rotate Z"), "{why}");
        flags.curve = "rotate Z".into();
        flags.key = 2;
        let why = set_key(dir.path(), file, &flags).unwrap_err().to_string();
        assert!(why.contains("give --key 0 to 1"), "{why}");
    }

    #[test]
    fn anim_set_writes_into_an_archive_member() {
        use citrustool_archive::testing::rzpk_bytes;
        use citrustool_h3d::testing::bch_animated;
        let member = "0000/romfs/a/c.rzpk::m.bch";
        let archive = rzpk_bytes(true, (1, 2), &[("m.bch", &bch_animated())]);
        let dir = project(&BTreeMap::from([("0000/romfs/a/c.rzpk", archive.clone())]));
        let flags = KeyFlags {
            animation: "wave".into(),
            kind: Some(citrustool_model::anim::Kind::Skeletal),
            target: "arm".into(),
            curve: "rotate Z".into(),
            key: 0,
            value: 0.5,
            frame: None,
            dry_run: false,
        };
        let text = set_key(dir.path(), member, &flags).unwrap();
        assert!(text.contains("Changed"), "{text}");
        let p = ModelProject::open(dir.path()).unwrap();
        let now = p.read(member).unwrap();
        let played = citrustool_model::bch::animations(&now).unwrap();
        assert!(format!("{:?}", played[0]).contains("value: 0.5"));
        restore_model(dir.path(), member).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("0000/romfs/a/c.rzpk")).unwrap(),
            archive
        );
    }

    #[test]
    fn edits_on_the_command_line_parse_or_say_why_not() {
        let c = parse_color_edit("a.b.constant2=00FF0080").unwrap();
        assert_eq!(c.material, "a.b");
        assert_eq!(c.slot, ColorSlot::Constant(2));
        assert_eq!(c.rgba[1], 1.0);
        assert!(
            parse_color_edit("m.nope=00FF0080")
                .unwrap_err()
                .contains("no colour")
        );
        assert!(
            parse_color_edit("m.diffuse=00FF")
                .unwrap_err()
                .contains("eight hex")
        );
        assert!(parse_color_edit("m=00FF0080").is_err());
        let m = parse_map_edit("m.1=2,3,0.5,0.25,0.75").unwrap();
        assert_eq!((m.unit, m.scale, m.rotation), (1, [2.0, 3.0], 0.5));
        assert!(parse_map_edit("m.1=2,3").is_err());
    }

    #[test]
    fn import_changes_the_file_only_when_all_goes_in_or_asked_to() {
        let dir = fixture();
        let path = dir.path().join(FILE);
        let before = std::fs::read(&path).unwrap();
        let out = tempfile::tempdir().unwrap();
        let flags = ExportFlags {
            target: None,
            format: Some(Format::Glb),
            up: None,
            scale: None,
            flip_v: false,
            no_skeleton: false,
            no_normals: false,
            no_colors: false,
            no_textures: true,
            alpha: None,
            hidden: false,
        };
        export_models(
            dir.path(),
            FILE,
            None,
            out.path(),
            &flags,
            &ExportAnimation::default(),
        )
        .unwrap();
        let glb = out.path().join("thing.glb");
        let dry = ImportFlags {
            dry_run: true,
            ..ImportFlags::default()
        };
        let text = import_model(dir.path(), FILE, None, &glb, &dry).unwrap();
        assert!(text.contains("arm: 3 to 3 vertices"), "{text}");
        assert!(text.contains("Nothing written"), "{text}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let text = import_model(dir.path(), FILE, None, &glb, &ImportFlags::default()).unwrap();
        assert!(text.contains("Changed"), "{text}");
        assert!(
            restore_model(dir.path(), FILE)
                .unwrap()
                .contains("restored")
        );
        // a mesh of another name is refused, and so is writing, unless asked
        let bytes = std::fs::read(&glb).unwrap();
        let renamed = String::from_utf8_lossy(&bytes).contains("\"arm\"");
        assert!(renamed);
        let other: Vec<u8> = bytes
            .windows(5)
            .position(|w| w == b"\"arm\"")
            .map(|_| {
                let mut b = bytes.clone();
                let mut at = 0;
                while let Some(found) = b[at..].windows(5).position(|w| w == b"\"arm\"") {
                    b[at + found + 1..at + found + 4].copy_from_slice(b"xyz");
                    at += found + 5;
                }
                b
            })
            .unwrap();
        std::fs::write(&glb, &other).unwrap();
        let e = import_model(dir.path(), FILE, None, &glb, &ImportFlags::default()).unwrap_err();
        assert!(e.to_string().contains("refused"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let skip = ImportFlags {
            skip_refused: true,
            ..ImportFlags::default()
        };
        let _ = import_model(dir.path(), FILE, None, &glb, &skip);
    }

    #[test]
    fn restoring_says_what_it_means_for_texture_changes() {
        let dir = fixture();
        let edits = Edits {
            shown: vec![("arm".into(), false)],
            ..Edits::default()
        };
        edit_model(dir.path(), FILE, None, &edits, false).unwrap();
        let backup = dir
            .path()
            .join(citrustool_texture::project::ORIGINALS)
            .join(FILE);
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        std::fs::write(&backup, b"x").unwrap();
        let text = restore_model(dir.path(), FILE).unwrap();
        assert!(text.contains("CitrusTool-Texture"), "{text}");
    }
}
