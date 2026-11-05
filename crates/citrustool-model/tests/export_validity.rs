//! The exports on a synthetic model against the rules of the formats.

mod common;

use citrustool_model::cgfx;
use citrustool_model::export::{Format, Options, Output, Up, files};
use citrustool_model::render::Textures;
use citrustool_model::testing;

use common::{gltf_problems, usda_problems};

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
