//! glTF 2.0: one JSON (with a `.bin` beside it, or both in one `.glb` with the PNGs inside). V runs
//! downwards in glTF, so UVs are turned here. Maps without a slot in glTF's material keep their
//! textures, named by role in the material's `extras`.

use std::fmt::Write;

use super::{FRAMES_PER_SECOND, Output, Prepared, Slot, Up, decompose};
use crate::ModelError;
use crate::scene::{MapRole, Wrap};

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A growing binary buffer with its views and accessors.
#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

impl Buffer {
    fn view(&mut self, data: &[u8], target: Option<u32>) -> usize {
        while self.bytes.len() % 4 != 0 {
            self.bytes.push(0);
        }
        let offset = self.bytes.len();
        self.bytes.extend_from_slice(data);
        let target = target.map_or(String::new(), |t| format!(",\"target\":{t}"));
        self.views.push(format!(
            "{{\"buffer\":0,\"byteOffset\":{offset},\"byteLength\":{}{target}}}",
            data.len()
        ));
        self.views.len() - 1
    }

    fn accessor(
        &mut self,
        data: &[u8],
        target: Option<u32>,
        component: u32,
        kind: &str,
        count: usize,
        extra: &str,
    ) -> usize {
        let view = self.view(data, target);
        self.accessors.push(format!(
            "{{\"bufferView\":{view},\"componentType\":{component},\"count\":{count},\"type\":\"{kind}\"{extra}}}"
        ));
        self.accessors.len() - 1
    }
}

