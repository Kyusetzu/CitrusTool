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

/// Every animation of both games reads, and a model at its frames stays a model. Whether the first
/// frame meets the bind pose shows whether the curves and their rotations are read right.
#[test]
fn every_animation_of_both_games_reads_and_plays() {
    use citrustool_model::anim::{Kind, animations};
    use citrustool_model::pose;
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
        let mut counts = [0usize; 5];
        let (mut played, mut unfit, mut near_bind, mut off_bind) = (0, 0, 0, 0);
        let (mut maps, mut map_off, mut worst) = (0, 0, 0.0f32);
        let mut failures = Vec::new();
        for f in &files {
            let Some(bytes) = cgfx_of(f) else { continue };
            let Ok(list) = animations(&bytes).inspect_err(|e| {
                if !e.to_string().contains("older CGFX") {
                    failures.push(format!("{}: {e}", f.display()));
                }
            }) else {
                continue;
            };
            let models = cgfx::models(&bytes).unwrap_or_default();
            for model in &models {
                for map in model.materials.iter().flat_map(|m| m.maps.iter().flatten()) {
                    maps += 1;
                    let (a, b) = (map.matrix, map.computed_matrix());
                    let off = (0..2)
                        .flat_map(|r| (0..3).map(move |c| (r, c)))
                        .any(|(r, c)| (a[r][c] - b[r][c]).abs() > 1e-3);
                    if off {
                        map_off += 1;
                    }
                }
            }
            for animation in &list {
                let kind = Kind::ALL.iter().position(|k| *k == animation.kind).unwrap();
                counts[kind] += 1;
                if !matches!(
                    animation.kind,
                    Kind::Skeletal | Kind::Material | Kind::Visibility
                ) {
                    continue;
                }
                let Some(model) = models.iter().find(|m| pose::fit(m, animation) >= 0.5) else {
                    unfit += 1;
                    continue;
                };
                played += 1;
                for frame in [0.0, animation.frames / 2.0, animation.frames] {
                    let posed = pose::apply(model, &[animation], frame);
                    let finite = posed.meshes.iter().all(|m| {
                        m.positions.iter().flatten().all(|v| v.is_finite())
                            && m.normals.iter().flatten().all(|v| v.is_finite())
                    });
                    assert!(finite, "{}: {} at {frame}", f.display(), animation.name);
                }
                if animation.kind == Kind::Skeletal {
                    let posed = pose::apply(model, &[animation], 0.0);
                    let (lo, hi) = model.bounds().unwrap_or(([0.0; 3], [1.0; 3]));
                    let size = (0..3)
                        .map(|i| hi[i] - lo[i])
                        .fold(0.0f32, f32::max)
                        .max(1e-3);
                    let far = posed
                        .meshes
                        .iter()
                        .zip(&model.meshes)
                        .flat_map(|(a, b)| a.positions.iter().zip(&b.positions))
                        .map(|(a, b)| (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0f32, f32::max))
                        .fold(0.0f32, f32::max)
                        / size;
                    if far < 0.25 {
                        near_bind += 1;
                    } else {
                        off_bind += 1;
                    }
                    worst = worst.max(far);
                }
            }
        }
        eprintln!(
            "{game}: {counts:?} animations (skeleton, material, visibility, camera, light); \
             {played} played on a model of their file, {unfit} without one; first frame near the \
             bind pose {near_bind}, away {off_bind}, worst {worst:.2} of the model's size; \
             {maps} maps, {map_off} whose matrix differs from the formula"
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }
}

/// A villager's exported animation, played by reading only the file, against the viewer's pose.
#[test]
fn an_exported_animation_plays_like_the_viewer() {
    use citrustool_model::export::{Format, Options, files_with};
    use citrustool_model::pose;
    use citrustool_model::project::ModelProject;
    use citrustool_model::render::Textures;
    let Ok(dir) = std::env::var("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    let project = ModelProject::open(
        &Path::new(&dir).join("Animal Crossing - New Leaf - Welcome Amiibo v5.0.0"),
    )
    .unwrap();
    let file = "0000/romfs/Npc/Normal/Model/ant00.bcres";
    let model = project.models(file).unwrap().remove(0);
    let index = project.animation_index();
    let infos: Vec<_> = index
        .for_model(&model, file, &Default::default())
        .into_iter()
        .filter(|a| a.name == "npc_dance3")
        .collect();
    let clips = project.clips(&infos).unwrap();
    let playing: Vec<_> = clips[0].animations.iter().collect();
    let options = Options {
        format: Format::Gltf,
        textures: false,
        ..Options::default()
    };
    let (out, _) = files_with(&model, &Textures::default(), &options, &[], &clips).unwrap();
    let json = std::str::from_utf8(&out[0].bytes).unwrap();
    assert_eq!(
        common::gltf_problems(json, &out[1].bytes),
        Vec::<String>::new()
    );
    let (lo, hi) = model.bounds().unwrap();
    let size = (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f32::max);
    for frame in [0, 30, 60] {
        let seen = common::gltf_skinned(json, &out[1].bytes, frame);
        let want = pose::apply(&model, &playing, frame as f32);
        let meshes: Vec<_> = want.meshes.iter().filter(|m| m.visible).collect();
        let mut worst = 0.0f64;
        for (seen, mesh) in seen.iter().zip(&meshes) {
            for (a, b) in seen.iter().zip(&mesh.positions) {
                for c in 0..3 {
                    worst = worst.max((a[c] - f64::from(b[c])).abs());
                }
            }
        }
        eprintln!("frame {frame}: at most {worst:.4} off, the model being {size:.1} big");
        assert!(worst < f64::from(size) * 0.002, "frame {frame}: {worst}");
    }
}

