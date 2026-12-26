//! The GUI's state for CitrusTool-Texture: a project's texture pane (the open file's decoded
//! textures, the expert view) and the Textures card's export and import jobs.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use citrustool::front::text::count;
use citrustool_texture::flim::Swizzle;
use citrustool_texture::folder::{self, Filter, ImportReport};
use citrustool_texture::inspect::{Candidate, Histogram, PixelSource, Section};
use citrustool_texture::pica::{self, Format, Rgba};
use citrustool_texture::project::{Holder, StoredFile, TextureEntry, TextureProject};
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

/// The image expert view's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageTab {
    #[default]
    Channels,
    Format,
    Pixels,
    File,
}

impl ImageTab {
    pub const ALL: [ImageTab; 4] = [
        ImageTab::Channels,
        ImageTab::Format,
        ImageTab::Pixels,
        ImageTab::File,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ImageTab::Channels => "Channels",
            ImageTab::Format => "Format and sizes",
            ImageTab::Pixels => "Pixels",
            ImageTab::File => "File",
        }
    }

    /// The tab `step` places on (Ctrl Tab is 1, Ctrl Shift Tab -1), going round.
    pub fn step(self, step: isize) -> ImageTab {
        let at = ImageTab::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let n = ImageTab::ALL.len() as isize;
        ImageTab::ALL[(at + step).rem_euclid(n) as usize]
    }
}

/// The formats "Compare encodings" tries: every one the GPU reads for a colour image (HILO8
/// holds normal maps, not pictures).
pub const GPU_FORMATS: [Format; 13] = [
    Format::Rgba8,
    Format::Rgb8,
    Format::Rgba5551,
    Format::Rgb565,
    Format::Rgba4,
    Format::La8,
    Format::L8,
    Format::A8,
    Format::La4,
    Format::L4,
    Format::A4,
    Format::Etc1,
    Format::Etc1A4,
];

/// The Pixels tab's zoom steps, in screen pixels per image pixel.
pub const PIXEL_ZOOMS: [f32; 9] = [2.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0];

/// One image level's histogram and counts, made once per image and level.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageStats {
    pub histogram: Histogram,
    /// Distinct RGBA values.
    pub colours: usize,
    /// Pixels with alpha 0, and with alpha between 0 and 255.
    pub clear: usize,
    pub half_clear: usize,
    /// The mean colour and alpha.
    pub mean: [u8; 4],
}

impl ImageStats {
    pub fn of(image: &Rgba) -> ImageStats {
        let mut seen = std::collections::HashSet::new();
        let (mut clear, mut half_clear) = (0, 0);
        let mut sum = [0u64; 4];
        for &p in &image.pixels {
            seen.insert(u32::from_le_bytes(p));
            match p[3] {
                0 => clear += 1,
                255 => {}
                _ => half_clear += 1,
            }
            for (s, v) in sum.iter_mut().zip(p) {
                *s += u64::from(v);
            }
        }
        let n = image.pixels.len().max(1) as u64;
        ImageStats {
            histogram: citrustool_texture::inspect::histogram(image),
            colours: seen.len(),
            clear,
            half_clear,
            mean: sum.map(|s| (s / n) as u8),
        }
    }
}

/// A pinned pixel: what it reads as and where it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedPixel {
    pub source: PixelSource,
    /// Where its bytes start in the (unpacked) file.
    pub file_offset: usize,
}

/// What "Compare encodings" gives: the candidates, or why it failed.
pub type Compared = Result<Vec<Candidate>, String>;

