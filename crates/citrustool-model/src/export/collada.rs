//! COLLADA 1.4.1: geometries, effects with their maps, and a skin controller per skinned mesh.

use std::fmt::Write;

use super::{FRAMES_PER_SECOND, Output, Prepared, PreparedMaterial, Up};
use crate::ModelError;
use crate::scene::MapRole;

fn numbers<const N: usize>(values: &[[f32; N]]) -> String {
    let mut s = String::with_capacity(values.len() * N * 9);
    for v in values.iter().flatten() {
        let _ = write!(s, "{v} ");
    }
    s.pop();
    s
}

fn matrix(m: &[[f32; 4]; 3]) -> String {
    format!(
        "{} {} {} {} {} {} {} {} {} {} {} {} 0 0 0 1",
        m[0][0],
        m[0][1],
        m[0][2],
        m[0][3],
        m[1][0],
        m[1][1],
        m[1][2],
        m[1][3],
        m[2][0],
        m[2][1],
        m[2][2],
        m[2][3]
    )
}

fn color(c: [f32; 4]) -> String {
    format!("{} {} {} {}", c[0], c[1], c[2], c[3])
}

fn source(s: &mut String, id: &str, data: &str, count: usize, params: &[&str], kind: &str) {
    let _ = writeln!(s, "<source id=\"{id}\">");
    // a matrix is one parameter of sixteen numbers
    let stride = if kind == "matrix" { 16 } else { params.len() };
    let n = count * stride;

    let array = if kind == "Name" {
        "Name_array"
    } else {
        "float_array"
    };
    let _ = writeln!(
        s,
        "<{array} id=\"{id}-array\" count=\"{n}\">{data}</{array}>"
    );
    let _ = writeln!(
        s,
        "<technique_common><accessor source=\"#{id}-array\" count=\"{count}\" stride=\"{stride}\">"
    );
    for p in params {
        let ty = match kind {
            "Name" => "name",
            "matrix" => "float4x4",
            _ => "float",
        };
        let _ = writeln!(s, "<param name=\"{p}\" type=\"{ty}\"/>");
    }
    s.push_str("</accessor></technique_common></source>\n");
}

/// One colour slot of an effect: its map if it has one, else the colour.
fn slot(s: &mut String, tag: &str, m: &PreparedMaterial, role: MapRole, fallback: [f32; 4]) {
    let _ = write!(s, "<{tag}>");
    match m.slot(role) {
        Some(map) => {
            let _ = write!(
                s,
                "<texture texture=\"{}-sampler\" texcoord=\"CHANNEL{}\"/>",
                map.name,
                map.channel.unwrap_or(0)
            );
        }
        None => {
            let _ = write!(s, "<color>{}</color>", color(fallback));
        }
    }
    let _ = writeln!(s, "</{tag}>");
}

/// COLLADA has no way to tell clips apart in a file: one clip stays in the file, several get a file
/// each beside the one without.
pub(super) fn with_clips(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    if p.clips.len() < 2 {
        return write(p);
    }
    let mut plain = p.clone();
    plain.clips.clear();
    let mut out = write(&plain)?;
    for clip in &p.clips {
        let mut single = plain.clone();
        single.clips = vec![clip.clone()];
        let mut file = write(&single)?;
        file[0].path = format!("{}_{}.dae", p.name, clip.name);
        out.append(&mut file);
    }
    Ok(out)
}

