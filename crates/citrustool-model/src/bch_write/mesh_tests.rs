//! Meshes exported from a synthetic BCH and brought back into it.

use super::*;
use crate::export::{Format, Options, files};
use crate::import::Level;
use crate::render::Textures;
use citrustool_h3d::testing::{self, BoneSpec, DataPointer, MaterialSpec, MeshSpec, ModelSpec};
use citrustool_h3d::{self as h3d, Bch, H3dMesh, Section};

fn identity() -> [[f32; 4]; 3] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]
}

/// Two plain meshes: "a" (short positions × 0.5 + (1, 2, 3), byte normals, float texture
/// coordinates, four bytes of padding, 16-bit indices) and "b" (a fixed colour, 8-bit indices).
fn plain_scene() -> testing::Scene {
    let a = MeshSpec {
        group: 0,
        positions: vec![[0, 0, 0], [4, 0, 0], [0, 4, 0], [4, 4, 0]],
        scale: 0.5,
        offset: [1.0, 2.0, 3.0],
        normals: vec![[0, 0, 127]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
        padding: true,
        indices: vec![0, 1, 2, 2, 1, 3],
        wide: true,
        ..MeshSpec::default()
    };
    let b = MeshSpec {
        group: 1,
        positions: vec![[0, 0, 0], [8, 0, 0], [0, 8, 0]],
        scale: 0.25,
        color: Some([0.25, 0.5, 0.75, 1.0]),
        indices: vec![0, 1, 2],
        ..MeshSpec::default()
    };
    testing::Scene {
        models: vec![ModelSpec {
            name: "thing".into(),
            materials: vec![MaterialSpec {
                texture: Some("tex".into()),
                ..MaterialSpec::default()
            }],
            meshes: vec![a, b],
            bones: vec![BoneSpec {
                name: "root".into(),
                flags: 1 << 25 | 1 << 23,
                scale: [1.0; 3],
                inverse: identity(),
                ..BoneSpec::default()
            }],
            groups: vec!["a".into(), "b".into()],
            hidden: Vec::new(),
        }],
        ..testing::Scene::default()
    }
}

/// Three meshes on a two-bone skeleton (the arm 2 up from the root), one per skinning kind:
/// "k0" follows the arm as a whole, "k1" is smooth on both bones, "k2" rigid on the arm.
fn skinned_scene() -> testing::Scene {
    let mut arm_inverse = identity();
    arm_inverse[1][3] = -2.0;
    let k0 = MeshSpec {
        group: 0,
        positions: vec![[0, 0, 0], [2, 0, 0], [0, 2, 0]],
        scale: 0.5,
        skinning: 0,
        palette: vec![1],
        indices: vec![0, 1, 2],
        ..MeshSpec::default()
    };
    let k1 = MeshSpec {
        group: 1,
        positions: vec![[0, 0, 0], [4, 0, 0], [0, 4, 0]],
        scale: 0.5,
        offset: [0.0, 0.0, 1.0],
        bones: vec![[0, 1]; 3],
        weights: vec![[50, 50], [60, 40], [80, 20]],
        skinning: 1,
        palette: vec![0, 1],
        indices: vec![0, 1, 2],
        ..MeshSpec::default()
    };
    let k2 = MeshSpec {
        group: 2,
        positions: vec![[0, 0, 0], [2, 0, 0], [0, 2, 0]],
        scale: 0.5,
        bones: vec![[0, 0]; 3],
        skinning: 2,
        palette: vec![1],
        indices: vec![0, 1, 2],
        wide: true,
        ..MeshSpec::default()
    };
    let bone = |name: &str, parent, translation, inverse| BoneSpec {
        name: String::from(name),
        parent,
        flags: 1 << 25 | 1 << 23,
        scale: [1.0; 3],
        translation,
        inverse,
        ..BoneSpec::default()
    };
    testing::Scene {
        models: vec![ModelSpec {
            name: "thing".into(),
            materials: vec![MaterialSpec::default()],
            meshes: vec![k0, k1, k2],
            bones: vec![
                bone("root", None, [0.0; 3], identity()),
                bone("arm", Some(0), [0.0, 2.0, 0.0], arm_inverse),
            ],
            groups: vec!["k0".into(), "k1".into(), "k2".into()],
            hidden: Vec::new(),
        }],
        ..testing::Scene::default()
    }
}

fn file(compat: u8, s: &testing::Scene) -> Vec<u8> {
    testing::scene(compat, 15, &[("tex", 8, 8, 0, 1)], s)
}

fn glb_of(bytes: &[u8]) -> (&[u8], &[u8]) {
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    (&bytes[20..20 + json_len], &bytes[20 + json_len + 8..])
}

/// The model "thing" of `b` exported as GLB and read back as an import reads it.
fn exported(b: &[u8]) -> GltfFile {
    let model = crate::bch::read(b)
        .unwrap()
        .models
        .into_iter()
        .find(|m| m.name == "thing")
        .unwrap();
    let options = Options {
        format: Format::Glb,
        hidden_meshes: true,
        ..Options::default()
    };
    let (out, _) = files(&model, &Textures::default(), &options, &[]).unwrap();
    let (json, bin) = glb_of(&out[0].bytes);
    crate::gltf_in::parse(json, bin).unwrap()
}

/// Only the meshes of `file` that came from the model's meshes `keep`.
fn only(mut file: GltfFile, keep: &[usize]) -> GltfFile {
    file.meshes
        .retain(|m| m.source.is_some_and(|s| keep.contains(&s)));
    file
}

fn run(b: &[u8], file: &GltfFile) -> Imported {
    import(b, "thing", file, &ImportOptions::default()).unwrap()
}

fn meshes(b: &[u8]) -> Vec<H3dMesh> {
    let bch = Bch::parse(b).unwrap();
    h3d::models(&bch).unwrap().remove(0).unwrap().meshes
}

fn scene_meshes(b: &[u8]) -> Vec<crate::scene::Mesh> {
    crate::bch::read(b).unwrap().models.remove(0).meshes
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// The file positions a mesh import may change for mesh `i`: its vertex buffer and index
/// buffers (to their capacity), its index count words, its box and centre, and the extra
/// words given.
fn allowed(b: &[u8], i: usize, extra: &[usize]) -> Vec<std::ops::Range<usize>> {
    let bch = Bch::parse(b).unwrap();
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    let data = bch.span(Section::Data).offset as usize;
    let h = &meshes(b)[i];
    let mut out = Vec::new();
    let start = h.layout.start.unwrap() as usize;
    out.push(start..start + 0x200);
    for s in &h.places.submeshes {
        for d in &s.draws {
            out.push(data + d.offset as usize..data + d.offset as usize + 0x200);
        }
        let (list, words) = s.list.unwrap();
        for w in h3d::command_words(b, commands + list as usize, words as usize, 0x228).unwrap() {
            out.push(w.at..w.at + 4);
        }
    }
    if let Some(values) = h.places.box_at {
        out.push(main + values as usize..main + values as usize + 60);
    }
    let at = main + h.places.at as usize;
    out.push(at + 32..at + 44);
    out.extend(extra.iter().map(|&e| e..e + 4));
    out
}

fn changed_outside(a: &[u8], b: &[u8], ranges: &[std::ops::Range<usize>]) -> Vec<usize> {
    assert_eq!(a.len(), b.len(), "the length changed");
    (0..a.len())
        .filter(|&k| a[k] != b[k] && !ranges.iter().any(|r| r.contains(&k)))
        .collect()
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-3)
}

#[test]
fn a_smaller_mesh_goes_in_place_in_the_shapes_layout() {
    for compat in [0x22u8, 0x21, 0x07] {
        let b = file(compat, &plain_scene());
        let mut gltf = only(exported(&b), &[0, 1]);
        // "a": its first triangle alone, moved half a unit along x; "b" as it was
        let a = gltf
            .meshes
            .iter_mut()
            .find(|m| m.source == Some(0))
            .unwrap();
        a.indices.truncate(3);
        for p in &mut a.positions {
            p[0] += 0.5;
        }
        let done = run(&b, &gltf);
        assert!(
            done.report.refused.is_empty(),
            "{compat:#x}: {:?}",
            done.report
        );
        assert!(
            done.report.done.iter().all(|m| m.level == Level::InPlace),
            "{compat:#x}"
        );
        let new = &done.bytes;
        assert!(
            changed_outside(
                &b,
                new,
                &[allowed(&b, 0, &[]), allowed(&b, 1, &[])].concat()
            )
            .is_empty(),
            "{compat:#x}"
        );
        // the vertices as the layout stores them: x' = (x − 1) / 0.5 as shorts at +0, the
        // normal as bytes × 127 at +6, the texture coordinate as floats at +12, padding to 24
        let h = &meshes(new)[0];
        assert_eq!(h.layout.stride, 24);
        let start = h.layout.start.unwrap() as usize;
        let short = |at: usize| i16::from_le_bytes([new[at], new[at + 1]]);
        let second = start + 24;
        assert_eq!(
            [short(second), short(second + 2), short(second + 4)],
            [5, 0, 0],
            "{compat:#x}: vertex 1 at (3.5, 2, 3)"
        );
        assert_eq!(new[second + 8] as i8, 127, "{compat:#x}: its normal's z");
        assert_eq!(
            f32::from_le_bytes(new[second + 12..second + 16].try_into().unwrap()),
            1.0,
            "{compat:#x}: its u"
        );
        assert_eq!(
            &new[second + 20..second + 24],
            &[0; 4],
            "{compat:#x}: padding"
        );
        // the draw: three 16-bit indices, and 0x228 says three
        let draw = &h.submeshes[0].draws[0];
        assert!(draw.wide);
        assert_eq!(draw.indices, [0, 1, 2], "{compat:#x}");
        // "b" keeps its 8-bit indices
        assert!(!meshes(new)[1].submeshes[0].draws[0].wide);
        let read = scene_meshes(new);
        assert_eq!(read[0].indices.len(), 3);
        assert_eq!(read[0].positions.len(), 3);
        assert!(near(read[0].positions[1], [3.5, 2.0, 3.0]), "{compat:#x}");
        // the box follows: around the new positions, its axes kept
        if let Some(bounds) = h.bounds {
            assert!(near(bounds.center, [2.5, 3.0, 3.0]), "{bounds:?}");
            assert!(near(bounds.size, [2.0, 2.0, 0.0]), "{bounds:?}");
            assert!(near(h.center, bounds.center));
        }
    }
}

#[test]
fn a_mesh_on_the_games_skeleton_keeps_its_skinning_kind() {
    for compat in [0x22u8, 0x21, 0x07] {
        let b = file(compat, &skinned_scene());
        let before = meshes(&b);
        let done = run(&b, &exported(&b));
        assert!(
            done.report.refused.is_empty(),
            "{compat:#x}: {:?}",
            done.report
        );
        assert_eq!(done.report.done.len(), 3);
        let after = meshes(&done.bytes);
        for (x, y) in before.iter().zip(&after) {
            let kinds = |m: &H3dMesh| m.submeshes.iter().map(|s| s.skinning).collect::<Vec<_>>();
            assert_eq!(kinds(x), kinds(y), "{compat:#x}");
        }
        // kinds 0 and 2 store what they stored: kind 2 went back into the arm's space
        for i in [0, 2] {
            let (x, y) = (&before[i], &after[i]);
            let len = (x.vertices * x.layout.stride) as usize;
            let (s, t) = (
                x.layout.start.unwrap() as usize,
                y.layout.start.unwrap() as usize,
            );
            assert_eq!(&b[s..s + len], &done.bytes[t..t + len], "{compat:#x} k{i}");
        }
        // and every kind reads back where it was, on its bones
        let (old, new) = (scene_meshes(&b), scene_meshes(&done.bytes));
        for (x, y) in old.iter().zip(&new) {
            assert_eq!(x.indices.len(), y.indices.len());
            for (p, q) in x.positions.iter().zip(&y.positions) {
                assert!(near(*p, *q), "{compat:#x} {}: {p:?} {q:?}", x.name);
            }
            for (v, (j, w)) in x.joints.iter().zip(&x.weights).enumerate() {
                let pairs = |j: &[u16; 4], w: &[f32; 4]| {
                    let mut v: Vec<(u16, i32)> = j
                        .iter()
                        .zip(w)
                        .filter(|(_, w)| **w > 0.0)
                        .map(|(j, w)| (*j, (w * 100.0).round() as i32))
                        .collect();
                    v.sort_unstable();
                    v
                };
                assert_eq!(
                    pairs(j, w),
                    pairs(&y.joints[v], &y.weights[v]),
                    "{compat:#x} {}",
                    x.name
                );
            }
        }
    }
}

#[test]
fn a_mesh_that_does_not_fit_is_refused_on_versions_that_cannot_grow() {
    for compat in [0x21u8, 0x07] {
        let b = file(compat, &plain_scene());
        let mut gltf = only(exported(&b), &[0]);
        // one more triangle and vertex than the buffers hold
        let m = &mut gltf.meshes[0];
        m.positions.push([5.0, 5.0, 3.0]);
        m.normals.push([0.0, 0.0, 1.0]);
        for uv in &mut m.uvs {
            uv.push([0.5, 0.5]);
        }
        m.indices.extend([3, 1, 4]);
        let done = run(&b, &gltf);
        assert_eq!(done.bytes, b, "{compat:#x}: nothing written");
        assert!(done.report.done.is_empty());
        let why = &done.report.refused[0].1;
        assert!(
            why.contains(&format!("compat 0x{compat:02x} cannot grow yet")),
            "{why}"
        );
    }
}

#[test]
fn old_versions_take_unedited_meshes_back_byte_for_byte() {
    for compat in [0x08u8, 0x04, 0x20] {
        let b = file(compat, &plain_scene());
        let done = run(&b, &exported(&b));
        assert_eq!(done.report.done.len(), 2, "{compat:#x}: {:?}", done.report);
        assert!(done.bytes == b, "{compat:#x}");
        // the kind-0 mesh of the skinned scene, which follows the arm as a whole
        let b = file(compat, &skinned_scene());
        let done = run(&b, &only(exported(&b), &[0]));
        assert_eq!(done.report.done.len(), 1, "{compat:#x}: {:?}", done.report);
        assert!(done.bytes == b, "{compat:#x}");
    }
}

#[test]
fn old_versions_take_a_smaller_mesh_in_place() {
    for compat in [0x08u8, 0x04, 0x20] {
        let b = file(compat, &plain_scene());
        let mut gltf = only(exported(&b), &[0]);
        gltf.meshes[0].positions[1] = [3.5, 2.0, 3.0];
        gltf.meshes[0].indices.truncate(3);
        let done = run(&b, &gltf);
        assert_eq!(done.report.done.len(), 1, "{compat:#x}: {:?}", done.report);
        assert_eq!(done.bytes.len(), b.len(), "{compat:#x}");
        assert!(
            changed_outside(&b, &done.bytes, &allowed(&b, 0, &[])).is_empty(),
            "{compat:#x}"
        );
        let read = scene_meshes(&done.bytes);
        assert_eq!(read[0].indices.len(), 3, "{compat:#x}");
        assert!(near(read[0].positions[1], [3.5, 2.0, 3.0]), "{compat:#x}");
        assert_eq!(
            format!("{:?}", read[1]),
            format!("{:?}", scene_meshes(&b)[1]),
            "{compat:#x}"
        );
    }
}

#[test]
fn skinned_parts_of_0x08_and_0x04_are_refused_per_mesh() {
    for (compat, why) in [
        (
            0x08u8,
            "BCH 0x08: skinned parts (kind {k}): their positions' space is not proven",
        ),
        (
            0x04,
            "BCH 0x04: skinned parts (kind {k}): they do not come back unchanged yet",
        ),
    ] {
        refused_per_mesh(compat, why);
    }
}

fn refused_per_mesh(compat: u8, why_of: &str) {
    let b = file(compat, &skinned_scene());
    let done = run(&b, &exported(&b));
    assert_eq!(done.bytes, b);
    // k0 goes back; k1 (smooth) and k2 (rigid) are refused, naming why
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
    assert_eq!(done.report.done[0].name, "k0");
    assert_eq!(done.report.refused.len(), 2);
    for ((_, why), k) in done.report.refused.iter().zip(["1", "2"]) {
        assert!(why.contains(&why_of.replace("{k}", k)), "{why}");
    }
    // a changed k0 is written while k1 is refused
    let mut gltf = only(exported(&b), &[0, 1]);
    gltf.meshes[0].positions[1][0] += 0.5;
    let done = run(&b, &gltf);
    assert_eq!(done.report.done.len(), 1);
    assert_ne!(done.bytes, b);
}

#[test]
fn skinned_parts_of_0x20_go_back_in_0x22s_spaces() {
    let b = file(0x20, &skinned_scene());
    let done = run(&b, &exported(&b));
    assert_eq!(done.report.done.len(), 3, "{:?}", done.report);
    assert!(done.bytes == b);
    // the rigid (kind 2) mesh moved: it reads back where it was put
    let mut gltf = only(exported(&b), &[2]);
    gltf.meshes[0].positions[1][0] += 0.5;
    let want = gltf.meshes[0].positions[1];
    let done = run(&b, &gltf);
    assert_eq!(done.report.done.len(), 1);
    let back = scene_meshes(&done.bytes)[2].positions[1];
    assert!(near(back, want), "{back:?} {want:?}");
}

#[test]
fn a_mesh_that_does_not_fit_is_refused_in_old_versions() {
    for compat in [0x08u8, 0x04, 0x20] {
        let b = file(compat, &plain_scene());
        let mut gltf = only(exported(&b), &[0]);
        let m = &mut gltf.meshes[0];
        m.positions.push([5.0, 5.0, 3.0]);
        m.normals.push([0.0, 0.0, 1.0]);
        for uv in &mut m.uvs {
            uv.push([0.5, 0.5]);
        }
        m.indices.extend([3, 1, 4]);
        let done = run(&b, &gltf);
        assert_eq!(done.bytes, b, "{compat:#x}");
        let why = &done.report.refused[0].1;
        assert!(
            why.contains(&format!("compat 0x{compat:02x} cannot grow yet")),
            "{why}"
        );
    }
}

#[test]
fn a_0x08_flag_8_or_9_index_buffer_changes_its_count_in_both_words() {
    let mut s = plain_scene();
    s.index_pairs = vec![0, 1];
    let b = file(0x08, &s);
    let bch = Bch::parse(&b).unwrap();
    let main = bch.span(Section::Main).offset as usize;
    // flag 8: mesh 0's 16-bit buffer; flag 9: mesh 1's 8-bit one (survey §13.7)
    let pair = |flag: u8| {
        bch.relocs()
            .iter()
            .find(|r| r.source() == 0 && r.flag == flag)
            .map(|r| main + r.position() as usize)
            .unwrap()
    };
    let (eight, nine) = (pair(8), pair(9));
    assert_eq!((word(&b, eight + 4), word(&b, nine + 4)), (6, 3));
    let mut gltf = only(exported(&b), &[0]);
    gltf.meshes[0].indices.truncate(3);
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    assert_eq!(
        word(&done.bytes, eight + 4),
        3,
        "the main copy of the count"
    );
    assert!(changed_outside(&b, &done.bytes, &allowed(&b, 0, &[eight + 4])).is_empty());
    // mesh 1's 8-bit buffer is written past its flag-9 word too
    let mut gltf = only(exported(&b), &[1]);
    gltf.meshes[0].positions[0][0] += 0.25;
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    assert_eq!(word(&done.bytes, nine + 4), 3);
}

/// The nine axis floats of mesh `i`'s box in `b`, as the file stores them, and their position.
fn stored_axes(b: &[u8], i: usize) -> (usize, Vec<f32>) {
    let bch = Bch::parse(b).unwrap();
    let main = bch.span(Section::Main).offset as usize;
    let at = main + meshes(b)[i].places.box_at.unwrap() as usize + 12;
    let axes = (0..9)
        .map(|k| f32::from_le_bytes(b[at + 4 * k..at + 4 * k + 4].try_into().unwrap()))
        .collect();
    (at, axes)
}

fn all_near(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
}

#[test]
fn a_0x08_box_goes_back_transposed() {
    // a rotation about z by 30 degrees: not symmetric, so a missing transpose shows
    let (c, s) = (0.866_025_4f32, 0.5f32);
    let rotation = [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0];
    let transposed = [c, s, 0.0, -s, c, 0.0, 0.0, 0.0, 1.0];
    let mut b = file(0x08, &plain_scene());
    let (at, _) = stored_axes(&b, 0);
    for (k, v) in transposed.iter().enumerate() {
        b[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
    }
    assert!(
        all_near(&meshes(&b)[0].bounds.unwrap().axes, &rotation),
        "the reader takes 0x08's axes transposed"
    );
    let mut gltf = only(exported(&b), &[0]);
    gltf.meshes[0].positions[1][0] += 0.5;
    let done = run(&b, &gltf);
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
    let bounds = meshes(&done.bytes)[0].bounds.unwrap();
    assert!(all_near(&bounds.axes, &rotation), "{:?}", bounds.axes);
    assert!(all_near(&stored_axes(&done.bytes, 0).1, &transposed));
    // the new positions lie in the box the reader takes
    for p in &scene_meshes(&done.bytes)[0].positions {
        assert!(bounds.excess(*p) < 1e-4, "{p:?}");
    }
}

/// Points mesh 1's vertex buffer at mesh 0's: two meshes read the same bytes.
fn sharing_vertices(b: &mut [u8]) {
    let bch = Bch::parse(b).unwrap();
    let commands = bch.span(Section::Commands).offset as usize;
    let m = meshes(b);
    let (_, offset) = m[0].places.buffer.unwrap();
    let at = commands + m[1].places.vertex_word as usize;
    b[at..at + 4].copy_from_slice(&offset.to_le_bytes());
}

#[test]
fn a_shared_buffer_is_refused_not_overwritten() {
    // below 0x22: refused, naming why; 0x22's growth is Task 6's
    for compat in [0x21u8, 0x07] {
        let mut b = file(compat, &plain_scene());
        sharing_vertices(&mut b);
        assert_eq!(meshes(&b)[1].layout.start, meshes(&b)[0].layout.start);
        let gltf = only(exported(&b), &[0]);
        let done = run(&b, &gltf);
        assert_eq!(done.bytes, b, "{compat:#x}");
        let why = &done.report.refused[0].1;
        assert!(why.contains("another mesh (b)"), "{why}");
        assert!(
            why.contains(&format!("compat 0x{compat:02x} cannot grow yet")),
            "{why}"
        );
    }
    // 0x22: never written over (a flag-4 word inside the vertices, or a second mesh)
    let mut b = file(0x22, &plain_scene());
    sharing_vertices(&mut b);
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 4);
    let done = run(&b, &gltf);
    assert_eq!(done.bytes, b);
    let why = &done.report.refused[0].1;
    assert!(why.contains("another mesh (b)"), "{why}");
    assert!(!why.contains("grow"), "{why}");
    let mut s = plain_scene();
    let plain = file(0x22, &s);
    let (_, offset) = meshes(&plain)[0].places.buffer.unwrap();
    s.data_pointers = vec![DataPointer::Data(offset + 12)];
    let b = file(0x22, &s);
    let done = run(&b, &only(exported(&b), &[0]));
    assert_eq!(done.bytes, b);
    assert!(
        done.report.refused[0].1.contains("a main word"),
        "{:?}",
        done.report
    );
}

/// The data offset of mesh `i`'s first draw and the file position of its 0x227 value word.
fn first_draw(b: &[u8], i: usize) -> (u32, usize) {
    let commands = Bch::parse(b).unwrap().span(Section::Commands).offset as usize;
    let d = &meshes(b)[i].places.submeshes[0].draws[0];
    (d.offset, commands + d.address as usize)
}

/// The 0x228 word of mesh `i`'s first submesh: its file position.
fn count_word(b: &[u8], i: usize) -> usize {
    let commands = Bch::parse(b).unwrap().span(Section::Commands).offset as usize;
    let (list, words) = meshes(b)[i].places.submeshes[0].list.unwrap();
    h3d::command_words(b, commands + list as usize, words as usize, 0x228).unwrap()[0].at
}

#[test]
fn a_shared_index_buffer_is_never_written_over() {
    for compat in [0x22u8, 0x21, 0x07] {
        // mesh b draws mesh a's index bytes
        let mut b = file(compat, &plain_scene());
        let (offset, _) = first_draw(&b, 0);
        let (_, at) = first_draw(&b, 1);
        b[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(first_draw(&b, 1).0, offset);
        let done = run(&b, &only(exported(&b), &[0]));
        assert_eq!(done.bytes, b, "{compat:#x}");
        let why = &done.report.refused[0].1;
        assert!(
            why.contains("another mesh (b) reads its index buffer"),
            "{why}"
        );
        // mesh b's list is mesh a's: the vertex list read by both
        let mut b = file(compat, &plain_scene());
        let bch = Bch::parse(&b).unwrap();
        let main = bch.span(Section::Main).offset as usize;
        let (a, m1) = (
            meshes(&b)[0].places.at as usize,
            meshes(&b)[1].places.at as usize,
        );
        let words = b[main + a + 8..main + a + 16].to_vec();
        b[main + m1 + 8..main + m1 + 16].copy_from_slice(&words);
        let done = run(&b, &only(exported(&b), &[0]));
        assert_eq!(done.bytes, b, "{compat:#x}");
        let why = &done.report.refused[0].1;
        assert!(
            why.contains("another mesh (b) reads its vertex buffer"),
            "{why}"
        );
    }
    // a flag-4 main word at the index buffer's start
    let mut s = plain_scene();
    let (offset, _) = first_draw(&file(0x22, &s), 0);
    s.data_pointers = vec![DataPointer::Data(offset)];
    let b = file(0x22, &s);
    let done = run(&b, &only(exported(&b), &[0]));
    assert_eq!(done.bytes, b);
    let why = &done.report.refused[0].1;
    assert!(why.contains("a main word reads its index buffer"), "{why}");
}

#[test]
fn a_count_word_not_as_the_draw_says_is_refused() {
    // a partial mask on 0x228
    let mut b = file(0x22, &plain_scene());
    let at = count_word(&b, 0) + 4;
    let header = word(&b, at) & !(0xF << 16) | 0x3 << 16;
    b[at..at + 4].copy_from_slice(&header.to_le_bytes());
    let done = run(&b, &only(exported(&b), &[0]));
    assert_eq!(done.bytes, b);
    let why = &done.report.refused[0].1;
    assert!(why.contains("index count word (0x228)"), "{why}");
}

#[test]
fn a_shared_box_takes_only_what_fits_inside_it() {
    // mesh b names mesh a's box
    let mut b = file(0x22, &plain_scene());
    let main = Bch::parse(&b).unwrap().span(Section::Main).offset as usize;
    let (x, y) = (
        meshes(&b)[0].places.box_at.unwrap(),
        meshes(&b)[1].places.box_at.unwrap(),
    );
    let named: Vec<usize> = (main..b.len() - 3)
        .step_by(4)
        .filter(|&k| word(&b, k) == y)
        .collect();
    assert_eq!(named.len(), 1);
    b[named[0]..named[0] + 4].copy_from_slice(&x.to_le_bytes());
    assert_eq!(meshes(&b)[1].places.box_at, Some(x));
    let gltf = only(exported(&b), &[0]);
    // inside: written, the box as it was
    let done = run(&b, &gltf);
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
    let at = main + x as usize;
    assert_eq!(done.bytes[at..at + 60], b[at..at + 60]);
    // past it: refused
    let mut wide = gltf.clone();
    wide.meshes[0].positions[3] = [9.0, 9.0, 3.0];
    let done = run(&b, &wide);
    assert_eq!(done.bytes, b);
    assert!(
        done.report.refused[0].1.contains("box is shared"),
        "{:?}",
        done.report
    );
}

#[test]
fn a_part_left_empty_and_a_rigid_box_are_said() {
    // two parts, each full: both are drawn again
    let mut s = plain_scene();
    s.models[0].meshes[0].indices = vec![0, 1, 2];
    s.models[0].meshes[0].parts = vec![vec![2, 1, 3]];
    let b = file(0x22, &s);
    let gltf = only(exported(&b), &[0]);
    assert_eq!(run(&b, &gltf).report.done.len(), 1);
    // one triangle for two parts: the second would draw nothing
    let mut one = gltf.clone();
    one.meshes[0].indices.truncate(3);
    let done = run(&b, &one);
    assert!(done.bytes == b);
    assert!(
        done.report.refused[0]
            .1
            .contains("part 1 would draw nothing"),
        "{:?}",
        done.report
    );
    // a rigid mesh moved keeps its box, and says so
    let b = file(0x22, &skinned_scene());
    let mut moved = only(exported(&b), &[2]);
    moved.meshes[0].positions[0][2] += 0.5;
    let done = run(&b, &moved);
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
    assert!(
        done.report.done[0]
            .notes
            .iter()
            .any(|n| n.contains("its box stays as it was")),
        "{:?}",
        done.report
    );
}

#[test]
fn indices_past_16_bits_are_refused() {
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    let m = &mut gltf.meshes[0];
    let n = 65_538u32;
    m.positions = (0..n)
        .map(|i| [(i % 256) as f32 * 0.25, (i / 256) as f32 * 0.25, 0.0])
        .collect();
    m.normals = vec![[0.0, 0.0, 1.0]; n as usize];
    m.uvs = vec![vec![[0.0, 0.0]; n as usize]];
    m.indices = (0..n).collect();
    let done = run(&b, &gltf);
    assert_eq!(done.bytes, b);
    assert!(
        done.report.refused[0].1.contains("16-bit"),
        "{:?}",
        done.report
    );
}

#[test]
fn a_flag_7_or_8_index_buffer_changes_its_count_in_both_words() {
    let mut s = plain_scene();
    s.index_pairs = vec![0, 1];
    let b = file(0x22, &s);
    let bch = Bch::parse(&b).unwrap();
    let main = bch.span(Section::Main).offset as usize;
    // the pair words: main words of flag 7 (mesh 0's 16-bit buffer) and 8 (mesh 1's 8-bit one)
    let pairs: Vec<(u8, usize)> = bch
        .relocs()
        .iter()
        .filter(|r| r.source() == 0 && matches!(r.flag, 7 | 8))
        .map(|r| (r.flag, main + r.position() as usize))
        .collect();
    assert_eq!(pairs.len(), 2);
    let mut gltf = only(exported(&b), &[0]);
    gltf.meshes[0].indices.truncate(3);
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    let (_, seven) = pairs.iter().find(|(f, _)| *f == 7).unwrap();
    assert_eq!(word(&b, seven + 4), 6);
    assert_eq!(
        word(&done.bytes, seven + 4),
        3,
        "the main copy of the count"
    );
    assert!(changed_outside(&b, &done.bytes, &allowed(&b, 0, &[seven + 4])).is_empty());
    // a main copy that does not hold the count is not followed: refused
    let mut odd = b.clone();
    odd[seven + 4..seven + 8].copy_from_slice(&5u32.to_le_bytes());
    let done = run(&odd, &gltf);
    assert_eq!(done.bytes, odd);
    assert!(!done.report.refused.is_empty());
}

#[test]
fn untouched_meshes_stay_byte_identical() {
    for compat in [0x22u8, 0x21, 0x07] {
        let b = file(compat, &skinned_scene());
        let done = run(&b, &only(exported(&b), &[1]));
        assert_eq!(done.report.done.len(), 1);
        assert_eq!(done.report.untouched.len(), 2);
        assert!(changed_outside(&b, &done.bytes, &allowed(&b, 1, &[])).is_empty());
        let (x, y) = (meshes(&b), meshes(&done.bytes));
        assert_eq!(x[0], y[0]);
        assert_eq!(x[2], y[2]);
    }
    // nothing asked for: the same bytes
    let b = file(0x22, &plain_scene());
    let done = run(&b, &only(exported(&b), &[]));
    assert_eq!(done.bytes, b);
}

#[test]
fn what_cannot_be_written_is_refused_by_name() {
    // a strip: its primitive mode would change
    let mut s = plain_scene();
    s.models[0].meshes[0].mode = 1;
    s.models[0].meshes[0].indices = vec![0, 1, 2, 3];
    let b = file(0x22, &s);
    let done = run(&b, &only(exported(&b), &[0]));
    assert_eq!(done.bytes, b);
    assert!(
        done.report.refused[0].1.contains("primitive mode"),
        "{:?}",
        done.report
    );
    // positions past what the scale can say
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    gltf.meshes[0].positions[0] = [1.0e6, 0.0, 0.0];
    let done = run(&b, &gltf);
    assert_eq!(done.bytes, b);
    assert!(
        done.report.refused[0].1.contains("scale"),
        "{:?}",
        done.report
    );
    // an attribute on v2 (meaning raw): the normals moved to v2 by the input map
    let mut b = file(0x22, &plain_scene());
    let bch = Bch::parse(&b).unwrap();
    let commands = bch.span(Section::Commands).offset as usize;
    let (list, words) = meshes(&b)[0].places.list;
    let perm = h3d::command_words(&b, commands + list as usize, words as usize, 0x2BB).unwrap();
    let at = perm[0].at;
    let v = word(&b, at) & !0xF0 | 2 << 4;
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let done = run(&b, &only(exported(&b), &[0]));
    assert_eq!(done.bytes, b);
    assert!(done.report.refused[0].1.contains("v2"), "{:?}", done.report);
    // more than 256 vertices on 8-bit indices: a width change
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[1]);
    let m = &mut gltf.meshes[0];
    m.positions = (0..300)
        .map(|i| [(i % 100) as f32 * 0.25, (i / 100) as f32 * 0.25, 0.0])
        .collect();
    m.indices = (0..300u32).collect();
    let done = run(&b, &gltf);
    assert_eq!(done.bytes, b);
    assert!(
        done.report.refused[0].1.contains("8-bit"),
        "{:?}",
        done.report
    );
}

#[test]
fn a_broken_file_gives_an_error_not_a_panic() {
    let good = file(0x22, &plain_scene());
    let gltf = exported(&good);
    for len in (0..good.len()).step_by(97) {
        let _ = import(&good[..len], "thing", &gltf, &ImportOptions::default());
    }
    assert!(import(&good, "nothing", &gltf, &ImportOptions::default()).is_err());
}

#[test]
fn a_mesh_without_weights_keeps_to_one_bone() {
    // a rigid mesh in two parts, each on its own bone: without weights its vertices could move
    // to the other part's bone
    let mut s = skinned_scene();
    let k2 = &mut s.models[0].meshes[2];
    k2.parts = vec![k2.indices.clone()];
    let mut b = file(0x22, &s);
    let mut gltf = only(exported(&b), &[2]);
    gltf.meshes[0].joints.clear();
    gltf.meshes[0].weights.clear();
    // both parts on one bone: written
    assert_eq!(
        run(&b, &gltf).report.done.len(),
        1,
        "{:?}",
        run(&b, &gltf).report
    );
    let main = Bch::parse(&b).unwrap().span(Section::Main).offset as usize;
    let at = main + meshes(&b)[2].places.submeshes[1].at as usize + 4;
    b[at..at + 2].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(meshes(&b)[2].submeshes[1].bones, [0]);
    let done = run(&b, &gltf);
    assert!(done.bytes == b);
    assert!(
        done.report.refused[0]
            .1
            .contains("parts hang on different bones"),
        "{:?}",
        done.report
    );
}

#[test]
fn a_vertex_without_weights_is_said_where_weights_are_not_stored() {
    // a smooth mesh on one bone whose vertices store no weights: a vertex given none follows
    // the bone whole, and the import says so
    let mut s = skinned_scene();
    let k1 = &mut s.models[0].meshes[1];
    k1.palette = vec![1];
    k1.bones = vec![[0, 0]; 3];
    k1.weights.clear();
    let b = file(0x22, &s);
    let mut gltf = only(exported(&b), &[1]);
    gltf.meshes[0].weights[0] = [0.0; 4];
    gltf.meshes[0].positions[0][2] += 0.5;
    let done = run(&b, &gltf);
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
    assert!(
        done.report.done[0]
            .notes
            .iter()
            .any(|n| n.contains("1 vertices have no weights")),
        "{:?}",
        done.report
    );
}

#[test]
fn a_part_that_sets_its_count_twice_is_refused() {
    // the 0x25E command after 0x228 turned into a second 0x228 with the same count
    let mut b = file(0x22, &plain_scene());
    let at = count_word(&b, 0);
    let count = word(&b, at);
    b[at + 8..at + 12].copy_from_slice(&count.to_le_bytes());
    let header = word(&b, at + 12) & !0xFFFF | 0x228;
    b[at + 12..at + 16].copy_from_slice(&header.to_le_bytes());
    let done = run(&b, &only(exported(&b), &[0]));
    assert!(done.bytes == b);
    let why = &done.report.refused[0].1;
    assert!(why.contains("sets its index count 2 times"), "{why}");
}

/// Mesh `place` of `b`'s model "thing" encoded from its own export, with its parts as `edit`
/// leaves them (and without weights where `unbound`): what the import does up to the writing.
fn encoded_with(
    b: &[u8],
    place: usize,
    unbound: bool,
    edit: impl Fn(&mut Vec<Sub>),
) -> Result<Encoded, String> {
    let bch = Bch::parse(b).unwrap();
    let h = find_model(&bch, "thing").unwrap();
    let model = crate::bch::read(b).unwrap().models.remove(0);
    let mut gltf = only(exported(b), &[place]);
    if unbound {
        gltf.meshes[0].joints.clear();
        gltf.meshes[0].weights.clear();
    }
    let bone_names: HashMap<String, usize> =
        exported_names(model.bones.iter().map(|b| b.name.as_str()))
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, i))
            .collect();
    let back = Back {
        up_z: gltf.up_z.unwrap_or(false),
        scale: gltf.scale.unwrap_or(1.0),
    };
    let hm = &h.meshes[place];
    let mut subs = subs_of(hm, &Room::new(&bch));
    edit(&mut subs);
    let material = &model.materials[model.meshes[place].material];
    let mut notes = Vec::new();
    let mesh = &gltf.meshes[0];
    let vertices = take_vertices(
        mesh,
        &gltf,
        material,
        hm,
        &bone_names,
        back,
        false,
        &mut notes,
    )?;
    encode(mesh, &vertices, hm, &subs, &model, &mut notes)
}

