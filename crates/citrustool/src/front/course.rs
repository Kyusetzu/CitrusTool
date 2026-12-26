//! The map of a course layout (KMP), as every front end shows it: the ground from the collision
//! file beside it, what its layers are called and coloured, the names of its objects, and the map
//! as a picture.

use std::collections::HashMap;
use std::path::Path;

use citrustool_archive::members::{self, Seen, Step};
use citrustool_model::ground::{Ground, Window};
use citrustool_model::kcl;
use citrustool_model::render::Image;
use citrustool_text::course::edit::{Edit, Layer, Place};
use citrustool_text::table;

/// The layers a map shows until others are chosen.
pub const AT_FIRST: [Layer; 5] = [
    Layer::Starts,
    Layer::Drivers,
    Layer::Checkpoints,
    Layer::Respawns,
    Layer::Objects,
];

/// What lies further out than any course does not count for what a map has to show.
const FAR: f32 = 1e6;

/// The largest object list read for its names.
const MAX_NAMES: u64 = 4 << 20;

/// The name of a layer.
pub fn word(layer: Layer) -> &'static str {
    match layer {
        Layer::Starts => "Start positions",
        Layer::Drivers => "Driver route",
        Layer::Items => "Item route",
        Layer::Gliders => "Glider route",
        Layer::Checkpoints => "Checkpoints",
        Layer::Respawns => "Respawn points",
        Layer::Objects => "Objects",
        Layer::Routes => "Routes of objects",
        Layer::Areas => "Areas",
        Layer::Cameras => "Cameras",
    }
}

/// What a layer is called where it is typed.
pub fn key(layer: Layer) -> &'static str {
    match layer {
        Layer::Starts => "starts",
        Layer::Drivers => "drivers",
        Layer::Items => "items",
        Layer::Gliders => "gliders",
        Layer::Checkpoints => "checkpoints",
        Layer::Respawns => "respawns",
        Layer::Objects => "objects",
        Layer::Routes => "routes",
        Layer::Areas => "areas",
        Layer::Cameras => "cameras",
    }
}

/// A layer as typed.
pub fn parse_layer(text: &str) -> Option<Layer> {
    Layer::ALL.into_iter().find(|&l| key(l) == text)
}

/// The colour a layer has on the map; it is told apart on light ground and on dark.
pub fn ink(layer: Layer) -> [u8; 3] {
    match layer {
        Layer::Starts => [240, 240, 240],
        Layer::Drivers => [66, 133, 244],
        Layer::Items => [0, 172, 160],
        Layer::Gliders => [150, 110, 240],
        Layer::Checkpoints => [230, 80, 70],
        Layer::Respawns => [245, 180, 0],
        Layer::Objects => [80, 175, 80],
        Layer::Routes => [225, 110, 190],
        Layer::Areas => [160, 130, 100],
        Layer::Cameras => [120, 200, 235],
    }
}

/// Shows `visit` the members right inside `container` (a file, or a container in one).
fn inside(root: &Path, container: &str, visit: &mut dyn FnMut(&Seen) -> Step) {
    let top = container.split_once("::").map_or(container, |(f, _)| f);
    // what does not read has no members
    let _ = members::walk(root, top, &mut |seen| match seen
        .address
        .strip_prefix(container)
        .and_then(|a| a.strip_prefix("::"))
    {
        Some(name) if !name.contains("::") => {
            if seen.short {
                return Step::More;
            }
            visit(seen)
        }
        Some(_) => Step::Skip,
        None if container.starts_with(&format!("{}::", seen.address))
            || container == seen.address =>
        {
            Step::Enter
        }
        None => Step::Skip,
    });
}

/// The ground of the course laid out at `path`: the largest collision file of its archive, since
/// the smaller ones belong to its objects. A layout that lies loose has the archive named like it.
pub fn ground_of(root: &Path, path: &str) -> Option<Ground> {
    let container = match path.rsplit_once("::") {
        Some((container, _)) => container.to_string(),
        None => {
            let name = path.rsplit('/').next()?;
            let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
            let (folder, _) = path.split_once("/romfs/")?;
            format!("{folder}/romfs/Course/{stem}.szs")
        }
    };
    let mut best: Option<(usize, String)> = None;
    inside(root, &container, &mut |seen| {
        if kcl::is_kcl(seen.head, seen.len) {
            let size = kcl::triangles(seen.head).unwrap_or(0);
            if best.as_ref().is_none_or(|b| b.0 < size) {
                best = Some((size, seen.address.to_string()));
            }
        }
        Step::Skip
    });
    let bytes = members::read(root, &best?.1).ok()?;
    Some(Ground::new(&kcl::read(&bytes).ok()?))
}

