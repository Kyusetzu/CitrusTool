//! The GUI's state for layouts, part of CitrusTool-Texture: the open archive, the drawn picture,
//! the animation playing and the changes not saved yet.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Instant, SystemTime};

use citrus_core::output::{WriteOptions, lies_inside, write_file_atomic};
use citrustool_texture::apng::{encode_apng, encode_png};
use citrustool_texture::darc::DarcFile;
use citrustool_texture::inspect::Section;
use citrustool_texture::layout::Blend;
use citrustool_texture::layout::{self, Layout, PaneKind};
use citrustool_texture::layout_anim::{Curve, CurveKind, LayoutAnim, Tag};
use citrustool_texture::layout_draw::{
    Assets, Drawing, MaterialRow, PaneRow, draw, pane_corners, tables,
};
use citrustool_texture::layout_patch::{self, LayoutEdit, MaterialEdit, PaneEdit};
use citrustool_texture::layout_project::AnimEntry;
use citrustool_texture::pica::Rgba;
use citrustool_texture::project::{TextureEntry, TextureProject};
use eframe::egui;

use crate::state::{GuiState, Status};

/// Panes kept open at once (each holds its archive's images).
const PANES: usize = 2;
/// Layouts run at the console's frame rate.
pub const FRAMES_PER_SECOND: f32 = 60.0;

/// The expert view's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Layout,
    Animations,
    Tables,
    File,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Layout, Tab::Animations, Tab::Tables, Tab::File];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Layout => "Layout",
            Tab::Animations => "Animations",
            Tab::Tables => "Tables",
            Tab::File => "File",
        }
    }

    /// The tab `step` places on, round the end.
    pub fn step(self, step: isize) -> Tab {
        let at = Tab::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let n = Tab::ALL.len() as isize;
        Tab::ALL[(at + step).rem_euclid(n) as usize]
    }
}

/// One curve of the chosen animation: what it moves, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// The pane or material it moves.
    pub owner: String,
    pub is_material: bool,
    pub tag: Tag,
    pub curve: Curve,
}

const CORNERS: [&str; 4] = ["top left", "top right", "bottom left", "bottom right"];
const CHANNELS: [&str; 4] = ["red", "green", "blue", "alpha"];

impl Track {
    /// The tag's magic, as in the file.
    pub fn code(&self) -> &'static str {
        match self.tag {
            Tag::Pane => "CLPA",
            Tag::Visible => "CLVI",
            Tag::VertexColor => "CLVC",
            Tag::MaterialColor => "CLMC",
            Tag::MapTransform => "CLTS",
            Tag::MapImage => "CLTP",
        }
    }

    /// The field the curve moves, in words.
    pub fn target(&self) -> String {
        let t = usize::from(self.curve.target);
        let map = self.curve.index;
        let indexed = |names: &[&str]| names.get(t).map_or(format!("field {t}"), |n| n.to_string());
        match self.tag {
            Tag::Pane => indexed(&[
                "x", "y", "z", "turn x", "turn y", "turn z", "scale x", "scale y", "width",
                "height",
            ]),
            Tag::Visible => "visible".to_string(),
            Tag::VertexColor if t == 16 => "alpha".to_string(),
            Tag::VertexColor => match (CORNERS.get(t / 4), CHANNELS.get(t % 4)) {
                (Some(corner), Some(channel)) => format!("{corner} {channel}"),
                _ => format!("field {t}"),
            },
            Tag::MaterialColor => {
                let slot = if t / 4 == 0 {
                    "black".to_string()
                } else {
                    format!("colour {}", t / 4)
                };
                format!("{slot} {}", CHANNELS[t % 4])
            }
            Tag::MapTransform => format!(
                "map {map} {}",
                indexed(&["move x", "move y", "turn", "scale x", "scale y"])
            ),
            Tag::MapImage => format!("map {map} image"),
        }
    }

    /// "Hermite, 2 keys".
    pub fn kind_and_keys(&self) -> String {
        let kind = match self.curve.kind {
            CurveKind::Step => "Step",
            CurveKind::Hermite => "Hermite",
        };
        let keys = self.curve.keys.len();
        format!("{kind}, {keys} {}", if keys == 1 { "key" } else { "keys" })
    }

    /// A value of this curve in words: an image's name, yes or no, or the number.
    pub fn value_text(&self, value: f32, images: &[String]) -> String {
        match self.tag {
            Tag::MapImage => images
                .get(value as usize)
                .cloned()
                .unwrap_or_else(|| format!("image {value}")),
            Tag::Visible => if value != 0.0 { "yes" } else { "no" }.to_string(),
            _ => number_text(value),
        }
    }
}