#[test]
fn a_fixed_bone_index_past_the_palette_is_refused() {
    // a rigid part whose one bone index lies past its palette: refused, not a panic
    let b = file(0x22, &skinned_scene());
    assert!(encoded_with(&b, 2, true, |_| ()).is_ok());
    let e = encoded_with(&b, 2, true, |subs| subs[0].fixed = Some(3));
    assert!(e.is_err());
    // the import says why
    let hm = &meshes(&b)[2];
    let mut subs = subs_of(hm, &Room::new(&Bch::parse(&b).unwrap()));
    subs[0].fixed = Some(3);
    let why = sub_refusal(&subs).unwrap();
    assert!(why.contains("past its part's palette"), "{why}");
}

#[test]
fn an_unedited_round_trip_is_byte_identical() {
    for compat in [0x22u8, 0x21, 0x07] {
        // normals, UVs, padding and a fixed colour
        let b = file(compat, &plain_scene());
        let done = run(&b, &exported(&b));
        assert_eq!(done.report.done.len(), 2, "{compat:#x}: {:?}", done.report);
        assert!(done.bytes == b, "{compat:#x}");
        // every skinning kind
        let b = file(compat, &skinned_scene());
        let done = run(&b, &exported(&b));
        assert_eq!(done.report.done.len(), 3, "{compat:#x}: {:?}", done.report);
        assert!(done.bytes == b, "{compat:#x}");
        // a UV set no map uses keeps its bytes, and no note says it is zero
        let mut s = plain_scene();
        s.models[0].materials[0].texture = None;
        let b = file(compat, &s);
        let done = run(&b, &only(exported(&b), &[0]));
        assert!(done.bytes == b, "{compat:#x}");
        assert!(
            !done.report.done[0]
                .notes
                .iter()
                .any(|n| n.contains("it is zero")),
            "{:?}",
            done.report
        );
    }
}

