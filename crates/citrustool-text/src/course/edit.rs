//! A course layout changed entry by entry, as a map does it: points are moved, added and taken
//! away, and what counts or names them follows.

use std::ops::Range;

use super::{
    AREAS, CAMERAS, CHECKPOINTS, Course, Field, GROUPED, LAYOUT, OBJECTS, RESPAWNS, ROUTE_POINT,
    ROUTES, Row, Value, bad, dangling, fields, read, shown, value, whole, write,
};
use crate::TextError;

/// How far from the entry it copies a new one lies where nothing says where to.
const ASIDE: f32 = 100.0;

/// What lies on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    Starts,
    Drivers,
    Items,
    Gliders,
    Checkpoints,
    Respawns,
    Objects,
    Routes,
    Areas,
    Cameras,
}

impl Layer {
    pub const ALL: [Layer; 10] = [
        Layer::Starts,
        Layer::Drivers,
        Layer::Items,
        Layer::Gliders,
        Layer::Checkpoints,
        Layer::Respawns,
        Layer::Objects,
        Layer::Routes,
        Layer::Areas,
        Layer::Cameras,
    ];

    /// The section of the entries; None for the points of the routes.
    fn section(self) -> Option<usize> {
        match self {
            Layer::Starts => Some(0),
            Layer::Drivers => Some(1),
            Layer::Items => Some(3),
            Layer::Gliders => Some(16),
            Layer::Checkpoints => Some(CHECKPOINTS),
            Layer::Respawns => Some(RESPAWNS),
            Layer::Objects => Some(OBJECTS),
            Layer::Routes => None,
            Layer::Areas => Some(AREAS),
            Layer::Cameras => Some(CAMERAS),
        }
    }

    /// The section of the groups the entries are cut into.
    fn groups(self) -> Option<usize> {
        match self.section() {
            None => Some(ROUTES),
            Some(s) => GROUPED.iter().find(|g| g.0 == s).map(|g| g.1),
        }
    }

    /// What the entries are called in the tables.
    pub fn title(self) -> &'static str {
        self.section()
            .map_or(ROUTE_POINT.title, |s| LAYOUT[s].title)
    }

    /// The columns of x, y and z (checkpoints have no height) for each place of an entry.
    fn columns(self) -> &'static [[&'static str; 3]] {
        match self {
            Layer::Checkpoints => &[["left x", "", "left z"], ["right x", "", "right z"]],
            Layer::Cameras => &[
                ["x", "y", "z"],
                ["target from x", "target from y", "target from z"],
                ["target to x", "target to y", "target to z"],
            ],
            _ => &[["x", "y", "z"]],
        }
    }

    /// How many places an entry has: a checkpoint its two ends, a camera itself and what it looks
    /// at first and last.
    pub fn places(self) -> usize {
        self.columns().len()
    }
}

/// A place on the map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub x: f32,
    /// None for a checkpoint: it stands as high as the course.
    pub y: Option<f32>,
    pub z: f32,
}

/// What names an entry of a section: the section, the column, and the numbers that stand for none.
type Link = (usize, &'static str, &'static [i64]);

/// The links to the entries of `section`.
fn links_to(section: usize) -> &'static [Link] {
    match section {
        RESPAWNS => &[(CHECKPOINTS, "respawn point", &[])],
        ROUTES => &[
            (OBJECTS, "route", &[-1]),
            (AREAS, "route", &[-1]),
            (CAMERAS, "route", &[-1]),
        ],
        CAMERAS => &[
            (AREAS, "camera", &[-1]),
            (CAMERAS, "next camera", &[254, 255]),
        ],
        _ => &[],
    }
}

/// A course layout that is being changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    course: Course,
}

impl Edit {
    /// Opens a layout; one that would not come back byte for byte is refused.
    pub fn read(b: &[u8]) -> Result<Edit, TextError> {
        let course = read(b)?;
        if write(&course)? != b {
            return Err(bad("this file would not come back as it is"));
        }
        Ok(Edit { course })
    }

    /// The layout as a file.
    pub fn bytes(&self) -> Result<Vec<u8>, TextError> {
        write(&self.course)
    }

    fn rows(&self, layer: Layer) -> &Vec<Row> {
        match layer.section() {
            Some(s) => &self.course.rows[s],
            None => &self.course.route_points,
        }
    }

