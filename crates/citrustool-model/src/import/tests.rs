//! A model exported and brought back, on the synthetic file with its three kinds of shape.

use super::*;
use crate::export::{Format, Options, files};
use crate::render::Textures;
use crate::testing;

fn original() -> Model {
    cgfx::models(&testing::cgfx_model()).unwrap().remove(0)
}

fn exported(options: &Options) -> GltfFile {
    let (out, _) = files(&original(), &Textures::default(), options, &[]).unwrap();
    let (json, bin) = glb_of(&out[0].bytes);
    crate::gltf_in::parse(json, bin).unwrap()
}

fn glb_of(bytes: &[u8]) -> (&[u8], &[u8]) {
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    (&bytes[20..20 + json_len], &bytes[20 + json_len + 8..])
}

fn glb() -> Options {
    Options {
        format: Format::Glb,
        hidden_meshes: true,
        ..Options::default()
    }
}

fn run(file: &GltfFile) -> Imported {
    import(
        &testing::cgfx_model(),
        "thing",
        file,
        &ImportOptions::default(),
    )
    .unwrap()
}

fn near(a: [f32; 3], b: [f32; 3], how: f32) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= how)
}

/// Every vertex of `new` is one of `old`: at the same place, and with its UV and bones. Vertices can
/// change order when a triangle goes to another sub-mesh that can also hold it.
fn same_vertices(new: &crate::scene::Mesh, old: &crate::scene::Mesh, how: f32) {
    assert_eq!(new.indices.len(), old.indices.len(), "{}", new.name);
    for (i, p) in new.positions.iter().enumerate() {
        let found = old.positions.iter().enumerate().any(|(o, q)| {
            near(*p, *q, how)
                && (old.uvs[0].is_empty()
                    || ((new.uvs[0][i][0] - old.uvs[0][o][0]).abs() < 1e-2
                        && (new.uvs[0][i][1] - old.uvs[0][o][1]).abs() < 1e-2))
                && (old.joints.is_empty() || new.joints[i][0] == old.joints[o][0])
        });
        assert!(
            found,
            "{}: vertex {i} at {p:?} is not among {:?}",
            new.name, old.positions
        );
    }
}

#[test]
fn what_went_out_comes_back_in_place() {
    let result = run(&exported(&glb()));
    assert!(
        result.report.refused.is_empty(),
        "{:?}",
        result.report.refused
    );
    assert_eq!(result.report.done.len(), 3);
    // the fan of the third is written as a list, which takes more room, and the two sub-meshes of
    // the second read one vertex as different bones, so it needs two
    let level = |name: &str| {
        result
            .report
            .done
            .iter()
            .find(|m| m.name == name)
            .unwrap()
            .level
    };
    assert_eq!(level("arm"), Level::InPlace);
    let back = cgfx::models(&result.bytes).unwrap().remove(0);
    let was = original();
    for (new, old) in back.meshes.iter().zip(&was.meshes) {
        assert_eq!(new.visible, old.visible);
        same_vertices(new, old, 1e-3);
    }
    assert_eq!(back.materials, was.materials, "materials are not touched");
    assert_eq!(back.bones, was.bones);
}

#[test]
fn a_list_of_the_same_size_does_not_grow_the_file() {
    let mut file = exported(&glb());
    file.meshes.retain(|m| m.name == "arm");
    let was = testing::cgfx_model();
    let result = run(&file);
    assert_eq!(result.bytes.len(), was.len());
    assert_eq!(result.report.untouched, ["body", "extra"]);
    assert_eq!(result.report.done[0].level, Level::InPlace);
}

#[test]
fn a_mesh_moved_in_an_editor_arrives_moved() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    for p in &mut arm.positions {
        p[0] += 1.5;
    }
    let back = cgfx::models(&run(&file).bytes).unwrap().remove(0);
    let was = original();
    for (new, old) in back.meshes[0]
        .positions
        .iter()
        .zip(&was.meshes[0].positions)
    {
        assert!(near(*new, [old[0] + 1.5, old[1], old[2]], 1e-3));
    }
    assert_eq!(
        back.meshes[1].positions, was.meshes[1].positions,
        "the others stay"
    );
}

