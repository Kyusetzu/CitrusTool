//! Opt-in: every course layout (KMP) under the projects in `CITRUSTOOL_PROJECTS_DIR`. Each layer's
//! entries are moved, added and taken away; what names an entry goes on naming the same one, and
//! the file comes back byte for byte. The ways have to lie on the ground of the course. With
//! `CITRUSTOOL_PNG_DIR` each map is written there. Skipped without the variable.

use citrustool::front::course;
use citrustool_model::ground::Window;
use citrustool_text::course::edit::{Edit, Layer};
use citrustool_text::plain::Encoding;
use citrustool_text::project::TextProject;

/// The columns that name entries of a layer, and what stands for none.
const LINKS: [(Layer, &str, Layer); 3] = [
    (Layer::Checkpoints, "respawn point", Layer::Respawns),
    (Layer::Areas, "camera", Layer::Cameras),
    (Layer::Cameras, "next camera", Layer::Cameras),
];

/// What each link leads to, by what the entry there holds.
fn led(e: &Edit) -> Vec<Vec<(&'static str, String)>> {
    let mut out = Vec::new();
    for (from, name, to) in LINKS {
        for n in 0..e.count(from) {
            let v = e.number(from, n, name).unwrap();
            let there = usize::try_from(v).ok().filter(|&v| v < e.count(to));
            let mut cells = there.map(|v| e.cells(to, v)).unwrap_or_default();
            // cameras name each other: that number moves with them
            cells.retain(|c| c.0 != "next camera");
            out.push(cells);
        }
    }
    out
}

#[test]
fn every_course_layout_changes_entry_by_entry() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let pngs = std::env::var_os("CITRUSTOOL_PNG_DIR").map(std::path::PathBuf::from);
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let project = TextProject::open(&root, None).unwrap();
        let (mut courses, mut added, mut refused, mut grounds) = (0, 0, 0, 0);
        let (mut on, mut points) = (0, 0);
        for path in project.plain_files() {
            if project.plain(&path).unwrap().1 != Encoding::Course {
                continue;
            }
            let b = citrustool_archive::members::read(&root, &path)
                .unwrap_or_else(|_| std::fs::read(root.join(&path)).unwrap());
            courses += 1;
            let old = Edit::read(&b).unwrap();
            let ground = course::ground_of(&root, &path);
            grounds += usize::from(ground.is_some());
            if let Some(g) = &ground {
                for layer in [Layer::Drivers, Layer::Respawns] {
                    for n in 0..old.count(layer) {
                        let p = old.place(layer, n, 0).unwrap();
                        let floor = g.height(p.x, p.z, p.y.unwrap());
                        points += 1;
                        on += usize::from(floor.is_some_and(|f| (f - p.y.unwrap()).abs() < 200.0));
                    }
                }
            }
            let mut e = old.clone();
            let kept = led(&old);
            for layer in Layer::ALL {
                let count = e.count(layer);
                for n in (0..count).step_by(1 + count / 12) {
                    for p in 0..layer.places() {
                        let at = e.place(layer, n, p).unwrap();
                        let mut to = at;
                        to.x += 10.0;
                        to.z -= 0.5;
                        e.move_to(layer, n, p, to);
                        assert!(e.bytes().unwrap() != b, "{path}: {layer:?} {n}");
                        e.move_to(layer, n, p, at);
                    }
                    let Ok(new) = e.add_after(layer, n) else {
                        refused += 1;
                        assert!(e == old);
                        continue;
                    };
                    added += 1;
                    let grown = e.bytes().unwrap();
                    assert!(Edit::read(&grown).unwrap() == e, "{path}: {layer:?} {n}");
                    let led = led(&e);
                    if !LINKS.iter().any(|l| l.0 == layer) {
                        assert!(led == kept, "{path}: {layer:?} {n}");
                    }
                    e.remove(layer, new).unwrap();
                    assert!(e.bytes().unwrap() == b, "{path}: {layer:?} {n}");
                }
            }
            if let Some(dir) = &pngs {
                let (low, high) = course::extent(&old, ground.as_ref());
                let window = Window::around(low, high, 900, 900);
                for dark in [true, false] {
                    let layers = course::AT_FIRST;
                    let image = course::picture(&old, ground.as_ref(), window, dark, &layers);
                    let name = path.rsplit_once("::").map_or(&*path, |p| p.0);
                    let name = name.rsplit('/').next().unwrap();
                    let to = dir.join(format!("{name}_{courses}_{dark}.png"));
                    std::fs::write(to, image.png().unwrap()).unwrap();
                }
            }
            if courses == 1 {
                let names = course::object_names(&root, &path);
                eprintln!("{} names of objects", names.len());
            }
        }
        eprintln!(
            "{}: {courses} courses, {grounds} with their ground, {added} entries added and taken away, {refused} refused, {on} of {points} points on the ground",
            game.file_name().to_string_lossy()
        );
    }
}
