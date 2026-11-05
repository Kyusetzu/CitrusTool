//! A CGFX file's lights and cameras (dictionaries 6 and 5 of the DATA block). Which of them a game
//! uses for what is in its code, so the viewer lets a person choose.

use crate::ModelError;
use crate::bin::Reader;
use crate::cgfx::{bad, data_block};
use crate::render::{Camera, Hemisphere, Settings};

const LIGHTS_DICT: usize = 6;
const CAMERAS_DICT: usize = 5;
const FRAGMENT_LIGHT: u32 = 0x4000_00A2;
const HEMISPHERE_LIGHT: u32 = 0x4000_0122;
const AMBIENT_LIGHT: u32 = 0x4000_0422;
/// A view by a target with an up vector, or with a twist; the third kind has a rotation instead.
const VIEW_LOOK_AT: u32 = 1;
const VIEW_AIM: u32 = 0;
const PERSPECTIVE: u32 = 0;

/// One light as far as the viewer's model of light goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Light {
    Fragment {
        /// The way the light shines.
        direction: [f32; 3],
        diffuse: [f32; 3],
        specular: [f32; 3],
    },
    Hemisphere(Hemisphere),
    Ambient([f32; 3]),
}

/// A file's lights that are switched on, by name.
pub fn lights(bytes: &[u8]) -> Result<Vec<(String, Light)>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let dict = r
        .dict(data + 8 + LIGHTS_DICT * 8)
        .ok_or_else(|| bad("the lights' dictionary cannot be read"))?;
    let mut out = Vec::new();
    for (name, at) in dict {
        let broken = || bad(format!("the light {name} cannot be read"));
        let enabled = r.u8(at + 0xB4).ok_or_else(broken)? != 0;
        if !enabled {
            continue;
        }
        if let Some(light) = light(&r, at).ok_or_else(broken)? {
            out.push((name, light));
        }
    }
    Ok(out)
}

fn rgb(r: &Reader, at: usize) -> Option<[f32; 3]> {
    let v = r.vec3(at)?;
    v.iter().all(|c| c.is_finite()).then_some(v)
}

fn light(r: &Reader, at: usize) -> Option<Option<Light>> {
    Some(Some(match r.u32(at)? {
        FRAGMENT_LIGHT => Light::Fragment {
            direction: rgb(r, at + 0x10C)?,
            diffuse: rgb(r, at + 0xD0)?,
            specular: rgb(r, at + 0xE0)?,
        },
        HEMISPHERE_LIGHT => Light::Hemisphere(Hemisphere {
            ground: rgb(r, at + 0xB8)?,
            sky: rgb(r, at + 0xC8)?,
            direction: rgb(r, at + 0xD8)?,
        }),
        AMBIENT_LIGHT => Light::Ambient(rgb(r, at + 0xB8)?),
        _ => return Some(None),
    }))
}

/// A file's cameras that look at something, by name, with their field of view across the height.
pub fn cameras(bytes: &[u8]) -> Result<Vec<(String, Camera, f32)>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let dict = r
        .dict(data + 8 + CAMERAS_DICT * 8)
        .ok_or_else(|| bad("the cameras' dictionary cannot be read"))?;
    let mut out = Vec::new();
    for (name, at) in dict {
        let found =
            camera(&r, at).ok_or_else(|| bad(format!("the camera {name} cannot be read")))?;
        if let Some((camera, fov)) = found {
            out.push((name, camera, fov));
        }
    }
    Ok(out)
}

fn camera(r: &Reader, at: usize) -> Option<Option<(Camera, f32)>> {
    let eye = rgb(r, at + 0x48)?;
    let kind = r.u32(at + 0xB4)?;
    // a flat projection has no field of view to read
    if (kind != VIEW_LOOK_AT && kind != VIEW_AIM) || r.u32(at + 0xB8)? != PERSPECTIVE {
        return Some(None);
    }
    let target = rgb(r, r.pointer(at + 0xBC)? + 8)?;
    let fov = r.f32(r.pointer(at + 0xC0)? + 0x10)?;
    if !fov.is_finite() {
        return None;
    }
    Some(Camera::looking(eye, target).map(|c| (c, fov)))
}