#[test]
fn zero_weights_come_back_as_zero_weights() {
    let mut s = skinned_scene();
    s.models[0].meshes[1].weights[1] = [0, 0];
    let b = file(0x22, &s);
    let weight_of = |b: &[u8]| {
        let m = &scene_meshes(b)[1];
        let i = m
            .positions
            .iter()
            .position(|p| (p[0] - 2.0).abs() < 1e-3 && p[1].abs() < 1e-3)
            .unwrap();
        m.weights[i]
    };
    assert_eq!(weight_of(&b), [0.0; 4]);
    // unedited: the file as it was
    let gltf = only(exported(&b), &[1]);
    let done = run(&b, &gltf);
    assert!(done.bytes == b, "{:?}", done.report);
    // moved (so not vertex by vertex as stored), zero weights in the glTF: still zero
    let mut moved = gltf.clone();
    for p in &mut moved.meshes[0].positions {
        p[2] += 0.5;
    }
    let k = moved.meshes[0]
        .positions
        .iter()
        .position(|p| (p[0] - 2.0).abs() < 1e-3)
        .unwrap();
    moved.meshes[0].weights[k] = [0.0; 4];
    let done = run(&b, &moved);
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
    assert_eq!(weight_of(&done.bytes), [0.0; 4]);
    assert!(
        !done.report.done[0]
            .notes
            .iter()
            .any(|n| n.contains("no weights")),
        "{:?}",
        done.report
    );
}