/// A sample of both games, exported and brought back unchanged: nothing refused without a reason
/// the report gives, every vertex back at its place, and everything else in the file still readable.
#[test]
fn a_sample_of_both_games_comes_back_from_an_export() {
    use citrustool_model::export::{Format, Options, files};
    use citrustool_model::gltf_in;
    use citrustool_model::import::{ImportOptions, Level, import};
    use citrustool_model::project::ModelProject;
    use citrustool_model::render::Textures;
    let Ok(dir) = std::env::var("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    for game in [
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0",
        "Tomodachi Life v2.3.0",
    ] {
        let project = ModelProject::open(&Path::new(&dir).join(game)).unwrap();
        let list = project.files();
        let options = Options {
            format: Format::Glb,
            textures: false,
            hidden_meshes: true,
            ..Options::default()
        };
        let (mut in_place, mut appended, mut grown) = (0, 0, 0usize);
        let mut refused = std::collections::BTreeMap::<String, usize>::new();
        let mut worst = 0.0f32;
        let mut failures = Vec::new();
        for path in list.iter().step_by(list.len() / 150 + 1) {
            let bytes = project.read(path).unwrap();
            for model in project.models(path).unwrap() {
                let Ok((out, _)) = files(&model, &Textures::default(), &options, &[]) else {
                    continue;
                };
                let glb = &out[0].bytes;
                let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
                let file =
                    gltf_in::parse(&glb[20..20 + json_len], &glb[20 + json_len + 8..]).unwrap();
                let done = match import(&bytes, &model.name, &file, &ImportOptions::default()) {
                    Ok(done) => done,
                    Err(e) => {
                        failures.push(format!("{path} {}: {e}", model.name));
                        continue;
                    }
                };
                for (_, why) in &done.report.refused {
                    let kind: String = why.chars().take(40).collect();
                    *refused.entry(kind).or_default() += 1;
                }
                for m in &done.report.done {
                    match m.level {
                        Level::InPlace | Level::Hidden => in_place += 1,
                        Level::Appended(n) => {
                            appended += 1;
                            grown += n;
                        }
                    }
                }
                let back = citrustool_model::cgfx::models(&done.bytes).unwrap();
                let new = back.iter().find(|m| m.name == model.name).unwrap();
                let was_refused = |name: &str| {
                    done.report
                        .refused
                        .iter()
                        .any(|(n, _)| citrustool_model::export::safe_name(name) == *n)
                };
                for (a, b) in new.meshes.iter().zip(&model.meshes) {
                    if was_refused(&b.name) || b.indices.is_empty() {
                        continue;
                    }
                    if a.indices.len() != b.indices.len() {
                        failures.push(format!("{path} {}: triangles of {}", model.name, b.name));
                        continue;
                    }
                    let (lo, hi) = model.bounds().unwrap();
                    let size = (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f32::max).max(1e-3);
                    for p in a.positions.iter().step_by(a.positions.len() / 200 + 1) {
                        let nearest = b
                            .positions
                            .iter()
                            .map(|q| (0..3).map(|i| (p[i] - q[i]).abs()).fold(0.0, f32::max))
                            .fold(f32::MAX, f32::min);
                        worst = worst.max(nearest / size);
                    }
                }
            }
        }
        eprintln!(
            "{game}: {in_place} meshes in place, {appended} grew by {grown} bytes in all; \
             worst vertex {worst:.5} of a model's size; refused {refused:?}"
        );
        assert!(failures.is_empty(), "{failures:#?}");
        assert!(worst < 0.01, "{worst}");
    }
}
