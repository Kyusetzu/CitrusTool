//! Read-only views of a model file for the viewer's expert panes: the blocks and dictionaries of
//! a CGFX file, which vertices a bone moves, and an animation's curves one channel at a time.

use std::sync::Arc;

use crate::anim::{Animation, Curve, Flags, Kind, Value};
use crate::bin::Reader;
use crate::cgfx::data_block;
use crate::scene::Model;
use crate::{gfmodel, kcl};

/// A stretch of a file's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub offset: usize,
    /// `None` when the file does not say.
    pub size: Option<usize>,
    /// How many entries a dictionary holds.
    pub count: Option<usize>,
    /// The magics of a dictionary's entries, each once, in the order first found.
    pub kinds: Vec<String>,
}

/// The DATA block's sixteen dictionaries, in their order.
pub const DICTIONARIES: [&str; 16] = [
    "Models",
    "Textures",
    "Lookup tables",
    "Materials",
    "Shaders",
    "Cameras",
    "Lights",
    "Fogs",
    "Scenes",
    "Skeletal animations",
    "Material animations",
    "Visibility animations",
    "Camera animations",
    "Light animations",
    "Fog animations",
    "Emitters",
];

/// The CGFX header, the DATA block with each dictionary that holds something, and the image block.
/// Bytes that are no CGFX file of this revision are one section, the whole file.
pub fn sections(bytes: &[u8]) -> Vec<Section> {
    let whole = || {
        vec![Section {
            name: "file".into(),
            offset: 0,
            size: Some(bytes.len()),
            count: None,
            kinds: Vec::new(),
        }]
    };
    let r = Reader::new(bytes);
    let Ok(data) = data_block(&r) else {
        if let Some(p) = kcl::places(bytes) {
            return collision(p, bytes.len());
        }
        let gf = |(name, offset, size)| Section {
            name,
            offset,
            size: Some(size),
            count: None,
            kinds: Vec::new(),
        };
        return gfmodel::places(bytes)
            .map_or_else(whole, |list| list.into_iter().map(gf).collect());
    };
    // a size the file states, if it stays inside the file
    let within = |offset: usize, size: Option<u32>| {
        size.map(|s| s as usize)
            .filter(|&s| offset.checked_add(s).is_some_and(|end| end <= bytes.len()))
    };
    let mut out = vec![Section {
        name: "CGFX header".into(),
        offset: 0,
        size: Some(data),
        count: None,
        kinds: Vec::new(),
    }];
    let data_size = within(data, r.u32(data + 4));
    out.push(Section {
        name: "DATA".into(),
        offset: data,
        size: data_size,
        count: None,
        kinds: Vec::new(),
    });
    for (i, name) in DICTIONARIES.iter().enumerate() {
        let entry = data + 8 + 8 * i;
        let Some(count) = r.u32(entry).map(|c| c as usize).filter(|&c| c > 0) else {
            continue;
        };
        let Some(dict) = r.pointer(entry + 4) else {
            continue;
        };
        if r.slice(dict, 4) != Some(b"DICT".as_slice()) {
            continue;
        }
        out.push(Section {
            name: (*name).into(),
            offset: dict,
            size: within(dict, r.u32(dict + 4)),
            // the count the DATA block gives for it
            count: Some(count),
            kinds: entry_kinds(&r, entry),
        });
    }
    if let Some(imag) = data_size.and_then(|s| data.checked_add(s))
        && r.slice(imag, 4) == Some(b"IMAG".as_slice())
    {
        out.push(Section {
            name: "IMAG".into(),
            offset: imag,
            size: within(imag, r.u32(imag + 4)),
            count: None,
            kinds: Vec::new(),
        });
    }
    out
}