/// A number with at most two decimals, trailing zeros left out.
pub fn number_text(value: f32) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// Every curve of `anim`, pane by pane and material by material, as in the file.
pub fn tracks(anim: &LayoutAnim) -> Vec<Track> {
    anim.contents
        .iter()
        .flat_map(|c| {
            c.tags.iter().flat_map(move |(tag, curves)| {
                curves.iter().map(move |curve| Track {
                    owner: c.name.clone(),
                    is_material: c.is_material,
                    tag: *tag,
                    curve: curve.clone(),
                })
            })
        })
        .collect()
}

/// The panes' table's columns.
pub const PANE_COLUMNS: [&str; 8] = [
    "Name", "Kind", "Parent", "Position", "Size", "Alpha", "Visible", "Material",
];
/// The materials' table's columns.
pub const MATERIAL_COLUMNS: [&str; 6] = ["Name", "Images", "Colours", "Blend", "Stages", "Panes"];

/// How a table is sorted: by a column, ascending or not; None keeps the file's order.
pub type Sort = Option<(usize, bool)>;

fn text_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

fn number_order(a: &[f32], b: &[f32]) -> std::cmp::Ordering {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.total_cmp(y))
        .find(|o| o.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// Sorts `rows`, each with its pane's index (stably, so equal ones keep the file's order).
pub fn sort_panes(rows: &mut [(usize, PaneRow)], sort: Sort) {
    let Some((column, ascending)) = sort else {
        return;
    };
    rows.sort_by(|(_, a), (_, b)| {
        let o = match column {
            0 => text_order(&a.name, &b.name),
            1 => text_order(a.kind, b.kind),
            2 => text_order(
                a.parent.as_deref().unwrap_or(""),
                b.parent.as_deref().unwrap_or(""),
            ),
            3 => number_order(&a.position, &b.position),
            4 => number_order(&a.size, &b.size),
            5 => a.alpha.cmp(&b.alpha),
            6 => a.visible.cmp(&b.visible),
            _ => text_order(
                a.material.as_deref().unwrap_or(""),
                b.material.as_deref().unwrap_or(""),
            ),
        };
        if ascending { o } else { o.reverse() }
    });
}

/// A blend in words.
pub fn blend_word(blend: Option<Blend>) -> &'static str {
    match blend.map(|b| b.op) {
        None => "none",
        Some(0) => "off",
        Some(1) => "add",
        Some(2) => "subtract",
        Some(3) => "reverse subtract",
        Some(_) => "other",
    }
}

/// Sorts `rows` (stably).
pub fn sort_materials(rows: &mut [MaterialRow], sort: Sort) {
    let Some((column, ascending)) = sort else {
        return;
    };
    rows.sort_by(|a, b| {
        let o = match column {
            0 => text_order(&a.name, &b.name),
            1 => text_order(&a.textures.join(", "), &b.textures.join(", ")),
            2 => a.black.cmp(&b.black).then(a.colors.cmp(&b.colors)),
            3 => blend_word(a.blend).cmp(blend_word(b.blend)),
            4 => a.stages.cmp(&b.stages),
            _ => a.panes.cmp(&b.panes),
        };
        if ascending { o } else { o.reverse() }
    });
}

/// The panes (each with its index in the layout) and the materials as table rows.
pub type PaneTables = (Vec<(usize, PaneRow)>, Vec<MaterialRow>);

/// What the File tab shows, read once when first shown.
pub struct FileFacts {
    /// The archive's members (or why they cannot be listed).
    pub members: Result<Vec<DarcFile>, String>,
    /// The chosen layout's sections.
    pub sections: Vec<Section>,
    /// Each image of the archive (file name) and the layouts of the archive that show it.
    pub uses: Vec<(String, Vec<String>)>,
}

/// What shows behind the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Background {
    #[default]
    Checkers,
    Black,
    White,
}

/// Which of the console's screens a layout is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Top,
    Bottom,
}

impl Screen {
    /// The top screen is 400 × 240 and the bottom one 320 × 240, and a whole-screen layout is
    /// made at exactly its screen's size. Any other size is a part (a button, a window, a
    /// piece put on a screen by the game's code): None, no screen and no pairing.
    pub fn of(width: f32, height: f32) -> Option<Screen> {
        match (width, height) {
            (400.0, 240.0) => Some(Screen::Top),
            (320.0, 240.0) => Some(Screen::Bottom),
            _ => None,
        }
    }

    pub fn size(self) -> [f32; 2] {
        match self {
            Screen::Top => [400.0, 240.0],
            Screen::Bottom => [320.0, 240.0],
        }
    }

