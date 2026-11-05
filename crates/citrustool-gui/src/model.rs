//! CitrusTool-Model in the app: a project's model panes. Loading and drawing happen on threads so
//! the window keeps answering; the newest picture asked for wins. The text and the file formats
//! live in `citrustool-model` and `citrustool::front::model`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use citrus_core::output::{WriteOptions, write_file_atomic};
use citrustool::front::model::{batch_summary, export_summary};
use citrustool_model::ModelError;
use citrustool_model::export::{Options, Target, export, safe_name};
use citrustool_model::project::{ModelProject, TextureIndex};
use citrustool_model::render::{Camera, Channel, Image, Settings, Textures, render};
use citrustool_model::scene::Model;

use crate::state::{GuiState, Status};

/// Panes kept open at once.
const PANES: usize = 2;

/// What a picture is drawn from.
pub struct Job {
    pub model: Arc<Model>,
    pub textures: Arc<Textures>,
    pub camera: Camera,
    pub settings: Settings,
    pub size: (usize, usize),
}

/// What the drawing thread and the window share.
#[derive(Default)]
struct Drawing {
    next: Option<Job>,
    running: bool,
    done: Option<Image>,
    /// Counts changes of what is shown: a picture of an earlier one is dropped.
    generation: u64,
}

/// Draws pictures: the newest asked for wins, and at most one thread runs.
#[derive(Default, Clone)]
pub struct Painter {
    shared: Arc<Mutex<Drawing>>,
}

impl Painter {
    /// Forgets what was asked: from now on only new pictures count.
    pub fn restart(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.generation += 1;
            s.next = None;
            s.done = None;
        }
    }

    /// Asks for a picture; the newest asked for wins.
    pub fn ask(&self, job: Job, threads: bool, wake: Option<eframe::egui::Context>) {
        if !threads {
            let image = render(
                &job.model,
                &job.textures,
                &job.camera,
                &job.settings,
                job.size.0,
                job.size.1,
            );
            if let Ok(mut s) = self.shared.lock() {
                s.done = Some(image);
            }
            return;
        }
        let Ok(mut s) = self.shared.lock() else {
            return;
        };
        s.next = Some(job);
        if s.running {
            return;
        }
        s.running = true;
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            loop {
                let (job, generation) = {
                    let Ok(mut s) = shared.lock() else { return };
                    match s.next.take() {
                        Some(job) => (job, s.generation),
                        None => {
                            s.running = false;
                            return;
                        }
                    }
                };
                let image = render(
                    &job.model,
                    &job.textures,
                    &job.camera,
                    &job.settings,
                    job.size.0,
                    job.size.1,
                );
                if let Ok(mut s) = shared.lock()
                    && s.generation == generation
                {
                    s.done = Some(image);
                }
                if let Some(ctx) = &wake {
                    ctx.request_repaint();
                }
            }
        });
    }

    /// The picture that has just been finished.
    pub fn take(&self) -> Option<Image> {
        self.shared.lock().ok()?.done.take()
    }
}

/// The right side of the expert window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    View,
    Light,
    Maps,
    Export,
    Info,
}

/// A file's models as read.
pub struct Loaded {
    pub models: Vec<Arc<Model>>,
    pub textures: Arc<Textures>,
}

/// The open file and everything chosen for it.
pub struct OpenModel {
    pub path: String,
    pub models: Vec<Arc<Model>>,
    pub textures: Arc<Textures>,
    pub selected: usize,
    pub camera: Camera,
    pub settings: Settings,
    /// The turntable's speed, in radians a second, when it runs.
    pub turntable: Option<f32>,
    pub options: Options,
    pub target: Option<Target>,
    pub folder: String,
    pub tab: Tab,
    /// The map shown in the Maps tab: material and unit.
    pub map: Option<(usize, usize)>,
    pub channel: Channel,
    pub show_textures: bool,
    pub status: Option<Status>,
    /// What the last picture was asked with.
    pub asked: Option<(Camera, Settings, (usize, usize), usize)>,
    /// The picture on screen.
    pub picture: Option<eframe::egui::TextureHandle>,
    /// The Maps tab's picture and what it shows.
    pub map_picture: Option<(eframe::egui::TextureHandle, (usize, usize, Channel))>,
}

/// Where a loading thread puts the file it read.
type LoadSlot = Arc<Mutex<Option<Result<Loaded, String>>>>;

/// One project's models.
pub struct ModelPane {
    pub project: PathBuf,
    pub models: Arc<ModelProject>,
    pub open: Option<OpenModel>,
    pub load_error: Option<(String, String)>,
    /// Whether the expert window is open.
    pub expert: bool,
    pub painter: Painter,
    /// A file being read, and where the thread puts it.
    loading: Option<(String, LoadSlot)>,
    index: Arc<Mutex<Option<Arc<TextureIndex>>>>,
}

