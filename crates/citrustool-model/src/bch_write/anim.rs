//! Keys of a BCH's skeletal and material animations, written in place through
//! [`citrustool_h3d::AnimPatch`] (survey §13.9): curves are named as the Animation curves tab and
//! [`crate::inspect::tracks`] name them, the target (bone or material) and the channel
//! (`rotate Z`, `diffuse R`, …).

use citrustool_h3d::{self as h3d, AnimPatch, Bch, Channel, H3dValue, KeyEdit, Slot};

use super::{h3d_err, refuse};
use crate::ModelError;
use crate::anim::{CurveOrigin, Kind};
use crate::inspect::{self, TrackCurve, TrackTarget};

/// One curve of a BCH that can be written: where it plays and where it is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveLine {
    pub animation: String,
    pub kind: Kind,
    /// The bone or material.
    pub target: String,
    /// Such as `rotate Z` or `diffuse R`.
    pub channel: String,
    pub origin: CurveOrigin,
    pub keys: usize,
    /// The key format of each segment (8: a constant segment).
    pub formats: Vec<u8>,
}

/// One key to change: the curve, the key's place among its keys, and the new value and frame
/// (at least one), in the file's units (radians for rotations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyChange {
    pub origin: CurveOrigin,
    pub key: usize,
    pub value: Option<f32>,
    pub frame: Option<f32>,
}

/// The changed file, with a line per key on what it stored.
#[derive(Debug, Clone, PartialEq)]
pub struct KeysEdited {
    pub bytes: Vec<u8>,
    pub notes: Vec<String>,
    /// Each key as it read before and reads now: (frame, value).
    pub keys: Vec<((f32, f32), (f32, f32))>,
}

fn target_name(t: &TrackTarget) -> &str {
    match t {
        TrackTarget::Bone(n)
        | TrackTarget::Material(n)
        | TrackTarget::Mesh(n)
        | TrackTarget::Other(n) => n,
    }
}

/// Every curve of the file's played skeletal and material animations that is stored as keys.
pub fn curves(bytes: &[u8]) -> Result<Vec<CurveLine>, ModelError> {
    let bch = Bch::parse(bytes).map_err(h3d_err)?;
    let mut read = std::collections::HashMap::new();
    for slot in [8u8, 9] {
        if let Ok(list) = h3d::animations(&bch, Slot::Raw(slot)) {
            read.insert(slot, list);
        }
    }
    let formats = |o: &CurveOrigin| -> Vec<u8> {
        let curve = read
            .get(&o.slot)
            .and_then(|l| l.get(o.animation))
            .and_then(|(_, a)| a.as_ref().ok())
            .and_then(|a| a.elements.get(o.element))
            .and_then(|e| match &e.value {
                H3dValue::Transform(c) => c.get(o.channel),
                H3dValue::Channels(c) => c.get(o.channel),
                H3dValue::Baked(_) | H3dValue::Shown(_) => None,
            });
        match curve {
            Some(Channel::Curve(c)) => c.segments.iter().map(|s| s.format).collect(),
            _ => Vec::new(),
        }
    };
    let mut out = Vec::new();
    for a in crate::bch::animations(bytes)? {
        for t in inspect::tracks(&a) {
            let TrackCurve::Keys(c) = &t.curve else {
                continue;
            };
            let Some(origin) = c.origin else { continue };
            out.push(CurveLine {
                animation: a.name.clone(),
                kind: a.kind,
                target: target_name(&t.target).to_string(),
                channel: t.channel.clone(),
                origin,
                keys: c.segments.iter().map(|s| s.keys.len()).sum(),
                formats: formats(&origin),
            });
        }
    }
    Ok(out)
}

/// The curve of `animation` (of `kind`, where the name is in both slots) that moves `target`
/// by `channel`, by the names [`curves`] lists.
pub fn find(
    bytes: &[u8],
    animation: &str,
    kind: Option<Kind>,
    target: &str,
    channel: &str,
) -> Result<CurveLine, ModelError> {
    let all = curves(bytes)?;
    let named: Vec<&CurveLine> = all
        .iter()
        .filter(|c| c.animation == animation && kind.is_none_or(|k| c.kind == k))
        .collect();
    if named.is_empty() {
        return Err(refuse(format!(
            "no animation {animation} with curves that can be written"
        )));
    }
    let kinds: std::collections::BTreeSet<&str> = named.iter().map(|c| c.kind.word()).collect();
    if kinds.len() > 1 {
        return Err(refuse(format!(
            "{animation} is a skeleton and a material animation: give --kind"
        )));
    }
    let found: Vec<&&CurveLine> = named
        .iter()
        .filter(|c| c.target == target && c.channel == channel)
        .collect();
    match found.as_slice() {
        [one] => Ok((**one).clone()),
        [] => {
            let mut choices: Vec<String> = named
                .iter()
                .filter(|c| c.target == target)
                .map(|c| c.channel.clone())
                .collect();
            choices.dedup();
            if choices.is_empty() {
                let mut targets: Vec<&str> = named.iter().map(|c| c.target.as_str()).collect();
                targets.dedup();
                return Err(refuse(format!(
                    "{animation} moves no {target} by keys; it moves {}",
                    targets.join(", ")
                )));
            }
            Err(refuse(format!(
                "{animation} has no {channel} curve for {target}; it has {}",
                choices.join(", ")
            )))
        }
        _ => Err(refuse(format!(
            "{animation} has {} {channel} curves for {target}",
            found.len()
        ))),
    }
}

