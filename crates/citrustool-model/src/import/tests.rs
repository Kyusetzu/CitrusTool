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