fn load(
    models: &ModelProject,
    index: &Mutex<Option<Arc<TextureIndex>>>,
    path: &str,
) -> Result<Loaded, ModelError> {
    let list = models.models(path)?;
    // the index outlives one file: the first model of a project pays for it
    let found = index.lock().ok().and_then(|i| i.clone());
    let found = found.unwrap_or_else(|| {
        let made = Arc::new(models.texture_index());
        if let Ok(mut i) = index.lock() {
            *i = Some(made.clone());
        }
        made
    });
    let refs: Vec<&Model> = list.iter().collect();
    let textures = models.textures(path, &refs, Some(&found))?;
    Ok(Loaded {
        models: list.into_iter().map(Arc::new).collect(),
        textures: Arc::new(textures),
    })
}

impl ModelPane {
    pub fn open(project: &Path) -> Result<ModelPane, ModelError> {
        Ok(ModelPane {
            project: project.to_path_buf(),
            models: Arc::new(ModelProject::open(project)?),
            open: None,
            load_error: None,
            expert: false,
            painter: Painter::default(),
            loading: None,
            index: Arc::default(),
        })
    }

    /// Whether a file is being read.
    pub fn busy(&self) -> bool {
        self.loading.is_some()
    }

    /// Opens the file at `path` (on a thread with `threads`); it stays as it is when already open.
    pub fn choose(&mut self, path: &str, threads: bool) {
        self.finish_loading();
        let is_open = self.open.as_ref().is_some_and(|o| o.path == path);
        let is_loading = self.loading.as_ref().is_some_and(|(p, _)| p == path);
        // a file that failed stays failed until asked for again: not read anew each frame
        let failed = self.load_error.as_ref().is_some_and(|(p, _)| p == path);
        if is_open || is_loading || failed {
            return;
        }
        self.start_loading(path, threads);
    }

    /// Reads the open file and its textures from disk again, keeping the view as it is.
    pub fn again(&mut self, threads: bool) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        if let Ok(mut i) = self.index.lock() {
            *i = None;
        }
        self.start_loading(&path, threads);
    }

    fn start_loading(&mut self, path: &str, threads: bool) {
        self.load_error = None;
        let slot = Arc::new(Mutex::new(None));
        self.loading = Some((path.to_string(), slot.clone()));
        let (models, index, owned) = (self.models.clone(), self.index.clone(), path.to_string());
        let work = move || {
            let result = load(&models, &index, &owned).map_err(|e| e.to_string());
            if let Ok(mut s) = slot.lock() {
                *s = Some(result);
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
        }
        self.finish_loading();
    }

    /// Takes a file that has finished loading.
    pub fn finish_loading(&mut self) {
        let Some((path, slot)) = &self.loading else {
            return;
        };
        let path = path.clone();
        let Some(result) = slot.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        self.loading = None;
        match result {
            Ok(loaded) => self.show(path, loaded),
            Err(why) => {
                self.open = None;
                self.load_error = Some((path, why));
            }
        }
    }

    fn show(&mut self, path: String, loaded: Loaded) {
        self.painter.restart();

        let Some(first) = loaded.models.first().cloned() else {
            self.open = None;
            self.load_error = Some((path, "this file holds no model".into()));
            return;
        };
        // the same file read again: all stays but what was read
        if let Some(open) = self.open.as_mut().filter(|o| o.path == path) {
            open.selected = open.selected.min(loaded.models.len() - 1);
            open.models = loaded.models;
            open.textures = loaded.textures;
            open.asked = None;
            open.map_picture = None;
            return;
        }
        // what was chosen for the last file holds for the next

        let (settings, options, target, tab, turntable) = match self.open.take() {
            Some(o) => {
                let mut settings = o.settings;
                settings.hidden.clear();
                (settings, o.options, o.target, o.tab, o.turntable)
            }
            None => (
                Settings::default(),
                Options::default(),
                Some(Target::Blender),
                Tab::default(),
                None,
            ),
        };
        let name = self
            .project
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
        let folder = self
            .project
            .parent()
            .unwrap_or(&self.project)
            .join(format!("{name} models"))
            .join(safe_name(&first.name))
            .display()
            .to_string();
        self.open = Some(OpenModel {
            path,
            camera: Camera::framing(&first),
            models: loaded.models,
            textures: loaded.textures,
            selected: 0,
            settings,
            turntable,
            options,
            target,
            folder,
            tab,
            map: None,
            channel: Channel::Rgb,
            show_textures: false,
            status: None,
            asked: None,
            picture: None,
            map_picture: None,
        });
    }

    /// Chooses another model of the file.
    pub fn select(&mut self, i: usize) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(i).cloned() else {
            return;
        };
        self.painter.restart();
        open.selected = i;
        open.asked = None;
        open.picture = None;
        open.camera = Camera::framing(&model);
        open.settings.hidden.clear();
        open.map = None;
        open.map_picture = None;
        if let Some(folder) = Path::new(&open.folder).parent() {
            open.folder = folder.join(safe_name(&model.name)).display().to_string();
        }
    }

    /// Asks for the picture of the camera and settings as they are, unless it is on its way.
    /// While dragging, one sample per pixel keeps it quick.
    pub fn ask_picture(
        &mut self,
        size: (usize, usize),
        moving: bool,
        threads: bool,
        wake: Option<eframe::egui::Context>,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(open.selected).cloned() else {
            return;
        };
        let mut settings = open.settings.clone();
        if moving {
            settings.antialias = 1;
        }
        let key = (open.camera, settings.clone(), size, open.selected);
        if open.asked.as_ref() == Some(&key) {
            return;
        }
        open.asked = Some(key);
        self.painter.ask(
            Job {
                model,
                textures: open.textures.clone(),
                camera: open.camera,
                settings,
                size,
            },
            threads,
            wake,
        );
    }

    /// Exports the model shown, without the meshes hidden in the view.
    pub fn export_model(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(open.selected).cloned() else {
            return;
        };
        let folder = PathBuf::from(open.folder.trim());
        let hidden: Vec<usize> = open.settings.hidden.iter().copied().collect();
        open.status = Some(
            match export(&model, &open.textures, &open.options, &hidden, &folder) {
                Ok(report) => Status::Info(export_summary(&report, &folder).trim().to_string()),
                Err(e) => Status::Error(format!("Cannot export: {e}")),
            },
        );
    }

    /// Writes a picture as PNG, at twice the view's size.
    pub fn save_picture(&mut self, target: &Path, size: (usize, usize)) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(open.selected) else {
            return;
        };
        let image = render(
            model,
            &open.textures,
            &open.camera,
            &open.settings,
            size.0 * 2,
            size.1 * 2,
        );
        let written = image.png().map_err(|e| e.to_string()).and_then(|png| {
            write_file_atomic(
                target,
                &[],
                WriteOptions {
                    force: true,
                    private: false,
                },
                |w| std::io::Write::write_all(w, &png),
            )
            .map_err(|e| e.to_string())
        });
        open.status = Some(match written {
            Ok(()) => Status::Info(format!("Saved {}", target.display())),
            Err(why) => Status::Error(format!("Cannot save the picture: {why}")),
        });
    }
}

