//! CitrusTool-Model in the app: a project's model panes. Loading and drawing happen on threads so
//! the window keeps answering; the newest picture asked for wins. The text and the file formats
//! live in `citrustool-model` and `citrustool::front::model`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use citrus_core::output::{WriteOptions, write_file_atomic};
use citrustool::front::model::{batch_summary, export_summary, import_summary};
use citrustool::front::settings::ModelView;
use citrustool_model::ModelError;
use citrustool_model::anim::Animation;
use citrustool_model::bch_write;
use citrustool_model::export::{Clip, Options, Target, export, export_with, safe_name};
use citrustool_model::gltf_in;
use citrustool_model::image::encode_apng;
use citrustool_model::import::{ImportOptions, ImportReport, import};
use citrustool_model::light;
use citrustool_model::patch::{self, Edits};
use citrustool_model::pose;
use citrustool_model::project::{
    AnimationIndex, AnimationInfo, FileCamera, FileFog, LightSet, ModelProject, SceneKind,
    TextureIndex,
};
use citrustool_model::render::{
    Background, Camera, Channel, Focus, Image, Projection, Settings, Shading, Textures, render,
};
use citrustool_model::scene::{LightTables, Model, Stage};

use crate::state::{GuiState, Status};

/// Panes kept open at once.
const PANES: usize = 2;

/// Runs work that reads what a file holds: a panic there is reported, and must not leave the window
/// waiting for the result for good.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .map_err(|_| "something in this file could not be handled".to_string())
}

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
    /// Drawing the last picture went wrong.
    failed: bool,
    /// Counts changes of what is shown: a picture of an earlier one is dropped.
    generation: u64,
}

/// The background that is `ground` in a picture drawn with `settings`, which exposure and gamma
/// leave as it is.
fn ground_of(settings: &Settings, ground: eframe::egui::Color32) -> Background {
    let [r, g, b, _] = ground.to_array();
    let (gamma, exposure) = (settings.gamma.max(0.01), settings.exposure.max(0.01));
    Background::Solid([r, g, b].map(|v| (f32::from(v) / 255.0).powf(gamma) / exposure))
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
                let image = guarded(|| {
                    render(
                        &job.model,
                        &job.textures,
                        &job.camera,
                        &job.settings,
                        job.size.0,
                        job.size.1,
                    )
                });
                if let Ok(mut s) = shared.lock()
                    && s.generation == generation
                {
                    match image {
                        Ok(image) => s.done = Some(image),
                        Err(_) => s.failed = true,
                    }
                }
                if let Some(ctx) = &wake {
                    ctx.request_repaint();
                }
            }
        });
    }

    /// Whether drawing went wrong since the last time this was asked.
    pub fn take_failed(&self) -> bool {
        self.shared
            .lock()
            .is_ok_and(|mut s| std::mem::take(&mut s.failed))
    }

    /// The picture that has just been finished.
    pub fn take(&self) -> Option<Image> {
        self.shared.lock().ok()?.done.take()
    }
}

/// Why nothing changes while an import waits.
pub const PENDING: &str = "Save or let go of the mesh import first.";

/// Why a BCH other than 0x22 takes no visibility change: what its bits mean is proven for 0x22
/// alone.
pub const NO_VISIBILITY: &str = "visibility: not read yet";

/// Why a BCH whose material edits are not written (0x04: its parameters lie elsewhere than
/// 0x22's and its colours are not read) takes no change.
pub const NO_MATERIALS: &str = "BCH 0x04: material edits: not written yet";

/// The tabs of the expert view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Scene,
    Materials,
    Curves,
    File,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Scene, Tab::Materials, Tab::Curves, Tab::File];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Scene => "Scene",
            Tab::Materials => "Materials",
            Tab::Curves => "Animation curves",
            Tab::File => "File",
        }
    }

    /// The tab `step` places on (Ctrl Tab is 1, Ctrl Shift Tab -1), going round.
    pub fn step(self, step: isize) -> Tab {
        let at = Tab::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let n = Tab::ALL.len() as isize;
        Tab::ALL[(at + step).rem_euclid(n) as usize]
    }
}

/// Each mesh a bone moves, with how many of its vertices it weighs on.
pub type Influences = Vec<(usize, usize)>;

/// A part of the model chosen in the Scene tab, for its inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Bone(usize),
    Mesh(usize),
    Material(usize),
}

/// What decides a [`MaterialCache`]: the material by its place, its stages and tables, and how
/// many times the file's light tables were read.
pub type MaterialKey = (usize, [Stage; 6], LightTables, u64);

/// A light table's line by the table's key, x and y from 0 to 1; `None` when the project lacks it.
pub type TableLine = (String, Option<Vec<[f32; 2]>>);

/// The Materials tab's combiner rows and light table lines for one material.
#[derive(Clone)]
pub struct MaterialCache {
    pub key: MaterialKey,
    /// Stage, sources A to C, colour op and alpha op.
    pub rows: Arc<Vec<[String; 6]>>,
    /// Each of the material's light tables, in the order the tab shows them.
    pub plots: Arc<Vec<TableLine>>,
}

/// The most points a track's curve is sampled at: one a frame up to this.
pub const CURVE_POINTS: usize = 2000;

/// The Animation curves tab's tracks of the animation playing, the curves sampled from them,
/// and what is shown. Made anew when another animation is chosen.
pub struct Curves {
    /// The animation they were made for, held so its place in memory is not given to another.
    pub animations: Arc<Vec<Animation>>,
    /// Every track of the animation, with the place of the animation in the list it is from.
    pub tracks: Arc<Vec<(usize, citrustool_model::inspect::Track)>>,
    /// The tracks by what they move, in the order first met: the name, a word on what it is
    /// (for a bone the parts it moves, T R S) and the tracks' places.
    pub groups: Arc<Vec<(String, String, Vec<usize>)>>,
    /// The values of each track sampled so far, by the track's place; rotations in degrees.
    pub samples: std::collections::HashMap<usize, Arc<Vec<f32>>>,
    /// The keys table of each track listed so far, by the track's place.
    pub tables: std::collections::HashMap<usize, Arc<KeyTable>>,
    /// The tracks drawn, in the order chosen.
    pub shown: Vec<usize>,
    /// The track whose keys are listed.
    pub keys: Option<usize>,
    /// The frames in view: from and to.
    pub span: Option<(f32, f32)>,
    /// The key row chosen to change, and its frame and value as typed (a rotation in degrees).
    pub row: Option<usize>,
    pub key_frame: String,
    pub key_value: String,
}

/// What the Animation curves tab shows, kept while the file is read again after a key is
/// written: the tracks drawn, the track listed and the key row chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveView {
    pub shown: Vec<usize>,
    pub keys: Option<usize>,
    pub row: Option<usize>,
}

/// A track's keys as the Animation curves tab lists them.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyTable {
    /// Baked values: how many frames.
    Baked(usize),
    /// Flags: the frame and the value where they change, the first included.
    Flags(Vec<[String; 2]>),
    /// Frame, value, curve, in and out, and each key's frame.
    Keys {
        rows: Vec<[String; 5]>,
        frames: Vec<f32>,
    },
}

/// A file's models as read.
pub struct Loaded {
    pub models: Vec<Arc<Model>>,
    pub textures: Arc<Textures>,
    /// What can play, per model.
    pub animations: Vec<Vec<AnimationInfo>>,
    pub light_sets: Vec<LightSet>,
    pub cameras: Vec<FileCamera>,
    pub fogs: Vec<FileFog>,
    /// Textures found nowhere, each with the name most like it and a file holding that.
    pub similar: Vec<(String, String, String)>,
    /// How many shader programs the file holds.
    pub shaders: usize,
    /// A BCH: colours, texture transforms, visibility and meshes (0x22 grows) change.
    pub bch: bool,
    /// Why nothing of a file of this kind changes ([`SceneKind::only_read`]).
    pub only_read: Option<&'static str>,
    /// No material changes ([`OpenModel::fixed`]): a BCH whose material edits are not written
    /// (0x04), or a file that is only read.
    pub materials_unread: bool,
    /// A BCH whose visibility bits are not read: no mesh is shown or hidden
    /// ([`NO_VISIBILITY`]).
    pub visibility_unread: bool,
    /// A BCH's plain bytes as read, for its previews: read again on save and reload only.
    pub plain: Option<Arc<Vec<u8>>>,
    /// Per model, the meshes of a BCH whose visibility bit is not read: they cannot be shown
    /// or hidden.
    pub without_bit: Vec<(String, Vec<usize>)>,
    /// The file's blocks and dictionaries.
    pub sections: Vec<citrustool_model::inspect::Section>,
    /// The start of the file's bytes.
    pub head: Vec<u8>,
    /// What each section holds, in words.
    pub section_holds: Vec<String>,
    /// Per model, the other files of the project holding its textures.
    pub texture_files: Vec<Vec<String>>,
    /// Per model, the other files whose animations fit it.
    pub animation_files: Vec<Vec<String>>,
}

/// How many bytes of the file's start the File tab shows.
pub const HEAD: usize = 128;

/// The most frames a turn of the turntable is written in; a slow one takes bigger steps.
pub const MAX_TURN_FRAMES: usize = 1800;

/// How many frames a whole turn at this speed takes.
pub fn turn_frames(speed: f32) -> usize {
    let frames = (std::f32::consts::TAU / speed.abs() * FRAMES_PER_SECOND).ceil();
    (frames as usize).clamp(1, MAX_TURN_FRAMES)
}