#[test]
fn a_larger_mesh_goes_to_the_end_and_the_file_says_how_large_it_is() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    let copy = arm.clone();
    for t in 0..4 {
        join(arm, &copy);
        let _ = t;
    }
    let was = testing::cgfx_model();
    let result = run(&file);
    let done = result.report.done.iter().find(|m| m.name == "arm").unwrap();
    assert!(
        matches!(done.level, Level::Appended(n) if n > 0),
        "{:?}",
        done.level
    );
    assert!(result.bytes.len() > was.len());
    let r = Reader::new(&result.bytes);
    assert_eq!(
        r.u32(0xC).unwrap() as usize,
        result.bytes.len(),
        "the file's size"
    );
    let tail = Tail::new(&r).unwrap();
    assert_eq!(
        tail.image + r.u32(tail.image + 4).unwrap() as usize,
        result.bytes.len(),
        "the block's size"
    );
    let back = cgfx::models(&result.bytes).unwrap().remove(0);
    assert_eq!(back.meshes[0].indices.len(), copy.indices.len() * 5);
    assert_eq!(back.texture_names(), original().texture_names());
}

#[test]
fn nothing_outside_what_was_patched_moves_when_a_file_grows() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    let copy = arm.clone();
    join(arm, &copy);
    join(arm, &copy);
    let was = testing::cgfx_model();
    let result = run(&file);
    let textures = citrustool_texture::cgfx::textures;
    assert_eq!(
        textures(&result.bytes).unwrap().len(),
        textures(&was).unwrap().len()
    );
    assert_eq!(
        cgfx::luts(&result.bytes).unwrap().len(),
        cgfx::luts(&was).unwrap().len()
    );
    let changed = was
        .iter()
        .zip(&result.bytes)
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed < was.len() / 4, "{changed} of {}", was.len());
}

#[test]
fn many_vertices_take_wide_indices() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    let copy = arm.clone();
    for n in 0..120 {
        // apart from each other, or they would be one
        let mut moved = copy.clone();
        for p in &mut moved.positions {
            p[2] += n as f32 + 1.0;
        }
        join(arm, &moved);
    }
    let back = cgfx::models(&run(&file).bytes).unwrap().remove(0);
    assert_eq!(back.meshes[0].positions.len(), copy.positions.len() * 121);
    let top = *back.meshes[0].indices.iter().max().unwrap();
    assert!(top > 255, "{top}");
}

#[test]
fn z_up_scale_and_flip_are_undone() {
    let options = Options {
        up: crate::export::Up::Z,
        scale: 10.0,
        flip_v: true,
        ..glb()
    };
    let file = exported(&options);
    assert_eq!(file.up_z, Some(true));
    let back = cgfx::models(&run(&file).bytes).unwrap().remove(0);
    let was = original();
    for (new, old) in back.meshes.iter().zip(&was.meshes) {
        same_vertices(new, old, 1e-2);
    }
}

#[test]
fn names_decide_and_an_editors_suffix_does_not_matter() {
    let mut file = exported(&glb());
    file.meshes[0].name = "arm.001".into();
    assert!(run(&file).report.refused.is_empty());
    let mut file = exported(&glb());
    file.meshes[0].name = "nobody".into();
    let report = run(&file).report;
    assert_eq!(report.refused[0].0, "nobody");
    assert!(report.refused[0].1.contains("no mesh of this name"));
    assert!(report.untouched.contains(&"arm".to_string()));
}

#[test]
fn an_unknown_bone_or_missing_weights_are_refused() {
    let mut file = exported(&glb());
    file.bones[1].0 = "ghost".into();
    let report = run(&file).report;
    assert!(
        report.refused.iter().any(|(_, why)| why.contains("ghost")),
        "{report:?}"
    );
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    arm.joints.clear();
    arm.weights.clear();
    let report = run(&file).report;
    assert!(
        report
            .refused
            .iter()
            .any(|(n, why)| n == "arm" && why.contains("no weights"))
    );
}

#[test]
fn a_bone_no_palette_holds_is_refused_and_names_itself() {
    // the rigid mesh's palette holds the arm alone
    let mut file = exported(&glb());
    let root = file.bones.iter().position(|(n, _)| n == "root").unwrap();
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    arm.joints.fill([Some(root), None, None, None]);
    let report = run(&file).report;
    let why = &report.refused.iter().find(|(n, _)| n == "arm").unwrap().1;
    assert!(
        why.contains("root") && why.contains("longer bone list"),
        "{why}"
    );
}