/// The moves of the first clip, as one matrix per bone and frame.
fn animations(s: &mut String, p: &Prepared) {
    let Some(clip) = p.clips.first() else { return };
    s.push_str("<library_animations>\n");
    let times: Vec<String> = (0..clip.frames.len())
        .map(|f| (f as f32 / FRAMES_PER_SECOND).to_string())
        .collect();
    let count = times.len();
    let times = times.join(" ");
    for (i, bone) in p.bones.iter().enumerate() {
        let id = format!("{}-anim", bone.name);
        let values: Vec<String> = clip.frames.iter().map(|f| matrix(&f[i])).collect();
        let linear = vec!["LINEAR"; count].join(" ");
        let _ = writeln!(
            s,
            "<animation id=\"{id}\"><source id=\"{id}-in\"><float_array id=\"{id}-in-a\" count=\"{count}\">{times}</float_array><technique_common><accessor source=\"#{id}-in-a\" count=\"{count}\"><param name=\"TIME\" type=\"float\"/></accessor></technique_common></source><source id=\"{id}-out\"><float_array id=\"{id}-out-a\" count=\"{}\">{}</float_array><technique_common><accessor source=\"#{id}-out-a\" count=\"{count}\" stride=\"16\"><param name=\"TRANSFORM\" type=\"float4x4\"/></accessor></technique_common></source><source id=\"{id}-how\"><Name_array id=\"{id}-how-a\" count=\"{count}\">{linear}</Name_array><technique_common><accessor source=\"#{id}-how-a\" count=\"{count}\"><param name=\"INTERPOLATION\" type=\"name\"/></accessor></technique_common></source><sampler id=\"{id}-s\"><input semantic=\"INPUT\" source=\"#{id}-in\"/><input semantic=\"OUTPUT\" source=\"#{id}-out\"/><input semantic=\"INTERPOLATION\" source=\"#{id}-how\"/></sampler><channel source=\"#{id}-s\" target=\"{}/transform\"/></animation>",
            count * 16,
            values.join(" "),
            bone.name
        );
    }
    s.push_str("</library_animations>\n");
}