/// The names of the objects a game knows, by their number, from the list in its common archive.
pub fn object_names(root: &Path, path: &str) -> HashMap<u16, String> {
    let Some((folder, _)) = path.split_once("/romfs/") else {
        return HashMap::new();
    };
    let mut csv = None;
    inside(
        root,
        &format!("{folder}/romfs/RaceCommon.szs"),
        &mut |seen| {
            if csv.is_none() && seen.head.starts_with(b"FBOC") && seen.len <= MAX_NAMES {
                if !seen.whole {
                    return Step::Whole;
                }
                csv = table::to_csv(seen.head).ok();
            }
            Step::Skip
        },
    );
    let rows = csv.iter().flat_map(|csv| csv.lines().skip(1));
    rows.filter_map(|row| {
        let mut cells = row.split(',');
        let id = cells.next()?.parse().ok()?;
        let name = cells.next()?.trim_matches('"');
        (!name.is_empty()).then(|| (id, name.to_string()))
    })
    .collect()
}

/// The corners of what a map has to show at first: the ways and checkpoints, or without any all
/// there is.
pub fn extent(edit: &Edit, ground: Option<&Ground>) -> ([f32; 2], [f32; 2]) {
    let of = |layers: &[Layer]| {
        let mut all: Option<([f32; 2], [f32; 2])> = None;
        for &layer in layers {
            // what a camera looks at may lie far out
            let places = if layer == Layer::Cameras {
                1
            } else {
                layer.places()
            };
            for n in 0..edit.count(layer) {
                for p in (0..places).filter_map(|p| edit.place(layer, n, p)) {
                    // a slip of the keyboard would make a dot of all the rest
                    if p.x.abs().max(p.z.abs()) > FAR {
                        continue;
                    }
                    let (low, high) = all.unwrap_or(([p.x, p.z], [p.x, p.z]));
                    all = Some((
                        [low[0].min(p.x), low[1].min(p.z)],
                        [high[0].max(p.x), high[1].max(p.z)],
                    ));
                }
            }
        }
        all
    };
    let ways = [
        Layer::Drivers,
        Layer::Items,
        Layer::Gliders,
        Layer::Checkpoints,
        Layer::Respawns,
        Layer::Starts,
    ];
    of(&ways)
        .or_else(|| ground.and_then(Ground::bounds))
        .or_else(|| of(&Layer::ALL))
        .unwrap_or(([-1000.0; 2], [1000.0; 2]))
}

/// The lines between the entries of a layer: from, to, and whether one group ends there and
/// another begins.
pub fn ways(edit: &Edit, layer: Layer) -> Vec<(usize, usize, bool)> {
    let mut out = Vec::new();
    // a checkpoint is a line of its own
    if layer == Layer::Checkpoints {
        return out;
    }
    for run in edit.groups(layer) {
        out.extend((run.start + 1..run.end).map(|n| (n - 1, n, false)));
    }
    out.extend(edit.joins(layer).into_iter().map(|(a, b)| (a, b, true)));
    out
}

