//! `citrustool model`: list a project's models, look into them, draw them and export them.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use citrus_core::output::{Cancel, WriteOptions, write_file_atomic};
use citrustool_model::export::{AlphaOut, Format, Options, Target, Up, export};
use citrustool_model::project::{ModelProject, romfs_path};
use citrustool_model::render::{Background, Camera, Settings, Shading, Viewpoint, render};
use citrustool_model::scene::Model;

use crate::front::model::{batch_summary, describe, export_summary, facts};
use crate::front::text::count;

fn print(text: String) -> Result<()> {
    io::stdout().write_all(text.as_bytes())?;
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
    Ok(out)
}

pub fn run_info(dir: &Path, file: &str, name: Option<&str>) -> Result<()> {
    print(model_info(dir, file, name)?)
}

/// Exports the models of `file`; several go into a folder each.
pub fn export_models(
    dir: &Path,
    file: &str,
    name: Option<&str>,
    out: &Path,
    flags: &ExportFlags,
) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let index = project.texture_index();
    let options = flags.options();
    let models = chosen(&project, file, name)?;
    let several = models.len() > 1;
    let mut text = String::new();
    for model in &models {
        let textures = project.textures(file, &[model], Some(&index))?;
        let folder = if several {
            out.join(citrustool_model::export::safe_name(&model.name))
        } else {
            out.to_path_buf()
        };
        let report = export(model, &textures, &options, &[], &folder)?;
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
) -> Result<()> {
    print(export_models(dir, file, name, out, flags)?)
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

/// Draws a model into a PNG file; returns what it says about it.
pub fn render_model(dir: &Path, file: &str, out: &Path, flags: &RenderFlags) -> Result<String> {
    let project = ModelProject::open(dir)?;
    let index = project.texture_index();
    let model = chosen(&project, file, flags.model.as_deref())?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("{file} holds no model"))?;
    let textures = project.textures(file, &[&model], Some(&index))?;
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
    let camera = Camera::framing(&model);
    let camera = flags.view.map_or(camera, |v| camera.from(v));
    let image = render(
        &model,
        &textures,
        &camera,
        &settings,
        flags.size.0,
        flags.size.1,
    );
    let png = image.png()?;
    write_file_atomic(
        out,
        &[],
        WriteOptions {
            force: true,
            private: false,
        },
        |w| w.write_all(&png),
    )?;
    Ok(format!(
        "{}: {}\nDrawn to {}\n",
        model.name,
        facts(&model),
        out.display()
    ))
}

pub fn run_render(dir: &Path, file: &str, out: &Path, flags: &RenderFlags) -> Result<()> {
    print(render_model(dir, file, out, flags)?)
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
        let text = export_models(dir.path(), FILE, None, out.path(), &flags).unwrap();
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
        };
        let text = render_model(dir.path(), FILE, &target, &flags).unwrap();
        assert!(text.contains("thing: 3 meshes"));
        let bytes = std::fs::read(&target).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
    }
}
