//! The formats with little structure: SMD (skeleton and triangles as text), PLY (one merged mesh)
//! and STL (triangles alone).

use std::fmt::Write;

use super::{Output, Prepared, euler, locals_of, rigid};
use crate::ModelError;

/// A Valve SMD: bones, their bind pose, and triangles with up to four bones per vertex.
pub(super) fn smd(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let mut s = String::from("version 1\nnodes\n");
    let rootless = p.bones.is_empty();
    if rootless {
        s.push_str("0 \"root\" -1\n");
    }
    for (i, b) in p.bones.iter().enumerate() {
        let parent = b.parent.map_or(-1, |x| x as i64);
        let _ = writeln!(s, "{i} \"{}\" {parent}", b.name);
    }
    s.push_str("end\nskeleton\ntime 0\n");
    if rootless {
        s.push_str("0 0 0 0 0 0 0\n");
    }
    for (i, b) in p.bones.iter().enumerate() {
        let r = euler(&b.local);
        let _ = writeln!(
            s,
            "{i} {:.6} {:.6} {:.6} {:.6} {:.6} {:.6}",
            b.local[0][3], b.local[1][3], b.local[2][3], r[0], r[1], r[2]
        );
    }
    s.push_str("end\ntriangles\n");
    for mesh in &p.meshes {
        let material = &p.materials[mesh.material];
        let texture = material
            .slot(crate::scene::MapRole::Base)
            .and_then(|m| m.file.as_deref())
            .unwrap_or(&material.name);
        let channel = material
            .slot(crate::scene::MapRole::Base)
            .and_then(|m| m.channel)
            .unwrap_or(0);
        let uv = mesh.channels.get(channel);
        for t in mesh.indices.chunks_exact(3) {
            let _ = writeln!(s, "{texture}");
            for &v in t {
                let v = v as usize;
                let at = mesh.positions[v];
                let n = mesh.normals.get(v).copied().unwrap_or([0.0, 1.0, 0.0]);
                let c = uv.and_then(|c| c.get(v)).copied().unwrap_or([0.0, 0.0]);
                let mut links = String::new();
                let mut count = 0;
                if let (Some(j), Some(w)) = (mesh.joints.get(v), mesh.weights.get(v)) {
                    for e in 0..4 {
                        if w[e] > 0.0 {
                            count += 1;
                            let _ = write!(links, " {} {:.6}", j[e], w[e]);
                        }
                    }
                }
                if count == 0 {
                    count = 1;
                    links.push_str(" 0 1.000000");
                }
                let _ = writeln!(
                    s,
                    "0 {:.6} {:.6} {:.6} {:.6} {:.6} {:.6} {:.6} {:.6} {count}{links}",
                    at[0], at[1], at[2], n[0], n[1], n[2], c[0], c[1]
                );
            }
        }
    }
    s.push_str("end\n");
    let clips = p.clips.iter().map(|clip| {
        // Source keeps each animation in a file of its own, without triangles
        let mut s = String::from("version 1\nnodes\n");
        for (i, b) in p.bones.iter().enumerate() {
            let parent = b.parent.map_or(-1, |x| x as i64);
            let _ = writeln!(s, "{i} \"{}\" {parent}", b.name);
        }
        s.push_str("end\nskeleton\n");
        for (time, worlds) in clip.worlds.iter().enumerate() {
            let _ = writeln!(s, "time {time}");
            // SMD has no scale: rigid bones, in the places the scaled ones have
            let worlds: Vec<_> = worlds.iter().map(rigid).collect();
            let locals = locals_of(&p.bones, &worlds);
            for (i, m) in locals.iter().enumerate() {
                let r = euler(m);
                let _ = writeln!(
                    s,
                    "{i} {:.6} {:.6} {:.6} {:.6} {:.6} {:.6}",
                    m[0][3], m[1][3], m[2][3], r[0], r[1], r[2]
                );
            }
        }
        s.push_str("end\n");
        Output {
            path: format!("{}_{}.smd", p.name, clip.name),
            bytes: s.into_bytes(),
        }
    });
    let clips: Vec<Output> = clips.collect();
    let mut out = vec![Output {
        path: format!("{}.smd", p.name),
        bytes: s.into_bytes(),
    }];
    out.extend(clips);
    Ok(out)
}

/// A binary PLY of all meshes joined.
pub(super) fn ply(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let vertices: usize = p.meshes.iter().map(|m| m.positions.len()).sum();
    let faces: usize = p.meshes.iter().map(|m| m.indices.len() / 3).sum();
    let mut h = String::from("ply\nformat binary_little_endian 1.0\ncomment CitrusTool export\n");
    let first_texture = p
        .materials
        .iter()
        .find_map(|m| m.slot(crate::scene::MapRole::Base))
        .and_then(|s| s.file.clone());
    if let Some(t) = &first_texture {
        let _ = writeln!(h, "comment TextureFile {t}");
    }
    let _ = writeln!(h, "element vertex {vertices}");
    h.push_str(
        "property float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty float s\nproperty float t\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nproperty uchar alpha\n",
    );
    let _ = writeln!(h, "element face {faces}");
    h.push_str("property list uchar int vertex_indices\nend_header\n");
    let mut out = h.into_bytes();
    for m in &p.meshes {
        let material = &p.materials[m.material];
        let channel = material
            .slot(crate::scene::MapRole::Base)
            .and_then(|s| s.channel)
            .unwrap_or(0);
        for (i, at) in m.positions.iter().enumerate() {
            let n = m.normals.get(i).copied().unwrap_or([0.0; 3]);
            let uv = m
                .channels
                .get(channel)
                .and_then(|c| c.get(i))
                .copied()
                .unwrap_or([0.0; 2]);
            let c = m.colors.get(i).copied().unwrap_or([1.0; 4]);
            for v in at.iter().chain(&n).chain(&uv) {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in c {
                out.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
    }
    let mut base = 0u32;
    for m in &p.meshes {
        for t in m.indices.chunks_exact(3) {
            out.push(3);
            for &v in t {
                out.extend_from_slice(&(v + base).to_le_bytes());
            }
        }
        base += m.positions.len() as u32;
    }
    Ok(vec![Output {
        path: format!("{}.ply", p.name),
        bytes: out,
    }])
}

/// A binary STL: the triangles with their face normals.
pub(super) fn stl(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let faces: usize = p.meshes.iter().map(|m| m.indices.len() / 3).sum();
    let mut out = vec![0u8; 80];
    let title = b"CitrusTool export";
    out[..title.len()].copy_from_slice(title);
    out.extend_from_slice(&(faces as u32).to_le_bytes());
    for m in &p.meshes {
        for t in m.indices.chunks_exact(3) {
            let (a, b, c) = (
                m.positions[t[0] as usize],
                m.positions[t[1] as usize],
                m.positions[t[2] as usize],
            );
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = super::normalized([
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]);
            for x in n.iter().chain(&a).chain(&b).chain(&c) {
                out.extend_from_slice(&x.to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
    }
    Ok(vec![Output {
        path: format!("{}.stl", p.name),
        bytes: out,
    }])
}
