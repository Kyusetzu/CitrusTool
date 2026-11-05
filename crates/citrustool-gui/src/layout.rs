//! The GUI's state for layouts, part of CitrusTool-Texture: the open archive, the drawn picture,
//! the animation playing and the changes not saved yet.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Instant, SystemTime};

use citrus_core::output::{WriteOptions, lies_inside, write_file_atomic};
use citrustool_texture::apng::{encode_apng, encode_png};
use citrustool_texture::layout::{self, Layout};
use citrustool_texture::layout_anim::{LayoutAnim, Tag};
use citrustool_texture::layout_draw::{Assets, Drawing, draw, pane_corners};
use citrustool_texture::layout_patch::{self, LayoutEdit, MaterialEdit, PaneEdit};
use citrustool_texture::layout_project::AnimEntry;
use citrustool_texture::project::TextureProject;
use eframe::egui;

use crate::state::{GuiState, Status};

/// Panes kept open at once (each holds its archive's images).
const PANES: usize = 2;
/// Layouts run at the console's frame rate.
pub const FRAMES_PER_SECOND: f32 = 60.0;

/// The expert window's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    View,
    Tree,
    Edit,
    Info,
}

/// What shows behind the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Background {
    #[default]
    Checkers,
    Black,
    White,
}

/// A picture drawn in the background, with each pane's corners on it.
type Drawn = (Drawing, Vec<[[f32; 2]; 4]>);

/// A running "Save animation".
pub struct SaveJob {
    pub done: Arc<AtomicUsize>,
    pub total: usize,
    pub cancel: Arc<AtomicBool>,
    pub result: Receiver<Result<String, String>>,
}

/// The archive the pane shows.
pub struct OpenLayout {
    pub path: String,
    pub stamp: Option<SystemTime>,
    pub changed: bool,
    pub layouts: Vec<String>,
    pub chosen: usize,
    pub assets: Arc<Assets>,
    /// The chosen layout as on disk.
    pub bytes: Vec<u8>,
    pub pane_edits: Vec<PaneEdit>,
    pub material_edits: Vec<MaterialEdit>,
    /// The chosen layout with the edits.
    pub base: Layout,
    pub anims: Vec<AnimEntry>,
    pub anim: Option<(usize, Arc<LayoutAnim>)>,
    pub filter: String,
    pub frame: f32,
    pub playing: bool,
    pub looped: bool,
    last_tick: Option<Instant>,
    /// What shows now, and each pane's corners on it.
    pub drawing: Option<Arc<Drawing>>,
    pub corners: Vec<[[f32; 2]; 4]>,
    pub picture: Option<egui::TextureHandle>,
    picture_stale: bool,
    dirty: bool,
    worker: Option<Receiver<Drawn>>,
    /// The chosen pane.
    pub pane: Option<usize>,
    pub tab: Tab,
    pub outlines: bool,
    pub bounding: bool,
    pub background: Background,
    pub zoom: f32,
    /// The Files pane shows the archive's images instead.
    pub show_images: bool,
    /// An image to go to in the Images tab.
    pub go_to_image: Option<String>,
    pub status: Option<Status>,
    pub saving: Option<SaveJob>,
}

/// One project's layouts.
pub struct LayoutPane {
    pub project: PathBuf,
    pub textures: TextureProject,
    pub open: Option<OpenLayout>,
    /// A file that could not be read, and why (read again only when chosen again).
    pub load_error: Option<(String, String)>,
    /// The expert window is open, showing the open file.
    pub expert: bool,
}

impl OpenLayout {
    fn all_edits(&self) -> Vec<LayoutEdit> {
        self.pane_edits
            .iter()
            .cloned()
            .map(LayoutEdit::Pane)
            .chain(
                self.material_edits
                    .iter()
                    .cloned()
                    .map(LayoutEdit::Material),
            )
            .collect()
    }

    /// Whether there are changes not saved.
    pub fn unsaved(&self) -> bool {
        !self.pane_edits.is_empty() || !self.material_edits.is_empty()
    }