/// The parts of mesh 0 of the plain scene, and an encoding small enough for its buffers.
fn small(b: &[u8]) -> (Bch<'_>, H3dMesh, Vec<Sub>, Encoded) {
    let bch = Bch::parse(b).unwrap();
    let hm = meshes(b).remove(0);
    let subs = subs_of(&hm, &Room::new(&bch));
    let e = Encoded {
        vertices: vec![0; hm.layout.stride as usize],
        indices: vec![vec![0, 0, 0]],
        positions: Vec::new(),
        stored_positions: false,
    };
    (bch, hm, subs, e)
}

#[test]
fn another_item_on_a_buffer_is_refused() {
    let b = file(0x21, &plain_scene());
    let (bch, hm, subs, e) = small(&b);
    let write = |room: &Room| {
        let mut patch = BchPatch::new(&b).unwrap();
        write_mesh(&mut patch, &bch, room, &hm, &subs, &e, &mut Vec::new()).unwrap_err()
    };
    // a second GPU word on the vertex buffer, from no mesh
    let mut room = Room::new(&bch);
    let (section, offset) = hm.places.buffer.unwrap();
    *room
        .users
        .entry((section_index(section).unwrap(), offset))
        .or_default() += 1;
    let why = write(&room);
    assert!(
        why.contains("another item reads its vertex buffer"),
        "{why}"
    );
    // a list main names that overlaps the vertex list
    let mut room = Room::new(&bch);
    let commands = bch.span(Section::Commands).offset as usize;
    let list = commands + hm.places.list.0 as usize;
    room.lists.push((usize::MAX, list..list + 4));
    let why = write(&room);
    assert!(
        why.contains("another item reads its vertex buffer"),
        "{why}"
    );
    // a second GPU word on the index buffer, from no mesh
    let mut room = Room::new(&bch);
    let d = hm.places.submeshes[0].draws[0];
    *room.users.entry((0, d.offset)).or_default() += 1;
    let why = write(&room);
    assert!(why.contains("another item reads its index buffer"), "{why}");
    // a list main names that overlaps the index list
    let mut room = Room::new(&bch);
    let (start, _) = hm.places.submeshes[0].list.unwrap();
    let at = commands + start as usize;
    room.lists.push((usize::MAX, at..at + 4));
    let why = write(&room);
    assert!(why.contains("another item reads its index buffer"), "{why}");
    // a section base past what 32 bits hold
    let mut room = Room::new(&bch);
    room.spans[section_index(section).unwrap()].0 = u32::MAX;
    let why = write(&room);
    assert!(why.contains("past"), "{why}");
}

