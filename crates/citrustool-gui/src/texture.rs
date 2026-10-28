//! The GUI's state for CitrusTool-Texture: a project's texture pane (the open file's decoded
//! textures, the expert window) and the Textures card's export and import jobs.

use std::collections::HashMap;
use std::path::PathBuf;

use citrustool::front::text::count;
use citrustool_texture::folder::{self, Filter, ImportReport};
use citrustool_texture::pica::Rgba;
use citrustool_texture::project::{TextureEntry, TextureProject};
use eframe::egui;

use crate::state::{GuiState, Status};

/// Panes kept open at once (each holds its decoded file).
const PANES: usize = 2;

/// Which part of a texture the preview shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Channel {
    /// Colour with its alpha, on a checkerboard.
    #[default]
    Rgba,
    /// Colour, alpha ignored.
    Rgb,
    Alpha,
    Red,
    Green,
    Blue,
}

impl Channel {
    pub const ALL: [Channel; 6] = [
        Channel::Rgba,
        Channel::Rgb,
        Channel::Alpha,
        Channel::Red,
        Channel::Green,
        Channel::Blue,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Channel::Rgba => "RGBA",
            Channel::Rgb => "RGB",
            Channel::Alpha => "Alpha",
            Channel::Red => "Red",
            Channel::Green => "Green",
            Channel::Blue => "Blue",
        }
    }
}

/// `image` as the preview shows `channel`.
pub fn view(image: &Rgba, channel: Channel) -> egui::ColorImage {
    let pixels: Vec<egui::Color32> = image
        .pixels
        .iter()
        .map(|&[r, g, b, a]| match channel {
            Channel::Rgba => egui::Color32::from_rgba_unmultiplied(r, g, b, a),
            Channel::Rgb => egui::Color32::from_rgb(r, g, b),
            Channel::Alpha => egui::Color32::from_gray(a),
            Channel::Red => egui::Color32::from_gray(r),
            Channel::Green => egui::Color32::from_gray(g),
            Channel::Blue => egui::Color32::from_gray(b),
        })
        .collect();
    egui::ColorImage::new([image.width, image.height], pixels)
}

/// The file whose textures the pane shows.
pub struct OpenTextures {
    pub path: String,
    pub images: Vec<(TextureEntry, Rgba)>,
    pub selected: usize,
    pub channel: Channel,
    pub zoom: f32,
    pub level: u32,
    /// The selected texture's levels (read when the expert view needs them).
    pub levels: Option<(usize, Vec<Rgba>)>,
    /// The thumbnails' GPU textures, made when first drawn.
    pub thumbs: Vec<Option<egui::TextureHandle>>,
    /// The large preview's GPU texture and what it shows.
    pub big: Option<((usize, Channel, u32), egui::TextureHandle)>,
}

/// One project's textures.
pub struct TexturePane {
    pub project: PathBuf,
    pub textures: TextureProject,
    pub open: Option<OpenTextures>,
    /// A file that could not be read, and why (read again only when chosen again).
    pub load_error: Option<(String, String)>,
    /// The expert window is open, showing the open file.
    pub expert: bool,
    /// Which model files use each texture name (read on demand).
    pub used_by: Option<HashMap<String, Vec<String>>>,
    /// The last "Export this file" line.
    pub exported: Option<Status>,
}

impl TexturePane {
    pub fn open(project: &std::path::Path) -> Result<TexturePane, String> {
        Ok(TexturePane {
            project: project.to_path_buf(),
            textures: TextureProject::open(project).map_err(|e| e.to_string())?,
            open: None,
            load_error: None,
            expert: false,
            used_by: None,
            exported: None,
        })
    }

    /// Shows the file at `path`, decoding it once.
    pub fn choose(&mut self, path: &str) {
        if self.open.as_ref().is_some_and(|o| o.path == path)
            || self.load_error.as_ref().is_some_and(|(p, _)| p == path)
        {
            return;
        }
        match self.textures.images(path) {
            Ok(images) => {
                self.load_error = None;
                self.open = Some(OpenTextures {
                    path: path.to_string(),
                    thumbs: images.iter().map(|_| None).collect(),
                    images,
                    selected: 0,
                    channel: Channel::Rgba,
                    zoom: 2.0,
                    level: 0,
                    levels: None,
                    big: None,
                });
            }
            Err(err) => {
                self.open = None;
                self.load_error = Some((path.to_string(), err.to_string()));
            }
        }
    }

    /// The selected texture's image at the chosen level.
    pub fn shown(&mut self) -> Option<Rgba> {
        let textures = &self.textures;
        let open = self.open.as_mut()?;
        let (entry, image) = open.images.get(open.selected)?;
        if open.level == 0 || entry.levels <= 1 {
            return Some(image.clone());
        }
        if open
            .levels
            .as_ref()
            .is_none_or(|(i, _)| *i != open.selected)
        {
            let levels = textures.levels(&open.path, &entry.name).unwrap_or_default();
            open.levels = Some((open.selected, levels));
        }
        let levels = &open.levels.as_ref()?.1;
        levels.get(open.level as usize).or(levels.first()).cloned()
    }