/// The entry that shows a whole file.
pub const ALL_MODELS: &str = "All models";

/// The game's frames a second.
pub const FRAMES_PER_SECOND: f32 = 30.0;

/// The speed of the simple view's Slow switch.
pub const SLOW: f32 = 0.25;

/// What goes along with an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationExport {
    #[default]
    None,
    /// The animation chosen, moving.
    Chosen,
    /// Every animation that fits, moving.
    All,
    /// The model held at the frame shown.
    Held,
}

/// A line of the simple view's list of animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListLine {
    /// The model without an animation.
    Still,
    /// The heading of this file's animations (true) or other files' (false).
    Heading(bool),
    /// An animation, by its place among the choices.
    Animation(usize),
    /// How many more of the group above the cap left out.
    More(usize),
}

/// The most animations of a group the simple list shows; the filter finds the rest.
pub const LISTED: usize = 200;

/// The animation playing and how.
pub struct Player {
    /// What can play on the model shown.
    pub choices: Vec<AnimationInfo>,
    /// Narrows the list.
    pub filter: String,
    pub chosen: Option<usize>,
    pub animations: Arc<Vec<Animation>>,
    pub frame: f32,
    pub frames: f32,
    pub running: bool,
    pub speed: f32,
    pub looping: bool,
    /// The simple list's scroll offset and height as last drawn.
    pub list_view: (f32, f32),
    /// The simple list's lines as last made, and the filter and count they were made for.
    lines: Option<(String, usize, Arc<Vec<ListLine>>)>,
    /// The line Up and Down walked to and when, chosen once the walk rests [`WALK_REST`].
    pub walk: Option<(Option<usize>, f64)>,
}

/// How long, in seconds, the arrow walk must rest before its line's animation is read.
pub const WALK_REST: f64 = 0.15;

impl Player {
    /// The line the list marks: where the walk is, else what plays.
    pub fn marked(&self) -> Option<usize> {
        self.walk.map_or(self.chosen, |(line, _)| line)
    }

    /// The simple list's lines: Still, then each group's heading and up to [`LISTED`] of its
    /// animations the filter lets through, with how many more under a group cut there. Made again only when the filter or the list changes.
    pub fn lines(&mut self, path: &str) -> Arc<Vec<ListLine>> {
        if let Some((filter, n, lines)) = &self.lines
            && *filter == self.filter
            && *n == self.choices.len()
        {
            return lines.clone();
        }
        let needle = self.filter.to_lowercase();
        let shown: Vec<usize> = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, c)| needle.is_empty() || c.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
        let mut lines = vec![ListLine::Still];
        for own in [true, false] {
            let group: Vec<usize> = shown
                .iter()
                .copied()
                .filter(|&i| (self.choices[i].file == path) == own)
                .collect();
            if !group.is_empty() {
                lines.push(ListLine::Heading(own));
                let more = group.len().saturating_sub(LISTED);
                lines.extend(group.into_iter().take(LISTED).map(ListLine::Animation));
                if more > 0 {
                    lines.push(ListLine::More(more));
                }
            }
        }
        let lines = Arc::new(lines);
        self.lines = Some((self.filter.clone(), self.choices.len(), lines.clone()));
        lines
    }

    /// Lets go of the lines made, for a list read anew.
    pub fn forget_lines(&mut self) {
        self.lines = None;
    }

    fn new(choices: Vec<AnimationInfo>) -> Player {
        Player {
            choices,
            filter: String::new(),
            chosen: None,
            animations: Arc::default(),
            frame: 0.0,
            frames: 0.0,
            running: false,
            speed: 1.0,
            looping: true,
            list_view: (0.0, 0.0),
            lines: None,
            walk: None,
        }
    }

    /// Moves on by `dt` seconds. At the end it goes round again or stops there.
    pub fn advance(&mut self, dt: f32) {
        if !self.running || self.frames <= 0.0 {
            return;
        }
        self.frame += dt * FRAMES_PER_SECOND * self.speed;
        if self.frame >= self.frames {
            if self.looping {
                self.frame %= self.frames;
            } else {
                self.frame = self.frames;
                self.running = false;
            }
        }
    }

    /// The model as this frame has it.
    fn posed(&self, model: &Arc<Model>) -> Arc<Model> {
        if self.animations.is_empty() {
            return model.clone();
        }
        let playing: Vec<&Animation> = self.animations.iter().collect();
        Arc::new(pose::apply(model, &playing, self.frame))
    }
}

/// The open file and everything chosen for it.
pub struct OpenModel {
    pub path: String,
    pub models: Vec<Arc<Model>>,
    pub textures: Arc<Textures>,
    pub selected: usize,
    pub camera: Camera,
    pub settings: Settings,
    /// The Dark background is chosen, `ground`, whatever `settings` hold.
    pub dark: bool,
    pub ground: eframe::egui::Color32,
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
    pub import_options: ImportOptions,
    /// The model as read, while a change not saved is showing in its place.
    pub pristine: Option<(usize, Arc<Model>)>,
    /// An import being looked at, before it is saved.
    pub pending: Option<PendingImport>,
    /// Changes shown but not yet saved, for the model selected.
    pub edits: Edits,
    pub player: Player,
    /// What can play, per model of the file.
    pub animations: Vec<Vec<AnimationInfo>>,
    pub animation_export: AnimationExport,
    pub light_sets: Vec<LightSet>,
    /// The view's projection, to go back to from a file's camera.
    pub own_projection: Option<Projection>,
    /// The file whose lights are in use, and the viewer's own to go back to.
    pub file_light: Option<(String, Settings)>,
    pub cameras: Vec<FileCamera>,
    /// The file's camera in use, by its place in the list.
    pub file_camera: Option<usize>,
    /// The fogs to choose from; the one in use is the settings'.
    pub fogs: Vec<FileFog>,
    pub similar: Vec<(String, String, String)>,
    /// What the last picture was asked with, the chosen animation and its frame among it.
    pub asked: Option<PictureKey>,
    /// The picture on screen.
    pub picture: Option<eframe::egui::TextureHandle>,
    /// The view's size in pixels as last drawn: a video is written at it.
    pub view_size: (usize, usize),
    /// Whether the file differs from its original here, as last read.
    pub changed: bool,
    /// The Maps tab's picture and what it shows.
    pub map_picture: Option<(eframe::egui::TextureHandle, (usize, usize, Channel))>,
    /// The Materials tab's combiner rows and light table lines, worked out once a material.
    pub material_cache: Option<MaterialCache>,
    /// The Animation curves tab's tracks and curves of the animation playing.
    pub curves: Option<Curves>,
    /// What the Animation curves tab showed before a key was written, until it is built again.
    pub curve_view: Option<CurveView>,
    /// How many times a track's curve was sampled since the file opened.
    pub sampled: u64,
    /// How many times the file was read again since it opened: what was worked out from the
    /// textures and light tables read before is stale once it grows.
    pub reads: u64,
    pub shaders: usize,
    /// A BCH: colours, texture transforms, visibility and meshes (0x22 grows) change.
    pub bch: bool,
    /// Why nothing of a file of this kind changes ([`SceneKind::only_read`]).
    pub only_read: Option<&'static str>,
    /// No material changes ([`OpenModel::fixed`]): a BCH whose material edits are not written
    /// (0x04), or a file that is only read.
    pub materials_unread: bool,
    /// A BCH whose visibility bits are not read: no mesh is shown or hidden
    /// ([`NO_VISIBILITY`]).
    pub visibility_unread: bool,
    /// A BCH's plain bytes as read, for its previews: read again on save and reload only.
    pub plain: Option<Arc<Vec<u8>>>,
    /// Per model, the meshes of a BCH whose visibility bit is not read: they cannot be shown
    /// or hidden.
    pub without_bit: Vec<(String, Vec<usize>)>,
    /// The file's blocks and dictionaries, as last read.
    pub sections: Vec<citrustool_model::inspect::Section>,
    /// The start of the file's bytes, as last read.
    pub head: Vec<u8>,
    /// What each section holds, in words, as last read.
    pub section_holds: Vec<String>,
    /// Per model, the other files of the project holding its textures.
    pub texture_files: Vec<Vec<String>>,
    /// Per model, the other files whose animations fit it.
    pub animation_files: Vec<Vec<String>>,
    /// The part shown in the Scene tab's inspector.
    pub chosen: Option<Part>,
    /// The meshes the chosen bone moves, worked out once: the model (by its place in memory),
    /// the bone, and each mesh with its vertices.
    pub influences: Option<(usize, usize, Influences)>,
    /// The Scene tab's view settings are folded out.
    pub view_settings: bool,
    /// The skeleton shows because a bone was chosen, not because it was turned on.
    pub skeleton_by_focus: bool,
    /// The shading to go back to when Shaded is turned on again.
    pub shaded: Shading,
}

impl OpenModel {
    /// The fogs to choose from; one that is no longer among them clears.
    fn take_fogs(&mut self, fogs: Vec<FileFog>) {
        let in_use = self.settings.fog;
        self.settings.fog = in_use.filter(|now| fogs.iter().any(|f| f.fog == *now));
        self.fogs = fogs;
    }

