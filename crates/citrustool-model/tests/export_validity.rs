//! The exports on a synthetic model against the rules of the formats.

mod common;

use citrustool_model::anim::{Kind, animations};
use citrustool_model::cgfx;
use citrustool_model::export::{Clip, Format, Options, Output, Up, files, files_with};
use citrustool_model::pose;
use citrustool_model::render::Textures;
use citrustool_model::scene::Model;
use citrustool_model::testing;

use common::{gltf_problems, gltf_skinned, usda_problems};

fn outputs(format: Format, up: Up) -> Vec<Vec<Output>> {
    cgfx::models(&testing::cgfx_model())
        .unwrap()
        .iter()
        .map(|model| {
            let options = Options {
                format,
                up,
                ..Options::default()
            };
            files(model, &Textures::default(), &options, &[]).unwrap().0
        })
        .collect()
}

#[test]
fn gltf_follows_the_validators_rules() {
    for up in [Up::Y, Up::Z] {
        for out in outputs(Format::Gltf, up) {
            let json = std::str::from_utf8(&out[0].bytes).unwrap();
            assert_eq!(gltf_problems(json, &out[1].bytes), Vec::<String>::new());
        }
    }
}

#[test]
fn the_rules_catch_a_broken_gltf() {
    let out = &outputs(Format::Gltf, Up::Y)[0];
    let json = std::str::from_utf8(&out[0].bytes).unwrap();
    assert!(!gltf_problems(json, &out[1].bytes[..8]).is_empty());
    let wrong = json.replacen("\"count\":", "\"count\":9", 1);
    assert!(!gltf_problems(&wrong, &out[1].bytes).is_empty());
}

#[test]
fn usda_holds_together() {
    for up in [Up::Y, Up::Z] {
        for out in outputs(Format::Usda, up) {
            let text = std::str::from_utf8(&out[0].bytes).unwrap();
            assert_eq!(usda_problems(text), Vec::<String>::new());
        }
    }
}

#[test]
fn the_rules_catch_a_broken_usda() {
    let out = &outputs(Format::Usda, Up::Y)[0];
    let text = std::str::from_utf8(&out[0].bytes).unwrap();
    assert!(!usda_problems(text.trim_end().trim_end_matches('}')).is_empty());
    let wrong = text.replacen(
        "rel material:binding = </",
        "rel material:binding = </gone",
        1,
    );
    assert!(!usda_problems(&wrong).is_empty());
}

fn animated() -> (Model, Vec<Clip>) {
    let bytes = testing::cgfx_animated();
    let model = cgfx::models(&bytes).unwrap().remove(0);
    let clips = animations(&bytes)
        .unwrap()
        .into_iter()
        .filter(|a| a.kind == Kind::Skeletal)
        .map(|a| Clip {
            name: a.name.clone(),
            frames: a.frames,
            animations: vec![a],
        })
        .collect();
    (model, clips)
}

fn with_clips(format: Format, up: Up) -> Vec<Output> {
    let (model, clips) = animated();
    let options = Options {
        format,
        up,
        ..Options::default()
    };
    files_with(&model, &Textures::default(), &options, &[], &clips)
        .unwrap()
        .0
}