#[test]
fn the_report_counts_the_vertices_written() {
    // a position no triangle uses is not written, and not counted
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    let m = &mut gltf.meshes[0];
    m.positions.push([0.5, 0.5, 0.0]);
    m.normals.push([0.0, 0.0, 1.0]);
    for set in &mut m.uvs {
        set.push([0.0, 0.0]);
    }
    let done = run(&b, &gltf);
    assert_eq!(done.report.done[0].vertices, (4, 4), "{:?}", done.report);
}

/// Mesh 0 of `gltf` with one vertex more and `extra` triangles more, all on that vertex.
fn larger(gltf: &mut GltfFile, source: usize, extra: usize) {
    let m = gltf
        .meshes
        .iter_mut()
        .find(|m| m.source == Some(source))
        .unwrap();
    let last = m.positions.len() as u32;
    let p = m.positions[0];
    m.positions.push([p[0] + 0.5, p[1] + 0.5, p[2]]);
    m.normals.push([0.0, 0.0, 1.0]);
    for uv in &mut m.uvs {
        uv.push([0.5, 0.5]);
    }
    for _ in 0..extra {
        m.indices.extend([0, 1, last]);
    }
}

/// The data's file offset and length.
fn data_of(b: &[u8]) -> (usize, usize) {
    let d = Bch::parse(b).unwrap().span(Section::Data);
    (d.offset as usize, d.len as usize)
}