/// The Models card's fields and last result.
#[derive(Debug, Clone)]
pub struct ModelCard {
    pub output: String,
    pub only: String,
    pub target: Target,
    pub exported: Option<(PathBuf, String)>,
}

impl Default for ModelCard {
    fn default() -> Self {
        ModelCard {
            output: String::new(),
            only: String::new(),
            target: Target::Blender,
            exported: None,
        }
    }
}

impl GuiState {
    /// The model pane of the project in view.
    pub fn model_pane(&mut self) -> Option<&mut ModelPane> {
        let project = self.text_project()?;
        if !self.model_panes.iter().any(|t| t.project == project) {
            let pane = ModelPane::open(&project).ok()?;
            while self.model_panes.len() >= PANES {
                self.model_panes.remove(0);
            }
            self.model_panes.push(pane);
        }
        self.model_panes.iter_mut().find(|t| t.project == project)
    }

    /// The Models card's one action: every model into its own folder.
    pub fn run_model_card(&mut self) {
        let Some(project) = self.text_project() else {
            return;
        };
        let output = PathBuf::from(self.model_card.output.trim());
        if output.as_os_str().is_empty() {
            return;
        }
        let only = self.model_card.only.trim().to_string();
        let options = self.model_card.target.options();
        let slot = self.model_slot.clone();
        self.model_job = true;
        let progress = citrustool::deliver::Progress::default();
        let reports = progress.clone();
        self.start_with("export the models", Some(progress), move |cancel| {
            let models = ModelProject::open(&project)?;
            let only = (!only.is_empty()).then_some(only.as_str());
            let report = models.export_all(only, &options, &output, cancel, |done, all| {
                reports.set(done, all, 0);
            })?;
            let line = batch_summary(&report, &output);
            if let Ok(mut s) = slot.lock() {
                *s = Some((project, line.trim().to_string()));
            }
            Ok(citrustool::ops::Outcome {
                text: line,
                ..Default::default()
            })
        });
    }

    /// Takes a finished Models card job's result (from [`GuiState::tick`]).
    pub(crate) fn model_done(&mut self) {
        if let Some(done) = self.model_slot.lock().ok().and_then(|mut s| s.take()) {
            self.model_card.exported = Some(done);
        }
    }
}