/// What a set of lights makes of the viewer's light.
pub fn apply(lights: &[Light], settings: &mut Settings) {
    settings.hemisphere = None;
    let mut ambient: Option<[f32; 3]> = None;
    let mut sun = false;
    for light in lights {
        match *light {
            Light::Fragment {
                direction,
                diffuse,
                specular,
            } if !sun => {
                sun = true;
                let [x, y, z] = direction;
                let length = (x * x + y * y + z * z).sqrt();
                if length > 1e-6 {
                    // where the light comes from: against the way it shines
                    settings.light_pitch = (-y / length).clamp(-1.0, 1.0).asin();
                    settings.light_yaw = (-x).atan2(-z);
                    settings.headlight = false;
                }
                let strength = diffuse.iter().copied().fold(0.0, f32::max).max(1e-3);
                settings.light_color = diffuse.map(|c| c / strength);
                settings.light_strength = strength;
                settings.highlight = (specular[0] + specular[1] + specular[2]) / 3.0;
            }
            Light::Hemisphere(h) if settings.hemisphere.is_none() => {
                settings.hemisphere = Some(h);
            }
            Light::Ambient(c) if ambient.is_none() => ambient = Some(c),
            _ => {}
        }
    }
    if let Some(c) = ambient {
        settings.ambient = (c[0] + c[1] + c[2]) / 3.0;
    } else if settings.hemisphere.is_some() {
        // a hemisphere light's colours say how strong it is
        settings.ambient = 1.0;
    }
    if settings.hemisphere.is_some() && ambient.is_some() {
        settings.ambient = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn a_files_lights_come_back_without_those_switched_off() {
        let list = lights(&testing::cgfx_lit()).unwrap();
        let names: Vec<&str> = list.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["sun", "dome", "fill"]);
        assert_eq!(
            list[0].1,
            Light::Fragment {
                direction: [0.0, -1.0, 0.0],
                diffuse: [0.5, 0.25, 0.25],
                specular: [0.3, 0.3, 0.3],
            }
        );
        let Light::Hemisphere(h) = list[1].1 else {
            panic!("a hemisphere");
        };
        assert_eq!(h.ground, [0.1, 0.1, 0.1]);
        assert_eq!(h.sky, [0.9, 0.9, 0.9]);
        assert_eq!(h.direction, [0.0, 1.0, 0.0]);
        assert_eq!(list[2].1, Light::Ambient([0.2, 0.2, 0.2]));
    }

    #[test]
    fn the_light_comes_from_against_its_direction() {
        let mut s = Settings {
            headlight: true,
            ..Settings::default()
        };
        apply(
            &[Light::Fragment {
                direction: [0.0, -1.0, 0.0],
                diffuse: [0.5, 0.25, 0.25],
                specular: [0.3, 0.3, 0.3],
            }],
            &mut s,
        );
        assert!(!s.headlight);
        assert!(
            (s.light_pitch - std::f32::consts::FRAC_PI_2).abs() < 1e-4,
            "from straight above"
        );
        assert_eq!(s.light_color, [1.0, 0.5, 0.5]);
        assert_eq!(s.light_strength, 0.5);
        assert!((s.highlight - 0.3).abs() < 1e-5);
    }

    #[test]
    fn ambient_and_hemisphere_set_the_rest() {
        let mut s = Settings::default();
        apply(&[Light::Ambient([0.2, 0.2, 0.2])], &mut s);
        assert!((s.ambient - 0.2).abs() < 1e-5);
        let dome = Hemisphere {
            ground: [0.0; 3],
            sky: [1.0; 3],
            direction: [0.0, 1.0, 0.0],
        };
        apply(&[Light::Ambient([0.2; 3]), Light::Hemisphere(dome)], &mut s);
        assert_eq!(s.hemisphere, Some(dome));
        assert_eq!(s.ambient, 1.0, "its colours say how strong");
        apply(&[], &mut s);
        assert_eq!(s.hemisphere, None, "going back to the viewer's");
    }

    #[test]
    fn a_files_cameras_come_back_looking_at_their_target() {
        let list = cameras(&testing::cgfx_lit()).unwrap();
        assert_eq!(
            list.len(),
            1,
            "the one by rotation and the flat one stay out"
        );
        let (name, camera, fov) = &list[0];
        assert_eq!(name, "shot");
        assert_eq!(camera.target, [0.0, 1.0, 0.0]);
        let eye = camera.eye();
        assert!(
            (eye[2] - 5.0).abs() < 1e-3 && (eye[1] - 1.0).abs() < 1e-3,
            "{eye:?}"
        );
        assert!((fov - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_camera_on_its_target_is_no_camera() {
        assert!(Camera::looking([1.0; 3], [1.0; 3]).is_none());
    }

    #[test]
    fn broken_files_give_errors_not_panics() {
        let good = testing::cgfx_lit();
        for at in 0..good.len() {
            for flip in [0xFF, 0x80, 0x01] {
                let mut bytes = good.clone();
                bytes[at] ^= flip;
                let _ = lights(&bytes);
                let _ = cameras(&bytes);
            }
        }
    }
}