#[test]
fn a_refused_mesh_leaves_the_others_and_the_bytes_of_its_own() {
    let mut file = exported(&glb());
    let was = testing::cgfx_model();
    file.meshes[0].name = "nobody".into();
    let result = run(&file);
    assert_eq!(result.report.done.len(), 2);
    assert_eq!(
        cgfx::models(&result.bytes).unwrap()[0].meshes[0],
        original().meshes[0]
    );
    let _ = was;
}

#[test]
fn a_mesh_without_triangles_is_hidden() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    arm.indices.clear();
    let result = run(&file);
    let done = result.report.done.iter().find(|m| m.name == "arm").unwrap();
    assert_eq!(done.level, Level::Hidden);
    assert!(!cgfx::models(&result.bytes).unwrap()[0].meshes[0].visible);
}

#[test]
fn weights_stay_whole_in_the_steps_of_their_format() {
    let v = Vertex {
        shares: [0.333, 0.333, 0.334, 0.0],
        count: 3,
        ..Vertex::default()
    };
    let w = weights_in_steps(&v, 0.01);
    assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-4, "{w:?}");
}

#[test]
fn a_box_grows_with_its_mesh() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    arm.positions[0][1] += 50.0;
    let result = run(&file);
    let r = Reader::new(&result.bytes);
    let at = model_at(&r, "thing").unwrap();
    let shape = r.pointers(at + 0xC4).unwrap()[0];
    if let Some(boxed) = r.pointer(shape + 0x1C) {
        assert!(r.vec3(boxed + 0x34).unwrap()[1] >= 50.0);
    }
}

#[test]
fn scales_fit_or_say_why_not() {
    let attr = Attr {
        at: 0,
        name: 0,
        format: FORMAT_BYTE,
        elements: 3,
        scale: 0.5,
        offset: 0,
    };
    assert_eq!(fitting_scale(&attr, [10.0, -20.0].into_iter()), Ok(0.5));
    let bigger = fitting_scale(&attr, [100.0].into_iter()).unwrap();
    assert!(100.0 / bigger <= 127.0 && bigger > 0.5);
    let unsigned = Attr {
        format: FORMAT_UBYTE,
        ..attr
    };
    assert!(fitting_scale(&unsigned, [-1.0].into_iter()).is_err());
    let float = Attr {
        format: FORMAT_FLOAT,
        ..attr
    };
    assert_eq!(fitting_scale(&float, [1e9].into_iter()), Ok(0.5));
}

#[test]
fn a_broken_file_gives_an_error_not_a_panic() {
    let file = exported(&glb());
    let good = testing::cgfx_model();
    for at in (0..good.len()).step_by(3) {
        let mut bytes = good.clone();
        bytes[at] ^= 0xFF;
        let _ = import(&bytes, "thing", &file, &ImportOptions::default());
    }
    for len in (0..good.len()).step_by(9) {
        let _ = import(&good[..len], "thing", &file, &ImportOptions::default());
    }
}

#[test]
fn without_a_block_to_grow_a_larger_mesh_is_refused_and_a_smaller_one_fits() {
    // the same model without the block at its end
    let mut bytes = testing::cgfx_model();
    let at = bytes.len() - 8;
    bytes.truncate(at);
    let mut file = exported(&glb());
    file.meshes.retain(|m| m.name == "arm");
    let fits = import(&bytes, "thing", &file, &ImportOptions::default()).unwrap();
    assert_eq!(fits.report.done.len(), 1);
    let arm = &mut file.meshes[0];
    let copy = arm.clone();
    let mut moved = copy.clone();
    for p in &mut moved.positions {
        p[2] += 5.0;
    }
    join(arm, &moved);
    let grown = import(&bytes, "thing", &file, &ImportOptions::default()).unwrap();
    assert!(grown.report.refused[0].1.contains("no image block"));
    assert_eq!(grown.bytes, bytes, "left as it was");
}

/// Points `from`'s vertex data at `to`'s, as a file can.
fn with_shared_buffer(bytes: &mut [u8], from: usize, to: usize) {
    let r = Reader::new(bytes);
    let at = model_at(&r, "thing").unwrap();
    let shapes = r.pointers(at + 0xC4).unwrap();
    let stream = |s: usize| {
        r.pointers(shapes[s] + 0x38)
            .unwrap()
            .into_iter()
            .find(|v| r.u32(*v) == Some(INTERLEAVED))
            .unwrap()
    };
    let (a, b) = (stream(from), stream(to));
    let (len, start) = r.list(b + 0x14, 1).unwrap();
    let rel = (start as i64 - (a + 0x18) as i64) as u32;
    let _ = len;
    bytes[a + 0x18..a + 0x1C].copy_from_slice(&rel.to_le_bytes());
}