    pub fn other(self) -> Screen {
        match self {
            Screen::Top => Screen::Bottom,
            Screen::Bottom => Screen::Top,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Screen::Top => "Top screen",
            Screen::Bottom => "Bottom screen",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Screen::Top => "top",
            Screen::Bottom => "bottom",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// The other screen's layout, drawn once as the file (and its changes not saved) say: it does
/// not play, a click on it shows it as the chosen layout.
pub struct OtherScreen {
    /// Which of the archive's layouts.
    pub index: usize,
    pub layout: Layout,
    pub drawing: Arc<Drawing>,
    pub corners: Vec<[[f32; 2]; 4]>,
    picture: Option<egui::TextureHandle>,
}

impl OtherScreen {
    /// Its GPU texture, made once.
    pub fn texture(&mut self, ctx: &egui::Context, path: &str) -> egui::TextureHandle {
        self.picture
            .get_or_insert_with(|| {
                ctx.load_texture(
                    format!("layout-other-{path}-{}", self.index),
                    picture_for(ctx, &self.drawing.image),
                    egui::TextureOptions::NEAREST,
                )
            })
            .clone()
    }
}

/// The images a layout's materials show, by file name in lower case, each once.
pub fn used_images(layout: &Layout) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in &layout.materials {
        for map in &m.maps {
            let name = map.image.to_ascii_lowercase();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// The picture panes of `layout` that show and whose first map is `image`: the panes a click
/// on the picture picks it from (`Drawing::image_at`).
pub fn panes_showing(layout: &Layout, image: &str) -> Vec<usize> {
    let shown = citrustool_texture::layout_draw::shown_panes(layout);
    layout
        .panes
        .iter()
        .enumerate()
        .filter(|&(i, _)| shown.get(i).copied().unwrap_or(false))
        .filter_map(|(i, p)| match &p.kind {
            PaneKind::Picture(s) => layout
                .materials
                .get(s.material)
                .and_then(|m| m.maps.first())
                .filter(|m| m.image.eq_ignore_ascii_case(image))
                .map(|_| i),
            _ => None,
        })
        .collect()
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

impl Drop for SaveJob {
    /// A pane that goes takes its save along; nothing half-made is left, it writes at the end.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Changes not saved to a layout.
pub type Draft = (Vec<PaneEdit>, Vec<MaterialEdit>);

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
    /// Each layout's screen (None for one that does not read).
    pub screens: Vec<Option<Screen>>,
    /// The layout last shown on each screen, by [`Screen::index`].
    pub picked: [Option<usize>; 2],
    /// The other screen's layout, when the archive has layouts for both.
    pub other: Option<OtherScreen>,
    /// The chosen image, by file name in lower case.
    pub image: Option<String>,
    /// The archive's own images (read from their headers; the pixels are the assets').
    pub images: Vec<TextureEntry>,
    /// The thumbnails' GPU textures by the image's name in lower case, made when first drawn.
    pub thumbs: BTreeMap<String, egui::TextureHandle>,
    /// The chosen image that is none of `images`, with what its file says, read when chosen.
    away: Option<(String, Option<TextureEntry>)>,
    /// The images of the layouts shown, made again when they change.
    listed: Option<Vec<(String, Vec<Screen>)>>,
    /// The chosen animation's curves, made when it is chosen, and the one looked at.
    pub tracks: Vec<Track>,
    pub track: Option<usize>,
    /// The panes and materials as sorted table rows, made again when the layout or a sort
    /// changes.
    rows: Option<PaneTables>,
    /// The frames of the keys the timeline marks: the chosen track's, else every track's.
    pub key_frames: Vec<f32>,
    /// The chosen animation's keys in all and its tags, found when it is chosen.
    pub anim_keys: usize,
    pub anim_tags: String,
    /// What is drawn approximately, found again when the layout changes.
    approx: Option<Vec<String>>,
    /// The expert view drew it last; the simple view pauses it on its return.
    pub in_expert: bool,
    pub pane_sort: Sort,
    pub material_sort: Sort,
    /// What the File tab shows, read when first shown.
    pub file: Option<FileFacts>,
}

/// One project's layouts.
pub struct LayoutPane {
    pub project: PathBuf,
    pub textures: TextureProject,
    pub open: Option<OpenLayout>,
    /// A file that could not be read, and why (read again only when chosen again).
    pub load_error: Option<(String, String)>,
    /// A write into the project happened that the explorer has not taken in yet.
    pub wrote: bool,
    /// The file view shows the open file in its expert view.
    pub expert: bool,
    /// Changes not saved to layouts not shown now, by archive and layout: leaving keeps them.
    pub drafts: BTreeMap<(String, String), Draft>,
    /// A "Save animation" under way; it goes on while another file is shown.
    pub saving: Option<SaveJob>,
    /// How the last "Save animation" ended.
    pub saved: Option<Status>,
    /// How often the pane decoded images of an archive for itself (the drawing's own images
    /// come with the assets): opening and reading again decode none.
    pub decoded: usize,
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

    /// The layout with the edits; on failure it stays as it was, and false.
    fn rebuild(&mut self) -> bool {
        let result = layout_patch::apply(&self.bytes, &self.all_edits())
            .and_then(|bytes| layout::read(&bytes));
        self.dirty = true;
        self.listed = None;
        self.rows = None;
        self.approx = None;
        match result {
            Ok(base) => {
                self.base = base;
                true
            }
            Err(err) => {
                self.status = Some(Status::Error(format!("Not applied: {err}")));
                false
            }
        }
    }

    /// Takes on `draft`, as far as it still fits the layout.
    fn adopt(&mut self, draft: Draft) {
        (self.pane_edits, self.material_edits) = draft;
        if !self.rebuild() {
            self.pane_edits.clear();
            self.material_edits.clear();
            self.rebuild();
            self.status = Some(Status::Error(
                "Changes not saved no longer fit this layout, and were dropped".to_string(),
            ));
        }
    }

    /// The chosen pane's edit, made when first needed; a value set goes on `change`.
    pub fn edit_pane(&mut self, name: &str, change: impl FnOnce(&mut PaneEdit)) {
        let before = self.pane_edits.clone();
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
        if !self.rebuild() {
            self.pane_edits = before;
        }
    }

    /// A material's colour: 0 black, 1 white, 2 to 6 the other constants.
    pub fn edit_material(&mut self, name: &str, slot: usize, color: [u8; 4]) {
        let before = self.material_edits.clone();
        self.material_edits
            .retain(|e| !(e.material == name && e.slot == slot));
        self.material_edits.push(MaterialEdit {
            material: name.to_string(),
            slot,
            color,
        });
        if !self.rebuild() {
            self.material_edits = before;
        }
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
        self.tracks.clear();
        self.track = None;
        self.key_frames.clear();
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
                self.tracks = tracks(&anim);
                self.anim_keys = self.tracks.iter().map(|t| t.curve.keys.len()).sum();
                let mut tags: Vec<&str> = self.tracks.iter().map(Track::code).collect();
                tags.sort_unstable();
                tags.dedup();
                self.anim_tags = if tags.is_empty() {
                    "none".to_string()
                } else {
                    tags.join(", ")
                };
                self.anim = Some((index, Arc::new(anim)));
                self.choose_track(None);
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

    /// The screen of the chosen layout; None for a part.
    pub fn screen(&self) -> Option<Screen> {
        Screen::of(self.base.width, self.base.height)
    }

    /// Whether `file` is this archive or a member of it.
    fn holds(&self, file: &str) -> bool {
        file.strip_prefix(self.path.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    }

    /// Why the simple view's All images does not list the image file `name`, which is not among
    /// [`Self::images`].
    pub fn why_not_listed(&self, name: &str) -> &'static str {
        match self.assets.places.get(&name.to_ascii_lowercase()) {
            None => "This image is neither in this archive nor in one beside it",
            Some(at) if self.holds(at) => {
                "This image is a member of its own: choose it in the file list"
            }
            Some(_) => "This image lies in an archive beside this one",
        }
    }

    /// Which of `images` is the image file `name`.
    pub fn entry_of(&self, name: &str) -> Option<usize> {
        self.images.iter().position(|e| {
            e.inner
                .as_deref()
                .and_then(|i| i.rsplit('/').next())
                .is_some_and(|f| f.eq_ignore_ascii_case(name))
        })
    }

    /// The images of the layouts shown, each with the screens it is on (none for a part's),
    /// found once per change of what is shown.
    pub fn screen_images(&mut self) -> &[(String, Vec<Screen>)] {
        if self.listed.is_none() {
            let mut out: Vec<(String, Vec<Screen>)> = Vec::new();
            let here = (self.screen(), &self.base);
            let there = self
                .other
                .as_ref()
                .map(|o| (self.screen().map(Screen::other), &o.layout));
            let mut shown = [Some(here), there];
            shown.sort_by_key(|s| s.and_then(|(screen, _)| screen.map(Screen::index)));
            for (screen, layout) in shown.into_iter().flatten() {
                for name in used_images(layout) {
                    let at = match out.iter().position(|(n, _)| *n == name) {
                        Some(at) => at,
                        None => {
                            out.push((name, Vec::new()));
                            out.len() - 1
                        }
                    };
                    out[at].1.extend(screen);
                }
            }
            self.listed = Some(out);
        }
        self.listed.as_deref().unwrap_or_default()
    }

    /// The panes and materials as table rows, sorted as chosen; made again only on a change.
    pub fn tables(&mut self) -> &PaneTables {
        if self.rows.is_none() {
            let (panes, mut materials) = tables(&self.base);
            let mut panes: Vec<(usize, PaneRow)> = panes.into_iter().enumerate().collect();
            sort_panes(&mut panes, self.pane_sort);
            sort_materials(&mut materials, self.material_sort);
            self.rows = Some((panes, materials));
        }
        self.rows.get_or_insert_default()
    }

    /// Sorts a table by `column`: ascending first, then descending, then ascending again.
    pub fn sort_by(&mut self, materials: bool, column: usize) {
        let sort = if materials {
            &mut self.material_sort
        } else {
            &mut self.pane_sort
        };
        *sort = match *sort {
            Some((c, true)) if c == column => Some((c, false)),
            _ => Some((column, true)),
        };
        self.rows = None;
    }

    /// Looks at the track at `index` (or none): the timeline marks its keys, else every key.
    pub fn choose_track(&mut self, index: Option<usize>) {
        self.track = index.filter(|&i| i < self.tracks.len());
        self.key_frames = match self.track.and_then(|t| self.tracks.get(t)) {
            Some(t) => t.curve.keys.iter().map(|k| k.frame).collect(),
            None => self
                .tracks
                .iter()
                .flat_map(|t| t.curve.keys.iter().map(|k| k.frame))
                .collect(),
        };
        self.key_frames.sort_by(f32::total_cmp);
        self.key_frames.dedup();
    }

    /// What is drawn approximately, found once per change of the layout or its drawing.
    pub fn approximations(&mut self) -> &[String] {
        if self.approx.is_none() {
            let mut lines = self.base.approximations(&self.assets);
            if self.drawing.as_ref().is_some_and(|d| d.cut_short) {
                lines.push("It takes too much work to draw it all".to_string());
            }
            self.approx = Some(lines);
        }
        self.approx.as_deref().unwrap_or_default()
    }

    /// One frame on (or back), from the whole frame shown; playing stops.
    pub fn step_frame(&mut self, by: f32) {
        self.play(false);
        let frame = self.frame.floor() + by;
        self.set_frame(frame);
    }

    /// The layout as shown now, the animation applied.
    pub fn posed(&self) -> Layout {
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
                    self.approx = None;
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
                self.approx = None;
            }
        }
    }

    /// The drawn picture's width and height; its texture may be smaller ([`picture_for`]).
    pub fn picture_size(&self) -> [usize; 2] {
        self.drawing
            .as_ref()
            .map_or([0, 0], |d| [d.image.width, d.image.height])
    }

    /// The picture's GPU texture, made when it changed.
    pub fn texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.picture_stale || self.picture.is_none() {
            let drawing = self.drawing.as_ref()?;
            let image = picture_for(ctx, &drawing.image);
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
}

/// `image` as the graphics card takes it: one longer than its largest texture (an e-manual's page)
/// is thinned out. It is shown at its own size all the same.
fn picture_for(ctx: &egui::Context, image: &Rgba) -> egui::ColorImage {
    let most = ctx.input(|i| i.max_texture_side).max(1);
    let step = image.width.max(image.height).div_ceil(most).max(1);
    if step == 1 {
        return crate::texture::view(image, crate::texture::Channel::Rgba);
    }
    let (width, height) = (image.width.div_ceil(step), image.height.div_ceil(step));
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| image.get(x * step, y * step)))
        .collect();
    let thinned = Rgba {
        width,
        height,
        pixels,
    };
    crate::texture::view(&thinned, crate::texture::Channel::Rgba)
}

fn stamp_of(project: &Path, path: &str) -> Option<SystemTime> {
    // an archive inside another one changes with the file around it
    std::fs::metadata(project.join(citrustool_archive::address::top(path)))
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
            wrote: false,
            expert: false,
            drafts: BTreeMap::new(),
            saving: None,
            saved: None,
            decoded: 0,
        })
    }

    /// Whether anything is not saved, here or among the drafts.
    pub fn unsaved_file(&self) -> Option<&str> {
        self.open
            .as_ref()
            .filter(|o| o.unsaved())
            .map(|o| o.path.as_str())
            .or(self.drafts.keys().next().map(|(path, _)| path.as_str()))
    }

    /// Puts what is not saved of the shown layout among the drafts.
    fn stash(&mut self) {
        if let Some(open) = self.open.as_mut()
            && open.unsaved()
        {
            let key = (open.path.clone(), open.layouts[open.chosen].clone());
            let draft = (
                std::mem::take(&mut open.pane_edits),
                std::mem::take(&mut open.material_edits),
            );
            self.drafts.insert(key, draft);
        }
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
        self.stash();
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
        &mut self,
        path: &str,
        stamp: Option<SystemTime>,
        kept: Option<OpenLayout>,
    ) -> Result<OpenLayout, String> {
        let text = |e: citrustool_texture::TextureError| e.to_string();
        let sizes = self.textures.layout_sizes(path).map_err(text)?;
        let layouts: Vec<String> = sizes.iter().map(|(l, _)| l.clone()).collect();
        if layouts.is_empty() {
            return Err("it holds no layout".to_string());
        }
        // drafts of layouts that went cannot be kept
        let gone = self
            .drafts
            .keys()
            .filter(|(p, l)| p == path && !layouts.contains(l))
            .cloned()
            .collect::<Vec<_>>();
        for key in &gone {
            self.drafts.remove(key);
        }
        let assets = Arc::new(self.textures.layout_assets(path).map_err(text)?);
        // the one shown before, else the first that reads: one bad layout does not hide the rest
        let wanted = kept
            .as_ref()
            .and_then(|o| layouts.iter().position(|l| *l == o.layouts[o.chosen]));
        let order = wanted.into_iter().chain(0..layouts.len());
        let mut first_error = None;
        let mut found = None;
        for i in order {
            let read = self
                .textures
                .layout_bytes(path, &layouts[i])
                .and_then(|bytes| {
                    let base = layout::read(&bytes)?;
                    Ok((bytes, base))
                });
            match read {
                Ok((bytes, base)) => {
                    found = Some((i, bytes, base));
                    break;
                }
                Err(err) => {
                    first_error.get_or_insert(format!("{}: {err}", layouts[i]));
                }
            }
        }
        let Some((chosen, bytes, base)) = found else {
            return Err(first_error.unwrap_or_default());
        };
        let anims = self
            .textures
            .layout_anims(path, &layouts[chosen])
            .map_err(text)?;
        let mut open = OpenLayout {
            path: path.to_string(),
            stamp,
            changed: self.textures.changed(path),
            layouts,
            chosen,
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
            tab: Tab::Layout,
            outlines: false,
            bounding: false,
            background: Background::Checkers,
            zoom: 2.0,
            show_images: false,
            go_to_image: None,
            status: first_error.map(|e| Status::Error(format!("Cannot be read: {e}"))),
            screens: Vec::new(),
            picked: [None; 2],
            other: None,
            image: None,
            images: self.textures.entries(path).unwrap_or_default(),
            thumbs: BTreeMap::new(),
            away: None,
            listed: None,
            tracks: Vec::new(),
            track: None,
            rows: None,
            key_frames: Vec::new(),
            anim_keys: 0,
            anim_tags: String::new(),
            approx: None,
            in_expert: false,
            pane_sort: None,
            material_sort: None,
            file: None,
        };
        open.screens = sizes
            .iter()
            .map(|(_, size)| size.and_then(|[w, h]| Screen::of(w, h)))
            .collect();
        if !gone.is_empty() {
            open.status = Some(Status::Error(format!(
                "A layout with changes not saved has gone from the file: {}",
                gone[0].1
            )));
        }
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
            open.filter = old.filter.clone();
            (open.pane_sort, open.material_sort) = (old.pane_sort, old.material_sort);
            if open.status.is_none() {
                open.status = old.status.clone();
            }
            open.picked = old.picked.map(|i| i.filter(|&i| i < open.layouts.len()));
            if wanted == Some(open.chosen) {
                open.image = old.image.clone();
                open.pane = old.pane.filter(|&i| i < open.base.panes.len());
                let member = old.anim.as_ref().map(|(i, _)| old.anims[*i].member.clone());
                let at = member.and_then(|m| open.anims.iter().position(|e| e.member == m));
                if at.is_some() {
                    open.choose_anim(&self.textures, at);
                    open.frame = old.frame.min(open.frames());
                    open.choose_track(old.track);
                    open.in_expert = old.in_expert;
                }
            }
        }
        self.take_draft(&mut open);
        if let Some(screen) = open.screen() {
            open.picked[screen.index()] = Some(open.chosen);
        }
        open.other = self.other_screen(&open);
        Ok(open)
    }