/// The value word of mesh `i`'s 0x203 (its vertex buffer offset): its file position.
fn vertex_word(b: &[u8], i: usize) -> usize {
    let commands = Bch::parse(b).unwrap().span(Section::Commands).offset as usize;
    commands + meshes(b)[i].places.vertex_word as usize
}

/// Asserts what growth by `n` may change: before the old data end only `words` and the
/// `ranges`; the bytes past it (padding, extended data, relocation table, tail) the same,
/// `n` later.
fn grown_only(old: &[u8], new: &[u8], ranges: &[std::ops::Range<usize>]) -> usize {
    let n = new.len() - old.len();
    assert!(n > 0 && n % 0x80 == 0, "grown by {n}");
    let (data, len) = data_of(old);
    let end = data + len;
    let outside: Vec<usize> = (0..end)
        .filter(|&k| old[k] != new[k] && !ranges.iter().any(|r| r.contains(&k)))
        .collect();
    assert!(
        outside.is_empty(),
        "changed before the data end: {outside:x?}"
    );
    // the padding, the extended data, the relocation table and the tail move whole
    assert!(
        old[end..] == new[end + n..],
        "the bytes past the data end changed"
    );
    let check = h3d::reloc_check(new).unwrap();
    assert_eq!(check.outside, 0);
    assert_eq!(check.entries, h3d::reloc_check(old).unwrap().entries);
    n
}