#[test]
fn a_buffer_another_mesh_also_reads_is_not_written_over() {
    let mut bytes = testing::cgfx_model();
    with_shared_buffer(&mut bytes, 1, 0);
    let before = cgfx::models(&bytes).unwrap().remove(0);
    let mut file = exported(&glb());
    file.meshes.retain(|m| m.name == "arm");
    for p in &mut file.meshes[0].positions {
        p[0] += 3.0;
    }
    let done = import(&bytes, "thing", &file, &ImportOptions::default()).unwrap();
    let after = cgfx::models(&done.bytes).unwrap().remove(0);
    assert_eq!(after.meshes[1].positions, before.meshes[1].positions);
    assert!(matches!(done.report.done[0].level, Level::Appended(_)));
    assert!(
        (after.meshes[0].positions[0][0] - before.meshes[0].positions[0][0] - 3.0).abs() < 1e-3
    );
}

#[test]
fn two_meshes_of_one_name_are_told_apart_by_what_the_export_wrote_or_refused() {
    let mut model = original();
    model.meshes[0].name = "sam".into();
    model.meshes[1].name = "sam".into();
    model.meshes[0].visible = false;
    let (out, _) = files(
        &model,
        &Textures::default(),
        &Options {
            format: Format::Glb,
            ..Options::default()
        },
        &[],
    )
    .unwrap();
    let (json, bin) = glb_of(&out[0].bytes);
    let read = crate::gltf_in::parse(json, bin).unwrap();
    let same = read.meshes.iter().find(|m| m.name == "sam").unwrap();
    assert_eq!(same.source, Some(1), "the shown one");
    // and it reaches the shown one, not the hidden one of that name
    let done = import(
        &bytes_named_same(),
        "thing",
        &read,
        &ImportOptions::default(),
    )
    .unwrap();
    assert!(done.report.refused.is_empty(), "{:?}", done.report.refused);
    assert!(
        done.report.untouched.contains(&"sam".to_string()),
        "{:?}",
        done.report
    );
    // without that, a name that fits two meshes is not guessed at
    let mut bytes = testing::cgfx_model();
    let names = bytes.windows(4).position(|w| w == b"arm\0").unwrap();
    let body = bytes.windows(5).position(|w| w == b"body\0").unwrap();
    bytes[names..names + 4].copy_from_slice(b"abc\0");
    bytes[body..body + 5].copy_from_slice(b"abc\0\0");
    let mut file = exported(&glb());
    file.meshes.retain(|m| m.name == "arm");
    file.meshes[0].name = "abc".into();
    file.meshes[0].source = None;
    let done = import(&bytes, "thing", &file, &ImportOptions::default());
    if let Ok(done) = done {
        assert!(
            done.report
                .refused
                .iter()
                .any(|(_, why)| why.contains("several")),
            "{:?}",
            done.report
        );
    }
}

/// What an editor writes that keeps names and drops all else this tool left in the file.
fn without_extras(bytes: &[u8]) -> GltfFile {
    let model = cgfx::models(bytes).unwrap().remove(0);
    let (out, _) = files(&model, &Textures::default(), &glb(), &[]).unwrap();
    let (json, bin) = glb_of(&out[0].bytes);
    let mut file = crate::gltf_in::parse(json, bin).unwrap();
    file.meshes.iter_mut().for_each(|m| m.source = None);
    file
}