    fn rebuild(&mut self) {
        let result = layout_patch::apply(&self.bytes, &self.all_edits())
            .and_then(|bytes| layout::read(&bytes));
        match result {
            Ok(base) => self.base = base,
            Err(err) => self.status = Some(Status::Error(format!("Not applied: {err}"))),
        }
        self.dirty = true;
    }

    /// The chosen pane's edit, made when first needed; a value set goes on `change`.
    pub fn edit_pane(&mut self, name: &str, change: impl FnOnce(&mut PaneEdit)) {
        let at = match self.pane_edits.iter().position(|e| e.pane == name) {
            Some(at) => at,
            None => {
                self.pane_edits.push(PaneEdit {
                    pane: name.to_string(),
                    ..PaneEdit::default()
                });
                self.pane_edits.len() - 1
            }
        };
        change(&mut self.pane_edits[at]);
        self.rebuild();
    }

    /// A material's colour: 0 black, 1 white, 2 to 6 the other constants.
    pub fn edit_material(&mut self, name: &str, slot: usize, color: [u8; 4]) {
        self.material_edits
            .retain(|e| !(e.material == name && e.slot == slot));
        self.material_edits.push(MaterialEdit {
            material: name.to_string(),
            slot,
            color,
        });
        self.rebuild();
    }

    /// Drops what is not saved.
    pub fn discard(&mut self) {
        self.pane_edits.clear();
        self.material_edits.clear();
        self.status = None;
        self.rebuild();
    }

    /// Plays nothing, or the animation at `index` from its start.
    pub fn choose_anim(&mut self, textures: &TextureProject, index: Option<usize>) {
        self.anim = None;
        self.frame = 0.0;
        self.playing = false;
        self.last_tick = None;
        self.dirty = true;
        let Some(index) = index else { return };
        let Some(entry) = self.anims.get(index) else {
            return;
        };
        match textures.layout_anim(&self.path, &entry.member) {
            Ok(anim) => {
                self.looped = anim.looped;
                self.anim = Some((index, Arc::new(anim)));
            }
            Err(err) => {
                self.status = Some(Status::Error(format!(
                    "This animation cannot be read: {err}"
                )));
            }
        }
    }

    /// The frames of the animation playing.
    pub fn frames(&self) -> f32 {
        self.anim
            .as_ref()
            .map_or(0.0, |(_, a)| f32::from(a.frames.max(1)))
    }

    pub fn set_frame(&mut self, frame: f32) {
        self.frame = frame.clamp(0.0, self.frames());
        self.dirty = true;
    }

    pub fn play(&mut self, on: bool) {
        self.playing = on && self.anim.is_some();
        self.last_tick = None;
        if self.playing && self.frame >= self.frames() {
            self.frame = 0.0;
        }
    }

    /// Whether the chosen animation drives what the Edit tab shows for `pane`.
    pub fn driven(&self, pane: &str) -> bool {
        self.anim.as_ref().is_some_and(|(_, a)| {
            a.contents.iter().any(|c| {
                !c.is_material
                    && c.name == pane
                    && c.tags
                        .iter()
                        .any(|(t, _)| matches!(t, Tag::Pane | Tag::Visible | Tag::VertexColor))
            })
        })
    }

    fn posed(&self) -> Layout {
        let mut posed = self.base.clone();
        if let Some((_, a)) = &self.anim {
            a.apply(&mut posed, self.frame);
        }
        posed
    }