/// The header words growth changes, as ranges.
fn header_words() -> Vec<std::ops::Range<usize>> {
    [0x18, 0x1C, 0x2C].iter().map(|&a| a..a + 4).collect()
}

#[test]
fn a_larger_mesh_appends_buffers_in_0x22() {
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 20);
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    let level = &done.report.done[0].level;
    assert!(matches!(level, Level::Appended(n) if *n > 0), "{level:?}");
    let new = &done.bytes;
    let (data, old_len) = data_of(&b);
    let (vertex_at, (index_old, index_at)) = (vertex_word(&b, 0), first_draw(&b, 0));
    let old_vertex = meshes(&b)[0].places.buffer.unwrap().1;
    // the 0x203 and 0x227 words name the new buffers, past the old data, aligned
    let v = word(new, vertex_at);
    let i = word(new, index_at);
    assert!(v as usize >= old_len && v % 4 == 0, "{v:#x}");
    assert!(i as usize >= old_len && i % 2 == 0, "{i:#x}");
    assert_eq!(meshes(new)[0].places.buffer.unwrap().1, v);
    assert_eq!(first_draw(new, 0).0, i);
    // the old buffers keep their bytes
    let stride = meshes(&b)[0].layout.stride as usize;
    let old_v = data + old_vertex as usize;
    assert_eq!(new[old_v..old_v + 4 * stride], b[old_v..old_v + 4 * stride]);
    let old_i = data + index_old as usize;
    assert_eq!(new[old_i..old_i + 12], b[old_i..old_i + 12]);
    // only the words that say where and how many, the box and the header changed
    let mut ranges = allowed(&b, 0, &[vertex_at, index_at]);
    ranges.retain(|r| r.start < data || r.start >= data + old_len);
    ranges.extend(header_words());
    let n = grown_only(&b, new, &ranges);
    assert_eq!(data_of(new).1, old_len + n);
    // it reads back with the new triangles; "b" as it was
    let read = scene_meshes(new);
    assert_eq!(read[0].indices.len(), 6 + 60);
    assert_eq!(read[0].positions.len(), 5);
    assert_eq!(
        format!("{:?}", read[1]),
        format!("{:?}", scene_meshes(&b)[1])
    );
}

#[test]
fn a_mesh_that_fits_stays_in_place_in_0x22() {
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    gltf.meshes[0].indices.truncate(3);
    let done = run(&b, &gltf);
    assert_eq!(done.report.done[0].level, Level::InPlace);
    assert_eq!(done.bytes.len(), b.len());
}

#[test]
fn growth_keeps_the_tail_byte_for_byte() {
    let b = file(0x22, &plain_scene());
    let tail: Vec<u8> = (0..300u32).map(|k| (k * 7 + 3) as u8).collect();
    let mut with_tail = b.clone();
    with_tail.extend(&tail);
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 4);
    let done = run(&with_tail, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    let new = &done.bytes;
    let extent = h3d::stated_extent(new).unwrap() as usize;
    assert_eq!(&new[extent..], &tail[..]);
    assert_eq!(new.len(), with_tail.len() + (extent - b.len()));
    assert_eq!(h3d::reloc_check(new).unwrap().outside, 0);
}

#[test]
fn growth_past_64_mib_is_refused_with_its_reason() {
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 4);
    // a limit just above the file: the growth passes it
    let limit = b.len() as u64 + 0x40;
    let done = import_within(&b, "thing", &gltf, &ImportOptions::default(), limit).unwrap();
    assert_eq!(done.bytes, b);
    assert!(done.report.done.is_empty());
    let why = &done.report.refused[0].1;
    assert!(why.contains(&format!("larger than {limit} bytes")), "{why}");
    // the import's own limit, said as such
    assert_eq!(MAX_BCH, 64 << 20);
    assert!(too_large(MAX_BCH).contains("larger than 64 MiB"));
    // under the limit it grows
    let done = import_within(
        &b,
        "thing",
        &gltf,
        &ImportOptions::default(),
        limit + 0x1000,
    )
    .unwrap();
    assert_eq!(done.report.done.len(), 1, "{:?}", done.report);
}