pub(super) fn write(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<COLLADA xmlns=\"http://www.collada.org/2005/11/COLLADASchema\" version=\"1.4.1\">\n<asset><contributor><authoring_tool>CitrusTool</authoring_tool></contributor><created>2000-01-01T00:00:00Z</created><modified>2000-01-01T00:00:00Z</modified>",
    );
    let _ = writeln!(
        s,
        "<unit name=\"meter\" meter=\"1\"/><up_axis>{}</up_axis></asset>",
        if p.up == Up::Y { "Y_UP" } else { "Z_UP" }
    );
    let mut images = String::new();
    let mut seen: Vec<&str> = Vec::new();
    for slot in p.materials.iter().flat_map(|m| &m.slots) {
        if let Some(file) = &slot.file
            && !seen.contains(&slot.name.as_str())
        {
            seen.push(&slot.name);
            let _ = writeln!(
                images,
                "<image id=\"{0}-image\" name=\"{0}\"><init_from>{file}</init_from></image>",
                slot.name
            );
        }
    }
    if !images.is_empty() {
        let _ = writeln!(s, "<library_images>\n{images}</library_images>");
    }
    s.push_str("<library_effects>\n");
    for m in &p.materials {
        let _ = writeln!(s, "<effect id=\"{}-effect\"><profile_COMMON>", m.name);
        let mut done: Vec<&str> = Vec::new();
        for map in &m.slots {
            if map.file.is_none() || done.contains(&map.name.as_str()) {
                continue;
            }
            done.push(&map.name);
            let _ = writeln!(
                s,
                "<newparam sid=\"{0}-surface\"><surface type=\"2D\"><init_from>{0}-image</init_from></surface></newparam>\n<newparam sid=\"{0}-sampler\"><sampler2D><source>{0}-surface</source></sampler2D></newparam>",
                map.name
            );
        }
        s.push_str("<technique sid=\"common\"><phong>\n");
        slot(&mut s, "emission", m, MapRole::Emission, m.emission);
        slot(&mut s, "ambient", m, MapRole::Detail, m.ambient);
        slot(&mut s, "diffuse", m, MapRole::Base, m.diffuse);
        let _ = writeln!(
            s,
            "<specular><color>{}</color></specular>",
            color(m.specular)
        );
        s.push_str("<shininess><float>32</float></shininess>\n");
        slot(
            &mut s,
            "reflective",
            m,
            MapRole::Environment,
            [0.0, 0.0, 0.0, 1.0],
        );
        if m.blend {
            if let Some(map) = m.slot(MapRole::Base) {
                let _ = writeln!(
                    s,
                    "<transparent opaque=\"A_ONE\"><texture texture=\"{}-sampler\" texcoord=\"CHANNEL{}\"/></transparent>",
                    map.name,
                    map.channel.unwrap_or(0)
                );
            }
        }
        s.push_str("</phong>");
        if let Some(map) = m.slot(MapRole::Normal) {
            let _ = write!(
                s,
                "<extra><technique profile=\"FCOLLADA\"><bump><texture texture=\"{}-sampler\" texcoord=\"CHANNEL{}\"/></bump></technique></extra>",
                map.name,
                map.channel.unwrap_or(0)
            );
        }
        s.push_str("</technique></profile_COMMON></effect>\n");
    }
    s.push_str("</library_effects>\n<library_materials>\n");
    for m in &p.materials {
        let _ = writeln!(
            s,
            "<material id=\"{0}-material\" name=\"{0}\"><instance_effect url=\"#{0}-effect\"/></material>",
            m.name
        );
    }
    s.push_str("</library_materials>\n<library_geometries>\n");
    for mesh in &p.meshes {
        let id = &mesh.name;
        let material = &p.materials[mesh.material];
        let count = mesh.positions.len();
        let _ = writeln!(s, "<geometry id=\"{id}-mesh\" name=\"{id}\"><mesh>");
        source(
            &mut s,
            &format!("{id}-positions"),
            &numbers(&mesh.positions),
            count,
            &["X", "Y", "Z"],
            "float",
        );
        if mesh.normals.len() == count {
            source(
                &mut s,
                &format!("{id}-normals"),
                &numbers(&mesh.normals),
                count,
                &["X", "Y", "Z"],
                "float",
            );
        }
        for (i, channel) in mesh.channels.iter().enumerate() {
            source(
                &mut s,
                &format!("{id}-uv{i}"),
                &numbers(channel),
                count,
                &["S", "T"],
                "float",
            );
        }
        if mesh.colors.len() == count {
            source(
                &mut s,
                &format!("{id}-colors"),
                &numbers(&mesh.colors),
                count,
                &["R", "G", "B", "A"],
                "float",
            );
        }
        let _ = writeln!(
            s,
            "<vertices id=\"{id}-vertices\"><input semantic=\"POSITION\" source=\"#{id}-positions\"/></vertices>"
        );
        let _ = writeln!(
            s,
            "<triangles material=\"{}-symbol\" count=\"{}\">",
            material.name,
            mesh.indices.len() / 3
        );
        let _ = writeln!(
            s,
            "<input semantic=\"VERTEX\" source=\"#{id}-vertices\" offset=\"0\"/>"
        );
        if mesh.normals.len() == count {
            let _ = writeln!(
                s,
                "<input semantic=\"NORMAL\" source=\"#{id}-normals\" offset=\"0\"/>"
            );
        }
        for i in 0..mesh.channels.len() {
            let _ = writeln!(
                s,
                "<input semantic=\"TEXCOORD\" source=\"#{id}-uv{i}\" offset=\"0\" set=\"{i}\"/>"
            );
        }
        if mesh.colors.len() == count {
            let _ = writeln!(
                s,
                "<input semantic=\"COLOR\" source=\"#{id}-colors\" offset=\"0\"/>"
            );
        }
        s.push_str("<p>");
        for v in &mesh.indices {
            let _ = write!(s, "{v} ");
        }
        s.pop();
        s.push_str("</p></triangles></mesh></geometry>\n");
    }
    s.push_str("</library_geometries>\n");
    let names: Vec<&str> = p.bones.iter().map(|b| b.name.as_str()).collect();
    if p.meshes.iter().any(|m| !m.joints.is_empty()) {
        s.push_str("<library_controllers>\n");
        for mesh in p.meshes.iter().filter(|m| !m.joints.is_empty()) {
            let id = &mesh.name;
            let _ = writeln!(
                s,
                "<controller id=\"{id}-skin\"><skin source=\"#{id}-mesh\"><bind_shape_matrix>1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1</bind_shape_matrix>"
            );
            source(
                &mut s,
                &format!("{id}-joints"),
                &names.join(" "),
                names.len(),
                &["JOINT"],
                "Name",
            );
            let poses: Vec<String> = p.bones.iter().map(|b| matrix(&b.inverse)).collect();
            source(
                &mut s,
                &format!("{id}-poses"),
                &poses.join(" "),
                names.len(),
                &["TRANSFORM"],
                "matrix",
            );
            // one weight per bone and vertex that is not zero
            let mut weights: Vec<f32> = Vec::new();
            let mut vcount = String::new();
            let mut v = String::new();
            for (j, w) in mesh.joints.iter().zip(&mesh.weights) {
                let mut n = 0;
                for e in 0..4 {
                    if w[e] > 0.0 {
                        let _ = write!(v, "{} {} ", j[e], weights.len());
                        weights.push(w[e]);
                        n += 1;
                    }
                }
                let _ = write!(vcount, "{n} ");
            }
            let list: Vec<[f32; 1]> = weights.iter().map(|&w| [w]).collect();
            source(
                &mut s,
                &format!("{id}-weights"),
                &numbers(&list),
                weights.len(),
                &["WEIGHT"],
                "float",
            );
            let _ = writeln!(
                s,
                "<joints><input semantic=\"JOINT\" source=\"#{id}-joints\"/><input semantic=\"INV_BIND_MATRIX\" source=\"#{id}-poses\"/></joints>"
            );
            let _ = writeln!(
                s,
                "<vertex_weights count=\"{}\"><input semantic=\"JOINT\" source=\"#{id}-joints\" offset=\"0\"/><input semantic=\"WEIGHT\" source=\"#{id}-weights\" offset=\"1\"/><vcount>{}</vcount><v>{}</v></vertex_weights>",
                mesh.joints.len(),
                vcount.trim_end(),
                v.trim_end()
            );
            s.push_str("</skin></controller>\n");
        }
        s.push_str("</library_controllers>\n");
    }
    animations(&mut s, p);
    s.push_str("<library_visual_scenes><visual_scene id=\"scene\" name=\"scene\">\n");
    fn bone_node(s: &mut String, p: &Prepared, i: usize) {
        let b = &p.bones[i];
        let _ = writeln!(
            s,
            "<node id=\"{0}\" name=\"{0}\" sid=\"{0}\" type=\"JOINT\"><matrix sid=\"transform\">{1}</matrix>",
            b.name,
            matrix(&b.local)
        );
        for (c, child) in p.bones.iter().enumerate() {
            if child.parent == Some(i) {
                bone_node(s, p, c);
            }
        }
        s.push_str("</node>\n");
    }
    let roots: Vec<usize> = p
        .bones
        .iter()
        .enumerate()
        .filter(|(_, b)| b.parent.is_none())
        .map(|(i, _)| i)
        .collect();
    for &r in &roots {
        bone_node(&mut s, p, r);
    }
    for mesh in &p.meshes {
        let id = &mesh.name;
        let material = &p.materials[mesh.material];
        let _ = writeln!(s, "<node id=\"{id}-node\" name=\"{id}\" type=\"NODE\">");
        let binding = {
            let mut b = String::new();
            let _ = write!(
                b,
                "<bind_material><technique_common><instance_material symbol=\"{0}-symbol\" target=\"#{0}-material\">",
                material.name
            );
            for i in 0..mesh.channels.len() {
                let _ = write!(
                    b,
                    "<bind_vertex_input semantic=\"CHANNEL{i}\" input_semantic=\"TEXCOORD\" input_set=\"{i}\"/>"
                );
            }
            b.push_str("</instance_material></technique_common></bind_material>");
            b
        };
        if mesh.joints.is_empty() {
            let _ = writeln!(
                s,
                "<instance_geometry url=\"#{id}-mesh\">{binding}</instance_geometry>"
            );
        } else {
            let skeletons: String = roots
                .iter()
                .map(|&r| format!("<skeleton>#{}</skeleton>", p.bones[r].name))
                .collect();
            let _ = writeln!(
                s,
                "<instance_controller url=\"#{id}-skin\">{skeletons}{binding}</instance_controller>"
            );
        }
        s.push_str("</node>\n");
    }
    s.push_str("</visual_scene></library_visual_scenes>\n<scene><instance_visual_scene url=\"#scene\"/></scene>\n</COLLADA>\n");
    Ok(vec![Output {
        path: format!("{}.dae", p.name),
        bytes: s.into_bytes(),
    }])
}
