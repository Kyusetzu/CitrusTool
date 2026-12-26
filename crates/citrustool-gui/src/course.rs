//! The map of a course layout (KMP) in the text pane: the tables' text laid out as entries that
//! can be moved, added and taken away. Every finished change goes into that text, so saving,
//! restoring and what is not saved are those of the tables.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use citrustool::front::course;
use citrustool_model::ground::{Ground, Window};
use citrustool_text::course::edit::{Edit, Layer, Place};
use citrustool_text::course::to_text;
use eframe::egui::{self, ColorImage};

use crate::state::Status;
use crate::text::TextPane;

/// The most steps that can be taken back.
const MAX_UNDO: usize = 100;
/// The most and the least a pixel is long on the course.
const PIXEL: std::ops::RangeInclusive<f32> = 0.02..=2000.0;

/// A place of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub layer: Layer,
    pub n: usize,
    /// Which of its places: a checkpoint has two ends.
    pub place: usize,
}

/// A place being dragged.
#[derive(Debug, Clone, Copy)]
struct Drag {
    spot: Spot,
    from: Place,
    /// Where on the course the pointer took hold of it.
    held: [f32; 2],
    /// How high above the ground it was.
    above: Option<f32>,
}

/// What the course has around its layout.
struct Around {
    ground: Option<Arc<Ground>>,
    names: HashMap<u16, String>,
}

/// A map asked for or drawn: its window, and whether it lies on dark ground.
type Asked = (Window, bool);

/// Draws the ground: the newest window asked for wins, and at most one thread runs.
#[derive(Default)]
struct Desk {
    busy: bool,
    next: Option<Asked>,
    done: Option<(Asked, ColorImage)>,
}