fn floats<const N: usize>(values: &[[f32; N]]) -> Vec<u8> {
    values
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn wrap_code(w: Wrap) -> u32 {
    match w {
        Wrap::Repeat => 10497,
        Wrap::Mirror => 33648,
        Wrap::ClampToEdge | Wrap::ClampToBorder => 33071,
    }
}

/// Whether a track says anything: a part that never leaves the node's own value stays out.
fn moves<const N: usize>(track: &[[f32; N]], rest: [f32; N]) -> bool {
    track
        .iter()
        .any(|v| v.iter().zip(&rest).any(|(a, b)| (a - b).abs() > 1e-5))
}

/// The clips: all frames of a clip share their times.
fn animations(p: &Prepared, b: &mut Buffer) -> Vec<String> {
    p.clips
        .iter()
        .map(|clip| {
            let count = clip.frames.len();
            let times: Vec<[f32; 1]> = (0..count).map(|f| [f as f32 / FRAMES_PER_SECOND]).collect();
            let last = times.last().map_or(0.0, |t| t[0]);
            let input = b.accessor(
                &floats(&times),
                None,
                5126,
                "SCALAR",
                count,
                &format!(",\"min\":[0],\"max\":[{last}]"),
            );
            let (mut samplers, mut channels) = (Vec::new(), Vec::new());
            let mut channel =
                |b: &mut Buffer, node: usize, path: &str, kind: &str, data: Vec<u8>| {
                    let output = b.accessor(&data, None, 5126, kind, count, "");
                    channels.push(format!(
                        "{{\"sampler\":{},\"target\":{{\"node\":{node},\"path\":\"{path}\"}}}}",
                        samplers.len()
                    ));
                    samplers.push(format!(
                        "{{\"input\":{input},\"interpolation\":\"LINEAR\",\"output\":{output}}}"
                    ));
                };
            for (i, bone) in p.bones.iter().enumerate() {
                let (rest_t, rest_q, rest_s) = decompose(&bone.local);
                let (mut ts, mut qs, mut ss) = (Vec::new(), Vec::new(), Vec::new());
                let mut previous = rest_q;
                for frame in &clip.frames {
                    let (t, mut q, s) = decompose(&frame[i]);
                    // stay on the near side, or the blend between two frames goes the long way
                    if q.iter().zip(&previous).map(|(a, b)| a * b).sum::<f32>() < 0.0 {
                        q = q.map(|v| -v);
                    }
                    previous = q;
                    ts.push(t);
                    qs.push(q);
                    ss.push(s);
                }
                if moves(&ts, rest_t) {
                    channel(b, i, "translation", "VEC3", floats(&ts));
                }
                if moves(&qs, rest_q) {
                    channel(b, i, "rotation", "VEC4", floats(&qs));
                }
                if moves(&ss, rest_s) {
                    channel(b, i, "scale", "VEC3", floats(&ss));
                }
            }
            format!(
                "{{\"name\":{},\"samplers\":[{}],\"channels\":[{}]}}",
                json_string(&clip.name),
                samplers.join(","),
                channels.join(",")
            )
        })
        .collect()
}

/// The JSON and its binary chunk. `embed` puts PNGs in the buffer; else images point at files.
fn build(
    p: &Prepared,
    pngs: &[Output],
    embed: bool,
    bin_uri: Option<&str>,
) -> Result<(String, Vec<u8>), ModelError> {
    let mut b = Buffer::default();
    // images, samplers and textures
    let mut images: Vec<String> = Vec::new();
    let mut image_of: Vec<&str> = Vec::new();
    for png in pngs {
        image_of.push(&png.path);
        let stem = png.path.rsplit('/').next().unwrap_or(&png.path);
        let stem = stem.strip_suffix(".png").unwrap_or(stem);
        if embed {
            let view = b.view(&png.bytes, None);
            images.push(format!(
                "{{\"name\":{},\"bufferView\":{view},\"mimeType\":\"image/png\"}}",
                json_string(stem)
            ));
        } else {
            images.push(format!(
                "{{\"name\":{},\"uri\":{}}}",
                json_string(stem),
                json_string(&png.path)
            ));
        }
    }
    let mut samplers: Vec<String> = Vec::new();
    let mut textures: Vec<String> = Vec::new();
    let mut texture_index = |slot: &Slot| -> Option<usize> {
        let image = image_of
            .iter()
            .position(|i| Some(*i) == slot.file.as_deref())?;
        let filter = if slot.linear { 9729 } else { 9728 };
        let sampler = format!(
            "{{\"magFilter\":{filter},\"minFilter\":{},\"wrapS\":{},\"wrapT\":{}}}",
            if slot.linear { 9987 } else { 9984 },
            wrap_code(slot.wrap_u),
            wrap_code(slot.wrap_v)
        );
        let s = samplers
            .iter()
            .position(|x| *x == sampler)
            .unwrap_or_else(|| {
                samplers.push(sampler);
                samplers.len() - 1
            });
        let texture = format!("{{\"sampler\":{s},\"source\":{image}}}");
        Some(
            textures
                .iter()
                .position(|x| *x == texture)
                .unwrap_or_else(|| {
                    textures.push(texture);
                    textures.len() - 1
                }),
        )
    };
    // materials
    let mut materials: Vec<String> = Vec::new();
    for m in &p.materials {
        let mut pbr = format!(
            "\"baseColorFactor\":[{:.5},{:.5},{:.5},{:.5}],\"metallicFactor\":0,\"roughnessFactor\":0.8",
            m.diffuse[0].clamp(0.0, 1.0),
            m.diffuse[1].clamp(0.0, 1.0),
            m.diffuse[2].clamp(0.0, 1.0),
            if m.blend {
                m.diffuse[3].clamp(0.0, 1.0)
            } else {
                1.0
            }
        );
        let mut extra = String::new();
        let mut extras: Vec<String> = Vec::new();
        let (mut base, mut normal, mut emission) = (false, false, false);
        for slot in &m.slots {
            let Some(index) = texture_index(slot) else {
                continue;
            };
            let channel = slot.channel.unwrap_or(0);
            let info = format!("{{\"index\":{index},\"texCoord\":{channel}}}");
            match slot.role {
                MapRole::Base if !base => {
                    base = true;
                    let _ = write!(pbr, ",\"baseColorTexture\":{info}");
                }
                MapRole::Normal if !normal => {
                    normal = true;
                    let _ = write!(extra, ",\"normalTexture\":{info}");
                }
                MapRole::Emission if !emission => {
                    emission = true;
                    let _ = write!(
                        extra,
                        ",\"emissiveTexture\":{info},\"emissiveFactor\":[1,1,1]"
                    );
                }
                // what glTF has no slot for keeps its texture, named by what it is
                role => extras.push(format!(
                    "{{\"role\":{},\"index\":{index},\"texCoord\":{channel}}}",
                    json_string(role.word())
                )),
            }
        }
        if !m
            .slots
            .iter()
            .any(|s| s.role == MapRole::Emission && s.file.is_some())
            && m.emission[..3].iter().any(|&v| v > 0.0)
        {
            let _ = write!(
                extra,
                ",\"emissiveFactor\":[{:.5},{:.5},{:.5}]",
                m.emission[0].clamp(0.0, 1.0),
                m.emission[1].clamp(0.0, 1.0),
                m.emission[2].clamp(0.0, 1.0)
            );
        }
        if m.blend {
            extra.push_str(",\"alphaMode\":\"BLEND\"");
        } else if let Some(cut) = m.cutout {
            let _ = write!(extra, ",\"alphaMode\":\"MASK\",\"alphaCutoff\":{cut:.4}");
        }
        if m.two_sided {
            extra.push_str(",\"doubleSided\":true");
        }
        if !extras.is_empty() {
            let _ = write!(extra, ",\"extras\":{{\"maps\":[{}]}}", extras.join(","));
        }
        materials.push(format!(
            "{{\"name\":{},\"pbrMetallicRoughness\":{{{pbr}}}{extra}}}",
            json_string(&m.name)
        ));
    }
    // meshes
    let mut meshes: Vec<String> = Vec::new();
    for mesh in &p.meshes {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for at in &mesh.positions {
            for i in 0..3 {
                lo[i] = lo[i].min(at[i]);
                hi[i] = hi[i].max(at[i]);
            }
        }
        let count = mesh.positions.len();
        let bounds = format!(
            ",\"min\":[{},{},{}],\"max\":[{},{},{}]",
            lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]
        );
        let position = b.accessor(
            &floats(&mesh.positions),
            Some(34962),
            5126,
            "VEC3",
            count,
            &bounds,
        );
        let mut attributes = format!("\"POSITION\":{position}");
        if mesh.normals.len() == count {
            let a = b.accessor(&floats(&mesh.normals), Some(34962), 5126, "VEC3", count, "");
            let _ = write!(attributes, ",\"NORMAL\":{a}");
            if mesh.tangents.len() == count {
                let t: Vec<[f32; 4]> = mesh
                    .tangents
                    .iter()
                    .map(|t| [t[0], t[1], t[2], 1.0])
                    .collect();
                let a = b.accessor(&floats(&t), Some(34962), 5126, "VEC4", count, "");
                let _ = write!(attributes, ",\"TANGENT\":{a}");
            }
        }
        for (i, channel) in mesh.channels.iter().enumerate() {
            let turned: Vec<[f32; 2]> = channel.iter().map(|c| [c[0], 1.0 - c[1]]).collect();
            let a = b.accessor(&floats(&turned), Some(34962), 5126, "VEC2", count, "");
            let _ = write!(attributes, ",\"TEXCOORD_{i}\":{a}");
        }
        if mesh.colors.len() == count {
            let a = b.accessor(&floats(&mesh.colors), Some(34962), 5126, "VEC4", count, "");
            let _ = write!(attributes, ",\"COLOR_0\":{a}");
        }
        if mesh.joints.len() == count && mesh.weights.len() == count {
            let joints: Vec<u8> = mesh
                .joints
                .iter()
                .flatten()
                .flat_map(|j| j.to_le_bytes())
                .collect();
            let a = b.accessor(&joints, Some(34962), 5123, "VEC4", count, "");
            let _ = write!(attributes, ",\"JOINTS_0\":{a}");
            let a = b.accessor(&floats(&mesh.weights), Some(34962), 5126, "VEC4", count, "");
            let _ = write!(attributes, ",\"WEIGHTS_0\":{a}");
        }
        let indices: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let index = b.accessor(
            &indices,
            Some(34963),
            5125,
            "SCALAR",
            mesh.indices.len(),
            "",
        );
        meshes.push(format!(
            "{{\"name\":{},\"primitives\":[{{\"attributes\":{{{attributes}}},\"indices\":{index},\"material\":{}}}]}}",
            json_string(&mesh.name),
            mesh.material
        ));
    }
    // nodes: the bones, then one per mesh
    let mut nodes: Vec<String> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    for (i, bone) in p.bones.iter().enumerate() {
        let children: Vec<String> = p
            .bones
            .iter()
            .enumerate()
            .filter(|(_, c)| c.parent == Some(i))
            .map(|(c, _)| c.to_string())
            .collect();
        let kids = if children.is_empty() {
            String::new()
        } else {
            format!(",\"children\":[{}]", children.join(","))
        };
        let m = &bone.local;
        // an animated node cannot have a matrix
        if !p.clips.is_empty() {
            let (t, q, s) = decompose(m);
            nodes.push(format!(
                "{{\"name\":{},\"translation\":[{},{},{}],\"rotation\":[{},{},{},{}],\"scale\":[{},{},{}]{kids}}}",
                json_string(&bone.name),
                t[0], t[1], t[2], q[0], q[1], q[2], q[3], s[0], s[1], s[2]
            ));
            if bone.parent.is_none() {
                roots.push(i);
            }
            continue;
        }
        // glTF matrices are column by column
        nodes.push(format!(
            "{{\"name\":{},\"matrix\":[{},{},{},0,{},{},{},0,{},{},{},0,{},{},{},1]{kids}}}",
            json_string(&bone.name),
            m[0][0],
            m[1][0],
            m[2][0],
            m[0][1],
            m[1][1],
            m[2][1],
            m[0][2],
            m[1][2],
            m[2][2],
            m[0][3],
            m[1][3],
            m[2][3]
        ));
        if bone.parent.is_none() {
            roots.push(i);
        }
    }
    let skins = if p.bones.is_empty() {
        String::new()
    } else {
        let inverse: Vec<[f32; 16]> = p
            .bones
            .iter()
            .map(|b| {
                let m = &b.inverse;
                [
                    m[0][0], m[1][0], m[2][0], 0.0, m[0][1], m[1][1], m[2][1], 0.0, m[0][2],
                    m[1][2], m[2][2], 0.0, m[0][3], m[1][3], m[2][3], 1.0,
                ]
            })
            .collect();
        let a = b.accessor(&floats(&inverse), None, 5126, "MAT4", p.bones.len(), "");
        let joints: Vec<String> = (0..p.bones.len()).map(|i| i.to_string()).collect();
        format!(
            ",\"skins\":[{{\"inverseBindMatrices\":{a},\"joints\":[{}]}}]",
            joints.join(",")
        )
    };
    for (i, mesh) in p.meshes.iter().enumerate() {
        let skin = if mesh.joints.is_empty() {
            ""
        } else {
            ",\"skin\":0"
        };
        roots.push(nodes.len());
        nodes.push(format!(
            "{{\"name\":{},\"mesh\":{i}{skin},\"extras\":{{\"citrustool\":{{\"mesh\":{}}}}}}}",
            json_string(&mesh.name),
            mesh.source
        ));
    }
    let scene_nodes: Vec<String> = roots.iter().map(|r| r.to_string()).collect();
    let optional = |key: &str, list: &[String]| {
        if list.is_empty() {
            String::new()
        } else {
            format!(",\"{key}\":[{}]", list.join(","))
        }
    };
    let animations = animations(p, &mut b);
    while b.bytes.len() % 4 != 0 {
        b.bytes.push(0);
    }
    let uri = bin_uri.map_or(String::new(), |u| format!(",\"uri\":{}", json_string(u)));
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"CitrusTool\",\"extras\":{{\"citrustool\":{{\"up\":\"{}\",\"scale\":{},\"flip_v\":{}}}}}}},\"scene\":0,\"scenes\":[{{\"name\":{},\"nodes\":[{}]}}],\"nodes\":[{}],\"meshes\":[{}],\"materials\":[{}]{}{}{}{}{},\"accessors\":[{}],\"bufferViews\":[{}],\"buffers\":[{{\"byteLength\":{}{uri}}}]}}",
        if p.up == Up::Y { "y" } else { "z" },
        p.scale,
        p.flip_v,
        json_string(&p.name),
        scene_nodes.join(","),
        nodes.join(","),
        meshes.join(","),
        materials.join(","),
        optional("images", &images),
        optional("samplers", &samplers),
        optional("textures", &textures),
        skins,
        optional("animations", &animations),
        b.accessors.join(","),
        b.views.join(","),
        b.bytes.len(),
    );
    Ok((json, b.bytes))
}

pub(super) fn text(p: &Prepared, pngs: &[Output]) -> Result<Vec<Output>, ModelError> {
    let bin = format!("{}.bin", p.name);
    let (json, data) = build(p, pngs, false, Some(&bin))?;
    Ok(vec![
        Output {
            path: format!("{}.gltf", p.name),
            bytes: json.into_bytes(),
        },
        Output {
            path: bin,
            bytes: data,
        },
    ])
}

pub(super) fn binary(p: &Prepared, pngs: &[Output]) -> Result<Vec<Output>, ModelError> {
    let (json, data) = build(p, pngs, true, None)?;
    let mut json = json.into_bytes();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + data.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&data);
    Ok(vec![Output {
        path: format!("{}.glb", p.name),
        bytes: out,
    }])
}