    /// The other screen's layout for `open`: the one last shown there, else the first made for
    /// it; None when the archive has none, or `open` shows a part.
    fn other_screen(&self, open: &OpenLayout) -> Option<OtherScreen> {
        let there = open.screen()?.other();
        let index = open.picked[there.index()]
            .filter(|&i| open.screens.get(i) == Some(&Some(there)))
            .or_else(|| open.screens.iter().position(|s| *s == Some(there)))?;
        let inner = &open.layouts[index];
        let bytes = self.textures.layout_bytes(&open.path, inner).ok()?;
        let edits: Vec<LayoutEdit> = self
            .drafts
            .get(&(open.path.clone(), inner.clone()))
            .map(|(panes, materials)| {
                panes
                    .iter()
                    .cloned()
                    .map(LayoutEdit::Pane)
                    .chain(materials.iter().cloned().map(LayoutEdit::Material))
                    .collect()
            })
            .unwrap_or_default();
        let bytes = layout_patch::apply(&bytes, &edits).unwrap_or(bytes);
        let layout = layout::read(&bytes).ok()?;
        Some(OtherScreen {
            index,
            drawing: Arc::new(draw(&layout, &open.assets)),
            corners: pane_corners(&layout),
            layout,
            picture: None,
        })
    }

    fn take_draft(&mut self, open: &mut OpenLayout) {
        let key = (open.path.clone(), open.layouts[open.chosen].clone());
        if let Some(draft) = self.drafts.remove(&key) {
            open.adopt(draft);
        }
    }