#[test]
fn a_grown_file_grows_again() {
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 4);
    let once = run(&b, &gltf);
    assert!(matches!(once.report.done[0].level, Level::Appended(_)));
    let caution = "Whether the game takes a grown BCH is not tested yet.";
    assert!(
        once.report.notes.iter().any(|n| n == caution),
        "{:?}",
        once.report
    );
    let first = scene_meshes(&once.bytes);
    // the second import grows "b": "a" keeps reading from its appended buffers
    let mut gltf = only(exported(&once.bytes), &[1]);
    larger(&mut gltf, 1, 4);
    let twice = run(&once.bytes, &gltf);
    assert!(twice.report.refused.is_empty(), "{:?}", twice.report);
    assert!(matches!(twice.report.done[0].level, Level::Appended(_)));
    assert!(twice.bytes.len() > once.bytes.len());
    let second = scene_meshes(&twice.bytes);
    assert_eq!(format!("{:?}", second[0]), format!("{:?}", first[0]));
    assert_eq!(second[1].indices.len(), 3 + 12);
    assert_eq!(h3d::reloc_check(&twice.bytes).unwrap().outside, 0);
    // and "a" grows a second time
    let mut gltf = only(exported(&twice.bytes), &[0]);
    larger(&mut gltf, 0, 4);
    let thrice = run(&twice.bytes, &gltf);
    assert!(thrice.report.refused.is_empty(), "{:?}", thrice.report);
    assert_eq!(scene_meshes(&thrice.bytes)[0].indices.len(), 18 + 12);
}

#[test]
fn a_moved_flag_7_index_buffer_takes_its_main_word_along() {
    let mut s = plain_scene();
    s.index_pairs = vec![0];
    let b = file(0x22, &s);
    let bch = Bch::parse(&b).unwrap();
    let main = bch.span(Section::Main).offset as usize;
    let seven = bch
        .relocs()
        .iter()
        .find(|r| r.source() == 0 && r.flag == 7)
        .map(|r| main + r.position() as usize)
        .unwrap();
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 20);
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    let (offset, _) = first_draw(&done.bytes, 0);
    assert_ne!(offset, first_draw(&b, 0).0);
    assert_eq!(word(&done.bytes, seven), offset, "the flag-7 word follows");
    assert_eq!(word(&done.bytes, seven + 4), 66, "its count too");
    assert_eq!(h3d::reloc_check(&done.bytes).unwrap().outside, 0);
}

#[test]
fn growth_is_refused_where_a_flag_4_value_is_the_data_end() {
    let mut s = plain_scene();
    s.extended = vec![0x5A; 0x40];
    s.data_pointers = vec![DataPointer::DataEnd];
    let b = file(0x22, &s);
    let mut gltf = only(exported(&b), &[0]);
    larger(&mut gltf, 0, 4);
    let done = run(&b, &gltf);
    assert_eq!(done.bytes, b);
    let why = &done.report.refused[0].1;
    assert!(why.contains("equal the data length"), "{why}");
}

/// Moves mesh 1's vertex buffer into the extended data (flag 43, offset 0).
fn vertices_in_ext(s: &mut testing::Scene) -> Vec<u8> {
    let plain = file(0x22, s);
    let h = &meshes(&plain)[1];
    let start = h.layout.start.unwrap() as usize;
    let len = (h.vertices * h.layout.stride) as usize;
    s.extended = plain[start..start + len].to_vec();
    let mut b = file(0x22, s);
    let bch = Bch::parse(&b).unwrap();
    let vertex_word = meshes(&b)[1].places.vertex_word;
    let table = word(&b, 0x1C) as usize;
    let entries = word(&b, 0x34) as usize / 4;
    let commands = bch.span(Section::Commands).offset as usize;
    drop(bch);
    let mut found = false;
    for k in 0..entries {
        let at = table + 4 * k;
        let r = h3d::reloc::Reloc::from_entry(word(&b, at));
        if r.source() == 2 && r.position() == vertex_word {
            let entry = (r.word & 0x1FF_FFFF) | (43 << 25);
            b[at..at + 4].copy_from_slice(&entry.to_le_bytes());
            found = true;
        }
    }
    assert!(found);
    let at = commands + vertex_word as usize;
    b[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        meshes(&b)[1].places.buffer,
        Some((Section::Extended, 0)),
        "mesh b reads the extended data"
    );
    b
}

#[test]
fn a_vertex_buffer_in_the_extended_data_moves_not_but_takes_writes_after_growth() {
    let b = vertices_in_ext(&mut plain_scene());
    // too large in the extended data: moving it would change its relocation kind
    let mut gltf = only(exported(&b), &[1]);
    larger(&mut gltf, 1, 2);
    let done = run(&b, &gltf);
    assert_eq!(done.bytes, b);
    let why = &done.report.refused[0].1;
    assert!(why.contains("extended data"), "{why}");
    // "a" grows, then "b" is written in place in the extended data, moved by the growth
    let mut gltf = only(exported(&b), &[0, 1]);
    larger(&mut gltf, 0, 4);
    let m = gltf
        .meshes
        .iter_mut()
        .find(|m| m.source == Some(1))
        .unwrap();
    for p in &mut m.positions {
        p[0] += 0.5;
    }
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    assert_eq!(done.report.done.len(), 2);
    let read = scene_meshes(&done.bytes);
    let old = scene_meshes(&b);
    for (p, q) in read[1].positions.iter().zip(&old[1].positions) {
        assert!(near(*p, [q[0] + 0.5, q[1], q[2]]), "{p:?} {q:?}");
    }
    assert_eq!(h3d::reloc_check(&done.bytes).unwrap().outside, 0);
}

#[test]
fn two_meshes_grow_in_one_import() {
    let b = file(0x22, &plain_scene());
    let mut gltf = only(exported(&b), &[0, 1]);
    larger(&mut gltf, 0, 20);
    larger(&mut gltf, 1, 20);
    let done = run(&b, &gltf);
    assert!(done.report.refused.is_empty(), "{:?}", done.report);
    assert_eq!(done.report.done.len(), 2);
    let grown: usize = done
        .report
        .done
        .iter()
        .map(|m| match m.level {
            Level::Appended(n) => n,
            Level::InPlace | Level::Hidden => panic!("{:?}", m.level),
        })
        .sum();
    assert_eq!(done.bytes.len(), b.len() + grown);
    let read = scene_meshes(&done.bytes);
    assert_eq!(read[0].indices.len(), 6 + 60);
    assert_eq!(read[1].indices.len(), 3 + 60);
    // the two meshes' new buffers do not overlap
    let after = meshes(&done.bytes);
    let (a, b2) = (
        after[0].places.buffer.unwrap().1,
        after[1].places.buffer.unwrap().1,
    );
    assert_ne!(a, b2);
    assert_eq!(h3d::reloc_check(&done.bytes).unwrap().outside, 0);
}

#[test]
fn a_buffer_not_in_first_use_order_comes_back_byte_for_byte() {
    for compat in [0x22u8, 0x21, 0x07, 0x04] {
        let mut s = plain_scene();
        // the triangles use vertex 3 first: the reader numbers it 0
        s.models[0].meshes[0].indices = vec![3, 1, 2, 2, 1, 0];
        let b = file(compat, &s);
        let done = run(&b, &exported(&b));
        assert_eq!(done.report.done.len(), 2, "{compat:#x}: {:?}", done.report);
        assert!(done.bytes == b, "{compat:#x}");
        // an edit still reads back as imported
        let mut gltf = only(exported(&b), &[0]);
        gltf.meshes[0].positions[0] = [3.5, 2.0, 3.0];
        let done = run(&b, &gltf);
        assert!(near(
            scene_meshes(&done.bytes)[0].positions[0],
            [3.5, 2.0, 3.0]
        ));
    }
}