/// The lists of a collision file.
fn collision(p: kcl::Places, len: usize) -> Vec<Section> {
    let list = |name: &str, from: usize, to: usize, row: usize| Section {
        name: name.into(),
        offset: from,
        size: Some(to.saturating_sub(from)),
        count: (row > 0).then(|| to.saturating_sub(from) / row),
        kinds: Vec::new(),
    };
    vec![
        list("KCL header", 0, p.vertices, 0),
        list("Vertices", p.vertices, p.normals, 12),
        list("Normals", p.normals, p.prisms, 12),
        list("Triangles", p.prisms, p.octree, 16),
        list("Octree", p.octree, len, 0),
    ]
}

/// The most kinds a dictionary's entries are named with: a file whose entries are all different
/// stops there.
pub const MOST_KINDS: usize = 8;

/// The magics of a dictionary's entries, up to `MOST_KINDS`: the record each points at starts
/// with its type, then its magic.
fn entry_kinds(r: &Reader, entry: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(dict) = r.pointer(entry + 4) else {
        return out;
    };
    let entries = r.u32(dict + 8).map_or(0, |n| n as usize);
    for i in 0..entries {
        let Some(node) = (16 * i).checked_add(dict + 0x1C) else {
            break;
        };
        if node >= r.len() {
            break;
        }
        let Some(at) = r.pointer(node + 12) else {
            continue;
        };
        let Some(magic) = at.checked_add(4).and_then(|m| r.slice(m, 4)) else {
            continue;
        };
        if !magic.iter().all(u8::is_ascii_alphanumeric) {
            continue;
        }
        let magic = String::from_utf8_lossy(magic).into_owned();
        if !out.contains(&magic) {
            out.push(magic);
            if out.len() == MOST_KINDS {
                break;
            }
        }
    }
    out
}

/// The meshes a bone moves: each mesh's index and how many of its vertices give the bone weight.
pub fn influences(model: &Model, bone: usize) -> Vec<(usize, usize)> {
    model
        .meshes
        .iter()
        .enumerate()
        .filter_map(|(i, mesh)| {
            let n = mesh
                .joints
                .iter()
                .zip(&mesh.weights)
                .filter(|(j, w)| {
                    j.iter()
                        .zip(w.iter())
                        .any(|(&j, &w)| usize::from(j) == bone && w > 0.0)
                })
                .count();
            (n > 0).then_some((i, n))
        })
        .collect()
}

/// What a track moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackTarget {
    Bone(String),
    Material(String),
    /// A mesh by its node's name, or `mesh N` by its index.
    Mesh(String),
    /// Anything else (cameras, lights), by the element's whole name.
    Other(String),
}

/// One number of an animation over time.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub target: TrackTarget,
    /// Such as `rotate X`, `diffuse R`, `map 0 translate X` or `visible`.
    pub channel: String,
    pub curve: TrackCurve,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrackCurve {
    Keys(Curve),
    Flags(Flags),
    /// One value per frame.
    Baked(Vec<f32>),
    /// The index into the names.
    Texture(Curve, Arc<[String]>),
}

const XYZW: [&str; 4] = ["X", "Y", "Z", "W"];
const RGBA: [&str; 4] = ["R", "G", "B", "A"];

/// `Prefix[i].rest` into its index and the rest.
fn indexed<'a>(path: &'a str, prefix: &str) -> Option<(usize, &'a str)> {
    let rest = path.strip_prefix(prefix)?.strip_prefix('[')?;
    let (index, rest) = rest.split_once(']')?;
    Some((index.parse().ok()?, rest.strip_prefix('.').unwrap_or(rest)))
}