    /// Shows the archive at `path` and in it the layout the explorer chose (`go_to`: its archive
    /// and its path inside it), if it is one of this archive's; that choice is then done.
    pub fn choose_entry(&mut self, path: &str, go_to: &mut Option<(String, String)>) {
        self.choose(path);
        let Some((_, inner)) = go_to.take_if(|(archive, _)| archive == path) else {
            return;
        };
        let Some(open) = self.open.as_mut().filter(|o| o.path == path) else {
            return;
        };
        open.show_images = false;
        if let Some(at) = open.layouts.iter().position(|l| *l == inner)
            && at != open.chosen
        {
            self.choose_layout(at);
        }
    }

    /// Shows another layout of the archive. What is not saved of the last one waits for its return.
    pub fn choose_layout(&mut self, chosen: usize) {
        self.stash();
        let Some(mut open) = self.open.take() else {
            return;
        };
        let inner = open.layouts[chosen].clone();
        let read = self
            .textures
            .layout_bytes(&open.path, &inner)
            .and_then(|bytes| {
                let base = layout::read(&bytes)?;
                let anims = self.textures.layout_anims(&open.path, &inner)?;
                Ok((bytes, base, anims))
            });
        match read {
            Ok((bytes, base, anims)) => {
                (open.bytes, open.base, open.anims) = (bytes, base, anims);
                open.chosen = chosen;
                open.anim = None;
                open.tracks.clear();
                open.track = None;
                open.key_frames.clear();
                open.rows = None;
                open.approx = None;
                open.file = None;
                open.frame = 0.0;
                open.playing = false;
                open.pane = None;
                open.image = None;
                open.dirty = true;
                open.status = None;
                self.take_draft(&mut open);
                if let Some(screen) = open.screen() {
                    open.picked[screen.index()] = Some(chosen);
                }
                open.other = self.other_screen(&open);
                open.listed = None;
            }
            Err(err) => {
                open.status = Some(Status::Error(format!("This layout cannot be read: {err}")));
            }
        }
        self.open = Some(open);
    }