#[test]
fn meshes_of_one_name_come_back_by_the_numbers_the_export_gave_them() {
    // `bytes_named_same`, with both of them shown
    let mut bytes = bytes_named_same();
    let r = Reader::new(&bytes);
    let at = model_at(&r, "thing").unwrap();
    let first = r.pointers(at + 0xB4).unwrap()[0];
    bytes[first + 0x24] = 1;
    let old = cgfx::models(&bytes).unwrap().remove(0);
    let twins: Vec<usize> = (0..old.meshes.len())
        .filter(|&i| old.meshes[i].name == "sam")
        .collect();
    assert_eq!(twins.len(), 2);
    assert!(twins.iter().all(|&i| old.meshes[i].visible));

    let mut file = without_extras(&bytes);
    file.meshes.reverse();
    let moved = file.meshes.iter_mut().find(|m| m.name == "sam_2").unwrap();
    moved.positions.iter_mut().for_each(|p| p[0] += 0.5);
    let done = import(&bytes, "thing", &file, &ImportOptions::default()).unwrap();
    assert!(done.report.refused.is_empty(), "{:?}", done.report.refused);
    let new = cgfx::models(&done.bytes).unwrap().remove(0);
    let left = |m: &crate::scene::Mesh| {
        let x = m.positions.iter().map(|p| p[0]);
        x.fold(f32::INFINITY, f32::min)
    };
    let shift = |i: usize| left(&new.meshes[i]) - left(&old.meshes[i]);
    assert!(shift(twins[0]).abs() < 0.02, "{}", shift(twins[0]));
    assert!((shift(twins[1]) - 0.5).abs() < 0.02, "{}", shift(twins[1]));

    // with one of them gone, nobody can say which the other was
    for gone in ["sam", "sam_2"] {
        let mut less = file.clone();
        less.meshes.retain(|m| m.name != gone);
        let done = import(&bytes, "thing", &less, &ImportOptions::default()).unwrap();
        let [(_, why)] = &done.report.refused[..] else {
            panic!("{gone}: {:?}", done.report.refused);
        };
        assert!(why.contains("Custom Properties"), "{why}");
    }
    // a hidden one among them: an export without it numbers the other differently
    let hidden = bytes_named_same();
    let done = import(
        &hidden,
        "thing",
        &without_extras(&hidden),
        &ImportOptions::default(),
    );
    let refused = done.unwrap().report.refused;
    assert_eq!(refused.len(), 2, "{refused:?}");
}

#[test]
fn a_number_in_a_mesh_name_is_not_taken_for_one_the_export_gave() {
    let mut model = original();
    for (i, name) in ["eye", "eye", "eye_2"].iter().enumerate() {
        model.meshes[i].name = name.to_string();
        model.meshes[i].visible = true;
    }
    let names: Vec<String> = model.meshes.iter().map(|m| m.name.clone()).collect();
    let file = |names: &[&str]| GltfFile {
        meshes: names
            .iter()
            .map(|n| GltfMesh {
                name: n.to_string(),
                ..GltfMesh::default()
            })
            .collect(),
        ..GltfFile::default()
    };
    let places = |list: &[&str]| -> Vec<(usize, usize)> {
        let mut report = ImportReport::default();
        let wanted = wanted_meshes(&file(list), &names, &model, &mut report);
        let mut at: Vec<(usize, usize)> = wanted
            .iter()
            .map(|(place, m)| (list.iter().position(|n| *n == m.name).unwrap(), *place))
            .collect();
        at.sort();
        assert_eq!(at.len() + report.refused.len(), list.len());
        at
    };
    // the export calls them eye, eye_2 and eye_2_2
    assert_eq!(
        places(&["eye", "eye_2", "eye_2_2"]),
        [(0, 0), (1, 1), (2, 2)]
    );
    // alone, eye_2 may be the second eye or the one of that name
    assert_eq!(places(&["eye_2"]), []);
}

#[test]
fn a_mesh_with_weights_on_part_of_it_is_refused_not_a_panic() {
    let mut file = exported(&glb());
    let arm = file.meshes.iter_mut().find(|m| m.name == "arm").unwrap();
    arm.joints.pop();
    let report = run(&file).report;
    assert!(
        report
            .refused
            .iter()
            .any(|(n, why)| n == "arm" && why.contains("weights")),
        "{report:?}"
    );
}

#[test]
fn joined_meshes_keep_each_attribute_on_its_own_vertices() {
    let mut first = GltfMesh {
        positions: vec![[0.0; 3]; 2],
        ..GltfMesh::default()
    };
    let second = GltfMesh {
        positions: vec![[1.0; 3]; 2],
        normals: vec![[0.0, 1.0, 0.0]; 2],
        colors: vec![[1.0; 4]; 2],
        uvs: vec![vec![[0.5; 2]; 2]],
        ..GltfMesh::default()
    };
    join(&mut first, &second);
    assert_eq!(first.positions.len(), 4);
    assert!(first.normals.is_empty() || first.normals.len() == 4);
    assert!(first.colors.is_empty() || first.colors.len() == 4);
    let mut third = second.clone();
    join(
        &mut third,
        &GltfMesh {
            positions: vec![[2.0; 3]; 1],
            ..GltfMesh::default()
        },
    );
    assert_eq!(
        third.normals[..2],
        second.normals[..2],
        "a prefix stays where it was"
    );
}

