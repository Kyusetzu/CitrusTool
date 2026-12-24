//! Each format on a small skinned model with a texture, read back with what is simple to check.

use citrustool_texture::pica::Rgba;

use super::*;
use crate::anim::{Baked, Element, Value};
use crate::render::{Texture, Textures};
use crate::scene::{Bone, Material, Mesh, TextureMap};

const IDENTITY: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

fn model() -> (Model, Textures) {
    let mut image = Rgba::new(8, 8);
    image.pixels[0] = [10, 20, 30, 40];
    let mut textures = Textures::default();
    textures.map.insert(
        "skin/a".into(),
        Texture {
            levels: vec![image],
        },
    );
    let map = TextureMap {
        texture: "skin/a".into(),
        role: MapRole::Base,
        mapping: Mapping::Uv,
        uv_set: 0,
        coordinate: 0,
        scale: [2.0, 1.0],
        rotation: 0.0,
        translation: [0.0; 2],
        transform_style: 0,
        matrix: [[2.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        wrap_u: Wrap::Mirror,
        wrap_v: Wrap::ClampToEdge,
        linear_mag: true,
        linear_min: true,
        linear_mip: false,
    };
    let model = Model {
        parts: Vec::new(),
        notes: Vec::new(),
        name: "cube one".into(),
        materials: vec![Material {
            name: "mat".into(),
            diffuse: [0.5, 0.5, 0.5, 1.0],
            maps: [Some(map), None, None],
            ..Material::default()
        }],
        bones: vec![
            Bone {
                name: "root".into(),
                parent: None,
                scale: [1.0; 3],
                world: IDENTITY,
                ..Bone::default()
            },
            Bone {
                name: "arm".into(),
                parent: Some(0),
                scale: [1.0; 3],
                translation: [0.0, 2.0, 0.0],
                world: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 2.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                ..Bone::default()
            },
        ],
        meshes: vec![Mesh {
            name: "body".into(),
            material: 0,
            visible: true,
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            colors: vec![[1.0, 0.0, 0.0, 1.0]; 3],
            uvs: [
                vec![[0.25, 0.25], [0.5, 0.25], [0.25, 1.0]],
                Vec::new(),
                Vec::new(),
            ],
            joints: vec![[0, 0, 0, 0], [0, 1, 0, 0], [1, 0, 0, 0]],
            weights: vec![
                [2.0, 0.0, 0.0, 0.0],
                [0.5, 0.5, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
            ],
            indices: vec![0, 1, 2],
            ..Mesh::default()
        }],
    };
    (model, textures)
}

fn export_as(format: Format) -> Vec<Output> {
    let (m, t) = model();
    let options = Options {
        format,
        ..Options::default()
    };
    files(&m, &t, &options, &[]).unwrap().0
}

fn named<'a>(files: &'a [Output], ending: &str) -> &'a Output {
    files
        .iter()
        .find(|f| f.path.ends_with(ending))
        .unwrap_or_else(|| panic!("no {ending}"))
}

#[test]
fn names_cannot_leave_the_folder() {
    assert_eq!(safe_name("../../evil name"), "_.._evil_name");
    assert_eq!(safe_name(".."), "unnamed");
    let out = export_as(Format::Obj);
    assert!(out.iter().all(|f| !f.path.contains("..")));
    assert!(out.iter().any(|f| f.path == "textures/skin_a.png"));
}

#[test]
fn y_up_stays_and_z_up_turns_points_and_bones_alike() {
    let (mut m, t) = model();
    m.bones[1].world[2][3] = 3.0;
    let options = Options {
        up: Up::Z,
        scale: 2.0,
        ..Options::default()
    };
    let (p, _, _) = prepare(&m, &t, &options, &[]).unwrap();
    // y goes to z, z to -y
    assert_eq!(p.meshes[0].positions[2], [0.0, 0.0, 2.0]);
    let w = &p.bones[1].world;
    assert_eq!([w[0][3], w[1][3], w[2][3]], [0.0, -6.0, 4.0]);
    // the bone still takes a point on it to the same place as before the turn
    let i = &p.bones[1].inverse;
    let at = [w[0][3], w[1][3], w[2][3]];
    let row = |r: &[f32; 4]| r[0] * at[0] + r[1] * at[1] + r[2] * at[2] + r[3];
    assert!(row(&i[0]).abs() < 1e-5 && row(&i[1]).abs() < 1e-5 && row(&i[2]).abs() < 1e-5);
}

#[test]
fn a_turned_bone_matrix_stays_a_rotation_of_the_right_handedness() {
    let turned = converted_matrix(
        &[
            [0.0, -1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        Up::Z,
        1.0,
    );
    // a turn about Y-up's y axis (z here for points) must take the x axis where a point goes
    let x = [turned[0][0], turned[1][0], turned[2][0]];
    let point = converted_direction([0.0, 1.0, 0.0], Up::Z);
    assert_eq!(x, point);
    let det = turned[0][0] * (turned[1][1] * turned[2][2] - turned[1][2] * turned[2][1])
        - turned[0][1] * (turned[1][0] * turned[2][2] - turned[1][2] * turned[2][0])
        + turned[0][2] * (turned[1][0] * turned[2][1] - turned[1][1] * turned[2][0]);
    assert!((det - 1.0).abs() < 1e-5, "{det}");
}

#[test]
fn inverse_undoes_a_transform() {
    let m = [
        [0.0, -2.0, 0.0, 1.0],
        [2.0, 0.0, 0.0, 2.0],
        [0.0, 0.0, 2.0, 3.0],
    ];
    let back = multiply(&invert(&m), &m);
    for (r, row) in back.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let want = if r == c { 1.0 } else { 0.0 };
            assert!((v - want).abs() < 1e-5, "{r} {c} {v}");
        }
    }
}

#[test]
fn euler_angles_give_the_matrix_back() {
    let bone = Bone {
        scale: [2.0, 2.0, 2.0],
        rotation: [0.3, -0.5, 1.1],
        ..Bone::default()
    };
    let m = crate::cgfx::local_matrix(&bone);
    let r = euler(&m);
    assert!(
        (r[0] - 0.3).abs() < 1e-4 && (r[1] + 0.5).abs() < 1e-4 && (r[2] - 1.1).abs() < 1e-4,
        "{r:?}"
    );
    assert!((scale_of(&m)[1] - 2.0).abs() < 1e-5);
}

#[test]
fn weights_sum_to_one_and_uv_transforms_are_baked() {
    let (m, t) = model();
    let (p, _, _) = prepare(&m, &t, &Options::default(), &[]).unwrap();
    assert_eq!(p.meshes[0].weights[0], [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(p.meshes[0].channels[0][0], [0.5, 0.25]);
}

#[test]
fn alpha_can_be_kept_stripped_or_split() {
    let (m, t) = model();
    let run = |alpha| {
        let options = Options {
            alpha,
            format: Format::Obj,
            ..Options::default()
        };
        files(&m, &t, &options, &[]).unwrap().0
    };
    assert_eq!(run(AlphaOut::Keep).len(), 3);
    assert_eq!(run(AlphaOut::Strip).len(), 3);
    let split = run(AlphaOut::Split);
    assert!(split.iter().any(|f| f.path == "textures/skin_a_alpha.png"));
}

#[test]
fn obj_points_at_its_material_and_texture() {
    let out = export_as(Format::Obj);
    let obj = String::from_utf8(named(&out, ".obj").bytes.clone()).unwrap();
    let mtl = String::from_utf8(named(&out, ".mtl").bytes.clone()).unwrap();
    assert!(obj.contains("mtllib cube_one.mtl"));
    assert!(obj.contains("f 1/1/1 2/2/2 3/3/3"));
    assert!(obj.contains("vt 0.500000 0.250000"));
    assert!(mtl.contains("map_Kd"));
    assert!(mtl.contains("textures/skin_a.png"));
}

#[test]
fn ply_and_stl_have_their_sizes() {
    let stl = named(&export_as(Format::Stl), ".stl").bytes.clone();
    assert_eq!(stl.len(), 84 + 50);
    assert_eq!(u32::from_le_bytes(stl[80..84].try_into().unwrap()), 1);
    let ply = named(&export_as(Format::Ply), ".ply").bytes.clone();
    assert!(ply.starts_with(b"ply\nformat binary_little_endian"));
    let header = ply.windows(11).position(|w| w == b"end_header\n").unwrap() + 11;
    assert_eq!(ply.len() - header, 3 * (32 + 4) + 13);
}

#[test]
fn smd_lists_bones_and_links() {
    let out = export_as(Format::Smd);
    let s = String::from_utf8(named(&out, ".smd").bytes.clone()).unwrap();
    assert!(s.starts_with("version 1\nnodes\n0 \"root\" -1\n1 \"arm\" 0\n"));
    assert!(s.contains(" 2 0 0.500000 1 0.500000"));
}

/// A chunk of the GLB: its JSON and binary.
fn glb_parts(bytes: &[u8]) -> (String, Vec<u8>) {
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!(
        u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize,
        bytes.len()
    );
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    assert_eq!(&bytes[16..20], b"JSON");
    let json = String::from_utf8(bytes[20..20 + json_len].to_vec()).unwrap();
    let bin_at = 20 + json_len;
    let bin_len = u32::from_le_bytes(bytes[bin_at..bin_at + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[bin_at + 4..bin_at + 8], b"BIN\0");
    (json, bytes[bin_at + 8..bin_at + 8 + bin_len].to_vec())
}

#[test]
fn glb_holds_skin_textures_and_turned_uvs() {
    let out = export_as(Format::Glb);
    assert_eq!(out.len(), 1, "the textures are inside");
    let (json, bin) = glb_parts(&out[0].bytes);
    assert!(json.contains("\"skins\""));
    assert!(json.contains("\"JOINTS_0\""));
    assert!(json.contains("\"baseColorTexture\""));
    assert!(json.contains("\"wrapS\":33648"));
    assert!(json.contains("\"mimeType\":\"image/png\""));
    assert_eq!(bin.len() % 4, 0);
    // a PNG inside the buffer
    assert!(bin.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"));
    // V runs the other way than in the game: 0.25 becomes 0.75
    let turned = 0.75f32.to_le_bytes();
    assert!(bin.windows(4).any(|w| w == turned));
}

#[test]
fn gltf_points_at_its_files() {
    let out = export_as(Format::Gltf);
    let json = String::from_utf8(named(&out, ".gltf").bytes.clone()).unwrap();
    assert!(json.contains("\"uri\":\"cube_one.bin\""));
    assert!(json.contains("\"uri\":\"textures/skin_a.png\""));
    assert!(out.iter().any(|f| f.path == "textures/skin_a.png"));
}

#[test]
fn collada_holds_the_skin_and_the_effect() {
    let out = export_as(Format::Dae);
    let s = String::from_utf8(named(&out, ".dae").bytes.clone()).unwrap();
    assert!(s.contains("<up_axis>Y_UP</up_axis>"));
    assert!(s.contains("<init_from>textures/skin_a.png</init_from>"));
    assert!(s.contains("<controller id=\"body-skin\">"));
    assert!(s.contains("<vcount>1 2 1</vcount>"));
    assert!(s.contains("type=\"JOINT\""));
}

#[test]
fn fbx_is_a_well_formed_record_tree() {
    let out = export_as(Format::Fbx);
    let b = &named(&out, ".fbx").bytes;
    assert!(b.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00"));
    assert_eq!(u32::from_le_bytes(b[23..27].try_into().unwrap()), 7400);
    // walk the top-level records: every end offset lands on the next record
    let mut at = 27;
    let mut names = Vec::new();
    loop {
        let end = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        if end == 0 {
            break;
        }
        assert!(end > at && end <= b.len());
        let name_len = b[at + 12] as usize;
        names.push(String::from_utf8(b[at + 13..at + 13 + name_len].to_vec()).unwrap());
        at = end;
    }
    assert!(names.iter().any(|n| n == "Objects"));
    assert!(names.iter().any(|n| n == "Connections"));
    // the footer's end
    assert!(b.ends_with(&FOOT_TAIL));
    let text = String::from_utf8_lossy(b);
    assert!(text.contains("LimbNode"));
    assert!(text.contains("Cluster"));
    assert!(text.contains("textures/skin_a.png"));
}

const FOOT_TAIL: [u8; 16] = [
    0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b,
];

#[test]
fn usd_binds_a_preview_surface() {
    let out = export_as(Format::Usda);
    let s = String::from_utf8(named(&out, ".usda").bytes.clone()).unwrap();
    assert!(s.starts_with("#usda 1.0"));
    assert!(s.contains("UsdPreviewSurface"));
    assert!(s.contains("@./textures/skin_a.png@"));
    assert!(s.contains("rel material:binding"));
}

#[test]
fn hidden_meshes_stay_out_and_an_empty_export_says_so() {
    let (m, t) = model();
    let e = files(&m, &t, &Options::default(), &[0]).unwrap_err();
    assert!(e.to_string().contains("no mesh"));
}

#[test]
fn euler_angles_hold_straight_up_and_down() {
    for y in [std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2] {
        let bone = Bone {
            scale: [1.0; 3],
            rotation: [0.5, y, 0.0],
            ..Bone::default()
        };
        let m = crate::cgfx::local_matrix(&bone);
        let again = crate::cgfx::local_matrix(&Bone {
            scale: [1.0; 3],
            rotation: euler(&m),
            ..Bone::default()
        });
        for r in 0..3 {
            for c in 0..3 {
                assert!((m[r][c] - again[r][c]).abs() < 1e-3, "{y} {r} {c}");
            }
        }
    }
}

#[test]
fn collada_declares_the_bind_poses_as_matrices() {
    let out = export_as(Format::Dae);
    let s = String::from_utf8(named(&out, ".dae").bytes.clone()).unwrap();
    assert!(
        s.contains("id=\"body-poses-array\" count=\"32\""),
        "two bones of 16"
    );
    assert!(s.contains("count=\"2\" stride=\"16\""));
    assert!(s.contains("<created>"));
    assert!(s.contains("<modified>"));
}

/// Whether a bone's transform is a rotation and a place alone.
fn rigid(m: &[[f32; 4]; 3]) -> bool {
    let column = |c: usize| [m[0][c], m[1][c], m[2][c]];
    let (x, y, z) = (column(0), column(1), column(2));
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = [
        x[1] * y[2] - x[2] * y[1],
        x[2] * y[0] - x[0] * y[2],
        x[0] * y[1] - x[1] * y[0],
    ];
    (dot(x, x) - 1.0).abs() < 1e-3
        && (dot(y, y) - 1.0).abs() < 1e-3
        && dot(x, y).abs() < 1e-3
        && (dot(cross, z) - 1.0).abs() < 1e-3
}

#[test]
fn scaled_mirrored_and_empty_bones_export_as_rigid_ones() {
    let (mut m, t) = model();
    // scaled, mirrored, sheared under a parent of other scales, and scaled to nothing
    m.bones[0].world = [
        [2.0, 0.0, 0.0, 1.0],
        [0.0, 3.0, 0.0, 0.0],
        [0.0, 0.0, 0.5, 0.0],
    ];
    m.bones[1].world = [
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.2, 2.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    m.bones.push(Bone {
        name: "gone".into(),
        parent: Some(1),
        world: [
            [0.0, 0.0, 0.0, 5.0],
            [0.0, 0.0, 0.0, 6.0],
            [0.0, 0.0, 0.0, 7.0],
        ],
        ..Bone::default()
    });
    let (p, _, _) = prepare(&m, &t, &Options::default(), &[]).unwrap();
    for b in &p.bones {
        assert!(rigid(&b.world), "{} {:?}", b.name, b.world);
        assert!(rigid(&b.local), "{} {:?}", b.name, b.local);
    }
    // the places stay
    assert_eq!(p.bones[2].world[0][3], 5.0);
    assert_eq!(p.bones[0].world[0][3], 1.0);
}

#[test]
fn a_mesh_without_triangles_stays_out() {
    let (mut m, t) = model();
    m.meshes.push(Mesh {
        name: "empty".into(),
        visible: true,
        ..Mesh::default()
    });
    for format in Format::ALL {
        let options = Options {
            format,
            ..Options::default()
        };
        let (p, _, _) = prepare(&m, &t, &options, &[]).unwrap();
        assert_eq!(p.meshes.len(), 1, "{format:?}");
    }
}

#[test]
fn unique_names_stay_unique_with_a_name_that_looks_numbered() {
    let names = ["a", "a", "a_2", "A"].map(String::from);
    let out = unique(names.into_iter());
    let mut lower: Vec<String> = out.iter().map(|n| n.to_ascii_lowercase()).collect();
    lower.sort();
    lower.dedup();
    assert_eq!(lower.len(), 4, "{out:?}");
}

#[test]
fn two_maps_of_one_role_both_stay_in_gltf() {
    let (mut m, t) = model();
    let mut detail = m.materials[0].maps[0].clone().unwrap();
    detail.role = MapRole::Detail;
    m.materials[0].maps[1] = Some(detail.clone());
    m.materials[0].maps[2] = Some(detail);
    let options = Options {
        format: Format::Gltf,
        ..Options::default()
    };
    let (out, _) = files(&m, &t, &options, &[]).unwrap();
    let json = String::from_utf8(named(&out, ".gltf").bytes.clone()).unwrap();
    assert!(
        !json.contains("\"skeleton\""),
        "several roots have no one skeleton"
    );
    assert!(json.contains("\"maps\":[{\"role\":\"Detail\""), "{json}");
}

#[test]
fn zero_normals_become_unit_vectors() {
    let (mut m, t) = model();
    m.meshes[0].normals[0] = [0.0; 3];
    let (p, _, _) = prepare(&m, &t, &Options::default(), &[]).unwrap();
    let n = p.meshes[0].normals[0];
    assert!((n[0] * n[0] + n[1] * n[1] + n[2] * n[2] - 1.0).abs() < 1e-5);
}

#[test]
fn collada_without_textures_or_skin_leaves_empty_libraries_out() {
    let (mut m, t) = model();
    m.bones.clear();
    m.meshes[0].joints.clear();
    m.meshes[0].weights.clear();
    let options = Options {
        format: Format::Dae,
        textures: false,
        ..Options::default()
    };
    let (out, _) = files(&m, &t, &options, &[]).unwrap();
    let s = String::from_utf8(named(&out, ".dae").bytes.clone()).unwrap();
    assert!(!s.contains("library_images"));
    assert!(!s.contains("library_controllers"));
}

#[test]
fn collada_ids_start_with_a_letter_or_underscore() {
    let (mut m, t) = model();
    m.meshes[0].name = "0body".into();
    m.bones[0].name = "1root".into();
    m.materials[0].name = "2mat".into();
    let options = Options {
        format: Format::Dae,
        ..Options::default()
    };
    let (out, _) = files(&m, &t, &options, &[]).unwrap();
    let s = String::from_utf8(named(&out, ".dae").bytes.clone()).unwrap();
    assert!(s.contains("id=\"_0body-mesh\""));
    assert!(s.contains("id=\"_1root\""));
    assert!(s.contains("id=\"_2mat-material\""));
}

#[test]
fn usd_binds_with_its_api_and_one_opacity() {
    let (mut m, t) = model();
    m.materials[0].blend.enabled = true;
    m.materials[0].alpha_test = crate::scene::AlphaTest::Greater(10);
    let options = Options {
        format: Format::Usda,
        ..Options::default()
    };
    let (out, _) = files(&m, &t, &options, &[]).unwrap();
    let s = String::from_utf8(named(&out, ".usda").bytes.clone()).unwrap();
    assert_eq!(s.matches("inputs:opacity.connect").count(), 1);
    assert!(s.contains("prepend apiSchemas = [\"MaterialBindingAPI\"]"));
}

#[test]
fn fbx_gives_every_uv_set_a_layer() {
    let (mut m, t) = model();
    let mut second = m.materials[0].maps[0].clone().unwrap();
    second.role = MapRole::Detail;
    second.matrix = [[1.0, 0.0, 0.5], [0.0, 1.0, 0.0]];
    m.materials[0].maps[1] = Some(second);
    let options = Options {
        format: Format::Fbx,
        ..Options::default()
    };
    let (out, _) = files(&m, &t, &options, &[]).unwrap();
    let b = &named(&out, ".fbx").bytes;
    // a Layer record: its name, then a value I (an i32) of 1
    let wanted = [b"Layer".as_slice(), b"I", &1i32.to_le_bytes()].concat();
    assert!(b.windows(wanted.len()).any(|w| w == wanted));
}

#[test]
fn every_target_has_options_and_a_key() {
    for t in Target::ALL {
        assert_eq!(Target::parse(t.key()), Some(t));
        let _ = t.options();
    }
    for f in Format::ALL {
        assert_eq!(Format::parse(f.extension()), Some(f));
    }
}

#[test]
fn an_export_writes_its_files() {
    let (m, t) = model();
    let dir = tempfile::tempdir().unwrap();
    let options = Options {
        format: Format::Obj,
        ..Options::default()
    };
    let report = export(&m, &t, &options, &[], dir.path()).unwrap();
    assert_eq!(report.written.len(), 3);
    assert!(dir.path().join("cube_one.obj").is_file());
    assert!(dir.path().join("textures/skin_a.png").is_file());
}

fn moving_clip(name: &str, bone: &str, value: Value) -> Clip {
    Clip {
        name: name.into(),
        frames: 1.0,
        animations: vec![Animation {
            name: name.into(),
            kind: Kind::Skeletal,
            frames: 1.0,
            looping: false,
            elements: vec![Element {
                name: bone.into(),
                value,
            }],
        }],
    }
}

fn held_scale(v: f32) -> Value {
    Value::Baked(Baked {
        scale: vec![[v; 3]],
        ..Baked::default()
    })
}

#[test]
fn clips_of_one_name_do_not_overwrite_each_other() {
    let (m, t) = model();
    let clips = [
        moving_clip("wait", "root", held_scale(2.0)),
        moving_clip("wait", "root", held_scale(3.0)),
        moving_clip("a b", "root", held_scale(2.0)),
        moving_clip("a_b", "root", held_scale(3.0)),
    ];
    for format in [Format::Dae, Format::Smd] {
        let options = Options {
            format,
            ..Options::default()
        };
        let (out, _) = files_with(&m, &t, &options, &[], &clips).unwrap();
        let mut names: Vec<&str> = out.iter().map(|o| o.path.as_str()).collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all, "{names:?}");
        assert_eq!(all, 6, "four clips, the model and its texture: {names:?}");
    }
}

#[test]
fn smd_puts_a_child_where_it_goes_though_it_cannot_hold_scale() {
    let (m, t) = model();
    let options = Options {
        format: Format::Smd,
        ..Options::default()
    };
    let clips = [moving_clip("grow", "root", held_scale(2.0))];
    let (out, _) = files_with(&m, &t, &options, &[], &clips).unwrap();
    let text = std::str::from_utf8(&named(&out, "_grow.smd").bytes).unwrap();
    let last = text.rsplit("time 1\n").next().unwrap();
    let arm: Vec<f32> = last
        .lines()
        .nth(1)
        .unwrap()
        .split(' ')
        .skip(1)
        .map(|v| v.parse().unwrap())
        .collect();
    // two up from a root that doubles it: four from the root, whose own size SMD leaves out
    assert!((arm[1] - 4.0).abs() < 1e-4, "{arm:?}");
}

#[test]
fn a_clip_that_cannot_go_in_leaves_collapsed_vertices_as_the_game_has_them() {
    let (mut m, t) = model();
    m.meshes[0].collapsed = vec![crate::scene::Collapsed {
        vertex: 0,
        position: [7.0, 7.0, 7.0],
        normal: [0.0, 1.0, 0.0],
    }];
    let mut clip = moving_clip("shine", "root", held_scale(2.0));
    clip.animations[0].kind = Kind::Material;
    let options = Options {
        format: Format::Gltf,
        ..Options::default()
    };
    let with = files_with(&m, &t, &options, &[], &[clip.clone()])
        .unwrap()
        .0;
    let without = files(&m, &t, &options, &[]).unwrap().0;
    assert_eq!(with[1].bytes, without[1].bytes);
    let skeleton_off = Options {
        skeleton: false,
        ..options
    };
    let mut moving = clip;
    moving.animations[0].kind = Kind::Skeletal;
    let with = files_with(&m, &t, &skeleton_off, &[], &[moving]).unwrap().0;
    let without = files(&m, &t, &skeleton_off, &[]).unwrap().0;
    assert_eq!(with[1].bytes, without[1].bytes);
}

#[test]
fn a_negative_scale_comes_back_from_what_fbx_writes() {
    let m = [
        [0.0, -1.0, 0.0, 1.0],
        [-2.0, 0.0, 0.0, 2.0],
        [0.0, 0.0, 1.0, 3.0],
    ];
    let (rotation, scale) = fbx::rotation_and_scale(&m);
    let back = crate::cgfx::local_matrix(&crate::scene::Bone {
        scale,
        rotation: rotation.map(f32::to_radians),
        translation: [1.0, 2.0, 3.0],
        ..Default::default()
    });
    for r in 0..3 {
        for c in 0..4 {
            assert!((back[r][c] - m[r][c]).abs() < 1e-4, "{back:?}");
        }
    }
}
