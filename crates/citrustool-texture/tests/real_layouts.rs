//! Opt-in: every layout and animation of the base projects in `CITRUSTOOL_CIA_DIR` reads and draws,
//! and a pane moved and moved back is the original file. Skipped without the projects.

use std::path::Path;
use std::time::{Duration, Instant};

use citrustool_texture::layout::{self, PaneKind};
use citrustool_texture::layout_anim;
use citrustool_texture::layout_draw::draw;
use citrustool_texture::layout_patch::{self, LayoutEdit, PaneEdit};
use citrustool_texture::project::TextureProject;

const PROJECTS: [(&str, usize, usize); 2] = [
    (
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0",
        342,
        1733,
    ),
    ("Tomodachi Life v2.3.0", 875, 4196),
];

#[test]
fn every_layout_reads_draws_and_patches_back() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    for (name, want_layouts, want_anims) in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            eprintln!("no {name}; skipped");
            continue;
        }
        let project = TextureProject::open(&root).unwrap();
        let (mut layouts, mut anims, mut approximate) = (0, 0, 0);
        let mut slowest = Duration::ZERO;
        for file in project.layout_files() {
            let assets = project.layout_assets(&file.path).unwrap();
            let mut seen = Vec::new();
            for inner in &file.layouts {
                let where_ = format!("{}::{inner}", file.path);
                let bytes = project.layout_bytes(&file.path, inner).unwrap();
                let l = layout::read(&bytes).unwrap_or_else(|e| panic!("{where_}: {e}"));
                layouts += 1;
                approximate += usize::from(!l.approximations(&assets).is_empty());
                let start = Instant::now();
                let d = draw(&l, &assets);
                slowest = slowest.max(start.elapsed());
                assert_eq!(d.image.width, l.width.max(1.0) as usize, "{where_}");
                assert!(!d.cut_short, "{where_}");
                // a pane moved and moved back is the original
                if let Some(p) = l
                    .panes
                    .iter()
                    .find(|p| l.panes.iter().filter(|q| q.name == p.name).count() == 1)
                {
                    let edit = |x: f32| {
                        [LayoutEdit::Pane(PaneEdit {
                            pane: p.name.clone(),
                            x: Some(x),
                            ..PaneEdit::default()
                        })]
                    };
                    let moved = layout_patch::apply(&bytes, &edit(p.translate[0] + 7.0)).unwrap();
                    assert_ne!(moved, bytes, "{where_}");
                    let back = layout_patch::apply(&moved, &edit(p.translate[0])).unwrap();
                    assert_eq!(back, bytes, "{where_}");
                }
                // every material and pane the file lists is there to be named
                for p in &l.panes {
                    if let PaneKind::Picture(s) = &p.kind {
                        assert!(s.material < l.materials.len(), "{where_}");
                    }
                }
                for e in project.layout_anims(&file.path, inner).unwrap() {
                    let a = project
                        .layout_anim(&file.path, &e.member)
                        .unwrap_or_else(|why| panic!("{}: {why}", e.member));
                    if !e.other {
                        anims += 1;
                    } else if !seen.contains(&e.member) {
                        seen.push(e.member.clone());
                        anims += 1;
                    }
                    let mut posed = l.clone();
                    a.apply(&mut posed, f32::from(a.frames) / 2.0);
                    let start = Instant::now();
                    let _ = draw(&posed, &assets);
                    slowest = slowest.max(start.elapsed());
                }
            }
        }
        eprintln!(
            "{name}: {layouts} layouts, {anims} animations, {approximate} drawn approximately, \
             slowest draw {slowest:?}"
        );
        assert_eq!(layouts, want_layouts, "{name}");
        assert_eq!(anims, want_anims, "{name}");
    }
}

/// Damaged real files give errors or pictures, never a panic.
#[test]
fn damaged_layouts_and_animations_do_not_panic() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for (name, _, _) in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let project = TextureProject::open(&root).unwrap();
        for file in project.layout_files().into_iter().step_by(6) {
            let assets = project.layout_assets(&file.path).unwrap();
            let inner = &file.layouts[0];
            let bytes = project.layout_bytes(&file.path, inner).unwrap();
            for _ in 0..40 {
                let mut hurt = bytes.clone();
                for _ in 0..1 + next() % 8 {
                    let at = next() % hurt.len();
                    hurt[at] = next() as u8;
                }
                if next() % 8 == 0 {
                    hurt.truncate(next() % hurt.len());
                }
                if let Ok(l) = layout::read(&hurt) {
                    let _ = draw(&l, &assets);
                }
            }
            let anims = project.layout_anims(&file.path, inner).unwrap();
            let Some(e) = anims.first() else { continue };
            let original = project.layout(&file.path, inner).unwrap();
            let raw = project.layout_member(&file.path, &e.member).unwrap();
            for _ in 0..40 {
                let mut hurt = raw.clone();
                for _ in 0..1 + next() % 8 {
                    let at = next() % hurt.len();
                    hurt[at] = next() as u8;
                }
                if let Ok(a) = layout_anim::read(&hurt) {
                    let mut posed = original.clone();
                    a.apply(&mut posed, 5.0);
                    let _ = draw(&posed, &assets);
                }
            }
        }
    }
}