/// A word with its first letter small: `Diffuse` to `diffuse`.
fn small(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What an element moves, and the channel name its parts start with.
fn target(kind: Kind, name: &str) -> (TrackTarget, String) {
    if kind == Kind::Skeletal {
        return (TrackTarget::Bone(name.to_string()), String::new());
    }
    if let Some((material, rest)) = crate::pose::material_path(name) {
        let channel = if let Some(colour) = rest.strip_prefix("MaterialColor.") {
            small(colour)
        } else if let Some((unit, what)) =
            indexed(rest, "TextureCoordinators").or_else(|| indexed(rest, "TextureMappers"))
        {
            format!("map {unit} {}", small(what))
        } else {
            rest.to_string()
        };
        return (TrackTarget::Material(material.to_string()), channel);
    }
    if kind == Kind::Visibility {
        if let Some((i, _)) = indexed(name, "Meshes") {
            return (TrackTarget::Mesh(format!("mesh {i}")), String::new());
        }
        if let Some((node, _)) = name
            .strip_prefix("MeshNodeVisibilities[\"")
            .and_then(|r| r.split_once("\"]"))
        {
            return (TrackTarget::Mesh(node.to_string()), String::new());
        }
    }
    (TrackTarget::Other(name.to_string()), String::new())
}

/// `base` and `part` with a space between, whichever are there.
fn join(base: &str, part: &str) -> String {
    match (base.is_empty(), part.is_empty()) {
        (true, true) => "value".into(),
        (true, false) => part.into(),
        (false, true) => base.into(),
        (false, false) => format!("{base} {part}"),
    }
}

/// Every channel of every element, constants included; parts an element leaves out are left out.
pub fn tracks(animation: &Animation) -> Vec<Track> {
    let mut out = Vec::new();
    for element in &animation.elements {
        let (target, base) = target(animation.kind, &element.name);
        let mut push = |channel: String, curve: TrackCurve| {
            out.push(Track {
                target: target.clone(),
                channel,
                curve,
            });
        };
        match &element.value {
            Value::Numbers(curves) => {
                let letters = if crate::pose::material_path(&element.name)
                    .is_some_and(|(_, rest)| rest.starts_with("MaterialColor."))
                {
                    RGBA
                } else {
                    XYZW
                };
                let single = curves.len() == 1;
                for (i, curve) in curves.iter().enumerate() {
                    if let Some(curve) = curve {
                        let part = if single { "" } else { letters[i] };
                        push(join(&base, part), TrackCurve::Keys(curve.clone()));
                    }
                }
            }
            Value::Transform(t) => {
                let turn = if t.half_axis { "half turn" } else { "rotate" };
                for (word, axes) in [
                    ("scale", &t.scale),
                    (turn, &t.rotation),
                    ("translate", &t.translation),
                ] {
                    for (axis, curve) in XYZW.iter().zip(axes) {
                        if let Some(curve) = curve {
                            push(
                                join(&base, &format!("{word} {axis}")),
                                TrackCurve::Keys(curve.clone()),
                            );
                        }
                    }
                }
            }
            Value::Baked(b) => {
                let parts: [(&str, Vec<&[f32]>); 3] = [
                    ("scale", b.scale.iter().map(|v| v.as_slice()).collect()),
                    ("rotate", b.rotation.iter().map(|v| v.as_slice()).collect()),
                    (
                        "translate",
                        b.translation.iter().map(|v| v.as_slice()).collect(),
                    ),
                ];
                for (word, frames) in parts {
                    let width = frames.first().map_or(0, |f| f.len());
                    for (i, axis) in XYZW.iter().take(width).enumerate() {
                        let values = frames.iter().map(|f| f[i]).collect();
                        push(
                            join(&base, &format!("{word} {axis}")),
                            TrackCurve::Baked(values),
                        );
                    }
                }
            }
            Value::Flags(flags) => {
                let word = if animation.kind == Kind::Visibility {
                    "visible"
                } else {
                    "flag"
                };
                let channel = if base.is_empty() {
                    word.to_string()
                } else {
                    base.clone()
                };
                push(channel, TrackCurve::Flags(flags.clone()));
            }
            Value::Texture { index, names } => {
                let channel = if base.is_empty() {
                    "texture".to_string()
                } else {
                    base.clone()
                };
                push(channel, TrackCurve::Texture(index.clone(), names.clone()));
            }
        }
    }
    out
}

/// The track's value at `points` frames spread evenly over `0..=frames`; flags are 1 or 0, a
/// texture its index.
pub fn sample(track: &Track, frames: f32, points: usize) -> Vec<f32> {
    let frames = if frames.is_finite() { frames } else { 0.0 };
    (0..points)
        .map(|i| {
            let frame = if points > 1 {
                frames * i as f32 / (points - 1) as f32
            } else {
                0.0
            };
            match &track.curve {
                TrackCurve::Keys(curve) | TrackCurve::Texture(curve, _) => curve.at(frame),
                TrackCurve::Flags(flags) => f32::from(u8::from(flags.at(frame))),
                TrackCurve::Baked(values) => crate::anim::sample_one(values, frame),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::animations;
    use crate::scene::Mesh;
    use crate::testing::{cgfx_animated, cgfx_model};

    #[test]
    fn sections_of_a_cgfx() {
        let bytes = cgfx_model();
        let s = sections(&bytes);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "CGFX header",
                "DATA",
                "Models",
                "Textures",
                "Lookup tables",
                "IMAG"
            ]
        );
        assert_eq!(s[0].offset, 0);
        assert_eq!(s[0].size, Some(0x14));
        assert_eq!(s[1].offset, 0x14);
        let imag = &s[5];
        assert_eq!(s[1].size, Some(imag.offset - 0x14));
        assert_eq!(imag.size, Some(8));
        assert_eq!(imag.offset + 8, bytes.len());
        assert_eq!(s[2].count, Some(2));
        assert_eq!(s[2].size, Some(0x1C + 32));
        assert_eq!(&bytes[s[2].offset..s[2].offset + 4], b"DICT");
        assert_eq!(s[3].count, Some(1));
        assert_eq!(s[4].count, Some(1));
        // what each dictionary's entries are
        assert_eq!(s[2].kinds, ["CMDL"]);
        assert_eq!(s[3].kinds, ["TXOB"]);
        assert_eq!(s[4].kinds, ["LUTS"]);
        assert!(s[0].kinds.is_empty() && s[5].kinds.is_empty());
        assert!(s.iter().all(|s| s.offset < bytes.len()));
    }

    #[test]
    fn a_dictionary_of_many_kinds_names_a_few() {
        use std::time::{Duration, Instant};
        let mut bytes = cgfx_model();
        // a dictionary that says it holds a great many entries, each pointing at a record of its
        // own magic
        let n: usize = 200_000;
        let start = bytes.len();
        bytes.resize(start + 0x1C + 16 * n + 16 * n, 0);
        let records = start + 0x1C + 16 * n;
        bytes[start..start + 4].copy_from_slice(b"DICT");
        bytes[start + 4..start + 8].copy_from_slice(&((0x1C + 16 * n) as u32).to_le_bytes());
        bytes[start + 8..start + 12].copy_from_slice(&(n as u32).to_le_bytes());
        for i in 0..n {
            let node = start + 0x1C + 16 * i;
            let record = records + 16 * i;
            bytes[node + 12..node + 16]
                .copy_from_slice(&((record - (node + 12)) as i32).to_le_bytes());
            let magic = format!("{:04}", i % 10_000);
            bytes[record + 4..record + 8].copy_from_slice(magic.as_bytes());
        }
        // the DATA block's Models entry points at it
        let entry = 0x14 + 8;
        bytes[entry..entry + 4].copy_from_slice(&(n as u32).to_le_bytes());
        bytes[entry + 4..entry + 8].copy_from_slice(&((start - (entry + 4)) as i32).to_le_bytes());
        let begun = Instant::now();
        let s = sections(&bytes);
        assert!(begun.elapsed() < Duration::from_secs(2));
        let dict = s.iter().find(|s| s.name == "Models").unwrap();
        assert_eq!(dict.kinds.len(), MOST_KINDS);
        assert_eq!(dict.kinds[0], "0000");
    }

    #[test]
    fn sections_of_other_bytes_is_the_whole_file() {
        let bytes = b"not a model at all".to_vec();
        assert_eq!(
            sections(&bytes),
            [Section {
                name: "file".into(),
                offset: 0,
                size: Some(bytes.len()),
                count: None,
                kinds: Vec::new(),
            }]
        );
        assert_eq!(sections(&[]).len(), 1);
    }

    #[test]
    fn every_prefix_of_a_cgfx_has_sections() {
        let bytes = cgfx_animated();
        for n in 0..=bytes.len() {
            let s = sections(&bytes[..n]);
            assert!(!s.is_empty());
            for section in &s {
                assert!(
                    section.offset <= n,
                    "{} starts inside {n} bytes",
                    section.name
                );
                if let Some(size) = section.size {
                    assert!(
                        section.offset + size <= n,
                        "{} ends inside {n} bytes",
                        section.name
                    );
                }
            }
        }
    }

    #[test]
    fn a_dictionary_has_the_size_it_says() {
        let mut bytes = cgfx_model();
        let models = sections(&bytes)[2].offset;
        bytes[models + 4..models + 8].copy_from_slice(&0x40u32.to_le_bytes());
        assert_eq!(sections(&bytes)[2].size, Some(0x40));
        // a size that runs past the end is not one
        bytes[models + 4..models + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(sections(&bytes)[2].size, None);
    }

    #[test]
    fn tracks_name_single_numbers_other_targets_and_plain_flags() {
        let constant = |v: f32| {
            Some(Curve {
                segments: vec![crate::anim::Segment {
                    keys: vec![crate::anim::Key {
                        value: v,
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Curve::default()
            })
        };
        let element = |name: &str, value| crate::anim::Element {
            name: name.into(),
            value,
        };
        let light = Animation {
            name: "l".into(),
            kind: Kind::Light,
            frames: 1.0,
            looping: false,
            elements: vec![
                element(
                    "LightNodes[\"sun\"].Intensity",
                    Value::Numbers(vec![constant(2.0)]),
                ),
                element(
                    "LightNodes[\"sun\"].IsEnabled",
                    Value::Flags(Flags::default()),
                ),
                element(
                    "Materials[\"m\"].Shininess",
                    Value::Numbers(vec![constant(1.0)]),
                ),
            ],
        };
        let other = TrackTarget::Other("LightNodes[\"sun\"].Intensity".into());
        assert_eq!(
            channels(&light),
            [
                (other, "value".to_string()),
                (
                    TrackTarget::Other("LightNodes[\"sun\"].IsEnabled".into()),
                    "flag".to_string()
                ),
                (TrackTarget::Material("m".into()), "Shininess".to_string()),
            ]
        );
        assert_eq!(sample(&tracks(&light)[0], 1.0, 2), [2.0, 2.0]);
    }

    #[test]
    fn influences_count_weighted_vertices() {
        let mesh = |joints: Vec<[u16; 4]>, weights: Vec<[f32; 4]>| Mesh {
            positions: vec![[0.0; 3]; joints.len()],
            joints,
            weights,
            ..Mesh::default()
        };
        let model = Model {
            meshes: vec![
                mesh(
                    vec![[0, 1, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0]],
                    vec![
                        [0.5, 0.5, 0.0, 0.0],
                        [1.0, 0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0, 0.0],
                    ],
                ),
                // no skin
                Mesh {
                    positions: vec![[0.0; 3]; 2],
                    ..Mesh::default()
                },
                mesh(vec![[1, 0, 0, 0]], vec![[1.0, 0.0, 0.0, 0.0]]),
            ],
            ..Model::default()
        };
        // the third vertex names bone 1 with no weight
        assert_eq!(influences(&model, 1), [(0, 2), (2, 1)]);
        assert_eq!(influences(&model, 0), [(0, 2)]);
        assert!(influences(&model, 9).is_empty());
    }

    fn channels(animation: &Animation) -> Vec<(TrackTarget, String)> {
        tracks(animation)
            .into_iter()
            .map(|t| (t.target, t.channel))
            .collect()
    }

    #[test]
    fn tracks_flatten_transform_numbers_flags_baked_texture() {
        let all = animations(&cgfx_animated()).unwrap();
        let find = |n: &str| all.iter().find(|a| a.name == n).unwrap();
        let bone = |n: &str, c: &str| (TrackTarget::Bone(n.into()), c.to_string());
        assert_eq!(
            channels(find("wave")),
            [
                bone("arm", "scale X"),
                bone("arm", "rotate Z"),
                bone("arm", "translate Y"),
                bone("root", "rotate X"),
                bone("root", "rotate Y"),
                bone("root", "rotate Z"),
                bone("root", "rotate W"),
                bone("root", "translate X"),
                bone("root", "translate Y"),
                bone("root", "translate Z"),
            ]
        );
        let wave = tracks(find("wave"));
        assert!(
            matches!(&wave[0].curve, TrackCurve::Keys(c) if c.at(5.0) == 3.0),
            "a constant"
        );
        assert!(matches!(&wave[3].curve, TrackCurve::Baked(v) if v.len() == 2));
        assert!(matches!(&wave[8].curve, TrackCurve::Baked(v) if v == &[5.0]));

        let material = |c: &str| (TrackTarget::Material("skin_material".into()), c.to_string());
        let shine = find("shine");
        let mut got = channels(shine);
        got.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            got,
            [
                material("diffuse A"),
                material("map 0 texture"),
                material("map 0 translate X"),
                material("map 1 texture"),
            ]
        );
        let held = tracks(shine)
            .into_iter()
            .find(|t| t.channel == "map 1 texture")
            .unwrap();
        assert!(matches!(held.curve, TrackCurve::Texture(_, names) if names[..] == ["held"]));

        let blink = tracks(find("blink"));
        let got: Vec<_> = blink
            .iter()
            .map(|t| (t.target.clone(), t.channel.as_str()))
            .collect();
        assert!(got.contains(&(TrackTarget::Mesh("mesh 0".into()), "visible")));
        assert!(got.contains(&(TrackTarget::Mesh("arm".into()), "visible")));
        assert!(
            blink
                .iter()
                .all(|t| matches!(t.curve, TrackCurve::Flags(_)))
        );
    }

    #[test]
    fn sample_matches_curve_at() {
        let all = animations(&cgfx_animated()).unwrap();
        let wave = all.iter().find(|a| a.name == "wave").unwrap();
        let turn = tracks(wave)
            .into_iter()
            .find(|t| t.channel == "rotate Z")
            .unwrap();
        let TrackCurve::Keys(curve) = &turn.curve else {
            panic!("a curve");
        };
        let points = sample(&turn, 10.0, 6);
        assert_eq!(points.len(), 6);
        for (i, v) in points.iter().enumerate() {
            assert_eq!(*v, curve.at(2.0 * i as f32));
        }
        assert_eq!(sample(&turn, 10.0, 1), [curve.at(0.0)]);
        assert!(sample(&turn, 10.0, 0).is_empty());

        let baked = Track {
            target: TrackTarget::Bone("b".into()),
            channel: "translate X".into(),
            curve: TrackCurve::Baked(vec![0.0, 2.0, 4.0]),
        };
        assert_eq!(sample(&baked, 2.0, 5), [0.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(sample(&baked, f32::NAN, 2), [0.0, 0.0]);

        let blink = all.iter().find(|a| a.name == "blink").unwrap();
        let named = tracks(blink)
            .into_iter()
            .find(|t| t.target == TrackTarget::Mesh("arm".into()))
            .unwrap();
        let TrackCurve::Flags(flags) = &named.curve else {
            panic!("flags");
        };
        let expect: Vec<f32> = (0..5)
            .map(|f| if flags.at(f as f32) { 1.0 } else { 0.0 })
            .collect();
        assert_eq!(sample(&named, 4.0, 5), expect);
    }
}