    /// The chosen image in the file that holds it: the archive's own, a member beside the layouts
    /// (in a SARC or NARC), or one of an archive beside this one (an e-manual's).
    pub fn chosen_entry(&mut self) -> Option<TextureEntry> {
        let open = self.open.as_mut()?;
        let name = open.image.clone()?;
        if let Some(i) = open.entry_of(&name) {
            return Some(open.images[i].clone());
        }
        if open.away.as_ref().is_none_or(|(n, _)| *n != name) {
            let file = |e: &TextureEntry| {
                let inner = e.inner.as_deref()?;
                Some(inner.rsplit('/').next().unwrap_or(inner).to_string())
            };
            let entry = open
                .assets
                .places
                .get(&name.to_ascii_lowercase())
                .and_then(|place| self.textures.entries(place).ok())
                .and_then(|all| {
                    all.into_iter()
                        .find(|e| file(e).is_none_or(|f| f.eq_ignore_ascii_case(&name)))
                });
            open.away = Some((name, entry));
        }
        open.away.as_ref()?.1.clone()
    }

    /// Replaces the chosen image with the PNG at `png`, which must have its size: the archive
    /// keeps the image's format and its number of sizes.
    pub fn replace_image(&mut self, png: &Path) {
        let Some(entry) = self.chosen_entry() else {
            return;
        };
        // an e-manual keeps images in archives of their own, which this file's restore leaves
        let beside = (self.open.as_ref())
            .filter(|o| !o.holds(&entry.file))
            .map(|_| {
                entry
                    .file
                    .rsplit("::")
                    .next()
                    .unwrap_or(&entry.file)
                    .to_string()
            });
        let result = citrustool_texture::folder::read_png(png)
            .map_err(|e| e.to_string())
            .and_then(|image| {
                if (image.width, image.height) != (entry.width, entry.height) {
                    return Err(format!(
                        "the PNG is {}×{}, {} is {}×{}: scale it to {}×{} first",
                        image.width,
                        image.height,
                        entry.name,
                        entry.width,
                        entry.height,
                        entry.width,
                        entry.height
                    ));
                }
                self.textures
                    .replace(&entry.file, &[(entry.clone(), image)])
                    .map_err(|e| e.to_string())
            });
        let status = match result {
            Ok(()) => {
                self.wrote = true;
                self.read_again();
                let how = format!("Replaced {} as {}", entry.name, entry.format.name());
                Status::Info(match beside {
                    None => format!("{how}; Restore original brings the file back"),
                    Some(other) => format!(
                        "{how} in {other}, beside this archive; to undo it, restore the original there"
                    ),
                })
            }
            Err(err) => Status::Error(format!("Not replaced: {err}")),
        };
        if let Some(open) = self.open.as_mut() {
            open.status = Some(status);
        }
    }