    /// Moves playing on and brings the picture up to date: while playing in the background, so
    /// the window keeps answering; otherwise at once.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.playing {
            let now = Instant::now();
            if let Some(last) = self.last_tick {
                self.frame += now.duration_since(last).as_secs_f32() * FRAMES_PER_SECOND;
                let end = self.frames();
                if self.frame >= end {
                    if self.looped {
                        self.frame %= end;
                    } else {
                        self.frame = end;
                        self.playing = false;
                    }
                }
                self.dirty = true;
            }
            self.last_tick = Some(now);
            ctx.request_repaint();
        }
        if let Some(worker) = &self.worker {
            match worker.try_recv() {
                Ok((drawing, corners)) => {
                    self.drawing = Some(Arc::new(drawing));
                    self.corners = corners;
                    self.picture_stale = true;
                    self.worker = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.worker = None,
            }
        }
        if self.dirty && self.worker.is_none() {
            let posed = self.posed();
            self.dirty = false;
            if self.playing {
                let assets = self.assets.clone();
                let (send, receive) = channel();
                self.worker = Some(receive);
                let waker = ctx.clone();
                std::thread::spawn(move || {
                    let drawing = draw(&posed, &assets);
                    let _ = send.send((drawing, pane_corners(&posed)));
                    waker.request_repaint();
                });
            } else {
                self.drawing = Some(Arc::new(draw(&posed, &self.assets)));
                self.corners = pane_corners(&posed);
                self.picture_stale = true;
            }
        }
    }

    /// The picture's GPU texture, made when it changed.
    pub fn texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.picture_stale || self.picture.is_none() {
            let drawing = self.drawing.as_ref()?;
            let image = crate::texture::view(&drawing.image, crate::texture::Channel::Rgba);
            match &mut self.picture {
                Some(handle) => handle.set(image, egui::TextureOptions::NEAREST),
                None => {
                    self.picture = Some(ctx.load_texture(
                        format!("layout-{}", self.path),
                        image,
                        egui::TextureOptions::NEAREST,
                    ));
                }
            }
            self.picture_stale = false;
        }
        self.picture.clone()
    }

    /// Takes a finished "Save animation", if any.
    pub fn poll_saving(&mut self) {
        let finished = self.saving.as_ref().and_then(|s| s.result.try_recv().ok());
        if let Some(result) = finished {
            self.saving = None;
            self.status = Some(match result {
                Ok(line) => Status::Info(line),
                Err(line) => Status::Error(line),
            });
        }
    }
}

fn stamp_of(project: &Path, path: &str) -> Option<SystemTime> {
    std::fs::metadata(project.join(path))
        .and_then(|m| m.modified())
        .ok()
}

impl LayoutPane {
    pub fn open(project: &Path) -> Result<LayoutPane, String> {
        Ok(LayoutPane {
            project: project.to_path_buf(),
            textures: TextureProject::open(project).map_err(|e| e.to_string())?,
            open: None,
            load_error: None,
            expert: false,
        })
    }