#[test]
fn a_clip_in_gltf_follows_the_rules_and_ends_where_the_game_does() {
    for up in [Up::Y, Up::Z] {
        let out = with_clips(Format::Gltf, up);
        let json = std::str::from_utf8(&out[0].bytes).unwrap();
        assert_eq!(gltf_problems(json, &out[1].bytes), Vec::<String>::new());
        assert!(json.contains("\"animations\":[{\"name\":\"wave\""));
        assert!(
            !json.contains("\"matrix\""),
            "animated nodes have no matrix"
        );
    }
    // the last frame's root: 5 up, as the baked frames say
    let out = with_clips(Format::Gltf, Up::Y);
    let root: serde_json::Value = serde_json::from_slice(&out[0].bytes).unwrap();
    let animation = &root["animations"][0];
    let channel = animation["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["target"]["node"] == 0 && c["target"]["path"] == "translation")
        .unwrap();
    let sampler = &animation["samplers"][channel["sampler"].as_u64().unwrap() as usize];
    let accessor = &root["accessors"][sampler["output"].as_u64().unwrap() as usize];
    assert_eq!(accessor["count"], 11, "frames 0 to 10");
    let view = &root["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
    let at = view["byteOffset"].as_u64().unwrap() as usize + 10 * 12 + 4;
    let y = f32::from_le_bytes(out[1].bytes[at..at + 4].try_into().unwrap());
    assert_eq!(y, 5.0);
}

#[test]
fn the_moves_in_a_file_match_the_pose() {
    let (model, clips) = animated();
    let playing: Vec<_> = clips[0].animations.iter().collect();
    let out = with_clips(Format::Smd, Up::Y);
    let clip = out.iter().find(|o| o.path.ends_with("_wave.smd")).unwrap();
    let text = std::str::from_utf8(&clip.bytes).unwrap();
    assert_eq!(text.matches("time ").count(), 11);
    assert!(!text.contains("triangles"));
    let last = text.rsplit("time 10\n").next().unwrap();
    let root: Vec<f32> = last
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .skip(1)
        .map(|v| v.parse().unwrap())
        .collect();
    let want = pose::bones_at(&model, &playing, 10.0)[0].world;
    assert!((root[1] - want[1][3]).abs() < 1e-4, "{root:?}");
}

#[test]
fn collada_holds_one_clip_and_gives_several_a_file_each() {
    let out = with_clips(Format::Dae, Up::Y);
    let text = std::str::from_utf8(&out[0].bytes).unwrap();
    assert!(text.contains("<library_animations>"));
    assert!(text.contains("target=\"root/transform\""));
    assert!(text.contains("count=\"176\""), "11 frames of 16 numbers");
    let (model, clips) = animated();
    let two = vec![
        clips[0].clone(),
        Clip {
            name: "again".into(),
            ..clips[0].clone()
        },
    ];
    let options = Options {
        format: Format::Dae,
        ..Options::default()
    };
    let (out, _) = files_with(&model, &Textures::default(), &options, &[], &two).unwrap();
    assert!(
        !std::str::from_utf8(&out[0].bytes)
            .unwrap()
            .contains("library_animations")
    );
    assert!(out.iter().any(|o| o.path.ends_with("_again.dae")));
    assert!(out.iter().any(|o| o.path.ends_with("_wave.dae")));
}

#[test]
fn fbx_holds_stacks_and_curves_and_stays_well_formed() {
    let out = with_clips(Format::Fbx, Up::Y);
    let bytes = &out[0].bytes;
    let holds = |what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
    assert!(holds(b"AnimationStack"));
    assert!(holds(b"AnimationCurveNode"));
    assert!(holds(b"KeyValueFloat"));
    assert!(holds(b"Lcl Translation"));
    let mut at = 27;
    while let Some(end) = bytes.get(at..at + 4) {
        let end = u32::from_le_bytes(end.try_into().unwrap()) as usize;
        if end == 0 {
            break;
        }
        assert!(end > at && end <= bytes.len());
        at = end;
    }
}

#[test]
fn a_format_without_animation_ignores_clips() {
    for format in [Format::Obj, Format::Ply, Format::Stl, Format::Usda] {
        let (model, clips) = animated();
        let options = Options {
            format,
            ..Options::default()
        };
        let with = files_with(&model, &Textures::default(), &options, &[], &clips).unwrap();
        let without = files(&model, &Textures::default(), &options, &[]).unwrap();
        assert_eq!(with.0.len(), without.0.len());
    }
}

#[test]
fn a_viewer_of_the_file_sees_what_the_pose_says() {
    let (model, clips) = animated();
    let playing: Vec<_> = clips[0].animations.iter().collect();
    let out = with_clips(Format::Gltf, Up::Y);
    let json = std::str::from_utf8(&out[0].bytes).unwrap();
    for frame in [0, 4, 10] {
        let seen = gltf_skinned(json, &out[1].bytes, frame);
        let want = pose::apply(&model, &playing, frame as f32);
        let meshes: Vec<_> = want.meshes.iter().filter(|m| m.visible).collect();
        assert_eq!(seen.len(), meshes.len());
        for (seen, mesh) in seen.iter().zip(&meshes) {
            for (a, b) in seen.iter().zip(&mesh.positions) {
                for c in 0..3 {
                    assert!(
                        (a[c] - f64::from(b[c])).abs() < 1e-3,
                        "frame {frame}: {a:?} against {b:?}"
                    );
                }
            }
        }
    }
}