    /// Why no material changes, where [`Self::materials_unread`] says so.
    pub fn fixed(&self) -> &'static str {
        self.only_read.unwrap_or(NO_MATERIALS)
    }

    /// Chooses a part for the inspector and points the view at it: a bone (with the skeleton
    /// shown, where its mark is drawn) or a material; a mesh or nothing points at nothing.
    pub fn choose_part(&mut self, part: Option<Part>) {
        self.chosen = part;
        // turned off by hand since, it is the person's again
        self.skeleton_by_focus &= self.settings.skeleton;
        self.settings.focus = match part {
            Some(Part::Bone(b)) => {
                if !self.settings.skeleton {
                    self.settings.skeleton = true;
                    self.skeleton_by_focus = true;
                }
                Some(Focus::Bone(b))
            }
            Some(Part::Material(m)) => Some(Focus::Material(m)),
            _ => None,
        };
        if !matches!(part, Some(Part::Bone(_))) && self.skeleton_by_focus {
            self.settings.skeleton = false;
            self.skeleton_by_focus = false;
        }
        if let Some(Part::Material(m)) = part
            && let Some(material) = self
                .models
                .get(self.selected)
                .and_then(|o| o.materials.get(m))
        {
            let unit = material.maps.iter().position(Option::is_some).unwrap_or(0);
            self.map = Some((m, unit));
            self.map_picture = None;
        }
    }

    /// The material the Materials tab shows, by its place among the selected model's: the chosen
    /// material, the chosen mesh's, else the first. Only a click in the tab's list chooses it.
    pub fn shown_material(&self) -> Option<usize> {
        let model = self.models.get(self.selected)?;
        let m = match self.chosen {
            Some(Part::Material(m)) => m,
            Some(Part::Mesh(x)) => model.meshes.get(x).map_or(0, |mesh| mesh.material),
            _ => 0,
        };
        (m < model.materials.len()).then_some(m)
    }

    /// What the live view points at: in the expert's Materials tab the material it shows,
    /// elsewhere the scene's choice.
    pub fn view_focus(&self, expert: bool) -> Option<Focus> {
        if expert && self.tab == Tab::Materials {
            self.shown_material().map(Focus::Material)
        } else {
            self.settings.focus
        }
    }

    /// The settings a saved picture, animation or frame is drawn with: what is pointed at in the
    /// view stays out of it.
    pub fn still_settings(&self) -> Settings {
        Settings {
            focus: None,
            background: self.background(),
            ..self.settings.clone()
        }
    }

    /// The background the view and what is saved from it are drawn with: the dark ground, or the
    /// one chosen.
    pub fn background(&self) -> Background {
        if self.dark {
            ground_of(&self.settings, self.ground)
        } else {
            self.settings.background
        }
    }

    /// The chosen part with its name, to find it again in the file read anew.
    pub fn part_name(&self) -> Option<(Part, String)> {
        let model = self.models.get(self.selected)?;
        let part = self.chosen?;
        let name = match part {
            Part::Bone(b) => &model.bones.get(b)?.name,
            Part::Mesh(m) => &model.meshes.get(m)?.name,
            Part::Material(m) => &model.materials.get(m)?.name,
        };
        Some((part, name.clone()))
    }

    /// Chooses again the part of this kind and name, or lets go when the model has none.
    pub fn find_part(&mut self, name: Option<(Part, String)>) {
        let Some((part, name)) = name else {
            return self.choose_part(None);
        };
        let found = self.models.get(self.selected).and_then(|model| match part {
            Part::Bone(_) => model
                .bones
                .iter()
                .position(|b| b.name == name)
                .map(Part::Bone),
            Part::Mesh(_) => model
                .meshes
                .iter()
                .position(|m| m.name == name)
                .map(Part::Mesh),
            Part::Material(_) => model
                .materials
                .iter()
                .position(|m| m.name == name)
                .map(Part::Material),
        });
        let map = self.map;
        self.choose_part(found);
        // the Materials tab's map is not the reader's to change
        if matches!(found, Some(Part::Material(_))) {
            self.map = map;
        }
    }

    /// The meshes the bone moves, each with its vertices weighted to it; worked out once a bone.
    pub fn influences(&mut self, bone: usize) -> &[(usize, usize)] {
        let Some(model) = self.models.get(self.selected) else {
            return &[];
        };
        let key = (Arc::as_ptr(model) as usize, bone);
        if self
            .influences
            .as_ref()
            .is_none_or(|(m, b, _)| (*m, *b) != key)
        {
            let found = citrustool_model::inspect::influences(model, bone);
            self.influences = Some((key.0, key.1, found));
        }
        self.influences.as_ref().map_or(&[], |(_, _, f)| f)
    }
}

/// An import read and checked, shown in the view, and not yet in the project.
pub struct PendingImport {
    pub file: PathBuf,
    /// The file it was made from: saved over anything else, it would undo that.
    pub source: Vec<u8>,
    pub bytes: Vec<u8>,
    pub report: ImportReport,
    pub summary: String,
    /// The person agrees to go without the meshes that were refused.
    pub without_refused: bool,
}

/// What decides a picture.
pub type PictureKey = (Camera, Settings, (usize, usize), usize, Option<usize>, u32);

/// Where a loading thread puts the file it read.
type LoadSlot = Arc<Mutex<Option<Result<Loaded, String>>>>;

/// A shader in the Files view: its text, changed or not.
pub struct OpenShader {
    pub project: PathBuf,
    pub path: String,
    pub program: usize,
    pub programs: usize,
    pub saved_text: String,
    pub text: String,
    pub status: Option<Status>,
}

impl OpenShader {
    pub fn open(models: &ModelProject, path: &str, program: usize) -> Result<OpenShader, String> {
        use citrustool_model::shader;
        let bytes = models.shader_bytes(path).map_err(|e| e.to_string())?;
        let programs = shader::programs(&bytes);
        let p = programs
            .get(program)
            .ok_or("this file holds no such shader")?;
        let text = shader::listing(&bytes, p);
        Ok(OpenShader {
            project: models.root().to_path_buf(),
            path: path.to_string(),
            program,
            programs: programs.len(),
            saved_text: text.clone(),
            text,
            status: None,
        })
    }

    pub fn unsaved(&self) -> bool {
        self.text != self.saved_text
    }

