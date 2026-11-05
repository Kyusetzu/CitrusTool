//! USD as text: meshes and UsdPreviewSurface materials (no skeleton: the bind pose only).

use std::fmt::Write;

use super::{Output, Prepared, Up, unique};
use crate::ModelError;
use crate::scene::MapRole;

fn list3(values: &[[f32; 3]]) -> String {
    let parts: Vec<String> = values
        .iter()
        .map(|v| format!("({},{},{})", v[0], v[1], v[2]))
        .collect();
    parts.join(",")
}

/// A USD prim name: a letter or `_` first, nothing but letters, digits and `_`.
fn prim(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if out.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

pub(super) fn write(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let root = prim(&p.name);
    let mut s = String::new();
    let _ = writeln!(
        s,
        "#usda 1.0\n(\n    defaultPrim = \"{root}\"\n    metersPerUnit = 1\n    upAxis = \"{}\"\n)\n\ndef Xform \"{root}\"\n{{",
        if p.up == Up::Y { "Y" } else { "Z" }
    );
    // two names can come out alike once only letters, digits and `_` remain
    let material_prims = unique(p.materials.iter().map(|m| prim(&m.name)));
    let mesh_prims = unique(p.meshes.iter().map(|m| prim(&format!("{}_mesh", m.name))));
    for (m, name) in p.materials.iter().zip(&material_prims) {
        let _ = writeln!(s, "    def Material \"{name}\"\n    {{");
        let _ = writeln!(
            s,
            "        token outputs:surface.connect = </{root}/{name}/Surface.outputs:surface>"
        );
        let _ = writeln!(
            s,
            "        def Shader \"Surface\"\n        {{\n            uniform token info:id = \"UsdPreviewSurface\""
        );
        let d = m.diffuse;
        match m.slot(MapRole::Base) {
            Some(_) => {
                let _ = writeln!(
                    s,
                    "            color3f inputs:diffuseColor.connect = </{root}/{name}/Base.outputs:rgb>"
                );
            }
            None => {
                let _ = writeln!(
                    s,
                    "            color3f inputs:diffuseColor = ({},{},{})",
                    d[0], d[1], d[2]
                );
            }
        }
        if (m.blend || m.cutout.is_some()) && m.slot(MapRole::Base).is_some() {
            let _ = writeln!(
                s,
                "            float inputs:opacity.connect = </{root}/{name}/Base.outputs:a>"
            );
            if let Some(cut) = m.cutout.filter(|_| !m.blend) {
                let _ = writeln!(s, "            float inputs:opacityThreshold = {cut}");
            }
        }
        if m.slot(MapRole::Normal).is_some() {
            let _ = writeln!(
                s,
                "            normal3f inputs:normal.connect = </{root}/{name}/Normal.outputs:rgb>"
            );
        }
        let e = m.emission;
        let _ = writeln!(
            s,
            "            color3f inputs:emissiveColor = ({},{},{})",
            e[0], e[1], e[2]
        );
        let _ = writeln!(
            s,
            "            float inputs:roughness = 0.8\n            token outputs:surface\n        }}"
        );
        for (role, shader) in [(MapRole::Base, "Base"), (MapRole::Normal, "Normal")] {
            let Some(slot) = m.slot(role) else { continue };
            let _ = writeln!(
                s,
                "        def Shader \"{shader}\"\n        {{\n            uniform token info:id = \"UsdUVTexture\""
            );
            let _ = writeln!(
                s,
                "            asset inputs:file = @./{}@",
                slot.file.as_deref().unwrap_or_default()
            );
            let _ = writeln!(
                s,
                "            float2 inputs:st.connect = </{root}/{name}/St{shader}.outputs:result>"
            );
            let wrap = |w: crate::scene::Wrap| match w {
                crate::scene::Wrap::Repeat => "repeat",
                crate::scene::Wrap::Mirror => "mirror",
                _ => "clamp",
            };
            let _ = writeln!(
                s,
                "            token inputs:wrapS = \"{}\"\n            token inputs:wrapT = \"{}\"",
                wrap(slot.wrap_u),
                wrap(slot.wrap_v)
            );
            if role == MapRole::Normal {
                let _ = writeln!(
                    s,
                    "            float4 inputs:scale = (2,2,2,1)\n            float4 inputs:bias = (-1,-1,-1,0)"
                );
            }
            let _ = writeln!(
                s,
                "            float3 outputs:rgb\n            float outputs:a\n        }}"
            );
            let _ = writeln!(
                s,
                "        def Shader \"St{shader}\"\n        {{\n            uniform token info:id = \"UsdPrimvarReader_float2\"\n            token inputs:varname = \"st{}\"\n            float2 outputs:result\n        }}",
                slot.channel.unwrap_or(0)
            );
        }
        s.push_str("    }\n");
    }
    for (mesh, name) in p.meshes.iter().zip(&mesh_prims) {
        let _ = writeln!(
            s,
            "    def Mesh \"{name}\" (\n        prepend apiSchemas = [\"MaterialBindingAPI\"]\n    )\n    {{"
        );
        let counts = vec!["3"; mesh.indices.len() / 3].join(",");
        let _ = writeln!(s, "        int[] faceVertexCounts = [{counts}]");
        let indices: Vec<String> = mesh.indices.iter().map(u32::to_string).collect();
        let _ = writeln!(
            s,
            "        int[] faceVertexIndices = [{}]",
            indices.join(",")
        );
        let _ = writeln!(s, "        point3f[] points = [{}]", list3(&mesh.positions));
        if mesh.normals.len() == mesh.positions.len() {
            let _ = writeln!(
                s,
                "        normal3f[] normals = [{}] (\n            interpolation = \"vertex\"\n        )",
                list3(&mesh.normals)
            );
        }
        for (i, channel) in mesh.channels.iter().enumerate() {
            let parts: Vec<String> = channel
                .iter()
                .map(|v| format!("({},{})", v[0], v[1]))
                .collect();
            let _ = writeln!(
                s,
                "        texCoord2f[] primvars:st{i} = [{}] (\n            interpolation = \"vertex\"\n        )",
                parts.join(",")
            );
        }
        if mesh.colors.len() == mesh.positions.len() {
            let parts: Vec<String> = mesh
                .colors
                .iter()
                .map(|v| format!("({},{},{})", v[0], v[1], v[2]))
                .collect();
            let _ = writeln!(
                s,
                "        color3f[] primvars:displayColor = [{}] (\n            interpolation = \"vertex\"\n        )",
                parts.join(",")
            );
        }
        let _ = writeln!(s, "        uniform token subdivisionScheme = \"none\"");
        let material = &material_prims[mesh.material];

        let _ = writeln!(
            s,
            "        rel material:binding = </{root}/{material}>\n    }}"
        );
    }
    s.push_str("}\n");
    Ok(vec![Output {
        path: format!("{}.usda", p.name),
        bytes: s.into_bytes(),
    }])
}
