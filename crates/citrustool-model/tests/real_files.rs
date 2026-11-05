//! Opt-in checks on the real games: set `CITRUSTOOL_CIA_DIR` to the samples folder.

mod common;

use std::path::{Path, PathBuf};

use citrustool_model::cgfx;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn cgfx_of(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.starts_with(b"CGFX") {
        return Some(bytes);
    }
    let name = path.file_name()?.to_str()?;
    if name.contains("_LZ") && bytes.first() == Some(&0x11) {
        let out = citrustool_texture::lz11::decompress(&bytes).ok()?;
        return out.starts_with(b"CGFX").then_some(out);
    }
    None
}

#[test]
fn every_model_of_both_games_reads() {
    let Ok(dir) = std::env::var("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    for game in [
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0",
        "Tomodachi Life v2.3.0",
    ] {
        let mut files = Vec::new();
        walk(&Path::new(&dir).join(game).join("0000/romfs"), &mut files);
        let (mut models, mut older, mut meshes, mut tris, mut bones) = (0, 0, 0, 0, 0);
        let (mut skinned, mut maps, mut off_bones, mut child_first) = (0, 0, 0, 0);
        let mut failures = Vec::new();
        for f in &files {
            let Some(bytes) = cgfx_of(f) else { continue };
            let list = match cgfx::models(&bytes) {
                Ok(list) => list,
                Err(e) if e.to_string().contains("older CGFX") => {
                    older += 1;
                    continue;
                }
                Err(e) => {
                    failures.push(format!("{}: {e}", f.display()));
                    continue;
                }
            };
            for m in list {
                models += 1;
                meshes += m.meshes.len();
                bones += m.bones.len();
                for mesh in &m.meshes {
                    tris += mesh.triangles();
                    skinned += usize::from(mesh.skinned());
                    let n = mesh.positions.len();
                    assert!(
                        mesh.indices.iter().all(|&i| (i as usize) < n),
                        "{}",
                        f.display()
                    );
                    assert!(
                        mesh.positions.iter().flatten().all(|v| v.is_finite()),
                        "{}",
                        f.display()
                    );
                    assert!(
                        mesh.normals.iter().flatten().all(|v| v.is_finite()),
                        "{}",
                        f.display()
                    );
                    assert!(mesh.material < m.materials.len());
                }
                maps += m
                    .materials
                    .iter()
                    .flat_map(|x| x.maps.iter().flatten())
                    .count();
                for (i, b) in m.bones.iter().enumerate() {
                    child_first += usize::from(b.parent.is_some_and(|p| p >= i));
                    // the world matrix we compute and the inverse the file holds undo each other
                    let full = cgfx::multiply(&b.inverse, &b.world);
                    let off = (0..3).any(|r| {
                        (0..4).any(|c| {
                            let want = if r == c { 1.0 } else { 0.0 };
                            (full[r][c] - want).abs() > 0.01 * (1.0 + b.world[r][3].abs())
                        })
                    });
                    off_bones += usize::from(off);
                }
            }
        }
        eprintln!(
            "{game}: {models} models, {older} of an older revision, {} failed, {meshes} meshes ({skinned} skinned), {tris} triangles, {bones} bones ({off_bones} off from their inverse, {child_first} before their parent), {maps} maps",
            failures.len()
        );
        for f in failures.iter().take(5) {
            eprintln!("  {f}");
        }
        assert!(models > 100, "{game}: only {models} models");
        assert!(older <= 3, "{game}: {older}");
        assert!(failures.is_empty(), "{game}");
        // what remains are bones scaled to nothing, which the game shows only when animated
        assert!(off_bones * 100 < bones, "{game}: {off_bones} of {bones}");
        assert_eq!(child_first, 0, "{game}");
    }
}