/// The file with `changes` written in place, in order. Each must name a stored curve; a value
/// outside its curve's quantised range re-quantises that curve (owner ruling).
pub fn set_keys(bytes: &[u8], changes: &[KeyChange]) -> Result<KeysEdited, ModelError> {
    let mut patch = AnimPatch::new(bytes).map_err(h3d_err)?;
    let mut notes = Vec::new();
    let mut keys = Vec::new();
    for c in changes {
        let o = c.origin;
        let n = patch
            .set(&KeyEdit {
                slot: o.slot,
                animation: o.animation,
                element: o.element,
                channel: o.channel,
                key: c.key,
                value: c.value,
                frame: c.frame,
            })
            .map_err(h3d_err)?;
        keys.push((n.before, n.after));
        let mut line = format!(
            "key {}: frame {} value {} → frame {} value {}",
            c.key, n.before.0, n.before.1, n.after.0, n.after.1
        );
        if n.requantised {
            line.push_str(&format!(
                "; the curve was re-quantised, its other keys moved by up to {}",
                n.moved
            ));
        }
        if n.shared > 0 {
            line.push_str(&format!(
                "; {} other {} the same curve and {} too",
                n.shared,
                if n.shared == 1 {
                    "channel plays"
                } else {
                    "channels play"
                },
                if n.shared == 1 { "changes" } else { "change" }
            ));
        }
        notes.push(line);
    }
    let done = patch.finish().map_err(h3d_err)?;
    Ok(KeysEdited {
        bytes: done.bytes,
        notes,
        keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_h3d::testing::{self, CurveSpec, WordSpec, animated_scene, scene};

    #[test]
    fn origins_line_up_with_the_tracks() {
        for compat in [0x22, 0x08, 0x07] {
            let b = scene(compat, 15, &[("tex", 8, 8, 0, 1)], &animated_scene());
            let lines = curves(&b).unwrap();
            let got: Vec<(&str, &str, &str, CurveOrigin)> = lines
                .iter()
                .map(|c| {
                    (
                        c.animation.as_str(),
                        c.target.as_str(),
                        c.channel.as_str(),
                        c.origin,
                    )
                })
                .collect();
            let o = |slot, element, channel| CurveOrigin {
                slot,
                animation: 0,
                element,
                channel,
            };
            assert_eq!(
                got,
                [
                    ("wave", "arm", "rotate Z", o(8, 0, 5)),
                    ("glow", "skin", "constant0 R", o(9, 0, 0)),
                    ("glow", "skin", "map 0 rotate", o(9, 2, 0)),
                ],
                "{compat:#x}"
            );
            assert_eq!(lines[0].keys, 2);
            assert_eq!(lines[0].formats, [0]);
        }
    }

    #[test]
    fn a_key_found_by_name_changes_what_plays() {
        let b = testing::bch_animated();
        let c = find(&b, "wave", None, "arm", "rotate Z").unwrap();
        let out = set_keys(
            &b,
            &[KeyChange {
                origin: c.origin,
                key: 1,
                value: Some(1.0),
                frame: None,
            }],
        )
        .unwrap();
        assert_eq!(
            out.keys,
            [((20.0, std::f32::consts::FRAC_PI_2), (20.0, 1.0))]
        );
        let played = crate::bch::animations(&out.bytes).unwrap();
        let track = inspect::tracks(&played[0])
            .into_iter()
            .find(|t| t.channel == "rotate Z")
            .unwrap();
        let TrackCurve::Keys(curve) = track.curve else {
            panic!("keys")
        };
        assert_eq!(curve.segments[0].keys[1].value, 1.0);
        // the names say what is there
        let why = |r: Result<CurveLine, ModelError>| r.unwrap_err().to_string();
        assert!(why(find(&b, "wave", None, "arm", "rotate X")).contains("it has rotate Z"));
        assert!(why(find(&b, "wave", None, "leg", "rotate Z")).contains("it moves arm"));
        assert!(why(find(&b, "none", None, "arm", "rotate Z")).contains("no animation none"));
        assert!(
            why(find(&b, "wave", Some(Kind::Material), "arm", "rotate Z"))
                .contains("no animation wave")
        );
    }

    #[test]
    fn a_requantised_curve_says_so() {
        let mut s = animated_scene();
        s.animations[0].elements[0].words[5] = WordSpec::Curve(CurveSpec {
            format: 7,
            scale: 0.5,
            offset: 1.0,
            keys: vec![[0, 0, 0, 0], [20, 2, 0, 0]],
            ..CurveSpec::floats(0.0, 20.0, 1, &[])
        });
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        let c = find(&b, "wave", Some(Kind::Skeletal), "arm", "rotate Z").unwrap();
        assert_eq!(c.formats, [7]);
        let out = set_keys(
            &b,
            &[KeyChange {
                origin: c.origin,
                key: 0,
                value: Some(-1.0),
                frame: None,
            }],
        )
        .unwrap();
        assert!(out.notes[0].contains("re-quantised"), "{:?}", out.notes);
    }
}