    /// Writes the chosen image, full size, as a PNG, refused inside the project.
    pub fn save_image(&mut self, target: &Path) {
        let refused = self.outside(target);
        let Some(TextureEntry { file, name, .. }) = self.chosen_entry() else {
            return;
        };
        let write = refused.and_then(|()| {
            self.decoded += 1;
            let levels = self
                .textures
                .levels(&file, &name)
                .map_err(|e| e.to_string())?;
            let image = levels.first().ok_or("it has no pixels")?;
            citrustool_texture::folder::write_png(target, image).map_err(|e| e.to_string())
        });
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.status = Some(match write {
            Ok(()) => Status::Info(format!("Saved {}", target.display())),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// What the File tab shows, read once per file read.
    pub fn file_facts(&mut self) -> Option<&FileFacts> {
        let open = self.open.as_mut()?;
        if open.file.is_none() {
            // which layout names which image, every layout read once
            let shows: Vec<(String, Vec<String>)> = open
                .layouts
                .iter()
                .map(|l| {
                    let images = self
                        .textures
                        .layout_bytes(&open.path, l)
                        .and_then(|bytes| layout::read(&bytes))
                        .map(|layout| layout.images)
                        .unwrap_or_default();
                    (l.rsplit('/').next().unwrap_or(l).to_string(), images)
                })
                .collect();
            let mut names: Vec<String> = open
                .images
                .iter()
                .filter_map(|e| e.inner.as_deref())
                .map(|inner| inner.rsplit('/').next().unwrap_or(inner).to_string())
                .collect();
            // the images of a SARC or NARC are members, no list of the archive's own; the places
            // are in lower case, the layouts have the name as it is
            if names.is_empty() {
                let places = open.assets.places.iter();
                let own = places.filter(|(_, at)| open.holds(at));
                let written = |name: &String| {
                    let mut all = shows.iter().flat_map(|(_, images)| images);
                    all.find(|i| i.eq_ignore_ascii_case(name)).cloned()
                };
                names.extend(own.map(|(name, _)| written(name).unwrap_or_else(|| name.clone())));
                names.sort();
            }
            let uses = names
                .into_iter()
                .map(|name| {
                    let by = shows
                        .iter()
                        .filter(|(_, images)| images.iter().any(|i| i.eq_ignore_ascii_case(&name)))
                        .map(|(l, _)| l.clone())
                        .collect();
                    (name, by)
                })
                .collect();
            open.file = Some(FileFacts {
                uses,
                members: self
                    .textures
                    .layout_members(&open.path)
                    .map_err(|e| e.to_string()),
                sections: citrustool_texture::inspect::sections(&open.bytes),
            });
        }
        open.file.as_ref()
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
        let status = match self.textures.save_layout(&open.path, &inner, &edits) {
            Ok(written) => {
                self.wrote |= written;
                open.pane_edits.clear();
                open.material_edits.clear();
                Status::Info(if written {
                    "Saved to the project; Restore original brings the file back".to_string()
                } else {
                    "Nothing changes: the file already says this".to_string()
                })
            }
            Err(err) => {
                open.status = Some(Status::Error(format!("Not saved: {err}")));
                return;
            }
        };
        self.read_again();
        if let Some(open) = self.open.as_mut() {
            open.status = Some(status);
        }
    }

    /// Puts the file back as unpacked.
    pub fn restore(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        self.wrote = true;
        let textures = &self.textures;
        let said =
            citrustool::front::restore_said_by(&textures.root, &path, "CitrusTool-Texture", || {
                textures.restore(&path)
            });
        let status = match said {
            Ok(line) => Status::Info(line.trim().to_string()),
            Err(err) => Status::Error(format!("Not restored: {err}")),
        };
        if let Some(open) = self.open.as_mut() {
            open.pane_edits.clear();
            open.material_edits.clear();
        }
        self.drafts.retain(|(file, _), _| *file != path);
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
        if self.saving.is_some() {
            return;
        }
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
        self.saving = Some(SaveJob {
            done: done.clone(),
            total,
            cancel: cancel.clone(),
            result: receive,
        });
        self.saved = None;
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

    /// Takes a finished "Save animation", if any.
    pub fn poll_saving(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.saving else { return };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Not saved: the drawing failed".to_string()),
        };
        self.saving = None;
        self.saved = Some(match result {
            Ok(line) => Status::Info(line),
            Err(line) => Status::Error(line),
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
            // panes with changes not saved are never dropped
            while self.layout_panes.len() >= PANES {
                let Some(old) = self
                    .layout_panes
                    .iter()
                    .position(|t| t.unsaved_file().is_none())
                else {
                    break;
                };
                self.layout_panes.remove(old);
            }
            self.layout_panes.push(pane);
        }
        self.layout_panes.iter_mut().find(|t| t.project == project)
    }

    /// A file with layout changes not saved, if any.
    pub fn unsaved_layout(&self) -> Option<String> {
        self.layout_panes
            .iter()
            .find_map(|t| t.unsaved_file().map(str::to_string))
    }
}