/// Every format on a sample of both games' models: writes without an error, and GLB and FBX hold
/// together. How other programs read the files is in the research note.
#[test]
fn every_format_writes_a_sample_of_both_games() {
    use citrustool_model::export::{Format, Options, Up, files};
    use citrustool_model::project::ModelProject;
    let Ok(dir) = std::env::var("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    for game in [
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0",
        "Tomodachi Life v2.3.0",
    ] {
        let project = ModelProject::open(&Path::new(&dir).join(game)).unwrap();
        let index = project.texture_index();
        let list = project.files();
        let mut written = 0;
        for path in list.iter().step_by(list.len() / 40 + 1) {
            for model in project.models(path).unwrap() {
                let textures = project.textures(path, &[&model], Some(&index)).unwrap();
                for format in Format::ALL {
                    for up in [Up::Y, Up::Z] {
                        let options = Options {
                            format,
                            up,
                            ..Options::default()
                        };
                        let Ok((out, _)) = files(&model, &textures, &options, &[]) else {
                            // a model with only meshes the game hides has nothing to export
                            assert!(model.meshes.iter().all(|m| !m.visible), "{path}");
                            continue;
                        };
                        written += 1;
                        let main = &out[0];
                        match format {
                            Format::Glb => {
                                let total =
                                    u32::from_le_bytes(main.bytes[8..12].try_into().unwrap());
                                assert_eq!(total as usize, main.bytes.len(), "{path}");
                            }
                            Format::Fbx => {
                                let mut at = 27;
                                while let Some(end) = main.bytes.get(at..at + 4) {
                                    let end = u32::from_le_bytes(end.try_into().unwrap()) as usize;
                                    if end == 0 {
                                        break;
                                    }
                                    assert!(end > at && end <= main.bytes.len(), "{path}");
                                    at = end;
                                }
                            }
                            Format::Gltf => {
                                let json = std::str::from_utf8(&main.bytes).unwrap();
                                let problems = common::gltf_problems(json, &out[1].bytes);
                                assert!(problems.is_empty(), "{path}: {problems:?}");
                            }
                            Format::Usda => {
                                let text = std::str::from_utf8(&main.bytes).unwrap();
                                let problems = common::usda_problems(text);
                                assert!(problems.is_empty(), "{path}: {problems:?}");
                            }
                            _ => {}
                        }
                        assert!(out.iter().all(|f| !f.path.contains("..")), "{path}");
                    }
                }
            }
        }
        eprintln!("{game}: {written} exports");
        assert!(written > 100, "{game}: {written}");
    }
}

/// How long the biggest models take to draw. A report, not a limit: the machine decides the numbers.
#[test]
fn render_times() {
    use citrustool_model::project::ModelProject;
    use citrustool_model::render::{Camera, Settings, render};
    let Ok(dir) = std::env::var("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    for game in [
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0",
        "Tomodachi Life v2.3.0",
    ] {
        let project = ModelProject::open(&Path::new(&dir).join(game)).unwrap();
        let index = project.texture_index();
        let triangles = |m: &citrustool_model::scene::Model| {
            m.meshes.iter().map(|m| m.indices.len() / 3).sum::<usize>()
        };
        let mut sizes: Vec<(usize, String, String)> = Vec::new();
        for path in project.files() {
            for model in project.models(&path).unwrap_or_default() {
                sizes.push((triangles(&model), path.clone(), model.name.clone()));
            }
        }
        sizes.sort();
        for (tris, path, name) in sizes.iter().rev().take(3) {
            {
                let list = project.models(path).unwrap();
                let model = list.iter().find(|m| &m.name == name).unwrap();
                let model = model.clone();
                let textures = project.textures(path, &[&model], Some(&index)).unwrap();
                let camera = Camera::framing(&model);
                for antialias in [1, 2] {
                    let settings = Settings {
                        antialias,
                        ..Settings::default()
                    };
                    let mut best = u128::MAX;
                    for _ in 0..5 {
                        let start = std::time::Instant::now();
                        std::hint::black_box(render(
                            &model, &textures, &camera, &settings, 800, 600,
                        ));
                        best = best.min(start.elapsed().as_millis());
                    }
                    eprintln!(
                        "{path} {} {tris} triangles, x{antialias}: {best} ms",
                        model.name
                    );
                }
            }
        }
    }
}