    /// Shows the archive at `path`, reading it once, and again when it changed on disk.
    pub fn choose(&mut self, path: &str) {
        let stamp = stamp_of(&self.project, path);
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.path == path && o.stamp == stamp)
            || self.load_error.as_ref().is_some_and(|(p, _)| p == path)
        {
            return;
        }
        let kept = self.open.take().filter(|o| o.path == path);
        match self.read(path, stamp, kept) {
            Ok(open) => {
                self.load_error = None;
                self.open = Some(open);
            }
            Err(err) => {
                self.open = None;
                self.load_error = Some((path.to_string(), err));
            }
        }
    }

    /// Reads the file again, whatever its time says (new images show on the layout).
    pub fn read_again(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        if let Some(open) = self.open.as_mut() {
            open.stamp = None;
        }
        self.choose(&path);
    }

    fn read(
        &self,
        path: &str,
        stamp: Option<SystemTime>,
        kept: Option<OpenLayout>,
    ) -> Result<OpenLayout, String> {
        let text = |e: citrustool_texture::TextureError| e.to_string();
        let layouts = self.textures.layouts(path).map_err(text)?;
        if layouts.is_empty() {
            return Err("it holds no layout".to_string());
        }
        let assets = Arc::new(self.textures.layout_assets(path).map_err(text)?);
        let inner = &layouts[0];
        let bytes = self.textures.layout_bytes(path, inner).map_err(text)?;
        let base = layout::read(&bytes).map_err(text)?;
        let anims = self.textures.layout_anims(path, inner).map_err(text)?;
        let mut open = OpenLayout {
            path: path.to_string(),
            stamp,
            changed: self.textures.changed(path),
            layouts,
            chosen: 0,
            assets,
            bytes,
            pane_edits: Vec::new(),
            material_edits: Vec::new(),
            base,
            anims,
            anim: None,
            filter: String::new(),
            frame: 0.0,
            playing: false,
            looped: false,
            last_tick: None,
            drawing: None,
            corners: Vec::new(),
            picture: None,
            picture_stale: true,
            dirty: true,
            worker: None,
            pane: None,
            tab: Tab::View,
            outlines: false,
            bounding: false,
            background: Background::Checkers,
            zoom: 2.0,
            show_images: false,
            go_to_image: None,
            status: None,
            saving: None,
        };
        // the same file read again keeps what the user chose
        if let Some(old) = kept {
            (
                open.tab,
                open.outlines,
                open.bounding,
                open.background,
                open.zoom,
            ) = (
                old.tab,
                old.outlines,
                old.bounding,
                old.background,
                old.zoom,
            );
            open.show_images = old.show_images;
            open.status = old.status;
            open.saving = old.saving;
            if let Some(chosen) = open
                .layouts
                .iter()
                .position(|l| *l == old.layouts[old.chosen])
            {
                self.load_chosen(&mut open, chosen).map_err(text)?;
                open.pane = old.pane.filter(|&i| i < open.base.panes.len());
                let anim = old.anim.as_ref().map(|(i, _)| *i);
                if anim.is_some() {
                    open.choose_anim(&self.textures, anim);
                    open.frame = old.frame.min(open.frames());
                }
                (open.pane_edits, open.material_edits) = (old.pane_edits, old.material_edits);
                open.rebuild();
            }
        }
        Ok(open)
    }

    fn load_chosen(
        &self,
        open: &mut OpenLayout,
        chosen: usize,
    ) -> Result<(), citrustool_texture::TextureError> {
        let inner = &open.layouts[chosen];
        let bytes = self.textures.layout_bytes(&open.path, inner)?;
        open.base = layout::read(&bytes)?;
        open.anims = self.textures.layout_anims(&open.path, inner)?;
        open.bytes = bytes;
        open.chosen = chosen;
        open.pane_edits.clear();
        open.material_edits.clear();
        open.anim = None;
        open.frame = 0.0;
        open.playing = false;
        open.pane = None;
        open.dirty = true;
        Ok(())
    }

    /// Shows another layout of the archive. What is not saved of the last one goes.
    pub fn choose_layout(&mut self, chosen: usize) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        if let Err(err) = self.load_chosen(&mut open, chosen) {
            open.status = Some(Status::Error(format!("This layout cannot be read: {err}")));
        }
        self.open = Some(open);
    }

    /// Picks the animation at `index`.
    pub fn choose_anim(&mut self, index: Option<usize>) {
        if let Some(open) = self.open.as_mut() {
            open.choose_anim(&self.textures, index);
        }
    }

    /// Writes the changes to the project.
    pub fn save(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let inner = open.layouts[open.chosen].clone();
        let edits = open.all_edits();
        match self.textures.save_layout(&open.path, &inner, &edits) {
            Ok(_) => {
                open.status = Some(Status::Info(
                    "Saved to the project; Restore original brings the file back".to_string(),
                ));
                open.pane_edits.clear();
                open.material_edits.clear();
                let chosen = open.chosen;
                let anim = open.anim.as_ref().map(|(i, _)| *i);
                let (frame, pane) = (open.frame, open.pane);
                let status = open.status.take();
                open.stamp = None;
                let path = open.path.clone();
                self.choose(&path);
                if let Some(open) = self.open.as_mut() {
                    open.status = status;
                    if open.chosen != chosen {
                        self.choose_layout(chosen);
                    }
                    if let Some(open) = self.open.as_mut() {
                        open.pane = pane;
                        if anim.is_some() && open.anim.is_none() {
                            open.choose_anim(&self.textures, anim);
                            open.frame = frame.min(open.frames());
                        }
                    }
                }
            }
            Err(err) => open.status = Some(Status::Error(format!("Not saved: {err}"))),
        }
    }

    /// Puts the file back as unpacked.
    pub fn restore(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        let also = self
            .textures
            .root
            .join(citrustool_model::project::ORIGINALS)
            .join(&path)
            .is_file()
            .then_some("CitrusTool-Model");
        let status = match self.textures.restore(&path) {
            Ok(done) => Status::Info(
                citrustool::front::restore_line(&path, done, also)
                    .trim()
                    .to_string(),
            ),
            Err(err) => Status::Error(format!("Not restored: {err}")),
        };
        if let Some(open) = self.open.as_mut() {
            open.pane_edits.clear();
            open.material_edits.clear();
        }
        self.read_again();
        if let Some(open) = self.open.as_mut() {
            open.status = Some(status);
        }
    }

    fn outside(&self, target: &Path) -> Result<(), String> {
        match lies_inside(&self.project, target) {
            Ok(false) => Ok(()),
            Ok(true) => Err(format!(
                "{} lies inside the project: write it elsewhere",
                target.display()
            )),
            Err(err) => Err(format!("{}: {err}", target.display())),
        }
    }

    /// Writes what is shown as a PNG, refused inside the project.
    pub fn save_picture(&mut self, target: &Path) {
        let refused = self.outside(target);
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let write = refused.and_then(|()| {
            let d = open.drawing.as_ref().ok_or("nothing is drawn yet")?;
            let png = encode_png(d.image.width, d.image.height, &d.image.pixels)
                .map_err(|e| e.to_string())?;
            write_out(target, &png)
        });
        open.status = Some(match write {
            Ok(()) => Status::Info(format!("Saved {}", target.display())),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Writes the animation as an animated PNG in the background, refused inside the project.
    pub fn save_animation(&mut self, target: &Path) {
        let refused = self.outside(target);
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if let Err(err) = refused {
            open.status = Some(Status::Error(format!("Not saved: {err}")));
            return;
        }
        let Some((_, anim)) = open.anim.clone() else {
            return;
        };
        let total = usize::from(anim.frames.max(1));
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, receive) = channel();
        open.saving = Some(SaveJob {
            done: done.clone(),
            total,
            cancel: cancel.clone(),
            result: receive,
        });
        open.status = None;
        let base = open.base.clone();
        let assets = open.assets.clone();
        let size = (base.width.max(1.0) as usize, base.height.max(1.0) as usize);
        let target = target.to_path_buf();
        std::thread::spawn(move || {
            let png = encode_apng(size, total, FRAMES_PER_SECOND as u16, |i| {
                // stopping: a picture of no pixels ends the writing with an error
                if cancel.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let mut posed = base.clone();
                anim.apply(&mut posed, i as f32);
                let image = draw(&posed, &assets).image;
                done.store(i + 1, Ordering::Relaxed);
                image.pixels
            });
            let line = if cancel.load(Ordering::Relaxed) {
                Err("Stopped: nothing was saved".to_string())
            } else {
                png.map_err(|e| e.to_string())
                    .and_then(|png| write_out(&target, &png))
                    .map(|()| format!("Saved {}", target.display()))
                    .map_err(|err| format!("Not saved: {err}"))
            };
            let _ = send.send(line);
        });
    }
}

fn write_out(target: &Path, bytes: &[u8]) -> Result<(), String> {
    write_file_atomic(
        target,
        &[],
        WriteOptions {
            force: true,
            private: false,
        },
        |w| w.write_all(bytes),
    )
    .map_err(|e| e.to_string())
}

impl GuiState {
    /// The selected project's layout pane, opened when first needed.
    pub fn layout_pane(&mut self) -> Option<&mut LayoutPane> {
        let project = self.text_project()?;
        if !self.layout_panes.iter().any(|t| t.project == project) {
            let pane = LayoutPane::open(&project).ok()?;
            while self.layout_panes.len() >= PANES {
                self.layout_panes.remove(0);
            }
            self.layout_panes.push(pane);
        }
        self.layout_panes.iter_mut().find(|t| t.project == project)
    }
}