/// The map of the course layout open in the text pane.
pub struct CourseMap {
    pub path: String,
    /// The text the entries come from.
    text: String,
    /// The entries, or why the text has none.
    pub edit: Result<Edit, String>,
    undo: Vec<String>,
    redo: Vec<String>,
    around: Option<Around>,
    coming: Option<Receiver<Around>>,
    pub layers: BTreeSet<Layer>,
    /// x and z in the middle of the view, and how long a pixel is; None: all of the course.
    pub view: Option<([f32; 2], f32)>,
    pub chosen: Option<Spot>,
    /// Whether what is dragged keeps its height above the ground.
    pub follow: bool,
    drag: Option<Drag>,
    /// A field that is being typed in: whose, which column, what.
    pub typed: Option<(Spot, &'static str, String)>,
    pub status: Option<Status>,
    /// Why what was typed last was not taken over, until the course changes.
    refused: Option<String>,
    desk: Arc<Mutex<Desk>>,
    asked: Option<Asked>,
    drawn: Option<(Asked, egui::TextureHandle)>,
}

impl CourseMap {
    /// The map of the layout at `path` in the project at `root`; its ground is read off the UI
    /// thread when `wake` is there to say so.
    pub fn new(root: PathBuf, path: &str, wake: Option<egui::Context>) -> CourseMap {
        let (send, coming) = channel();
        let of = path.to_string();
        let threads = wake.is_some();
        let work = move || {
            // a file that cannot be handled is no ground, not the end of the view
            let around = std::panic::catch_unwind(|| Around {
                ground: course::ground_of(&root, &of).map(Arc::new),
                names: course::object_names(&root, &of),
            });
            let _ = send.send(around.unwrap_or(Around {
                ground: None,
                names: HashMap::new(),
            }));
            if let Some(ctx) = wake {
                ctx.request_repaint();
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
        }
        CourseMap {
            path: path.to_string(),
            text: String::new(),
            edit: Err(String::new()),
            undo: Vec::new(),
            redo: Vec::new(),
            around: None,
            coming: Some(coming),
            layers: course::AT_FIRST.into(),
            view: None,
            chosen: None,
            follow: true,
            drag: None,
            typed: None,
            status: None,
            refused: None,
            desk: Arc::default(),
            asked: None,
            drawn: None,
        }
    }

    /// Takes what the thread read of the course.
    pub fn arrive(&mut self) {
        if let Some(around) = self.coming.as_ref().and_then(|c| c.try_recv().ok()) {
            self.around = Some(around);
            self.coming = None;
            self.asked = None;
        }
    }

    /// Whether the ground is still being read.
    pub fn waits(&self) -> bool {
        self.coming.is_some()
    }

    pub fn ground(&self) -> Option<&Arc<Ground>> {
        self.around.as_ref()?.ground.as_ref()
    }

    /// What an entry is called, where the game has a name for it.
    pub fn name(&self, layer: Layer, n: usize) -> Option<&str> {
        let edit = self.edit.as_ref().ok()?;
        let id = (layer == Layer::Objects).then(|| edit.number(layer, n, "object"))??;
        let names = &self.around.as_ref()?.names;
        names.get(&u16::try_from(id).ok()?).map(String::as_str)
    }

    /// How many entries there are like the chosen one, while that is there.
    fn like_chosen(&self) -> Option<usize> {
        let (edit, s) = (self.edit.as_ref().ok()?, self.chosen?);
        edit.place(s.layer, s.n, s.place)?;
        Some(edit.count(s.layer))
    }

    /// Takes over other entries. With more or fewer of a kind the chosen number may mean another
    /// one now: then none is chosen.
    fn take(&mut self, edit: Result<Edit, String>) {
        let before = self.like_chosen();
        self.edit = edit;
        self.drag = None;
        self.typed = None;
        self.status = None;
        self.refused = None;
        if before.is_none() || self.like_chosen() != before {
            self.chosen = None;
        }
    }

    /// Why what was typed last is not in `text`, if nothing else has changed since.
    pub fn refused(&self, text: &str) -> Option<&str> {
        self.refused.as_deref().filter(|_| self.text == text)
    }

    /// The file is written with `text`, or put back: why what was typed last is not in it, if the
    /// course has not changed since. Nothing else that went wrong before counts any more.
    pub fn take_refused(&mut self, text: &str) -> Option<String> {
        self.status = None;
        self.refused.take().filter(|_| self.text == text)
    }

    /// Takes over `text`, which `read` makes entries of, where it is another one than before.
    fn follow_text(&mut self, text: &str, read: impl FnOnce(&str) -> Result<Edit, String>) {
        if self.text == text && self.edit.is_ok() {
            return;
        }
        if self.text != text {
            if !self.text.is_empty() {
                self.keep();
            }
            self.text = text.to_string();
        } else if self.edit.as_ref().is_err_and(|why| !why.is_empty()) {
            // it could not be read before either
            return;
        }
        self.take(read(text));
    }

    /// Keeps the text there is for taking a step back.
    fn keep(&mut self) {
        self.undo.push(self.text.clone());
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Makes the entries as they are now the text; whether that is another one.
    fn commit(&mut self) -> bool {
        let Ok(edit) = &self.edit else {
            return false;
        };
        let text = edit.bytes().and_then(|b| to_text(&b));
        match text {
            Ok(text) if text == self.text => false,
            Ok(text) => {
                self.keep();
                self.text = text;
                self.status = None;
                self.refused = None;
                true
            }
            Err(e) => {
                self.status = Some(Status::Error(e.to_string()));
                false
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The window of the view on `size` pixels.
    pub fn window(&self, size: [usize; 2]) -> Window {
        let [width, height] = size;
        match (self.view, &self.edit) {
            (Some((middle, pixel)), _) => Window {
                from: [
                    middle[0] - pixel * width as f32 / 2.0,
                    middle[1] - pixel * height as f32 / 2.0,
                ],
                pixel,
                width,
                height,
            },
            (None, Ok(edit)) => {
                let (low, high) = course::extent(edit, self.ground().map(|g| &**g));
                Window::around(low, high, width, height)
            }
            (None, Err(_)) => Window::around([-1000.0; 2], [1000.0; 2], width, height),
        }
    }

    /// Shows `window` from now on.
    pub fn look(&mut self, window: Window) {
        let pixel = window.pixel.clamp(*PIXEL.start(), *PIXEL.end());
        let middle = [
            window.from[0] + window.pixel * window.width as f32 / 2.0,
            window.from[1] + window.pixel * window.height as f32 / 2.0,
        ];
        if middle.iter().all(|v| v.is_finite() && v.abs() < 1e7) {
            self.view = Some((middle, pixel));
        }
    }

    /// Asks for the ground of `window`, and gives the newest one drawn with the window it shows.
    pub fn picture(
        &mut self,
        ctx: &egui::Context,
        window: Window,
        dark: bool,
        threads: bool,
    ) -> Option<(Window, egui::TextureHandle)> {
        let wanted = (window, dark);
        if let Some(ground) = self.ground().cloned()
            && self.asked != Some(wanted)
        {
            self.asked = Some(wanted);
            self.ask(ground, wanted, threads.then(|| ctx.clone()));
        }
        let done = self.desk.lock().ok().and_then(|mut d| d.done.take());
        if let Some((asked, image)) = done {
            let options = egui::TextureOptions::LINEAR;
            match &mut self.drawn {
                Some((of, t)) => {
                    *of = asked;
                    t.set(image, options);
                }
                None => {
                    let texture = ctx.load_texture("course-map", image, options);
                    self.drawn = Some((asked, texture));
                }
            }
        }
        // one for the other theme is no ground to lie on
        self.drawn
            .as_ref()
            .filter(|d| d.0.1 == dark)
            .map(|((window, _), t)| (*window, t.clone()))
    }

    fn ask(&self, ground: Arc<Ground>, wanted: Asked, wake: Option<egui::Context>) {
        let Ok(mut desk) = self.desk.lock() else {
            return;
        };
        desk.next = Some(wanted);
        if std::mem::replace(&mut desk.busy, true) {
            return;
        }
        drop(desk);
        let threads = wake.is_some();
        let shared = self.desk.clone();
        let work = move || {
            loop {
                let Ok(mut desk) = shared.lock() else { return };
                let Some(next) = desk.next.take() else {
                    desk.busy = false;
                    return;
                };
                drop(desk);
                let (window, dark) = next;
                let image = ground.draw(window, dark);
                let bytes: Vec<u8> = image.pixels.iter().flatten().copied().collect();
                let size = [image.width, image.height];
                let image = ColorImage::from_rgba_unmultiplied(size, &bytes);
                if let Ok(mut desk) = shared.lock()
                    && size[0] > 0
                {
                    desk.done = Some((next, image));
                }
                if let Some(ctx) = &wake {
                    ctx.request_repaint();
                }
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
        }
    }

    /// The place nearest to x and z within `reach`, of the layers shown; the chosen entry's come
    /// first, among them those only it shows.
    pub fn nearest(&self, x: f32, z: f32, reach: f32) -> Option<Spot> {
        let edit = self.edit.as_ref().ok()?;
        let away = |s: Spot| {
            let p = edit.place(s.layer, s.n, s.place)?;
            let far = (p.x - x).hypot(p.z - z);
            (far <= reach).then_some((far, s))
        };
        let nearest = |spots: &mut dyn Iterator<Item = Spot>| {
            let near = spots.filter_map(away);
            near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|n| n.1)
        };
        if let Some(c) = self.chosen {
            let places = (0..c.layer.places()).map(|place| Spot { place, ..c });
            if let Some(s) = nearest(&mut places.into_iter()) {
                return Some(s);
            }
        }
        let shown = self.layers.iter().flat_map(|&layer| {
            let places = if layer == Layer::Checkpoints { 2 } else { 1 };
            (0..edit.count(layer))
                .flat_map(move |n| (0..places).map(move |place| Spot { layer, n, place }))
        });
        nearest(&mut shown.into_iter())
    }

    /// Takes hold of a place, with the pointer at `held` on the course.
    pub fn grab(&mut self, spot: Spot, held: [f32; 2]) {
        self.chosen = Some(spot);
        let Some(from) =
            (self.edit.as_ref().ok()).and_then(|e| e.place(spot.layer, spot.n, spot.place))
        else {
            return;
        };
        let above = from.y.and_then(|y| {
            let floor = self.ground()?.under(from.x, from.z, y)?;
            Some(y - floor)
        });
        self.drag = Some(Drag {
            spot,
            from,
            held,
            above,
        });
    }

    pub fn drags(&self) -> bool {
        self.drag.is_some()
    }

    /// Moves what is held as far as the pointer has gone, which is at `to` on the course now.
    pub fn drag_to(&mut self, to: [f32; 2]) {
        let Some(Drag {
            spot,
            from,
            held,
            above,
        }) = self.drag
        else {
            return;
        };
        let (x, z) = (from.x + to[0] - held[0], from.z + to[1] - held[1]);
        let mut y = from.y;
        if self.follow
            && let (Some(old), Some(above)) = (from.y, above)
            && let Some(floor) = self.ground().and_then(|g| g.height(x, z, old - above))
        {
            y = Some(floor + above);
        }
        if let Ok(edit) = &mut self.edit {
            edit.move_to(spot.layer, spot.n, spot.place, Place { x, y, z });
        }
    }
}

impl TextPane {
    /// The map of the open course layout, up to date with its text.
    pub fn course_map(&mut self, wake: Option<egui::Context>) -> Option<&mut CourseMap> {
        let open = self.plain.as_ref()?;
        if self.map.as_ref().is_none_or(|m| m.path != open.path) {
            self.map = Some(CourseMap::new(self.project.clone(), &open.path, wake));
        }
        let map = self.map.as_mut()?;
        map.arrive();
        let text = &self.text;
        map.follow_text(&open.text, |new| {
            text.course_with(&open.path, new).map_err(|e| e.to_string())
        });
        self.map.as_mut()
    }

    /// Runs a change on the entries of the open course and takes it into the text.
    pub fn change_course<T>(
        &mut self,
        change: impl FnOnce(&mut Edit) -> Result<T, citrustool_text::TextError>,
    ) -> Option<T> {
        let map = self.map.as_mut()?;
        let edit = map.edit.as_mut().ok()?;
        let result = match change(edit) {
            Ok(done) => Some(done),
            Err(e) => {
                map.status = Some(Status::Error(e.to_string()));
                None
            }
        };
        if result.is_some() {
            (map.status, map.refused) = (None, None);
            self.course_changed();
        }
        result
    }

    /// Takes what was typed for the value `name` of an entry into the open course.
    pub fn set_course_value(&mut self, spot: Spot, name: &str, text: &str) {
        let set = self.change_course(|e| e.set(spot.layer, spot.n, name, text));
        if set.is_none()
            && let Some(map) = &mut self.map
            && let Some(Status::Error(why)) = &map.status
        {
            map.refused = Some(why.clone());
        }
    }

    /// Takes over what is typed in a field beside the map, before its place is left.
    pub fn settle_course(&mut self) {
        let Some(map) = self.map.as_mut() else { return };
        // never into entries older than the text
        let current =
            (self.plain.as_ref()).is_some_and(|p| p.path == map.path && p.text == map.text);
        if let Some((s, name, text)) = map.typed.take().filter(|_| current) {
            self.set_course_value(s, name, &text);
        }
    }

    /// Lets go of what is dragged: where it lies now goes into the text.
    pub fn drop_course(&mut self) {
        if let Some(map) = &mut self.map
            && map.drag.take().is_some()
        {
            self.course_changed();
        }
    }

    fn course_changed(&mut self) {
        if let (Some(map), Some(open)) = (&mut self.map, &mut self.plain)
            && map.path == open.path
            && map.commit()
        {
            open.text = map.text.clone();
            open.status = None;
        }
    }

    /// Takes the last step of the open course back, or with `again` the last one taken back.
    pub fn step_course(&mut self, again: bool) {
        let (Some(map), Some(open)) = (&mut self.map, &mut self.plain) else {
            return;
        };
        if map.path != open.path {
            return;
        }
        let step = if again {
            map.redo.pop()
        } else {
            map.undo.pop()
        };
        let Some(text) = step else {
            return;
        };
        let now = std::mem::replace(&mut map.text, text.clone());
        if again {
            map.undo.push(now);
        } else {
            map.redo.push(now);
        }
        map.take((self.text.course_with(&map.path, &text)).map_err(|e| e.to_string()));
        open.text = text;
        open.status = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_model::kcl;

    #[test]
    fn a_floor_overhead_is_no_ground_to_follow() {
        // the flat ground at 0, and over the corner of it a bridge at 50
        let mut c = kcl::read(&citrustool_model::testing::kcl_bytes(true)).unwrap();
        let bridge = c.prisms[0];
        c.vertices.push([0.0, 50.0, 0.0]);
        c.prisms.push(kcl::Prism {
            height: bridge.height / 2.0,
            vertex: c.vertices.len() as u16 - 1,
            ..bridge
        });
        let ground = Ground::new(&c);
        assert_eq!(ground.height(3.0, 3.0, 40.0), Some(50.0));
        assert_eq!(ground.height(13.0, 13.0, 40.0), Some(0.0));
        let mut map = CourseMap::new(PathBuf::from("nowhere"), "a.kmp", None);
        map.arrive();
        map.around = Some(Around {
            ground: Some(Arc::new(ground)),
            names: HashMap::new(),
        });
        let bytes = citrustool_text::testing::course_bytes(3100);
        map.edit = Ok(Edit::read(&bytes).unwrap());
        let spot = Spot {
            layer: Layer::Drivers,
            n: 0,
            place: 0,
        };
        let mut lands = |y: f32| {
            let (x, z) = (3.0, 3.0);
            let from = Place { x, y: Some(y), z };
            let edit = map.edit.as_mut().unwrap();
            edit.move_to(spot.layer, 0, 0, from);
            map.grab(spot, [x, z]);
            map.drag_to([13.0, 13.0]);
            let edit = map.edit.as_ref().unwrap();
            edit.place(spot.layer, 0, 0).unwrap().y.unwrap()
        };
        // between the two it stays as high over the road
        assert!((lands(40.0) - 40.0).abs() < 1e-3);
        // from the bridge it comes down to the road
        assert!((lands(52.0) - 2.0).abs() < 1e-3);
        assert!((lands(48.0) + 2.0).abs() < 1e-3);
    }
}