#[test]
fn a_float_attribute_with_a_scale_round_trips() {
    let attr = Attr {
        at: 0,
        name: 0,
        format: FORMAT_FLOAT,
        elements: 1,
        scale: 0.5,
        offset: 0,
    };
    let mut out = [0u8; 4];
    put_number(&mut out, &attr, 0.5, 0, 1.0);
    assert_eq!(f32::from_le_bytes(out) * 0.5, 1.0);
}

#[test]
fn an_exact_name_comes_before_a_stripped_one() {
    let names = vec!["a".to_string(), "a.1".to_string()];
    assert_eq!(find_name(&names, "a.1"), vec![1]);
    assert_eq!(find_name(&names, "a"), vec![0]);
    assert_eq!(
        find_name(&names, "a.002"),
        vec![0],
        "an editor's copy of the first"
    );
    assert!(find_name(&names, "b").is_empty());
}

#[test]
fn something_after_the_image_block_keeps_the_file_from_growing() {
    let mut bytes = testing::cgfx_model();
    bytes.extend_from_slice(b"XTRA");
    assert!(Tail::new(&Reader::new(&bytes)).is_err());
    let mut padded = testing::cgfx_model();
    padded.extend_from_slice(&[0; 8]);
    assert!(Tail::new(&Reader::new(&padded)).is_ok());
}

#[test]
fn a_vertex_of_two_bones_does_not_land_in_a_rigid_part() {
    let vertex = Vertex {
        bones: [1, 2, 0, 0],
        shares: [0.5, 0.5, 0.0, 0.0],
        count: 2,
        ..Vertex::default()
    };
    let sub = |palette: Vec<usize>, smooth| Sub {
        palette,
        smooth,
        descriptors: vec![1],
    };
    let subs = [sub(vec![1, 2], false), sub(vec![1, 2], true)];
    assert_eq!(sub_for(&subs, &[vertex], &[0, 0, 0]), Some(1));
    let empty = [
        Sub {
            palette: vec![1, 2],
            smooth: true,
            descriptors: Vec::new(),
        },
        sub(vec![1, 2], true),
    ];
    assert_eq!(
        sub_for(&empty, &[vertex], &[0, 0, 0]),
        Some(1),
        "a part without faces holds nothing"
    );
}

#[test]
fn an_attribute_nothing_here_knows_refuses_the_mesh() {
    let attr = Attr {
        at: 0,
        name: 9,
        format: FORMAT_FLOAT,
        elements: 1,
        scale: 1.0,
        offset: 0,
    };
    assert!(unknown_attribute(&[attr]).is_some());
    let known = Attr { name: 8, ..attr };
    assert!(unknown_attribute(&[known]).is_none());
}

#[test]
fn what_an_import_changes_is_all_it_changes() {
    let mut bad = testing::cgfx_model();
    let good = bad.clone();
    // a model's other mesh altered behind its back
    let r = Reader::new(&good);
    let at = model_at(&r, "thing").unwrap();
    let shape = r.pointers(at + 0xC4).unwrap()[1];
    let stream = r
        .pointers(shape + 0x38)
        .unwrap()
        .into_iter()
        .find(|v| r.u32(*v) == Some(INTERLEAVED))
        .unwrap();
    let (_, start) = r.list(stream + 0x14, 1).unwrap();
    bad[start] ^= 0x40;
    assert!(same_except(&good, &bad, "thing", &[0]).is_err());
    assert!(same_except(&good, &bad, "thing", &[1]).is_ok());
    assert!(same_except(&good, &good, "thing", &[]).is_ok());
}

/// The synthetic file with its first two meshes under one name, the first of them hidden.
fn bytes_named_same() -> Vec<u8> {
    let mut bytes = testing::cgfx_model();
    let arm = bytes.windows(4).position(|w| w == b"arm\0").unwrap();
    let body = bytes.windows(5).position(|w| w == b"body\0").unwrap();
    bytes[arm..arm + 4].copy_from_slice(b"sam\0");
    bytes[body..body + 5].copy_from_slice(b"sam\0\0");
    let r = Reader::new(&bytes);
    let at = model_at(&r, "thing").unwrap();
    let first = r.pointers(at + 0xB4).unwrap()[0];
    bytes[first + 0x24] = 0;
    bytes
}