    /// Exports the open file's textures to a folder next to the project, "<project> textures".
    pub fn export_file(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let name = self
            .project
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
        let out = self
            .project
            .parent()
            .unwrap_or(&self.project)
            .join(format!("{name} textures"));
        let filter = Filter {
            prefix: Some(open.path.clone()),
            only_changed: false,
        };
        self.exported = Some(
            match folder::export(&self.textures, &filter, &out, &Default::default()) {
                Ok(report) => Status::Info(format!(
                    "Exported {} to {}",
                    count(report.textures, "texture", "textures"),
                    out.display()
                )),
                Err(err) => Status::Error(format!("Not exported: {err}")),
            },
        );
    }
}

/// What the Textures card does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureTask {
    #[default]
    Export,
    Import,
}

/// The Textures card's fields and last results.
#[derive(Debug, Clone, Default)]
pub struct TextureCard {
    pub task: TextureTask,
    pub output: String,
    pub only_changed: bool,
    pub folder: String,
    /// The last export: its project and line.
    pub exported: Option<(PathBuf, String)>,
    /// The last import: its project and folder, the report, and whether it was applied.
    pub import: Option<(PathBuf, String, ImportReport, bool)>,
}

/// What a finished Textures card job hands back.
#[derive(Debug, Clone)]
pub enum TextureDone {
    Exported(PathBuf, String),
    Imported(PathBuf, String, ImportReport, bool),
}

impl GuiState {
    /// The selected project's texture pane, opened when first needed.
    pub fn texture_pane(&mut self) -> Option<&mut TexturePane> {
        let project = self.text_project()?;
        if !self.texture_panes.iter().any(|t| t.project == project) {
            let pane = TexturePane::open(&project).ok()?;
            while self.texture_panes.len() >= PANES {
                self.texture_panes.remove(0);
            }
            self.texture_panes.push(pane);
        }
        self.texture_panes.iter_mut().find(|t| t.project == project)
    }

    fn texture_start(
        &mut self,
        what: String,
        f: impl FnOnce(&citrus_core::output::Cancel) -> anyhow::Result<TextureDone> + Send + 'static,
    ) {
        let slot = self.texture_slot.clone();
        self.texture_job = true;
        self.start(what, move |cancel| {
            let done = f(cancel)?;
            let text = match &done {
                TextureDone::Exported(_, line) => line.clone(),
                TextureDone::Imported(_, _, report, applied) => {
                    if *applied {
                        format!(
                            "Imported: {} written",
                            count(report.written.len(), "file", "files")
                        )
                    } else {
                        format!(
                            "Checked: {} change",
                            count(report.changes.len(), "texture", "textures")
                        )
                    }
                }
            };
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(done);
            }
            Ok(citrustool::ops::Outcome {
                text: format!("{text}\n"),
                ..Default::default()
            })
        });
    }

    /// Exports the selected project's textures to the card's folder in the background.
    pub fn texture_export(&mut self) {
        let Some(project) = self.text_project() else {
            return;
        };
        let output = PathBuf::from(self.texture_card.output.trim());
        if output.as_os_str().is_empty() {
            return;
        }
        let filter = Filter {
            prefix: None,
            only_changed: self.texture_card.only_changed,
        };
        self.texture_start("export the textures".into(), move |cancel| {
            let textures = TextureProject::open(&project)?;
            if output.exists() && std::fs::read_dir(&output)?.next().is_some() {
                anyhow::bail!("{} is not empty: choose a new folder", output.display());
            }
            let report = folder::export(&textures, &filter, &output, cancel)?;
            let mut line = format!(
                "Exported {} of {} to {}",
                count(report.textures, "texture", "textures"),
                count(report.files, "file", "files"),
                output.display()
            );
            if !report.skipped.is_empty() {
                line.push_str(&format!(
                    " ({} could not be read)",
                    count(report.skipped.len(), "file", "files")
                ));
            }
            Ok(TextureDone::Exported(project, line))
        });
    }

    /// Checks (or with `apply` writes) the import of the card's folder in the background.
    pub fn texture_import(&mut self, apply: bool) {
        let Some(project) = self.text_project() else {
            return;
        };
        let folder_path = self.texture_card.folder.trim().to_string();
        if folder_path.is_empty() {
            return;
        }
        let what = if apply {
            "import the textures"
        } else {
            "check the texture import"
        };
        self.texture_start(what.into(), move |cancel| {
            let textures = TextureProject::open(&project)?;
            let report =
                folder::import(&textures, std::path::Path::new(&folder_path), apply, cancel)?;
            Ok(TextureDone::Imported(project, folder_path, report, apply))
        });
    }

    /// Runs the card's task (its primary button).
    pub fn run_texture_card(&mut self) {
        match self.texture_card.task {
            TextureTask::Export => self.texture_export(),
            TextureTask::Import => self.texture_import(false),
        }
    }

    /// Takes a finished Textures card job's result (from [`GuiState::tick`]).
    pub(crate) fn texture_done(&mut self) {
        let Some(done) = self.texture_slot.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        match done {
            TextureDone::Exported(project, line) => {
                self.texture_card.exported = Some((project, line));
            }
            TextureDone::Imported(project, folder_path, report, applied) => {
                if applied {
                    // the files changed on disk: decode them again
                    for pane in self
                        .texture_panes
                        .iter_mut()
                        .filter(|t| t.project == project)
                    {
                        pane.open = None;
                        pane.load_error = None;
                    }
                    if let Some(files) = self.files.as_mut().filter(|f| f.project == project) {
                        files.stamp = None;
                    }
                }
                self.texture_card.import = Some((project, folder_path, report, applied));
            }
        }
    }
}