/// A "Compare encodings" run on one image: its result once done. Dropping it (another run on
/// the image, another file, closing) cancels the run between two formats.
pub struct Comparison {
    slot: Arc<Mutex<Option<Compared>>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Comparison {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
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

/// `image` as the simple image view shows it: its colour with alpha (drawn on a checkerboard),
/// or with `alpha_only` its alpha as grey.
pub fn simple_view(image: &Rgba, alpha_only: bool) -> egui::ColorImage {
    if alpha_only {
        let alpha = citrustool_texture::inspect::channel(
            image,
            citrustool_texture::inspect::Channel::Alpha,
        );
        view(&alpha, Channel::Rgb)
    } else {
        view(image, Channel::Rgba)
    }
}

/// `name` as a file name: no folders.
pub(crate) fn file_stem(name: &str) -> String {
    name.replace(['/', '\\'], "_")
}

/// Writes the PNGs `set` (file name, image) into the folder `out`: all of them or none. They are
/// written into a folder beside them first and moved in once all are written.
pub(crate) fn save_set(out: &std::path::Path, set: &[(String, Rgba)]) -> Result<(), String> {
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let temp = out.join(format!(".citrustool-sizes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    let written = set
        .iter()
        .try_for_each(|(file, image)| folder::write_png(&temp.join(file), image))
        .map_err(|e| e.to_string());
    let mut moved = Vec::new();
    let result = written.and_then(|()| {
        set.iter().try_for_each(|(file, _)| {
            let to = out.join(file);
            std::fs::rename(temp.join(file), &to)
                .map(|()| moved.push(to))
                .map_err(|e| format!("{}: {e}", out.join(file).display()))
        })
    });
    if result.is_err() {
        for file in &moved {
            let _ = std::fs::remove_file(file);
        }
    }
    let _ = std::fs::remove_dir_all(&temp);
    result
}

/// The file whose textures the pane shows.
pub struct OpenTextures {
    pub path: String,
    pub holder: Option<Holder>,
    /// The file's modification time when it was read: a newer one reads it again.
    pub stamp: Option<std::time::SystemTime>,
    /// Changed since unpacking (an original is kept).
    pub changed: bool,
    /// The Files pane's own view: alpha on or off, always level 1 (the expert view keeps
    /// `channel` and `level`).
    pub pane_alpha: bool,
    pub pane_big: Option<((usize, bool), egui::TextureHandle)>,
    /// The simple image view's switch: alpha as grey in place of the colour.
    pub alpha_only: bool,
    /// The simple image view's GPU textures, one per stored size, and what they show
    /// (image, alpha only); made when that changes, not per frame.
    pub sizes: Option<((usize, bool), Vec<egui::TextureHandle>)>,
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
    /// The file as stored, read when the Format, Pixels or File tab first needs it, with its
    /// size on disk.
    pub stored: Option<Result<(StoredFile, u64), String>>,
    /// The stored file's sections, found once.
    pub sections: Option<Vec<Section>>,
    /// The chosen image level's histogram and counts, and which (image, level) they are of.
    pub histogram: Option<((usize, u32), Box<ImageStats>)>,
    /// The Channels tab's red, green, blue and alpha thumbnails, and which (image, level).
    pub channel_thumbs: Option<((usize, u32), Vec<egui::TextureHandle>)>,
    /// The "Compare encodings" runs, by image.
    pub compare: HashMap<usize, Comparison>,
    /// The Pixels tab: its zoom, the pinned pixel (x, y) and which (image, level) it is of, and
    /// the grid's GPU texture.
    pub pixel_zoom: f32,
    pub pinned: Option<(usize, usize)>,
    pub pinned_of: (usize, u32),
    pub pixels: Option<((usize, u32), egui::TextureHandle)>,
}

/// One project's textures.
pub struct TexturePane {
    pub project: PathBuf,
    pub textures: TextureProject,
    pub open: Option<OpenTextures>,
    /// A file that could not be read, and why (read again only when chosen again).
    pub load_error: Option<(String, String)>,
    /// A write into the project happened that the explorer has not taken in yet.
    pub wrote: bool,
    /// The file view shows the open file in its expert view.
    pub expert: bool,
    /// The image expert view's tab.
    pub tab: ImageTab,
    /// Which model files use each texture name (read on demand).
    pub used_by: Option<HashMap<String, Vec<String>>>,
    /// The last "Export" or "Import" line for the open file.
    pub exported: Option<Status>,
    /// A checked import of a file's folder, waiting for Apply: the file and what it would change.
    pub checked: Option<(String, ImportReport)>,
    /// The icon file's names being edited.
    pub names: Option<IconNames>,
    /// The Files pane's character of a font, as typed.
    pub font_char: String,
    /// What it holds now: glyph and widths.
    pub font_widths: Option<(u16, citrustool_texture::bcfnt::Widths)>,
    /// The last line about a font.
    pub font_status: Option<Status>,
}

/// What the Files view shows of the icon file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IconTab {
    #[default]
    Pictures,
    Names,
    Settings,
}

/// The icon file's names and settings being edited in the Files view.
pub struct IconNames {
    pub path: String,
    pub language: usize,
    pub titles: Vec<citrustool_texture::smdh::Title>,
    pub saved: Vec<citrustool_texture::smdh::Title>,
    pub settings: citrustool_texture::smdh::Settings,
    pub settings_saved: citrustool_texture::smdh::Settings,
    pub status: Option<Status>,
}

impl IconNames {
    /// Whether something here is not in the file yet.
    pub fn unsaved(&self) -> bool {
        self.titles != self.saved || self.settings != self.settings_saved
    }
}

impl TexturePane {
    pub fn open(project: &std::path::Path) -> Result<TexturePane, String> {
        Ok(TexturePane {
            project: project.to_path_buf(),
            textures: TextureProject::open(project).map_err(|e| e.to_string())?,
            open: None,
            load_error: None,
            wrote: false,
            expert: false,
            tab: ImageTab::Channels,
            used_by: None,
            exported: None,
            checked: None,
            names: None,
            font_char: String::new(),
            font_widths: None,
            font_status: None,
        })
    }

    fn stamp(&self, path: &str) -> Option<std::time::SystemTime> {
        // a member changes with the file that holds it
        let file = path.split_once("::").map_or(path, |(file, _)| file);
        std::fs::metadata(self.project.join(file))
            .and_then(|m| m.modified())
            .ok()
    }

    /// Shows the file at `path`, decoding it once, and again when it changed on disk.
    pub fn choose(&mut self, path: &str) {
        let stamp = self.stamp(path);
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.path == path && o.stamp == stamp)
            || self.load_error.as_ref().is_some_and(|(p, _)| p == path)
        {
            return;
        }
        // the same file read again keeps what the user chose
        let kept = self.open.take().filter(|o| o.path == path);
        if kept.is_none() {
            // the last line was about another file
            self.exported = None;
            self.checked = None;
            self.font_char.clear();
            self.font_widths = None;
            self.font_status = None;
        }
        match self.textures.images(path) {
            Ok(images) => {
                self.load_error = None;
                let mut open = OpenTextures {
                    path: path.to_string(),
                    holder: self.textures.holder(path).ok(),
                    stamp,
                    changed: self.textures.changed(path),
                    pane_alpha: true,
                    pane_big: None,
                    alpha_only: false,
                    sizes: None,
                    thumbs: images.iter().map(|_| None).collect(),
                    images,
                    selected: 0,
                    channel: Channel::Rgba,
                    zoom: 2.0,
                    level: 0,
                    levels: None,
                    big: None,
                    stored: None,
                    sections: None,
                    histogram: None,
                    channel_thumbs: None,
                    compare: HashMap::new(),
                    pixel_zoom: 16.0,
                    pinned: None,
                    pinned_of: (0, 0),
                    pixels: None,
                };
                if let Some(old) = kept {
                    open.selected = old.selected.min(open.images.len().saturating_sub(1));
                    (open.channel, open.zoom, open.level, open.pane_alpha) =
                        (old.channel, old.zoom, old.level, old.pane_alpha);
                    open.alpha_only = old.alpha_only;
                    open.pixel_zoom = old.pixel_zoom;
                    // the pinned pixel stays while its image, level and place still exist
                    let (image, level) = old.pinned_of;
                    let fits = |(x, y): (usize, usize)| {
                        open.images.get(image).is_some_and(|(e, _)| {
                            level < e.levels
                                && x < (e.width >> level).max(1)
                                && y < (e.height >> level).max(1)
                        })
                    };
                    if old.pinned.is_some_and(fits) {
                        (open.pinned, open.pinned_of) = (old.pinned, old.pinned_of);
                    }
                }
                self.open = Some(open);
            }
            Err(err) => {
                self.open = None;
                self.load_error = Some((path.to_string(), err.to_string()));
            }
        }
    }

    /// The selected texture's image at the chosen level, decoded once per image.
    pub fn level_image(&mut self) -> Option<&Rgba> {
        let (whole, stale) = {
            let open = self.open.as_ref()?;
            let (entry, _) = open.images.get(open.selected)?;
            let stale = open
                .levels
                .as_ref()
                .is_none_or(|(i, _)| *i != open.selected);
            (open.level == 0 || entry.levels <= 1, stale)
        };
        if !whole && stale {
            let open = self.open.as_mut()?;
            let name = open.images.get(open.selected)?.0.name.clone();
            let levels = self.textures.levels(&open.path, &name).unwrap_or_default();
            open.levels = Some((open.selected, levels));
        }
        let open = self.open.as_ref()?;
        let image = open.images.get(open.selected).map(|(_, image)| image);
        if whole {
            return image;
        }
        let levels = &open.levels.as_ref()?.1;
        levels.get(open.level as usize).or(levels.first()).or(image)
    }

    /// The open file as stored and its size on disk, read once.
    pub fn stored(&mut self) -> Option<&(StoredFile, u64)> {
        let open = self.open.as_mut()?;
        if open.stored.is_none() {
            let disk = std::fs::metadata(self.project.join(&open.path)).map_or(0, |m| m.len());
            open.stored = Some(
                self.textures
                    .stored(&open.path)
                    .map(|s| (s, disk))
                    .map_err(|e| e.to_string()),
            );
        }
        self.open.as_ref()?.stored.as_ref()?.as_ref().ok()
    }

    /// Why the open file's stored bytes cannot be read, if they cannot.
    pub fn stored_error(&self) -> Option<&str> {
        self.open
            .as_ref()?
            .stored
            .as_ref()?
            .as_ref()
            .err()
            .map(String::as_str)
    }

    /// The chosen image level's histogram and counts, made once per image and level.
    pub fn stats(&mut self) -> Option<&ImageStats> {
        let key = self.open.as_ref().map(|o| (o.selected, o.level))?;
        let stale = self
            .open
            .as_ref()
            .is_some_and(|o| o.histogram.as_ref().is_none_or(|(k, _)| *k != key));
        if stale {
            let stats = Box::new(ImageStats::of(self.level_image()?));
            self.open.as_mut()?.histogram = Some((key, stats));
        }
        self.open
            .as_ref()?
            .histogram
            .as_ref()
            .map(|(_, s)| s.as_ref())
    }

    /// The open file's sections (by offset), found once.
    pub fn sections(&mut self) -> Option<&[Section]> {
        if self.open.as_ref()?.sections.is_none() {
            let sections = citrustool_texture::inspect::sections(&self.stored()?.0.bytes);
            self.open.as_mut()?.sections = Some(sections);
        }
        self.open.as_ref()?.sections.as_deref()
    }

    /// Starts "Compare encodings" for the selected image (level 0): on a thread with `threads`.
    pub fn compare(&mut self, threads: bool) {
        self.compare_with(threads, |image, go_on| {
            citrustool_texture::inspect::compare_encodings_while(image, &GPU_FORMATS, go_on)
        });
    }

    /// Runs `work` on the selected image as "Compare encodings" does. `work` asks its second
    /// argument whether to go on and gives None once told to stop. A panic in it ends the run
    /// with an error, so the view never waits for it.
    pub fn compare_with(
        &mut self,
        threads: bool,
        work: impl FnOnce(&Rgba, &dyn Fn() -> bool) -> Option<Vec<Candidate>> + Send + 'static,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some((_, image)) = open.images.get(open.selected) else {
            return;
        };
        let image = image.clone();
        let slot = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        // a run before on this image is dropped, which cancels it
        open.compare.insert(
            open.selected,
            Comparison {
                slot: slot.clone(),
                cancel: cancel.clone(),
            },
        );
        let run = move || {
            let go_on = || !cancel.load(Ordering::Relaxed);
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&image, &go_on)))
                    .map_err(|_| "the encoder stopped on this image".to_string());
            let result = match result {
                Ok(Some(candidates)) => Ok(candidates),
                // cancelled: nobody waits for it
                Ok(None) => return,
                Err(err) => Err(err),
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some(result);
            }
        };
        if threads {
            std::thread::spawn(run);
        } else {
            run();
        }
    }

    /// The selected image's comparison: None when none ran for it, Some(None) while it runs.
    pub fn comparison(&self) -> Option<Option<Compared>> {
        let open = self.open.as_ref()?;
        let run = open.compare.get(&open.selected)?;
        // a poisoned lock means the worker died: say so rather than wait
        Some(match run.slot.lock() {
            Ok(s) => s.clone(),
            Err(_) => Some(Err("the encoder stopped on this image".into())),
        })
    }

    /// Whether a comparison of the selected image is still running.
    pub fn comparing(&self) -> bool {
        self.open
            .as_ref()
            .and_then(|o| o.compare.get(&o.selected))
            .is_some_and(|run| run.slot.lock().is_ok_and(|s| s.is_none()))
    }

    /// Pixel (`x`, `y`) of the chosen level as stored: None when the file keeps its pixels in
    /// a way the view does not trace (icons, fonts, particles, banners, patterns).
    pub fn pixel(&mut self, x: usize, y: usize) -> Option<PinnedPixel> {
        let (selected, level, format, visible, bch) = self.open.as_ref().and_then(|o| {
            o.images.get(o.selected).map(|(e, _)| {
                (
                    o.selected,
                    o.level.min(e.levels.saturating_sub(1)),
                    e.format,
                    (e.width, e.height),
                    o.holder.is_some_and(|h| h.is_bch()),
                )
            })
        })?;
        let (stored, _) = self.stored()?;
        let image = (*stored.images.get(selected)?)?;
        let ((w, h), before) = pica::stored_level(bch, format, image.width, image.height, level);
        // a BCH level under a whole tile is not traced pixel by pixel
        if w == 0 || h == 0 || w % 8 != 0 || h % 8 != 0 {
            return None;
        }
        let start = image.offset + before;
        // the grid shows the visible image: a turned BFLIM (one level) keeps that pixel elsewhere
        let (x, y) = if image.swizzle == Swizzle::None {
            (x, y)
        } else {
            if x >= visible.0 || y >= visible.1 {
                return None;
            }
            image.stored_at(x, y)
        };
        let source = citrustool_texture::inspect::pixel_source(
            format,
            stored.bytes.get(start..)?,
            w,
            h,
            x,
            y,
        )?;
        Some(PinnedPixel {
            file_offset: start + source.offset,
            source,
        })
    }

    /// Every stored size of the selected image, the largest first.
    pub fn selected_levels(&mut self) -> Vec<Rgba> {
        let textures = &self.textures;
        let Some(open) = self.open.as_mut() else {
            return Vec::new();
        };
        let Some((entry, image)) = open.images.get(open.selected) else {
            return Vec::new();
        };
        if entry.levels <= 1 {
            return vec![image.clone()];
        }
        if open
            .levels
            .as_ref()
            .is_none_or(|(i, _)| *i != open.selected)
        {
            let levels = textures.levels(&open.path, &entry.name).unwrap_or_default();
            open.levels = Some((open.selected, levels));
        }
        match open.levels.as_ref() {
            Some((_, levels)) if !levels.is_empty() => levels.clone(),
            _ => vec![image.clone()],
        }
    }

    /// Replaces the selected image with the PNG at `png`, which must have its size: the file
    /// keeps the image's format and its number of sizes, the smaller ones made again from it.
    pub fn replace_png(&mut self, png: &std::path::Path) {
        let Some((path, entry)) = self.open.as_ref().and_then(|o| {
            o.images
                .get(o.selected)
                .map(|(e, _)| (o.path.clone(), e.clone()))
        }) else {
            return;
        };
        let result = folder::read_png(png)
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
                    .replace(&path, &[(entry.clone(), image)])
                    .map_err(|e| e.to_string())
            });
        self.exported = Some(match result {
            Ok(()) => {
                self.wrote = true;
                if let Some(open) = self.open.as_mut() {
                    open.stamp = None;
                }
                self.choose(&path);
                let again = if entry.levels > 1 {
                    ", its smaller sizes made again"
                } else {
                    ""
                };
                Status::Info(format!(
                    "Replaced {} as {}{again}; Restore original brings the file back",
                    entry.name,
                    entry.format.name()
                ))
            }
            Err(err) => Status::Error(format!("Not replaced: {err}")),
        });
    }

    /// Writes the selected image, full size, as the PNG at `out`.
    pub fn save_png(&mut self, out: &std::path::Path) {
        let Some(image) = self
            .open
            .as_ref()
            .and_then(|o| o.images.get(o.selected).map(|(_, i)| i.clone()))
        else {
            return;
        };
        self.exported = Some(match folder::write_png(out, &image) {
            Ok(()) => Status::Info(format!("Saved {}", out.display())),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Writes every stored size of the selected image into the folder `out`, one PNG each
    /// ("bark_level1.png", …); PNGs of those names already there are left alone.
    pub fn save_sizes(&mut self, out: &std::path::Path) {
        let Some(name) = self
            .open
            .as_ref()
            .and_then(|o| o.images.get(o.selected).map(|(e, _)| file_stem(&e.name)))
        else {
            return;
        };
        let levels = self.selected_levels();
        let files: Vec<PathBuf> = (1..=levels.len())
            .map(|n| out.join(format!("{name}_level{n}.png")))
            .collect();
        if let Some(there) = files.iter().find(|f| f.exists()) {
            self.exported = Some(Status::Error(format!(
                "Not saved: {} is already there; choose another folder",
                there.display()
            )));
            return;
        }
        let set: Vec<(String, Rgba)> = (1..=levels.len())
            .map(|n| format!("{name}_level{n}.png"))
            .zip(levels.iter().cloned())
            .collect();
        let result = save_set(out, &set);
        self.exported = Some(match result {
            Ok(()) => Status::Info(format!(
                "Saved {} to {}",
                count(levels.len(), "size", "sizes"),
                out.display()
            )),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Puts the open file back as unpacked and shows it again.
    pub fn restore(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        self.names = None;
        self.wrote = true;
        let textures = &self.textures;
        let said =
            citrustool::front::restore_said_by(&textures.root, &path, "CitrusTool-Texture", || {
                citrustool::front::texture::restore(textures, &path)
            });
        self.exported = Some(match said {
            Ok(line) => Status::Info(line.trim().to_string()),
            Err(err) => Status::Error(format!("Not restored: {err}")),
        });
        if let Some(open) = self.open.as_mut() {
            open.stamp = None;
        }
        self.choose(&path);
    }

    /// Finds the typed character in the open font; a character it lacks can be added.
    pub fn font_find(&mut self, path: &str) {
        let code = self.font_code();
        self.font_widths = code.and_then(|code| {
            let list = self.textures.font_characters(path).ok()?;
            list.into_iter()
                .find(|e| e.0 == code)
                .map(|(_, glyph, w)| (glyph, w))
        });
    }

    fn font_code(&self) -> Option<u16> {
        let mut chars = self.font_char.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        u16::try_from(u32::from(c)).ok()
    }

    /// Writes the found character's widths.
    pub fn font_save_widths(&mut self, path: &str) {
        let Some((glyph, widths)) = self.font_widths else {
            return;
        };
        let result = self
            .textures
            .font_with_widths(path, glyph, widths)
            .and_then(|(old, new)| self.textures.save_font(path, &old, &new));
        self.font_status = Some(match result {
            Ok(_) => Status::Info("Saved; Restore original brings the file back".into()),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
        self.choose(path);
    }

    /// Adds the typed character from a PNG of a cell's size.
    pub fn font_add(&mut self, path: &str, png: &std::path::Path) {
        let Some(code) = self.font_code() else {
            self.font_status = Some(Status::Error("Type one character first".into()));
            return;
        };
        let result = folder::read_png(png).and_then(|cell| {
            let width = u8::try_from(cell.width).unwrap_or(u8::MAX);
            let widths = citrustool_texture::bcfnt::Widths {
                left: 0,
                glyph: width,
                advance: width,
            };
            let (old, new) = self
                .textures
                .font_with_character(path, code, &cell, widths)?;
            self.textures.save_font(path, &old, &new)
        });
        self.font_status = Some(match result {
            Ok(_) => Status::Info("Added; Restore original brings the file back".into()),
            Err(err) => Status::Error(format!("Not added: {err}")),
        });
        self.font_find(path);
        self.choose(path);
    }

    /// The icon file's names, read when first asked for.
    pub fn names(&mut self, path: &str) -> Option<&mut IconNames> {
        if self.names.as_ref().is_none_or(|n| n.path != path) {
            let titles = self.textures.titles(path).ok()?;
            let settings = self.textures.icon_settings(path).ok()?;
            self.names = Some(IconNames {
                path: path.to_string(),
                language: 1,
                saved: titles.clone(),
                titles,
                settings,
                settings_saved: settings,
                status: None,
            });
        }
        self.names.as_mut()
    }

    /// Writes the names that changed.
    pub fn save_names(&mut self) {
        let Some(names) = self.names.as_mut() else {
            return;
        };
        let changes: Vec<_> = names
            .titles
            .iter()
            .enumerate()
            .filter(|(i, t)| names.saved.get(*i) != Some(*t))
            .map(|(i, t)| (i, t.clone()))
            .collect();
        names.status = Some(match self.textures.save_titles(&names.path, &changes) {
            Ok(_) => {
                self.wrote = true;
                names.saved = names.titles.clone();
                Status::Info("Saved to the project; Restore original brings the file back".into())
            }
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Writes the icon file's settings that changed here.
    pub fn save_icon_settings(&mut self) {
        let Some(names) = self.names.as_mut() else {
            return;
        };
        let (textures, path) = (&self.textures, names.path.as_str());
        let saved = textures.icon_settings(path).and_then(|now| {
            let new = now.with_change(&names.settings_saved, &names.settings);
            textures.save_icon_settings(path, &new).map(|_| new)
        });
        names.status = Some(match saved {
            Ok(new) => {
                self.wrote = true;
                (names.settings, names.settings_saved) = (new, new);
                Status::Info("Saved to the project; Restore original brings the file back".into())
            }
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// The open file's own folder in "<project> textures" next to the project.
    pub fn file_folder(&self) -> Option<PathBuf> {
        let open = self.open.as_ref()?;
        let name = self
            .project
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
        let file = open.path.rsplit('/').next().unwrap_or(&open.path);
        Some(
            self.project
                .parent()
                .unwrap_or(&self.project)
                .join(format!("{name} textures"))
                .join(file),
        )
    }

    /// Exports the open file's textures to [`TexturePane::file_folder`]; a folder that is not
    /// empty is left alone.
    pub fn export_file(&mut self) {
        let (Some(open), Some(out)) = (self.open.as_ref(), self.file_folder()) else {
            return;
        };
        if out.exists() && std::fs::read_dir(&out).is_ok_and(|mut d| d.next().is_some()) {
            self.exported = Some(Status::Error(format!(
                "{} is not empty: its PNGs may hold your edits; import or move them first",
                out.display()
            )));
            return;
        }
        let filter = Filter {
            prefix: Some(open.path.clone()),
            only_changed: false,
            romfs: None,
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

    /// Imports the changed PNGs of [`TexturePane::file_folder`]: a check first (kept in
    /// `checked`), then with `apply` the writing, after which the file is shown again.
    pub fn import_file(&mut self, apply: bool) {
        let (Some(path), Some(folder)) = (
            self.open.as_ref().map(|o| o.path.clone()),
            self.file_folder(),
        ) else {
            return;
        };
        self.checked = None;
        if !folder.join("textures.toml").is_file() {
            self.exported = Some(Status::Error(format!(
                "Nothing to import: Export this file first, edit its PNGs in {}, then Import",
                folder.display()
            )));
            return;
        }
        let report = match folder::import(&self.textures, &folder, apply, &Default::default()) {
            Ok(report) => report,
            Err(err) => {
                self.exported = Some(Status::Error(format!("Not imported: {err}")));
                return;
            }
        };
        let changes = count(report.changes.len(), "change", "changes");
        let mut line = if apply {
            format!("Imported {changes}; the mipmaps were rebuilt")
        } else if report.changes.is_empty() {
            format!("No changed PNGs in {}", folder.display())
        } else {
            format!(
                "{changes} ready: {}",
                report
                    .changes
                    .iter()
                    .map(|c| c.1.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        for (png, why) in &report.refused {
            line.push_str(&format!("\nrefused: {png}: {why}"));
        }
        self.exported = Some(if report.refused.is_empty() {
            Status::Info(line)
        } else {
            Status::Error(line)
        });
        if apply {
            self.wrote = true;
            if let Some(open) = self.open.as_mut() {
                open.stamp = None;
            }
            self.choose(&path);
        } else if !report.changes.is_empty() {
            self.checked = Some((path, report));
        }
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
    /// Only this RomFS folder ("Fish"); all when empty.
    pub only_folder: String,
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
    /// An icon file with names or settings not saved, if any.
    pub fn unsaved_names(&self) -> Option<String> {
        self.texture_panes.iter().find_map(|t| {
            t.names
                .as_ref()
                .filter(|n| n.unsaved())
                .map(|n| n.path.clone())
        })
    }

    /// The selected project's texture pane, opened when first needed.
    pub fn texture_pane(&mut self) -> Option<&mut TexturePane> {
        let project = self.text_project()?;
        if !self.texture_panes.iter().any(|t| t.project == project) {
            let pane = TexturePane::open(&project).ok()?;
            // names and settings not saved are never dropped
            while self.texture_panes.len() >= PANES {
                let Some(old) = self
                    .texture_panes
                    .iter()
                    .position(|t| t.names.as_ref().is_none_or(|n| !n.unsaved()))
                else {
                    break;
                };
                self.texture_panes.remove(old);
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
            romfs: Some(self.texture_card.only_folder.trim().to_string()).filter(|f| !f.is_empty()),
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
            if report.garcs_left > 0 {
                let left = citrustool::front::texture::garcs_left(report.garcs_left);
                line.push_str(&format!("; {left}"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_texture::testing::{flim_bytes, project_with};

    /// For a turned BFLIM the pinned pixel is the visible one: its colour, offset and bytes all
    /// describe the pixel the grid shows at (x, y).
    #[test]
    fn a_turned_bflims_pinned_pixel_is_the_visible_one() {
        for swizzle in [4, 8] {
            let path = "0000/romfs/ui/a.bflim";
            let dir = project_with(&[(path, flim_bytes(5, 20, Format::Rgba8, swizzle))]);
            let mut pane = TexturePane::open(dir.path()).unwrap();
            pane.choose(path);
            let image = pane.open.as_ref().unwrap().images[0].1.clone();
            let bytes = std::fs::read(dir.path().join(path)).unwrap();
            for (x, y) in [(0, 0), (4, 0), (0, 19), (3, 11)] {
                let pinned = pane.pixel(x, y).unwrap();
                assert_eq!(pinned.source.rgba, image.get(x, y), "{swizzle} ({x}, {y})");
                let at = pinned.file_offset;
                assert_eq!(&bytes[at..at + 4], &pinned.source.bytes[..], "{swizzle}");
                let [r, g, b, a] = image.get(x, y);
                // RGBA8 is stored A, B, G, R
                assert_eq!(pinned.source.bytes, [a, b, g, r], "{swizzle} ({x}, {y})");
            }
            assert!(pane.pixel(5, 0).is_none(), "outside the visible image");
        }
    }
}
