//! Wavefront OBJ and MTL. OBJ has one UV set, so every mesh gives the channel of its base map.

use std::fmt::Write;

use super::{Output, Prepared, Slot};
use crate::ModelError;
use crate::scene::{MapRole, Wrap};

fn map_line(key: &str, slot: &Slot) -> String {
    let clamp = if slot.wrap_u == Wrap::Repeat || slot.wrap_v == Wrap::Repeat {
        ""
    } else {
        " -clamp on"
    };
    format!(
        "{key}{clamp} {}\n",
        slot.file.as_deref().unwrap_or_default()
    )
}

pub(super) fn write(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let mut mtl = String::from("# CitrusTool export\n");
    for m in &p.materials {
        let _ = writeln!(mtl, "\nnewmtl {}", m.name);
        let _ = writeln!(
            mtl,
            "Ka {:.4} {:.4} {:.4}",
            m.ambient[0], m.ambient[1], m.ambient[2]
        );
        let _ = writeln!(
            mtl,
            "Kd {:.4} {:.4} {:.4}",
            m.diffuse[0], m.diffuse[1], m.diffuse[2]
        );
        let _ = writeln!(
            mtl,
            "Ks {:.4} {:.4} {:.4}",
            m.specular[0], m.specular[1], m.specular[2]
        );
        let _ = writeln!(
            mtl,
            "Ke {:.4} {:.4} {:.4}",
            m.emission[0], m.emission[1], m.emission[2]
        );
        let _ = writeln!(
            mtl,
            "Ns 32\nd {:.4}\nillum 2",
            if m.blend { m.diffuse[3] } else { 1.0 }
        );
        for slot in &m.slots {
            let Some(file) = &slot.file else { continue };
            match slot.role {
                MapRole::Base => {
                    mtl.push_str(&map_line("map_Kd", slot));
                    if m.blend || m.cutout.is_some() {
                        let alpha = slot.alpha_file.as_deref().unwrap_or(file);
                        let _ = writeln!(mtl, "map_d {alpha}");
                    }
                }
                MapRole::Normal | MapRole::Tangent => {
                    mtl.push_str(&map_line("map_Bump", slot));
                    mtl.push_str(&map_line("norm", slot));
                }
                MapRole::Emission => mtl.push_str(&map_line("map_Ke", slot)),
                MapRole::Environment => {
                    let _ = writeln!(mtl, "refl -type sphere {file}");
                }
                MapRole::Mask => {
                    let alpha = slot.alpha_file.as_deref().unwrap_or(file);
                    let _ = writeln!(mtl, "map_d {alpha}");
                }
                MapRole::Detail => mtl.push_str(&map_line("map_Ks", slot)),
                MapRole::Projection | MapRole::Shadow => {
                    let _ = writeln!(mtl, "# not a surface map: {file}");
                }
            }
        }
    }
    let mut obj = format!("# CitrusTool export\nmtllib {}.mtl\n", p.name);
    let mut base = 1usize;
    for mesh in &p.meshes {
        let material = &p.materials[mesh.material];
        let _ = writeln!(obj, "\no {}\nusemtl {}", mesh.name, material.name);
        for (i, at) in mesh.positions.iter().enumerate() {
            match mesh.colors.get(i) {
                Some(c) => {
                    let _ = writeln!(
                        obj,
                        "v {:.6} {:.6} {:.6} {:.4} {:.4} {:.4}",
                        at[0], at[1], at[2], c[0], c[1], c[2]
                    );
                }
                None => {
                    let _ = writeln!(obj, "v {:.6} {:.6} {:.6}", at[0], at[1], at[2]);
                }
            }
        }
        let channel = material
            .slot(MapRole::Base)
            .and_then(|s| s.channel)
            .unwrap_or(0);
        let uv = mesh.channels.get(channel);
        if let Some(uv) = uv {
            for c in uv {
                let _ = writeln!(obj, "vt {:.6} {:.6}", c[0], c[1]);
            }
        }
        for n in &mesh.normals {
            let _ = writeln!(obj, "vn {:.5} {:.5} {:.5}", n[0], n[1], n[2]);
        }
        for t in mesh.indices.chunks_exact(3) {
            obj.push('f');
            for &v in t {
                let i = v as usize + base;
                let _ = match (uv.is_some(), !mesh.normals.is_empty()) {
                    (true, true) => write!(obj, " {i}/{i}/{i}"),
                    (true, false) => write!(obj, " {i}/{i}"),
                    (false, true) => write!(obj, " {i}//{i}"),
                    (false, false) => write!(obj, " {i}"),
                };
            }
            obj.push('\n');
        }
        base += mesh.positions.len();
    }
    Ok(vec![
        Output {
            path: format!("{}.obj", p.name),
            bytes: obj.into_bytes(),
        },
        Output {
            path: format!("{}.mtl", p.name),
            bytes: mtl.into_bytes(),
        },
    ])
}