    /// Writes the text to the project, over the file as it is now: another tool may have changed
    /// the rest of it. A text that does not assemble changes nothing.
    pub fn save(&mut self, models: &ModelProject) {
        use citrustool_model::shader;
        let result = models.shader_bytes(&self.path).and_then(|mut bytes| {
            let programs = shader::programs(&bytes);
            let p = *programs
                .get(self.program)
                .ok_or_else(|| citrustool_model::ModelError::NotModel(self.path.clone()))?;
            shader::write_listing(&mut bytes, &p, &self.text)?;
            models.save_shader(&self.path, &bytes)
        });
        self.status = Some(match result {
            Ok(_) => {
                self.saved_text = self.text.clone();
                Status::Info("Saved to the project; Restore original brings the file back".into())
            }
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }
}

/// A particle file's emitters in the Files view.
pub struct OpenEmitters {
    pub project: PathBuf,
    pub path: String,
    pub stamp: Option<std::time::SystemTime>,
    pub list: Vec<(citrustool_texture::ptcl::Emitter, Vec<u32>)>,
    pub chosen: usize,
    /// A word being dragged: written when the drag ends.
    pub pending: Option<(usize, u32)>,
    pub status: Option<Status>,
}

/// One project's models.
pub struct ModelPane {
    pub project: PathBuf,
    pub models: Arc<ModelProject>,
    pub open: Option<OpenModel>,
    pub load_error: Option<(String, String)>,
    /// A write into the project happened that the explorer has not taken in yet.
    pub wrote: bool,
    /// Whether the expert view is open.
    pub expert: bool,
    pub painter: Painter,
    /// How the viewer looked last time, for the first file.
    pub view: Option<ModelView>,
    /// A file being read, and where the thread puts it.
    loading: Option<(String, LoadSlot)>,
    index: Arc<Mutex<Option<Arc<TextureIndex>>>>,
    animation_index: Arc<Mutex<Option<Arc<AnimationIndex>>>>,
    /// An animated picture being written, and where its thread puts the outcome.
    saving: Option<Arc<Mutex<Option<Status>>>>,
}

fn load(
    models: &ModelProject,
    index: &Mutex<Option<Arc<TextureIndex>>>,
    animation_index: &Mutex<Option<Arc<AnimationIndex>>>,
    path: &str,
) -> Result<Loaded, ModelError> {
    // read once: the models, the sections and the bytes shown all come from the same bytes
    let bytes = models.read(path)?;
    let list = models.models_in(path, &bytes)?;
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
    let known = animation_index.lock().ok().and_then(|i| i.clone());
    let known = known.unwrap_or_else(|| {
        let made = Arc::new(models.animation_index());
        if let Ok(mut i) = animation_index.lock() {
            *i = Some(made.clone());
        }
        made
    });
    let mut similar = Vec::new();
    for model in &list {
        for name in model.texture_names() {
            if !textures.map.contains_key(&name)
                && !similar.iter().any(|(n, _, _)| n == &name)
                && let Some((other, file)) = found.similar(&name)
            {
                similar.push((name, other, file));
            }
        }
    }
    let mut list = list;
    if list.len() > 1 {
        list.push(Model::joined(ALL_MODELS, &list));
    }
    let near = models.animations_near(path);
    if let Some(note) = near.note() {
        list.iter_mut().for_each(|m| m.notes.push(note.clone()));
    }
    let animations: Vec<Vec<AnimationInfo>> = list
        .iter()
        .map(|m| known.for_model(m, path, &near))
        .collect();
    let texture_files = list
        .iter()
        .map(|m| {
            let mut files: Vec<String> = Vec::new();
            for name in m.texture_names() {
                for file in found.files(&name).iter().chain(near.texture_files(&name)) {
                    if file != path && !files.contains(file) {
                        files.push(file.clone());
                    }
                }
            }
            files.sort();
            files
        })
        .collect();
    let animation_files = animations_files(&animations, path);
    // a CGFX file: its shaders count in these bytes, as `shader_bytes` would give them; a BCH's
    // are not read yet
    let kind = SceneKind::of(&bytes);
    let bch = kind == Some(SceneKind::Bch);
    let only_read = kind.and_then(SceneKind::only_read);
    let materials_unread = only_read.is_some()
        || bch
            && (bytes.get(4) == Some(&0x04)
                || list
                    .iter()
                    .any(|m| m.notes.iter().any(|n| n == "materials: not read yet")));
    let visibility_unread = bch && bytes.get(4) != Some(&0x22);
    let without_bit = if bch {
        citrustool_model::bch::meshes_without_bit(&bytes).unwrap_or_default()
    } else {
        Vec::new()
    };
    let shaders = if bch || only_read.is_some() {
        0
    } else {
        citrustool_model::shader::programs(&bytes).len()
    };
    let sections = citrustool_model::inspect::sections(&bytes);
    let head = bytes[..bytes.len().min(HEAD)].to_vec();
    let section_holds = holds(&sections, &head);
    Ok(Loaded {
        models: list.into_iter().map(Arc::new).collect(),
        textures: Arc::new(textures),
        animations,
        light_sets: known.light_sets(path, &near),
        cameras: known.cameras(path, &near),
        fogs: known.fogs(path, &near),
        similar,
        shaders,
        bch,
        only_read,
        materials_unread,
        visibility_unread,
        without_bit,
        plain: bch.then(|| Arc::new(bytes.clone())),
        sections,
        head,
        texture_files,
        animation_files,
        section_holds,
    })
}

/// What each section holds, in words: a dictionary its count and the kinds of its entries.
fn holds(sections: &[citrustool_model::inspect::Section], head: &[u8]) -> Vec<String> {
    use citrustool_model::inspect::DICTIONARIES;
    let dictionaries = sections.iter().filter(|s| s.count.is_some()).count();
    let header = {
        let magic = head
            .get(..4)
            .filter(|m| m.iter().all(u8::is_ascii_graphic))
            .map_or("no magic".into(), |m| {
                String::from_utf8_lossy(m).into_owned()
            });
        match head.get(8..12) {
            Some(v) => format!(
                "{magic}, v0x{:08X}",
                u32::from_le_bytes([v[0], v[1], v[2], v[3]])
            ),
            None => magic,
        }
    };
    sections
        .iter()
        .map(|s| match (s.name.as_str(), s.count) {
            (_, Some(n)) if s.kinds.is_empty() => n.to_string(),
            (_, Some(n)) => format!("{n} ({})", s.kinds.join(", ")),
            ("CGFX header", _) => header.clone(),
            ("DATA", _) => format!(
                "{dictionaries} of {} dictionaries in use",
                DICTIONARIES.len()
            ),
            ("IMAG", _) => "texture data".into(),
            // a list of another kind of file: its name says it
            _ if sections.len() > 1 => String::new(),
            _ => "not a CGFX file this reads".into(),
        })
        .collect()
}

/// Per model, the other files whose animations fit it, sorted.
fn animations_files(animations: &[Vec<AnimationInfo>], path: &str) -> Vec<Vec<String>> {
    animations
        .iter()
        .map(|list| {
            let mut files: Vec<String> = list
                .iter()
                .map(|a| a.file.clone())
                .filter(|f| f != path)
                .collect();
            files.sort();
            files.dedup();
            files
        })
        .collect()
}

impl ModelPane {
    pub fn open(project: &Path) -> Result<ModelPane, ModelError> {
        Ok(ModelPane {
            project: project.to_path_buf(),
            models: Arc::new(ModelProject::open(project)?),
            open: None,
            load_error: None,
            wrote: false,
            expert: false,
            painter: Painter::default(),
            view: None,
            loading: None,
            index: Arc::default(),
            animation_index: Arc::default(),
            saving: None,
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
        if let Ok(mut i) = self.animation_index.lock() {
            *i = None;
        }
        self.start_loading(&path, threads);
    }

    fn start_loading(&mut self, path: &str, threads: bool) {
        self.load_error = None;
        let slot = Arc::new(Mutex::new(None));
        self.loading = Some((path.to_string(), slot.clone()));
        let (models, index, owned) = (self.models.clone(), self.index.clone(), path.to_string());
        let animation_index = self.animation_index.clone();
        let work = move || {
            let result = guarded(|| load(&models, &index, &animation_index, &owned))
                .and_then(|loaded| loaded.map_err(|e| e.to_string()));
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
        let changed = self.models.is_changed(&path);
        // the same file read again: all stays but what was read
        if let Some(open) = self.open.as_mut().filter(|o| o.path == path) {
            // the lists can have changed: what is in use is found again by name, or let go
            let player = &open.player;
            let playing = player
                .chosen
                .and_then(|c| player.choices.get(c))
                .map(|c| (c.file.clone(), c.name.clone()));
            let (frame, running) = (player.frame, player.running);
            let looked = open
                .file_camera
                .and_then(|c| open.cameras.get(c))
                .map(|c| (c.file.clone(), c.name.clone()));
            let part = open.part_name();
            open.selected = open.selected.min(loaded.models.len() - 1);
            open.pristine = None;
            open.pending = None;
            open.edits = Edits::default();
            open.models = loaded.models;
            open.textures = loaded.textures;
            open.reads += 1;
            open.asked = None;
            open.map_picture = None;
            open.player.forget_lines();
            open.player.choices = loaded
                .animations
                .get(open.selected)
                .cloned()
                .unwrap_or_default();
            open.animations = loaded.animations;
            open.light_sets = loaded.light_sets;
            open.cameras = loaded.cameras;
            open.take_fogs(loaded.fogs);
            open.similar = loaded.similar;
            open.shaders = loaded.shaders;
            open.bch = loaded.bch;
            open.only_read = loaded.only_read;
            open.materials_unread = loaded.materials_unread;
            open.visibility_unread = loaded.visibility_unread;
            open.without_bit = loaded.without_bit;
            open.plain = loaded.plain;
            open.sections = loaded.sections;
            open.head = loaded.head;
            open.section_holds = loaded.section_holds;
            open.texture_files = loaded.texture_files;
            open.animation_files = loaded.animation_files;
            open.changed = changed;
            open.influences = None;
            open.find_part(part);
            let again = playing.and_then(|(file, name)| {
                open.player
                    .choices
                    .iter()
                    .position(|c| c.file == file && c.name == name)
            });
            let camera = looked.and_then(|(file, name)| {
                open.cameras
                    .iter()
                    .position(|c| c.file == file && c.name == name)
            });
            if camera.is_some() {
                open.file_camera = camera;
            } else {
                self.choose_camera(None);
            }
            self.leave_lights_not_there();
            self.choose_animation(again);
            if let Some(open) = self.open.as_mut()
                && open.player.chosen.is_some()
            {
                open.player.frame = frame.min(open.player.frames);
                open.player.running = running;
            }
            return;
        }
        // what was chosen for the last file holds for the next

        let mut file_light = None;
        let (settings, dark, ground, options, target, tab, turntable, animation_export) =
            match self.open.take() {
                Some(o) => {
                    file_light = o.file_light;
                    let mut settings = o.settings;
                    settings.hidden.clear();
                    settings.focus = None;
                    if o.skeleton_by_focus {
                        settings.skeleton = false;
                    }
                    if let Some(own) = o.own_projection {
                        settings.projection = own;
                    }
                    (
                        settings,
                        o.dark,
                        o.ground,
                        o.options,
                        o.target,
                        o.tab,
                        o.turntable,
                        o.animation_export,
                    )
                }
                None => {
                    let mut settings = Settings::default();
                    let mut target = Target::Blender;
                    if let Some(view) = &self.view {
                        settings.grid = view.grid;
                        settings.antialias = view.antialias.clamp(1, 4);
                        settings.game_lighting = view.game_lighting;
                        if let Some(s) = Shading::ALL.into_iter().find(|s| s.word() == view.shading)
                        {
                            settings.shading = s;
                        }
                        target = Target::parse(&view.target).unwrap_or(target);
                    }
                    (
                        settings,
                        true,
                        // the view gives it the theme's own
                        crate::look::tokens(crate::look::DEFAULT_SEED, eframe::egui::Theme::Dark)
                            .roles
                            .surface,
                        target.options(),
                        Some(target),
                        Tab::default(),
                        None,
                        AnimationExport::default(),
                    )
                }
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
            dark,
            ground,
            turntable,
            options,
            target,
            folder,
            tab,
            map: None,
            channel: Channel::Rgb,
            show_textures: false,
            status: None,
            import_options: ImportOptions::default(),
            pristine: None,
            pending: None,
            edits: Edits::default(),
            player: Player::new(loaded.animations.first().cloned().unwrap_or_default()),
            animations: loaded.animations,
            animation_export,
            light_sets: loaded.light_sets,
            own_projection: None,
            file_light,
            cameras: loaded.cameras,
            file_camera: None,
            fogs: Vec::new(),
            similar: loaded.similar,
            asked: None,
            picture: None,
            view_size: (640, 480),
            changed,
            map_picture: None,
            material_cache: None,
            curves: None,
            curve_view: None,
            sampled: 0,
            reads: 0,
            shaders: loaded.shaders,
            bch: loaded.bch,
            only_read: loaded.only_read,
            materials_unread: loaded.materials_unread,
            visibility_unread: loaded.visibility_unread,
            without_bit: loaded.without_bit,
            plain: loaded.plain,
            sections: loaded.sections,
            head: loaded.head,
            section_holds: loaded.section_holds,
            texture_files: loaded.texture_files,
            animation_files: loaded.animation_files,
            chosen: None,
            influences: None,
            view_settings: false,
            skeleton_by_focus: false,
            shaded: Shading::Material,
        });
        if let Some(open) = self.open.as_mut() {
            open.take_fogs(loaded.fogs);
        }
        self.leave_lights_not_there();
    }

    /// Goes back to the viewer's own light when the file whose lights are on is not among those
    /// to choose from: the list is that of the project and the model's own archive.
    fn leave_lights_not_there(&mut self) {
        let gone = self.open.as_ref().is_some_and(|open| {
            (open.file_light.as_ref())
                .is_some_and(|(file, _)| open.light_sets.iter().all(|s| s.file != *file))
        });
        if gone {
            self.choose_lights(None);
        }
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
        // what was only showing goes: what is selected next must be what is in the file
        if let Some((place, model)) = open.pristine.take()
            && let Some(slot) = open.models.get_mut(place)
        {
            *slot = model;
        }
        if let Some(own) = open.own_projection.take() {
            open.settings.projection = own;
        }
        open.file_camera = None;
        open.selected = i;
        open.pending = None;
        open.edits = Edits::default();
        open.asked = None;
        open.picture = None;
        open.camera = Camera::framing(&model);
        open.settings.hidden.clear();
        open.map = None;
        open.map_picture = None;
        open.choose_part(None);
        open.influences = None;
        open.player = Player::new(open.animations.get(i).cloned().unwrap_or_default());
        if let Some(folder) = Path::new(&open.folder).parent() {
            open.folder = folder.join(safe_name(&model.name)).display().to_string();
        }
    }

    /// Keeps a change for saving and shows it at once.
    pub fn change(&mut self, change: impl FnOnce(&mut Edits)) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.pending.is_some() {
            open.status = Some(Status::Error(PENDING.to_string()));
            return;
        }
        let kept = open.edits.clone();
        change(&mut open.edits);
        if open.pristine.is_none()
            && let Some(model) = open.models.get(open.selected)
        {
            open.pristine = Some((open.selected, model.clone()));
        }
        // a BCH is shown as the saved file will read, from the bytes read when it opened: a
        // stale stage constant stays as it is
        let bch = if open.bch {
            let name = open.models.get(open.selected).map(|m| m.name.clone());
            name.map(|name| {
                let bytes = match &open.plain {
                    Some(b) => Ok(b.clone()),
                    None => self.models.read(&open.path).map(Arc::new),
                };
                bytes.and_then(|b| bch_write::preview(&b, &name, &open.edits))
            })
        } else {
            None
        };
        if let Some(model) = open.models.get_mut(open.selected) {
            match bch {
                Some(Ok(new)) => *model = Arc::new(new),
                // what the save would refuse is not shown, and not kept
                Some(Err(e)) => {
                    open.status = Some(Status::Error(format!("Cannot change it: {e}")));
                    open.edits = kept;
                }
                None => patch::apply_to_model(Arc::make_mut(model), &open.edits),
            }
        }
        open.map_picture = None;
    }

    /// Reads a glTF and shows what importing it would do, writing nothing.
    pub fn start_import(&mut self, file: &Path) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(open.selected).cloned() else {
            return;
        };
        if model.name == ALL_MODELS {
            open.status = Some(Status::Error(
                "All models is only a view: choose one model to import into.".to_string(),
            ));
            return;
        }
        if !open.edits.is_empty() {
            open.status = Some(Status::Error(
                "Save or discard the changes first.".to_string(),
            ));
            return;
        }
        if let Some(why) = open.only_read {
            open.status = Some(Status::Error(why.to_string()));
            return;
        }
        let options = open.import_options;
        let bch = open.bch;
        let result = gltf_in::read_file(file).and_then(|read| {
            let source = self.models.read(&open.path)?;
            let done = if bch {
                citrustool_model::bch_write::import(&source, &model.name, &read, &options)?
            } else {
                import(&source, &model.name, &read, &options)?
            };
            Ok((source, done))
        });
        match result {
            Ok((source, done)) => {
                open.pristine = Some((open.selected, model.clone()));
                let summary = import_summary(&done.report);
                // shown as a saved file would read
                let list = if bch {
                    citrustool_model::bch::models(&done.bytes)
                } else {
                    citrustool_model::cgfx::models(&done.bytes)
                };
                if let Ok(list) = list
                    && let Some(new) = list.into_iter().find(|m| m.name == model.name)
                    && let Some(slot) = open.models.get_mut(open.selected)
                {
                    *slot = Arc::new(new);
                }
                open.edits = Edits::default();
                open.status = None;
                open.pending = Some(PendingImport {
                    file: file.to_path_buf(),
                    source,
                    bytes: done.bytes,
                    report: done.report,
                    summary,
                    without_refused: false,
                });
            }
            Err(e) => open.status = Some(Status::Error(format!("Cannot import: {e}"))),
        }
    }

    /// Writes the import being looked at into the project, then reads the file again.
    pub fn save_import(&mut self, threads: bool) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(pending) = open.pending.as_ref() else {
            return;
        };
        if !pending.report.refused.is_empty() && !pending.without_refused {
            open.status = Some(Status::Error(
                "Some meshes were refused: agree to go without them first.".to_string(),
            ));
            return;
        }
        if self.models.read(&open.path).ok().as_ref() != Some(&pending.source) {
            open.status = Some(Status::Error(
                "The file changed since this was read: import it again.".to_string(),
            ));
            return;
        }
        let saved = self.models.save(&open.path, &pending.bytes);
        open.status = Some(match &saved {
            Ok(None) => Status::Info(format!("Saved to {}", open.path)),
            Ok(Some(div)) => {
                let note = citrustool_model::div::followed(div);
                Status::Info(format!("Saved to {}. {note}", open.path))
            }
            Err(e) => Status::Error(format!("Cannot save: {e}")),
        });
        if saved.is_ok() {
            open.pending = None;
            self.wrote = true;
            self.again(threads);
        }
    }

    /// Lets go of the import being looked at.
    pub fn drop_import(&mut self, threads: bool) {
        if let Some(open) = self.open.as_mut() {
            open.pending = None;
        }
        self.again(threads);
    }

    /// Writes the changes shown into the project, then reads the file again.
    pub fn save_edits(&mut self, threads: bool) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(open.selected) else {
            return;
        };
        if open.materials_unread {
            open.status = Some(Status::Error(open.fixed().to_string()));
            return;
        }
        if open.visibility_unread && !open.edits.shown.is_empty() {
            open.status = Some(Status::Error(NO_VISIBILITY.to_string()));
            return;
        }
        if model.name == ALL_MODELS {
            open.status = Some(Status::Error(
                "All models is only a view: choose one model to change it.".to_string(),
            ));
            return;
        }
        let saved = self.models.read(&open.path).and_then(|bytes| {
            let (new, notes) = if SceneKind::of(&bytes) == Some(SceneKind::Bch) {
                let done = bch_write::edit_noted(&bytes, &model.name, &open.edits)?;
                (done.bytes, done.notes)
            } else {
                (patch::edit(&bytes, &model.name, &open.edits)?, Vec::new())
            };
            self.models.save(&open.path, &new)?;
            Ok(notes)
        });
        open.status = Some(match &saved {
            Ok(notes) if notes.is_empty() => Status::Info(format!("Saved to {}", open.path)),
            Ok(notes) => Status::Info(format!("Saved to {}. {}", open.path, notes.join("; "))),
            Err(e) => Status::Error(format!("Cannot save: {e}")),
        });
        if saved.is_ok() {
            open.edits = Edits::default();
            self.wrote = true;
            self.again(threads);
        }
    }