/// The map as a picture: the ground and `layers` over it.
pub fn picture(
    edit: &Edit,
    ground: Option<&Ground>,
    window: Window,
    dark: bool,
    layers: &[Layer],
) -> Image {
    let empty = Ground::empty();
    let mut image = ground.unwrap_or(&empty).draw(window, dark);
    let paper = if dark { [24, 26, 28] } else { [250, 250, 250] };
    for p in &mut image.pixels {
        let a = u32::from(p[3]);
        for (c, under) in p.iter_mut().zip(paper) {
            *c = ((u32::from(*c) * a + under * (255 - a)) / 255) as u8;
        }
        p[3] = 255;
    }
    if image.pixels.is_empty() {
        return image;
    }
    for &layer in layers {
        let [r, g, b] = ink(layer);
        let color = [r, g, b, 255];
        let flat = |p: Place| [p.x, p.z];
        for (a, b, _) in ways(edit, layer) {
            if let (Some(a), Some(b)) = (edit.place(layer, a, 0), edit.place(layer, b, 0)) {
                window.line(&mut image, flat(a), flat(b), color);
            }
        }
        for n in 0..edit.count(layer) {
            let Some(at) = edit.place(layer, n, 0).map(flat) else {
                continue;
            };
            if layer == Layer::Checkpoints
                && let Some(to) = edit.place(layer, n, 1)
            {
                window.line(&mut image, at, flat(to), color);
                // those with a key are drawn thicker
                if edit.number(layer, n, "key").is_some_and(|k| k >= 0) {
                    let on = window.pixel;
                    for by in [[on, 0.0], [0.0, on]] {
                        let beside = |p: [f32; 2]| [p[0] + by[0], p[1] + by[1]];
                        window.line(&mut image, beside(at), beside(flat(to)), color);
                    }
                }
                continue;
            }
            if let Some(to) = edit.heading(layer, n) {
                let long = 9.0 * window.pixel;
                let tip = [at[0] + to[0] * long, at[1] + to[1] * long];
                window.line(&mut image, at, tip, color);
            }
            window.dot(&mut image, at, 3, color);
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::testing::sarc_bytes;
    use citrustool_model::testing::kcl_bytes;
    use citrustool_text::testing::course_bytes;

    /// A project with a course in its archive, and one that lies loose.
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let courses = dir.path().join("0000/romfs/Course");
        std::fs::create_dir_all(&courses).unwrap();
        let (kmp, kcl) = (course_bytes(3100), kcl_bytes(true));
        let szs = sarc_bytes(
            false,
            4,
            &[
                ("Test.kcl", &kcl),
                ("Test.kmp", &kmp),
                ("a/none.bin", b"nothing at all"),
            ],
        );
        std::fs::write(courses.join("Test.szs"), szs).unwrap();
        let patch = dir.path().join("0000/romfs/Patch");
        std::fs::create_dir_all(&patch).unwrap();
        std::fs::write(patch.join("Test.kmp"), &kmp).unwrap();
        std::fs::write(patch.join("Other.kmp"), &kmp).unwrap();
        dir
    }

    #[test]
    fn the_ground_lies_beside_the_course_or_in_the_archive_of_its_name() {
        let dir = project();
        let of = |path: &str| ground_of(dir.path(), path).and_then(|g| g.bounds());
        let there = Some(([0.0, 0.0], [30.0, 40.0]));
        assert_eq!(of("0000/romfs/Course/Test.szs::Test.kmp"), there);
        assert_eq!(of("0000/romfs/Patch/Test.kmp"), there);
        assert_eq!(of("0000/romfs/Patch/Other.kmp"), None);
        assert_eq!(of("Test.kmp"), None);
        assert!(object_names(dir.path(), "0000/romfs/Patch/Test.kmp").is_empty());
    }

    #[test]
    fn a_map_shows_the_layers_asked_for() {
        let dir = project();
        let path = "0000/romfs/Course/Test.szs::Test.kmp";
        let mut edit = Edit::read(&course_bytes(3100)).unwrap();
        let ground = ground_of(dir.path(), path);
        let to = Place {
            x: 15.0,
            y: None,
            z: 5.0,
        };
        edit.move_to(Layer::Drivers, 0, 0, to);
        let window = Window {
            from: [-10.0, -10.0],
            pixel: 0.5,
            width: 100,
            height: 120,
        };
        for dark in [true, false] {
            let bare = picture(&edit, ground.as_ref(), window, dark, &[]);
            let with = picture(&edit, ground.as_ref(), window, dark, &[Layer::Drivers]);
            let at = |image: &Image, x: f32, z: f32| {
                image.pixels[((z + 10.0) * 2.0) as usize * 100 + ((x + 10.0) * 2.0) as usize]
            };
            let [r, g, b] = ink(Layer::Drivers);
            assert_eq!(at(&with, 15.0, 5.0), [r, g, b, 255]);
            assert_ne!(at(&bare, 15.0, 5.0), [r, g, b, 255]);
            // and nothing see-through is left
            assert!(bare.pixels.iter().all(|p| p[3] == 255));
        }
        let none = picture(&edit, None, window, true, &Layer::ALL);
        assert_eq!(none.pixels.len(), 100 * 120);
        // the ways say what has to fit
        let (low, high) = extent(&edit, ground.as_ref());
        assert!(low[0] <= 0.0 && high[0] >= 15.0);
        let mut slip = edit.clone();
        let x = 3e7;
        slip.move_to(Layer::Drivers, 0, 0, Place { x, ..to });
        let (low, high) = extent(&slip, ground.as_ref());
        assert!(low[0] <= 0.0 && high[0] < 1000.0);
        assert_eq!(ways(&edit, Layer::Drivers), [(0, 1, false), (1, 0, true)]);
        assert!(ways(&edit, Layer::Checkpoints).is_empty());
    }

    #[test]
    fn every_layer_has_a_name_to_type() {
        for layer in Layer::ALL {
            assert_eq!(parse_layer(key(layer)), Some(layer));
            assert!(!word(layer).is_empty());
        }
        assert_eq!(parse_layer("nothing"), None);
    }
}