    fn rows_mut(&mut self, layer: Layer) -> &mut Vec<Row> {
        match layer.section() {
            Some(s) => &mut self.course.rows[s],
            None => &mut self.course.route_points,
        }
    }

    pub fn count(&self, layer: Layer) -> usize {
        self.rows(layer).len()
    }

    fn names(&self, layer: Layer) -> Vec<&'static str> {
        match layer.section() {
            Some(s) => shown(s, self.course.version),
            None => ROUTE_POINT.fields.iter().map(|f| f.0).collect(),
        }
    }

    fn column(&self, layer: Layer, name: &str) -> Option<usize> {
        self.names(layer).iter().position(|n| *n == name)
    }

    /// The columns of a place of the entries of `layer`.
    fn at(&self, layer: Layer, place: usize) -> Option<[Option<usize>; 3]> {
        let names = layer.columns().get(place)?;
        Some(names.map(|n| self.column(layer, n)))
    }

    /// Where the entry `n` lies, or its other places.
    pub fn place(&self, layer: Layer, n: usize, place: usize) -> Option<Place> {
        let row = self.rows(layer).get(n)?;
        let [x, y, z] = self.at(layer, place)?;
        let float = |c: Option<usize>| match row.get(c?) {
            Some(Value::Float(v)) => Some(*v),
            _ => None,
        };
        Some(Place {
            x: float(x)?,
            y: float(y),
            z: float(z)?,
        })
    }

    /// Moves a place of the entry `n`; a height only counts where it has one.
    pub fn move_to(&mut self, layer: Layer, n: usize, place: usize, to: Place) {
        let Some(columns) = self.at(layer, place) else {
            return;
        };
        let Some(row) = self.rows_mut(layer).get_mut(n) else {
            return;
        };
        for (column, v) in columns.into_iter().zip([Some(to.x), to.y, Some(to.z)]) {
            if let (Some(c), Some(v)) = (column, v.filter(|v| v.is_finite())) {
                row[c] = Value::Float(v);
            }
        }
    }

    /// Where the entry points to on the map, along x and z and one long: a camera at what it looks
    /// at first, others as they are turned. None for what has no direction, or points up or down.
    pub fn heading(&self, layer: Layer, n: usize) -> Option<[f32; 2]> {
        let [x, z] = if layer == Layer::Cameras {
            let (from, to) = (self.place(layer, n, 0)?, self.place(layer, n, 1)?);
            // most that look at something else have no place here
            if (to.x, to.y, to.z) == (0.0, Some(0.0), 0.0) {
                return None;
            }
            [to.x - from.x, to.z - from.z]
        } else {
            let turn = |name| {
                let column = self.column(layer, name)?;
                match self.rows(layer).get(n)?.get(column) {
                    Some(Value::Float(v)) => Some(v.sin_cos()),
                    _ => None,
                }
            };
            // turned around x, then y, then z, from looking along z
            let (sx, cx) = turn("rotation x")?;
            let (sy, cy) = turn("rotation y")?;
            let (sz, cz) = turn("rotation z")?;
            [cx * sy * cz + sx * sz, cx * cy]
        };
        let long = x.hypot(z);
        (long.is_finite() && long > 0.05).then_some([x / long, z / long])
    }

    /// The number in the column `name` of the entry `n`.
    pub fn number(&self, layer: Layer, n: usize, name: &str) -> Option<i64> {
        let column = self.column(layer, name)?;
        match self.rows(layer).get(n)?.get(column) {
            Some(Value::Whole(v)) => Some(*v),
            _ => None,
        }
    }

    /// The runs of entries that belong together, in their order: the groups of a way, or the
    /// routes. Empty for entries that stand for themselves.
    pub fn groups(&self, layer: Layer) -> Vec<Range<usize>> {
        let Some(groups) = layer.groups() else {
            return Vec::new();
        };
        let mut from = 0;
        self.course.rows[groups]
            .iter()
            .map(|g| {
                let start = from;
                from += whole(g, 0).max(0) as usize;
                start..from
            })
            .collect()
    }

    /// The group the entry `n` belongs to.
    pub fn group_of(&self, layer: Layer, n: usize) -> Option<usize> {
        self.groups(layer).iter().position(|g| g.contains(&n))
    }

    /// The groups that follow the group `g`.
    fn after(&self, layer: Layer, g: usize) -> Vec<usize> {
        let Some(section) = layer.groups().filter(|&s| s != ROUTES) else {
            return Vec::new();
        };
        let column = shown(section, self.course.version);
        let column = column.iter().position(|n| *n == "next");
        let row = self.course.rows[section].get(g);
        match row.zip(column).and_then(|(row, c)| row.get(c)) {
            Some(Value::List(v)) => v.iter().filter_map(|&n| usize::try_from(n).ok()).collect(),
            _ => Vec::new(),
        }
    }

    /// Where a way goes on from the end of a group: that entry and the first of the next group.
    pub fn joins(&self, layer: Layer) -> Vec<(usize, usize)> {
        let groups = self.groups(layer);
        let mut out = Vec::new();
        for (g, run) in groups.iter().enumerate() {
            for next in self.after(layer, g) {
                if let Some(to) = groups.get(next)
                    && !run.is_empty()
                    && !to.is_empty()
                {
                    out.push((run.end - 1, to.start));
                }
            }
        }
        out
    }

    /// The columns of the entry `n` and what they hold.
    pub fn cells(&self, layer: Layer, n: usize) -> Vec<(&'static str, String)> {
        let Some(row) = self.rows(layer).get(n) else {
            return Vec::new();
        };
        let texts = row.iter().map(Value::text);
        self.names(layer).into_iter().zip(texts).collect()
    }

    /// Sets the column `name` of the entry `n`; what it cannot hold, or what leads nowhere, is
    /// refused.
    pub fn set(&mut self, layer: Layer, n: usize, name: &str, text: &str) -> Result<(), TextError> {
        let kinds: Vec<(&str, Field)> = match layer.section() {
            Some(s) => fields(s, self.course.version).to_vec(),
            None => ROUTE_POINT.fields.to_vec(),
        };
        let kinds = kinds.into_iter().filter(|f| f.1.shown());
        let (column, (_, kind)) = kinds
            .enumerate()
            .find(|(_, f)| f.0 == name)
            .ok_or_else(|| bad(format!("there is no column {name}")))?;
        let new = value(kind, text.trim()).map_err(|want| bad(format!("{name}: {want}")))?;
        let title = layer.title();
        self.with(|e| {
            let row = e.rows_mut(layer).get_mut(n);
            row.ok_or_else(|| bad(format!("there is no [{title}] {n}")))?[column] = new;
            Ok(())
        })
    }

    /// Runs a change and takes it back when it fails, or when it leads a link nowhere.
    fn with<T>(
        &mut self,
        change: impl FnOnce(&mut Edit) -> Result<T, TextError>,
    ) -> Result<T, TextError> {
        let before = self.course.clone();
        let result = change(self).and_then(|out| {
            self.course.extra[ROUTES] = self.course.route_points.len() as u16;
            match dangling(&self.course).filter(|_| dangling(&before).is_none()) {
                Some(why) => Err(bad(why)),
                None => write(&self.course).map(|_| out),
            }
        });
        if result.is_err() {
            self.course = before;
        }
        result
    }

    /// Moves the links to the entries of `section` from `from` on by one place.
    fn shift(&mut self, section: usize, from: usize, by: i64) -> Result<(), TextError> {
        for &(s, name, none) in links_to(section) {
            let version = self.course.version;
            let column = shown(s, version).iter().position(|n| *n == name);
            let kind = fields(s, version).iter().find(|f| f.0 == name);
            let (Some(column), Some(&(_, kind))) = (column, kind) else {
                continue;
            };
            for row in &mut self.course.rows[s] {
                let v = whole(row, column);
                if none.contains(&v) || v < from as i64 {
                    continue;
                }
                let new = v + by;
                // one that then reads as none cannot be numbered either
                let fits = value(kind, &new.to_string()).ok();
                let Some(new) = fits.filter(|_| !none.contains(&new)) else {
                    return Err(bad(format!(
                        "[{}]: a {name} cannot name number {new}",
                        LAYOUT[s].title
                    )));
                };
                row[column] = new;
            }
        }
        Ok(())
    }

    /// What else names the entry `n` of `section`, the first of it.
    fn used_by(&self, section: usize, n: usize) -> Option<String> {
        links_to(section).iter().find_map(|&(s, name, none)| {
            let column = shown(s, self.course.version)
                .iter()
                .position(|n| *n == name)?;
            let row = (self.course.rows[s].iter().enumerate()).position(|(i, row)| {
                let v = whole(row, column);
                v == n as i64 && !none.contains(&v) && (s, i) != (section, n)
            })?;
            Some(format!("[{}] {row}", LAYOUT[s].title))
        })
    }

    /// Counts the entries of a group anew.
    fn recount(&mut self, layer: Layer, g: usize, by: i64) {
        if let Some(section) = layer.groups()
            && let Some(row) = self.course.rows[section].get_mut(g)
        {
            row[0] = Value::Whole(whole(row, 0) + by);
        }
    }

    /// Adds an entry like `n` after it, on the way to the next one or beside it; returns its
    /// number.
    pub fn add_after(&mut self, layer: Layer, n: usize) -> Result<usize, TextError> {
        let new = n + 1;
        self.with(|e| {
            let row = e.rows(layer).get(n).cloned();
            let mut row = row.ok_or_else(|| bad(format!("there is no [{}] {n}", layer.title())))?;
            let group = e.group_of(layer, n);
            // the next on the way, else as far on as from the one before
            let groups = e.groups(layer);
            let run = group.map(|g| groups[g].clone());
            let next = run.clone().and_then(|run| {
                if new < run.end {
                    return Some(new);
                }
                let on = e.after(layer, group?);
                on.into_iter()
                    .filter_map(|g| groups.get(g))
                    .find(|g| !g.is_empty())
                    .map(|g| g.start)
            });
            let before = run.filter(|run| run.start < n).map(|_| n - 1);
            let to: Vec<Option<Place>> = (0..layer.places())
                .map(|p| {
                    let here = e.place(layer, n, p)?;
                    let (other, sign) = match (next.filter(|&o| o != n), before) {
                        (Some(o), _) => (e.place(layer, o, p)?, 0.5),
                        (None, Some(o)) => (e.place(layer, o, p)?, -0.5),
                        (None, None) => {
                            let x = here.x + ASIDE;
                            return Some(Place { x, ..here });
                        }
                    };
                    let on = |a: f32, b: f32| a + (b - a) * sign;
                    Some(Place {
                        x: on(here.x, other.x),
                        y: here.y.zip(other.y).map(|(a, b)| on(a, b)),
                        z: on(here.z, other.z),
                    })
                })
                .collect();
            if layer == Layer::Checkpoints
                && let Some(key) = e.column(layer, "key")
            {
                // the keys stay as they are counted
                row[key] = Value::Whole(-1);
            }
            if layer == Layer::Starts
                && let Some(player) = e.column(layer, "player")
            {
                let taken: Vec<i64> = e.rows(layer).iter().map(|r| whole(r, player)).collect();
                let free = (0..).find(|v| !taken.contains(v)).unwrap_or(0);
                row[player] = Value::Whole(free);
            }
            e.room(layer)?;
            e.rows_mut(layer).insert(new, row);
            if let Some(section) = layer.section() {
                e.shift(section, new, 1)?;
            }
            if let Some(g) = group {
                e.recount(layer, g, 1);
            }
            // a camera keeps what it looks at
            let moved = if layer == Layer::Cameras { 1 } else { to.len() };
            for (p, to) in to.into_iter().take(moved).enumerate() {
                if let Some(to) = to {
                    e.move_to(layer, new, p, to);
                }
            }
            Ok(new)
        })
    }

    /// Whether the file can count one entry more.
    fn room(&self, layer: Layer) -> Result<(), TextError> {
        let most = match layer {
            Layer::Checkpoints | Layer::Gliders => 0xFF,
            _ => 0xFFFF,
        };
        if self.count(layer) >= most {
            return Err(bad(format!(
                "the file cannot count more than {most} {}",
                layer.title()
            )));
        }
        Ok(())
    }

    /// Takes the entry `n` away.
    pub fn remove(&mut self, layer: Layer, n: usize) -> Result<(), TextError> {
        self.with(|e| {
            if n >= e.count(layer) {
                return Err(bad(format!("there is no [{}] {n}", layer.title())));
            }
            let group = e.group_of(layer, n);
            if let Some(g) = group
                && e.groups(layer)[g].len() == 1
            {
                return Err(bad(match layer {
                    Layer::Routes => "it is the only point of its route: delete the route",
                    _ => "it is the only point of its group",
                }));
            }
            if let Some(user) = layer.section().and_then(|s| e.used_by(s, n)) {
                return Err(bad(format!("{user} leads to it")));
            }
            if layer == Layer::Checkpoints {
                e.without_key(n)?;
            }
            e.rows_mut(layer).remove(n);
            if let Some(section) = layer.section() {
                e.shift(section, n, -1)?;
            }
            if let Some(g) = group {
                e.recount(layer, g, -1);
            }
            Ok(())
        })
    }

    /// Closes the gap the key of checkpoint `n` leaves: the keys count on without a hole.
    fn without_key(&mut self, n: usize) -> Result<(), TextError> {
        let Some(column) = self.column(Layer::Checkpoints, "key") else {
            return Ok(());
        };
        let rows = &mut self.course.rows[CHECKPOINTS];
        let key = whole(&rows[n], column);
        let shared = rows
            .iter()
            .enumerate()
            .any(|(i, r)| i != n && whole(r, column) == key);
        if key < 0 || shared {
            return Ok(());
        }
        if key == 0 && rows.iter().any(|r| whole(r, column) > 0) {
            return Err(bad("it is key 0, from which the others count"));
        }
        for row in rows {
            let v = whole(row, column);
            if v > key {
                row[column] = Value::Whole(v - 1);
            }
        }
        Ok(())
    }

    /// Adds a route like `route` as the last one, its points beside the old ones; returns its
    /// number.
    pub fn add_route(&mut self, route: usize) -> Result<usize, TextError> {
        self.with(|e| {
            let run = e.groups(Layer::Routes).get(route).cloned();
            let run = run.ok_or_else(|| bad(format!("there is no route {route}")))?;
            let row = e.course.rows[ROUTES][route].clone();
            let points = e.course.route_points[run].to_vec();
            let most = 0xFFFF;
            if e.course.route_points.len() + points.len() > most
                || e.course.rows[ROUTES].len() >= most
            {
                return Err(bad(format!(
                    "the file cannot count more than {most} points"
                )));
            }
            let from = e.course.route_points.len();
            e.course.rows[ROUTES].push(row);
            e.course.route_points.extend(points);
            for n in from..e.course.route_points.len() {
                if let Some(at) = e.place(Layer::Routes, n, 0) {
                    let x = at.x + ASIDE;
                    e.move_to(Layer::Routes, n, 0, Place { x, ..at });
                }
            }
            Ok(e.course.rows[ROUTES].len() - 1)
        })
    }

    /// Takes a route away that nothing follows.
    pub fn remove_route(&mut self, route: usize) -> Result<(), TextError> {
        self.with(|e| {
            let run = e.groups(Layer::Routes).get(route).cloned();
            let run = run.ok_or_else(|| bad(format!("there is no route {route}")))?;
            if let Some(user) = e.used_by(ROUTES, route) {
                return Err(bad(format!("{user} follows it")));
            }
            e.shift(ROUTES, route, -1)?;
            e.course.route_points.drain(run);
            e.course.rows[ROUTES].remove(route);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::course_bytes;

    fn groups(e: &Edit, layer: Layer) -> Vec<(usize, usize)> {
        e.groups(layer).iter().map(|g| (g.start, g.end)).collect()
    }

    fn open() -> Edit {
        Edit::read(&course_bytes(3100)).unwrap()
    }

    /// What the file holds after a change reads again as the same.
    fn sound(e: &Edit) {
        assert!(&Edit::read(&e.bytes().unwrap()).unwrap() == e);
    }

    fn at(x: f32, y: f32, z: f32) -> Place {
        Place { x, y: Some(y), z }
    }

    #[test]
    fn every_layer_has_its_entries_and_moves_them() {
        for version in [3000, 3100] {
            let b = course_bytes(version);
            let mut e = Edit::read(&b).unwrap();
            assert_eq!(e.bytes().unwrap(), b);
            let counts = Layer::ALL.map(|l| e.count(l));
            assert_eq!(counts[..4], [1, 2, 1, e.count(Layer::Gliders)]);
            assert_eq!(counts[4..], [3, 1, 2, 2, 1, 1]);
            for layer in Layer::ALL {
                for n in 0..e.count(layer) {
                    for p in 0..layer.places() {
                        let old = e.place(layer, n, p).unwrap();
                        assert_eq!(old.y.is_none(), layer == Layer::Checkpoints);
                        e.move_to(layer, n, p, at(-7.5, 8.0, 9.0));
                        let new = e.place(layer, n, p).unwrap();
                        assert_eq!((new.x, new.z), (-7.5, 9.0));
                        assert_eq!(new.y, old.y.map(|_| 8.0));
                        sound(&e);
                        e.move_to(layer, n, p, old);
                    }
                }
                assert!(e.place(layer, e.count(layer), 0).is_none());
                assert!(e.place(layer, 0, layer.places()).is_none());
            }
            assert_eq!(e.bytes().unwrap(), b);
            // no number at all moves nothing
            e.move_to(Layer::Objects, 0, 0, at(f32::NAN, f32::INFINITY, 3.0));
            assert_eq!(e.bytes().unwrap(), b);
        }
    }

    #[test]
    fn an_entry_points_where_it_is_turned_to_and_a_camera_at_what_it_looks_at() {
        use std::f32::consts::{FRAC_PI_2, PI};
        let mut e = open();
        let is = |e: &Edit, layer, to: Option<[f32; 2]>| match (e.heading(layer, 0), to) {
            (Some(a), Some(b)) => (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-4,
            (a, b) => a == b,
        };
        let around = |v: f32| [v.sin(), v.cos()];
        assert!(is(&e, Layer::Respawns, Some(around(1.5))));
        assert!(is(&e, Layer::Drivers, None));
        let mut turn = |x: f32, y: f32, z: f32| {
            for (name, v) in [("rotation x", x), ("rotation y", y), ("rotation z", z)] {
                e.set(Layer::Objects, 0, name, &v.to_string()).unwrap();
            }
            e.clone()
        };
        assert!(is(&turn(0.0, 0.5, 0.0), Layer::Objects, Some(around(0.5))));
        // more than a quarter turn, as it is mostly written: turned over around x and z as well
        let over = turn(PI, 0.5, PI);
        assert!(is(&over, Layer::Objects, Some(around(PI - 0.5))));
        assert!(is(
            &turn(-PI, 0.5, PI),
            Layer::Objects,
            Some(around(PI - 0.5))
        ));
        // straight up
        assert!(is(&turn(FRAC_PI_2, 0.0, 0.0), Layer::Objects, None));
        // a camera's own turn says nothing
        let from = e.place(Layer::Cameras, 0, 0).unwrap();
        let (x, z) = (from.x + 30.0, from.z + 40.0);
        e.move_to(Layer::Cameras, 0, 1, Place { x, z, ..from });
        assert!(is(&e, Layer::Cameras, Some([0.6, 0.8])));
        e.move_to(Layer::Cameras, 0, 1, from);
        assert!(is(&e, Layer::Cameras, None));
        // and one that has no place to look at has no direction
        let (x, z) = (0.0, 0.0);
        e.move_to(Layer::Cameras, 0, 1, Place { x, z, y: Some(0.0) });
        assert!(is(&e, Layer::Cameras, None));
        e.move_to(Layer::Cameras, 0, 1, Place { x, z, y: Some(5.0) });
        assert!(e.heading(Layer::Cameras, 0).is_some());
        assert!(is(&e, Layer::Checkpoints, None));
        assert_eq!(e.heading(Layer::Objects, 999), None);
    }

    #[test]
    fn a_way_knows_its_groups_and_where_it_goes_on() {
        let e = open();
        assert_eq!(groups(&e, Layer::Drivers), [(0, 2)]);
        assert_eq!(e.joins(Layer::Drivers), [(1, 0)]);
        assert_eq!(groups(&e, Layer::Checkpoints), [(0, 2), (2, 3)]);
        assert_eq!(e.joins(Layer::Checkpoints), [(1, 2), (2, 0)]);
        assert_eq!(e.group_of(Layer::Checkpoints, 2), Some(1));
        assert_eq!(groups(&e, Layer::Routes), [(0, 2)]);
        assert!(e.joins(Layer::Routes).is_empty());
        assert!(e.groups(Layer::Objects).is_empty());
    }

    #[test]
    fn a_new_point_lies_on_the_way_and_is_counted() {
        let mut e = open();
        e.move_to(Layer::Drivers, 1, 0, at(11.0, 4.0, 13.0));
        assert_eq!(e.add_after(Layer::Drivers, 0).unwrap(), 1);
        assert_eq!(e.place(Layer::Drivers, 1, 0), Some(at(6.0, 3.0, 8.0)));
        assert_eq!(groups(&e, Layer::Drivers), [(0, 3)]);
        sound(&e);
        // after the last one it lies on the way to the next group's first
        assert_eq!(e.add_after(Layer::Drivers, 2).unwrap(), 3);
        assert_eq!(e.place(Layer::Drivers, 3, 0), Some(at(6.0, 3.0, 8.0)));
        // the points of a route go nowhere from the last: as far on as from the one before
        e.move_to(Layer::Routes, 0, 0, at(1.0, 2.0, -7.0));
        assert_eq!(e.add_after(Layer::Routes, 1).unwrap(), 2);
        assert_eq!(e.place(Layer::Routes, 2, 0), Some(at(1.0, 2.0, 8.0)));
        assert_eq!(groups(&e, Layer::Routes), [(0, 3)]);
        // what belongs to no way lies beside the one it copies
        assert_eq!(e.add_after(Layer::Objects, 1).unwrap(), 2);
        assert_eq!(e.place(Layer::Objects, 2, 0), Some(at(101.0, 2.0, 3.0)));
        assert_eq!(e.number(Layer::Objects, 2, "object"), Some(102));
        assert_eq!(e.add_after(Layer::Starts, 0).unwrap(), 1);
        assert_eq!(e.number(Layer::Starts, 1, "player"), Some(0));
        sound(&e);
        assert!(e.add_after(Layer::Objects, 9).is_err());
    }

    #[test]
    fn what_names_an_entry_goes_on_naming_the_same_one() {
        let mut e = open();
        // a second and a third respawn point; the last checkpoint leads to the third
        e.add_after(Layer::Respawns, 0).unwrap();
        e.add_after(Layer::Respawns, 1).unwrap();
        e.set(Layer::Checkpoints, 2, "respawn point", "2").unwrap();
        e.add_after(Layer::Respawns, 0).unwrap();
        let leads = |e: &Edit| [0, 1, 2].map(|n| e.number(Layer::Checkpoints, n, "respawn point"));
        assert_eq!(leads(&e), [Some(0), Some(0), Some(3)]);
        e.remove(Layer::Respawns, 1).unwrap();
        assert_eq!(leads(&e), [Some(0), Some(0), Some(2)]);
        sound(&e);
        let kept = e.clone();
        let why = e.remove(Layer::Respawns, 2).unwrap_err().to_string();
        assert!(why.contains("[checkpoints] 2 leads to it"), "{why}");
        assert!(e == kept);

        // cameras: the area shows the first, and each names the next
        e.add_after(Layer::Cameras, 0).unwrap();
        e.set(Layer::Cameras, 1, "next camera", "255").unwrap();
        e.set(Layer::Areas, 0, "camera", "1").unwrap();
        e.set(Layer::Cameras, 0, "next camera", "1").unwrap();
        e.add_after(Layer::Cameras, 0).unwrap();
        let next = |e: &Edit, n| e.number(Layer::Cameras, n, "next camera");
        assert_eq!([next(&e, 0), next(&e, 1)], [Some(2), Some(2)]);
        assert_eq!(next(&e, 2), Some(255));
        assert_eq!(e.number(Layer::Areas, 0, "camera"), Some(2));
        assert!(e.remove(Layer::Cameras, 2).is_err());
        e.remove(Layer::Cameras, 1).unwrap();
        assert_eq!(e.number(Layer::Areas, 0, "camera"), Some(1));
        // one that only names itself can go
        e.set(Layer::Areas, 0, "camera", "-1").unwrap();
        e.set(Layer::Cameras, 0, "next camera", "0").unwrap();
        e.remove(Layer::Cameras, 1).unwrap();
        e.set(Layer::Cameras, 0, "route", "-1").unwrap();
        e.remove(Layer::Cameras, 0).unwrap();
        assert_eq!(e.count(Layer::Cameras), 0);
        sound(&e);
    }

    #[test]
    fn the_keys_of_the_checkpoints_count_on_without_a_hole() {
        let mut e = open();
        let keys = |e: &Edit| -> Vec<i64> {
            (0..e.count(Layer::Checkpoints))
                .map(|n| e.number(Layer::Checkpoints, n, "key").unwrap())
                .collect()
        };
        assert_eq!(keys(&e), [0, -1, 1]);
        e.set(Layer::Checkpoints, 1, "key", "1").unwrap();
        e.set(Layer::Checkpoints, 2, "key", "2").unwrap();
        assert_eq!(e.add_after(Layer::Checkpoints, 0).unwrap(), 1);
        assert_eq!(keys(&e), [0, -1, 1, 2]);
        assert_eq!(groups(&e, Layer::Checkpoints), [(0, 3), (3, 4)]);
        sound(&e);
        e.remove(Layer::Checkpoints, 2).unwrap();
        assert_eq!(keys(&e), [0, -1, 1]);
        // the one the others count from stays, and so does the last of its group
        assert!(e.remove(Layer::Checkpoints, 0).is_err());
        let why = e.remove(Layer::Checkpoints, 2).unwrap_err().to_string();
        assert!(why.contains("only point of its group"), "{why}");
        // two ways may share a key: then none is missing
        e.set(Layer::Checkpoints, 1, "key", "0").unwrap();
        e.remove(Layer::Checkpoints, 0).unwrap();
        assert_eq!(keys(&e), [0, 1]);
        sound(&e);
    }

    #[test]
    fn routes_come_and_go_with_what_follows_them() {
        let mut e = open();
        assert_eq!(e.add_route(0).unwrap(), 1);
        assert_eq!(groups(&e, Layer::Routes), [(0, 2), (2, 4)]);
        assert_eq!(e.place(Layer::Routes, 2, 0), Some(at(101.0, 2.0, 3.0)));
        e.set(Layer::Objects, 1, "route", "1").unwrap();
        assert!(e.remove_route(1).is_err());
        assert!(e.remove_route(0).is_err());
        e.set(Layer::Objects, 0, "route", "-1").unwrap();
        e.set(Layer::Cameras, 0, "route", "1").unwrap();
        e.remove_route(0).unwrap();
        assert_eq!(e.number(Layer::Objects, 1, "route"), Some(0));
        assert_eq!(e.number(Layer::Cameras, 0, "route"), Some(0));
        assert_eq!(groups(&e, Layer::Routes), [(0, 2)]);
        sound(&e);
        e.remove(Layer::Routes, 0).unwrap();
        let why = e.remove(Layer::Routes, 0).unwrap_err().to_string();
        assert!(why.contains("delete the route"), "{why}");
        assert!(e.add_route(1).is_err() && e.remove_route(1).is_err());
    }

    #[test]
    fn a_value_that_cannot_be_is_refused_and_changes_nothing() {
        let mut e = open();
        let kept = e.clone();
        for (layer, name, text) in [
            (Layer::Objects, "route", "1"),
            (Layer::Objects, "route", "x"),
            (Layer::Objects, "x", "inf"),
            (Layer::Objects, "object", "70000"),
            (Layer::Objects, "nothing", "1"),
            (Layer::Checkpoints, "respawn point", "1"),
        ] {
            assert!(e.set(layer, 0, name, text).is_err(), "{name} {text}");
            assert!(e == kept);
        }
        assert!(e.set(Layer::Objects, 2, "object", "1").is_err());
        e.set(Layer::Objects, 0, "scale x", " 2.5 ").unwrap();
        let cells = e.cells(Layer::Objects, 0);
        assert!(cells.contains(&("scale x", "2.5".into())), "{cells:?}");
    }

    #[test]
    fn there_is_no_room_past_what_a_byte_counts() {
        let mut e = open();
        while e.count(Layer::Checkpoints) < 0xFF {
            e.add_after(Layer::Checkpoints, 0).unwrap();
        }
        let why = e.add_after(Layer::Checkpoints, 0).unwrap_err().to_string();
        assert!(why.contains("more than 255 checkpoints"), "{why}");
        sound(&e);
        // the camera of an area is a number up to 127
        for _ in 0..127 {
            e.add_after(Layer::Cameras, 0).unwrap();
        }
        e.set(Layer::Areas, 0, "camera", "127").unwrap();
        let kept = e.clone();
        assert!(e.add_after(Layer::Cameras, 0).is_err());
        assert!(e == kept);
    }
}