    /// Lets go of the changes not saved.
    pub fn discard_edits(&mut self, threads: bool) {
        if let Some(open) = self.open.as_mut() {
            open.edits = Edits::default();
        }
        self.again(threads);
    }

    /// Puts the file back as it was before the first change, then reads it again.
    pub fn restore_original(&mut self, threads: bool) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        self.wrote = true;
        let models = &self.models;
        let said = citrustool::front::restore_said_by(
            &self.project,
            &open.path,
            "CitrusTool-Model",
            || models.restore(&open.path),
        );
        open.status = Some(match said {
            Ok(line) => Status::Info(line.trim().to_string()),
            Err(e) => Status::Error(format!("Cannot put it back: {e}")),
        });
        open.edits = Edits::default();
        self.again(threads);
    }

    /// The file of the animation playing, and the track listed in the Animation curves tab
    /// with the place of its key row chosen.
    fn chosen_key(&self) -> Option<(String, usize, usize)> {
        let open = self.open.as_ref()?;
        let file = open
            .player
            .chosen
            .and_then(|c| open.player.choices.get(c))?
            .file
            .clone();
        let curves = open.curves.as_ref()?;
        Some((file, curves.keys?, curves.row?))
    }

    /// Writes the key row chosen in the Animation curves tab into the animation's own file:
    /// `value` in the file's units and `frame`, either left out to keep it. Then reads the file
    /// again, the tab as it was.
    pub fn write_key(&mut self, value: Option<f32>, frame: Option<f32>, threads: bool) {
        let Some((file, track, row)) = self.chosen_key() else {
            return;
        };
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(curves) = open.curves.as_ref() else {
            return;
        };
        let origin = match curves.tracks.get(track).map(|(_, t)| &t.curve) {
            Some(citrustool_model::inspect::TrackCurve::Keys(c)) => c.origin,
            _ => None,
        };
        let Some(origin) = origin else {
            open.status = Some(Status::Error(
                "This track's keys are not written.".to_string(),
            ));
            return;
        };
        let view = CurveView {
            shown: curves.shown.clone(),
            keys: curves.keys,
            row: curves.row,
        };
        let models = &self.models;
        let done = models.read(&file).and_then(|bytes| {
            let done = bch_write::anim::set_keys(
                &bytes,
                &[bch_write::anim::KeyChange {
                    origin,
                    key: row,
                    value,
                    frame,
                }],
            )?;
            models.save(&file, &done.bytes)?;
            Ok(done.notes)
        });
        match done {
            Ok(notes) => {
                open.status = Some(Status::Info(format!(
                    "Saved to {file}: {}; Restore original puts it back",
                    notes.join("; ")
                )));
            }
            Err(e) => {
                open.status = Some(Status::Error(format!("Cannot write the key: {e}")));
                return;
            }
        }
        open.curve_view = Some(view);
        self.wrote = true;
        self.again(threads);
    }

    /// Puts the file of the animation playing back as it was before the first change, then
    /// reads the file again.
    pub fn restore_animation_file(&mut self, threads: bool) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(file) = open
            .player
            .chosen
            .and_then(|c| open.player.choices.get(c))
            .map(|c| c.file.clone())
        else {
            return;
        };
        if let Some(c) = open.curves.as_ref() {
            open.curve_view = Some(CurveView {
                shown: c.shown.clone(),
                keys: c.keys,
                row: c.row,
            });
        }
        self.wrote = true;
        let models = &self.models;
        let said =
            citrustool::front::restore_said_by(&self.project, &file, "CitrusTool-Model", || {
                models.restore(&file)
            });
        open.status = Some(match said {
            Ok(line) => Status::Info(line.trim().to_string()),
            Err(e) => Status::Error(format!("Cannot put it back: {e}")),
        });
        self.again(threads);
    }

    /// Lights the model with this set of the list, `None` for the viewer's own light.
    pub fn choose_lights(&mut self, choice: Option<usize>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        // each set starts from the viewer's own: what it does not say must not linger from the last
        let own = open.file_light.take().map(|(_, own)| own);
        if let Some(own) = &own {
            let s = &mut open.settings;
            s.light_yaw = own.light_yaw;
            s.light_pitch = own.light_pitch;
            s.light_color = own.light_color;
            s.light_strength = own.light_strength;
            s.ambient = own.ambient;
            s.highlight = own.highlight;
            s.headlight = own.headlight;
            s.hemisphere = None;
        }
        if let Some(set) = choice.and_then(|c| open.light_sets.get(c).cloned()) {
            let own = own.unwrap_or_else(|| open.settings.clone());
            light::apply(&set.lights, &mut open.settings);
            open.file_light = Some((set.file, own));
        }
    }

    /// Looks through this camera of the list, with its field of view.
    pub fn choose_camera(&mut self, choice: Option<usize>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        match choice.and_then(|c| open.cameras.get(c).map(|found| (c, found))) {
            Some((c, found)) => {
                open.file_camera = Some(c);
                open.camera = found.camera;
                let own = open.settings.projection;
                open.own_projection.get_or_insert(own);
                open.settings.projection =
                    Projection::Perspective(found.fov.to_degrees().clamp(5.0, 120.0));
            }
            None => {
                open.file_camera = None;
                if let Some(own) = open.own_projection.take() {
                    open.settings.projection = own;
                }
            }
        }
    }

    /// Chooses what plays, `None` for the bind pose. It starts at its first frame, paused.
    pub fn choose_animation(&mut self, choice: Option<usize>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.player.walk = None;
        open.player.frame = 0.0;
        open.player.running = false;
        open.player.chosen = None;
        open.player.animations = Arc::default();
        open.player.frames = 0.0;
        let Some(info) = choice.and_then(|c| open.player.choices.get(c).cloned()) else {
            return;
        };
        let list = match self.models.animations(&info.file, &info.name) {
            Ok(list) => list,
            Err(e) => {
                open.status = Some(Status::Error(format!("Cannot read {}: {e}", info.name)));
                return;
            }
        };
        // textures it switches to that the model itself never named
        let playing: Vec<&Animation> = list.iter().collect();
        let more: Vec<String> = pose::texture_names(&playing)
            .into_iter()
            .filter(|n| !open.textures.map.contains_key(n))
            .collect();
        if !more.is_empty() {
            let index = self.index.lock().ok().and_then(|i| i.clone());
            let refs: Vec<&Model> = open.models.iter().map(Arc::as_ref).collect();
            if let Ok(found) = self
                .models
                .textures_and(&open.path, &refs, &more, index.as_deref())
            {
                open.textures = Arc::new(found);
            }
        }
        open.player.chosen = choice;
        open.player.frames = info.frames.max(1.0);
        open.player.looping = info.looping;
        open.player.animations = Arc::new(list);
    }

    /// Takes the outcome of an animated picture that has been written.
    pub fn finish_saving(&mut self) {
        let Some(slot) = &self.saving else { return };
        let Some(status) = slot.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        self.saving = None;
        if let Some(open) = self.open.as_mut() {
            open.status = Some(status);
        }
    }

    #[cfg(test)]
    pub fn set_saving_for_test(&mut self) {
        self.saving = Some(Arc::default());
    }

    /// Whether an animated picture is being written.
    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Writes the animation, or a turn of the turntable, as an animated PNG, on a thread with
    /// `threads`. Nothing to move, nothing written.
    pub fn save_animation(&mut self, target: &Path, size: (usize, usize), threads: bool) {
        self.save_moving(target, size, threads, false);
    }

    /// The animation chosen as an animated PNG at the view's size.
    pub fn save_video(&mut self, target: &Path, threads: bool) {
        let Some(size) = self.open.as_ref().map(|o| o.view_size) else {
            return;
        };
        self.save_animation(target, size, threads);
    }

    /// The same as a folder of PNG files, one a frame.
    pub fn save_frames(&mut self, folder: &Path, size: (usize, usize), threads: bool) {
        self.save_moving(folder, size, threads, true);
    }

    fn save_moving(&mut self, target: &Path, size: (usize, usize), threads: bool, as_files: bool) {
        // its outcome would have nowhere to go
        if self.saving.is_some() {
            return;
        }
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if let Err(why) = self.models.check_outside(target) {
            open.status = Some(Status::Error(format!("Cannot save it: {why}")));
            return;
        }
        let Some(model) = open.models.get(open.selected).cloned() else {
            return;
        };
        let animations = open.player.animations.clone();
        let textures = open.textures.clone();
        let (camera, settings) = (open.camera, open.still_settings());
        let turn = open.turntable.filter(|s| s.abs() > 1e-3);
        let count = if animations.is_empty() {
            match turn {
                Some(speed) => turn_frames(speed),
                None => {
                    open.status = Some(Status::Error(
                        "Choose an animation or start the turntable first.".to_string(),
                    ));
                    return;
                }
            }
        } else {
            match citrustool_model::image::picture_frames(open.player.frames) {
                Ok(count) => count,
                Err(why) => {
                    open.status = Some(Status::Error(format!("Cannot save it: {why}")));
                    return;
                }
            }
        };
        let target = target.to_path_buf();
        let slot = Arc::new(Mutex::new(None));
        self.saving = Some(slot.clone());
        let work = move || {
            let write = || {
                let playing: Vec<&Animation> = animations.iter().collect();
                let picture = |f: usize| {
                    let posed = pose::apply(&model, &playing, f as f32);
                    let mut camera = camera;
                    if playing.is_empty() {
                        let way = turn.unwrap_or(0.0).signum();
                        camera.yaw += way * std::f32::consts::TAU * f as f32 / count as f32;
                    }
                    render(&posed, &textures, &camera, &settings, size.0, size.1)
                };
                let options = WriteOptions {
                    force: true,
                    private: false,
                };
                if as_files {
                    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
                    for f in 0..count {
                        let png = picture(f).png().map_err(|e| e.to_string())?;
                        let file = target.join(format!("frame_{f:04}.png"));
                        write_file_atomic(&file, &[], options, |w| {
                            std::io::Write::write_all(w, &png)
                        })
                        .map_err(|e| e.to_string())?;
                    }
                    return Ok(());
                }
                let png = encode_apng(size, count, FRAMES_PER_SECOND as u16, picture)
                    .map_err(|e| e.to_string())?;
                write_file_atomic(&target, &[], options, |w| {
                    std::io::Write::write_all(w, &png)
                })
                .map_err(|e| e.to_string())
            };
            // a panic must not leave the window waiting for an outcome for good
            let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write))
                .unwrap_or_else(|_| Err("drawing it failed".to_string()));
            let status = match written {
                Ok(()) => Status::Info(format!("Wrote {count} frames to {}", target.display())),
                Err(why) => Status::Error(format!("Cannot write the picture: {why}")),
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some(status);
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
            self.finish_saving();
        }
    }

    /// Asks for the picture of the camera and settings as they are, unless it is on its way.
    /// While dragging, one sample per pixel keeps it quick. `ground` is the colour of the
    /// Dark background.
    pub fn ask_picture(
        &mut self,
        size: (usize, usize),
        ground: eframe::egui::Color32,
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
        settings.focus = open.view_focus(self.expert);
        open.ground = ground;
        settings.background = open.background();
        if moving {
            settings.antialias = 1;
        }
        let key = (
            open.camera,
            settings.clone(),
            size,
            open.selected,
            open.player.chosen,
            open.player.frame.to_bits(),
        );
        if open.asked.as_ref() == Some(&key) {
            return;
        }
        open.asked = Some(key);
        self.painter.ask(
            Job {
                model: open.player.posed(&model),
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
        let wanted: Vec<AnimationInfo> = match open.animation_export {
            AnimationExport::All => open.player.choices.clone(),
            AnimationExport::Chosen => open
                .player
                .chosen
                .and_then(|c| open.player.choices.get(c).cloned())
                .into_iter()
                .collect(),
            AnimationExport::None | AnimationExport::Held => Vec::new(),
        };
        let clips: Result<Vec<Clip>, ModelError> = self
            .models
            .check_outside(&folder)
            .and_then(|()| self.models.clips(&wanted));
        let result = clips.and_then(|clips| {
            if open.animation_export == AnimationExport::Held {
                let held = open.player.posed(&model);
                export(&held, &open.textures, &open.options, &hidden, &folder)
            } else {
                export_with(
                    &model,
                    &open.textures,
                    &open.options,
                    &hidden,
                    &folder,
                    &clips,
                )
            }
        });
        open.status = Some(match result {
            Ok(report) => Status::Info(export_summary(&report, &folder).trim().to_string()),
            Err(e) => Status::Error(format!("Cannot export: {e}")),
        });
    }

    /// Exports the model shown for Blender with the chosen animation moving, into the export
    /// folder; what the expert's Export tab is set to stays as it is.
    pub fn save_for_blender(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let kept = (open.target, open.options.clone(), open.animation_export);
        open.target = Some(Target::Blender);
        open.options = Target::Blender.options();
        open.animation_export = AnimationExport::Chosen;
        self.export_model();
        if let Some(open) = self.open.as_mut() {
            (open.target, open.options, open.animation_export) = kept;
        }
    }

    /// Writes a picture as PNG, at twice the view's size.
    pub fn save_picture(&mut self, target: &Path, size: (usize, usize)) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(model) = open.models.get(open.selected) else {
            return;
        };
        if let Err(why) = self.models.check_outside(target) {
            open.status = Some(Status::Error(format!("Cannot save the picture: {why}")));
            return;
        }
        let image = render(
            &open.player.posed(model),
            &open.textures,
            &open.camera,
            &open.still_settings(),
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
    /// Keeps how the viewer looks for the next run, when it has changed.
    pub fn remember_model_view(&mut self) {
        let project = self.text_project();
        let open = self
            .model_panes
            .iter()
            .find(|p| Some(&p.project) == project.as_ref())
            .and_then(|p| p.open.as_ref());
        let Some(open) = open else {
            return;
        };
        let view = ModelView {
            shading: open.settings.shading.word().to_string(),
            grid: open.settings.grid,
            antialias: open.settings.antialias,
            game_lighting: open.settings.game_lighting,
            target: open.target.unwrap_or(Target::Blender).key().to_string(),
        };
        if self.settings.model_view.as_ref() != Some(&view) {
            self.settings.model_view = Some(view);
            self.save_settings();
        }
    }

    /// The model pane of the project in view.
    /// A shader with changes not saved, if any.
    pub fn unsaved_shader(&self) -> Option<String> {
        self.shader
            .as_ref()
            .filter(|s| s.unsaved())
            .map(|s| s.path.clone())
            .or_else(|| self.shader_drafts.keys().next().map(|k| k.1.clone()))
    }

    pub fn model_pane(&mut self) -> Option<&mut ModelPane> {
        let project = self.text_project()?;
        if !self.model_panes.iter().any(|t| t.project == project) {
            let mut pane = ModelPane::open(&project).ok()?;
            pane.view = self.settings.model_view.clone();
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_file_that_cannot_be_read_does_not_load() {
        use citrustool_model::testing::{cgfx_model, project};
        let path = "0000/romfs/Model/thing.bcres";
        let dir = project(&std::collections::BTreeMap::from([(path, cgfx_model())]));
        let models = ModelProject::open(dir.path()).unwrap();
        // the file is now a folder: reading it fails, and so does the load
        let full = dir.path().join(path);
        std::fs::remove_file(&full).unwrap();
        std::fs::create_dir(&full).unwrap();
        let loaded = load(&models, &Mutex::default(), &Mutex::default(), path);
        assert!(loaded.is_err(), "no sections of a file that was not read");
    }

    #[test]
    fn a_collision_file_is_viewed_and_not_changed() {
        use citrustool_model::testing::{kcl_bytes, project};
        let path = "0000/romfs/Boo.kcl";
        let ground = kcl_bytes(true);
        let dir = project(&std::collections::BTreeMap::from([(path, ground.clone())]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.models[0].meshes.len(), 3);
        assert!(!open.bch && open.materials_unread && open.shaders == 0);
        assert_eq!(open.sections[3].name, "Triangles");
        assert_eq!(open.section_holds[3], "4");
        let why = |pane: &ModelPane| match &pane.open.as_ref().unwrap().status {
            Some(Status::Error(why)) => why.clone(),
            _ => String::new(),
        };
        pane.save_edits(false);
        assert_eq!(why(&pane), citrustool_model::kcl::ONLY_READ);
        pane.open.as_mut().unwrap().status = None;
        pane.start_import(&dir.path().join("any.glb"));
        assert_eq!(why(&pane), citrustool_model::kcl::ONLY_READ);
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), ground);
    }

    #[test]
    fn a_model_of_the_later_pokemon_games_is_viewed_and_not_changed() {
        use citrustool_model::testing::{gf_model, project};
        let path = "0000/romfs/a.bin";
        let dir = project(&std::collections::BTreeMap::from([(
            path,
            gf_model("Fs", "skin"),
        )]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.models[0].meshes.len(), 1);
        assert!(!open.bch && open.materials_unread && open.shaders == 0);
        let names: Vec<&str> = open.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["gfmodel", "material Skin", "mesh Body"]);
        assert!(open.section_holds.iter().all(String::is_empty));
        pane.save_edits(false);
        let status = &pane.open.as_ref().unwrap().status;
        let only = citrustool_model::gfmodel::ONLY_READ;
        assert!(matches!(status, Some(Status::Error(why)) if why == only));
    }

    #[test]
    fn a_bch_takes_edits_and_an_import() {
        use citrustool_model::export::{Format, Options, files};
        use citrustool_model::testing::project;
        let path = "0000/romfs/Model/thing.bch";
        let bch = citrustool_h3d::testing::bch_model();
        let dir = project(&std::collections::BTreeMap::from([(path, bch.clone())]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        let open = pane.open.as_mut().unwrap();
        assert_eq!(open.models[0].name, "thing");
        assert!(open.bch && !open.materials_unread);
        // no DVLB scan over a BCH's bytes
        assert_eq!(open.shaders, 0);
        open.edits.shown.push(("arm".into(), false));
        pane.save_edits(false);
        let open = pane.open.as_ref().unwrap();
        assert!(
            matches!(&open.status, Some(Status::Info(s)) if s.starts_with("Saved to")),
            "{:?}",
            open.status
        );
        assert!(!open.models[0].meshes[0].visible, "read back from the file");
        let saved = std::fs::read(dir.path().join(path)).unwrap();
        assert_ne!(saved, bch);
        // the arm exported, then brought back at half its size: shown first as it will read
        let options = Options {
            format: Format::Glb,
            textures: false,
            hidden_meshes: true,
            scale: 2.0,
            ..Options::default()
        };
        let (out, _) = files(&open.models[0], &open.textures, &options, &[]).unwrap();
        let glb = dir.path().join("x.glb");
        std::fs::write(&glb, &out[0].bytes).unwrap();
        pane.open.as_mut().unwrap().import_options.scale = Some(4.0);
        pane.start_import(&glb);
        let open = pane.open.as_ref().unwrap();
        let pending = open.pending.as_ref().expect("an import waits");
        assert!(pending.summary.contains("arm"), "{}", pending.summary);
        assert!(!pending.report.refused.is_empty(), "the strip is refused");
        let arm = &open.models[0].meshes[0];
        let before = citrustool_model::bch::read(&saved).unwrap().models[0].meshes[0].clone();
        assert!(
            (arm.positions[1][0] - before.positions[1][0] / 2.0).abs() < 1e-3,
            "the view shows the import: {:?}",
            arm.positions
        );
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), saved);
        pane.open
            .as_mut()
            .unwrap()
            .pending
            .as_mut()
            .unwrap()
            .without_refused = true;
        let bytes = pane
            .open
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .bytes
            .clone();
        pane.save_import(false);
        assert!(pane.open.as_ref().unwrap().pending.is_none());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), bytes);
        pane.restore_original(false);
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), bch);
    }

    #[test]
    fn a_bch_change_shows_what_the_save_will_hold() {
        use citrustool_h3d::testing::{model_scene, scene};
        use citrustool_model::patch::{ColorEdit, ColorSlot};
        use citrustool_model::testing::project;
        let mut s = model_scene();
        s.models[0].materials[0].selector = 0; // every stage on constant 0
        let mut bch = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        // stage 1's constant word no longer holds constant 0
        let stale = {
            let parsed = citrustool_h3d::Bch::parse(&bch).unwrap();
            let m = citrustool_h3d::models(&parsed).unwrap().remove(0).unwrap();
            let p = m.materials[0].params.clone().unwrap();
            let list = parsed.span(citrustool_h3d::Section::Commands).offset + p.list.0;
            citrustool_h3d::command_words(&bch, list as usize, p.list.1 as usize, 0x0CB).unwrap()[0]
                .at
        };
        bch[stale..stale + 4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let path = "0000/romfs/Model/thing.bch";
        let dir = project(&std::collections::BTreeMap::from([(path, bch)]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        pane.change(|e| {
            e.colors.push(ColorEdit {
                material: "skin".into(),
                slot: ColorSlot::Constant(0),
                rgba: [0.0, 0.0, 1.0, 1.0],
            })
        });
        let shown = pane.open.as_ref().unwrap().models[0].clone();
        let old = 0x1234_5678u32.to_le_bytes().map(|v| f32::from(v) / 255.0);
        assert_eq!(
            shown.materials[0].stages[1].constant, old,
            "left, as the save leaves it"
        );
        assert_eq!(shown.materials[0].stages[0].constant, [0.0, 0.0, 1.0, 1.0]);
        pane.save_edits(false);
        let saved = pane.open.as_ref().unwrap().models[0].clone();
        assert_eq!(*shown, *saved);
    }

    fn diffuse(rgba: [f32; 4]) -> citrustool_model::patch::ColorEdit {
        citrustool_model::patch::ColorEdit {
            material: "skin".into(),
            slot: citrustool_model::patch::ColorSlot::Diffuse,
            rgba,
        }
    }

    #[test]
    fn a_bch_preview_works_from_the_bytes_read_once() {
        use citrustool_model::testing::project;
        let path = "0000/romfs/Model/thing.bch";
        let bch = citrustool_h3d::testing::bch_model();
        let dir = project(&std::collections::BTreeMap::from([(path, bch.clone())]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        assert_eq!(pane.open.as_ref().unwrap().plain.as_deref(), Some(&bch));
        // the file changes behind the pane: the preview keeps to the bytes it read
        let other = citrustool_model::bch_write::edit(
            &bch,
            "thing",
            &Edits {
                colors: vec![citrustool_model::patch::ColorEdit {
                    slot: citrustool_model::patch::ColorSlot::Ambient,
                    ..diffuse([0.0, 0.0, 0.0, 1.0])
                }],
                ..Edits::default()
            },
        )
        .unwrap();
        std::fs::write(dir.path().join(path), &other).unwrap();
        let ambient = pane.open.as_ref().unwrap().models[0].materials[0].ambient;
        pane.change(|e| e.colors.push(diffuse([1.0, 0.0, 0.0, 1.0])));
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.models[0].materials[0].diffuse, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            open.models[0].materials[0].ambient, ambient,
            "not read again"
        );
        // a reload reads the file again
        pane.discard_edits(false);
        assert_eq!(pane.open.as_ref().unwrap().plain.as_deref(), Some(&other));
    }

    #[test]
    fn a_refused_bch_preview_keeps_the_model_and_the_edits() {
        use citrustool_model::patch::MapEdit;
        use citrustool_model::testing::project;
        let path = "0000/romfs/Model/thing.bch";
        let bch = citrustool_h3d::testing::bch_model();
        let dir = project(&std::collections::BTreeMap::from([(path, bch)]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        pane.change(|e| e.colors.push(diffuse([1.0, 0.0, 0.0, 1.0])));
        let before = pane.open.as_ref().unwrap().models[0].clone();
        let edits = pane.open.as_ref().unwrap().edits.clone();
        pane.change(|e| {
            e.maps.push(MapEdit {
                material: "skin".into(),
                unit: 0,
                scale: [2.0, 2.0],
                rotation: 0.0,
                translation: [0.0, 0.0],
            })
        });
        let open = pane.open.as_ref().unwrap();
        assert!(
            matches!(&open.status, Some(Status::Error(e)) if e.contains("its coordinate is not used")),
            "{:?}",
            open.status
        );
        assert_eq!(*open.models[0], *before, "the view as it was");
        assert_eq!(open.edits, edits, "the refused change is let go");
    }

    #[test]
    fn meshes_without_a_bit_read_are_known() {
        use citrustool_model::testing::project;
        let path = "0000/romfs/Model/thing.bch";
        let dir = project(&std::collections::BTreeMap::from([(path, no_bits())]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.without_bit, [("thing".to_string(), vec![0, 1])]);
    }

    /// The model fixture as 0x22 with a bit set of 0 bits: both meshes on bit 0, which no bit
    /// read names.
    pub(crate) fn no_bits() -> Vec<u8> {
        let mut b = citrustool_h3d::testing::bch_model();
        let bch = citrustool_h3d::Bch::parse(&b).unwrap();
        let main = bch.span(citrustool_h3d::Section::Main).offset as usize;
        let item = main + bch.entries(citrustool_h3d::Slot::Models).unwrap()[0].offset as usize;
        let meshes =
            main + u32::from_le_bytes(b[item + 64..item + 68].try_into().unwrap()) as usize;
        b[item + 128..item + 132].copy_from_slice(&0u32.to_le_bytes());
        b[meshes + 4..meshes + 6].copy_from_slice(&0u16.to_le_bytes());
        b
    }

    #[test]
    fn visibility_of_a_bch_other_than_0x22_is_not_read_yet() {
        use citrustool_h3d::testing::{model_scene, scene};
        use citrustool_model::testing::project;
        let path = "0000/romfs/Model/thing.bch";
        let bch = scene(0x21, 15, &[("tex", 8, 8, 0, 1)], &model_scene());
        let dir = project(&std::collections::BTreeMap::from([(path, bch.clone())]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        let open = pane.open.as_mut().unwrap();
        assert!(open.visibility_unread && !open.materials_unread);
        open.edits.shown.push(("arm".into(), false));
        pane.save_edits(false);
        let status = pane.open.as_ref().unwrap().status.clone();
        assert!(matches!(status, Some(Status::Error(e)) if e == NO_VISIBILITY));
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), bch);
    }

    #[test]
    fn a_0x04_bch_is_shown_but_its_materials_not_changed() {
        use citrustool_h3d::testing::{model_scene, scene};
        use citrustool_model::testing::project;
        let path = "0000/romfs/Model/old.bch";
        let bch = scene(0x04, 15, &[("tex", 8, 8, 0, 1)], &model_scene());
        let dir = project(&std::collections::BTreeMap::from([(path, bch.clone())]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(path, false);
        let open = pane.open.as_mut().unwrap();
        assert!(open.bch && open.materials_unread);
        open.edits.shown.push(("arm".into(), false));
        pane.save_edits(false);
        let status = pane.open.as_ref().unwrap().status.clone();
        assert!(matches!(status, Some(Status::Error(e)) if e == NO_MATERIALS));
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), bch);
    }

    #[test]
    fn the_dark_ground_carries_over_to_the_next_file() {
        use citrustool_model::testing::{cgfx_model, project};
        let [a, b] = ["a", "b"].map(|n| format!("0000/romfs/Model/{n}.bcres"));
        let dir = project(&std::collections::BTreeMap::from([
            (a.as_str(), cgfx_model()),
            (b.as_str(), cgfx_model()),
        ]));
        let mut pane = ModelPane::open(dir.path()).unwrap();
        pane.choose(&a, false);
        let own = crate::scheme::tone(crate::scheme::SEEDS[6].1, crate::scheme::Pal::Neutral, 6);
        pane.open.as_mut().unwrap().ground = own;
        pane.choose(&b, false);
        // a picture saved before the next draw has the view's ground
        assert_eq!(pane.open.as_ref().unwrap().ground, own);
    }

    #[test]
    fn a_panic_in_guarded_work_comes_back_as_an_error() {
        assert_eq!(guarded(|| 1), Ok(1));
        let quiet = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let failed: Result<u8, String> = guarded(|| panic!("no"));
        std::panic::set_hook(quiet);
        assert!(failed.is_err());
    }

    #[test]
    fn the_painter_keeps_going_after_failing() {
        let painter = Painter::default();
        if let Ok(mut s) = painter.shared.lock() {
            s.failed = true;
        }
        assert!(painter.take_failed());
        assert!(!painter.take_failed());
    }
}
