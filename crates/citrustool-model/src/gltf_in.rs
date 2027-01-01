//! Reading glTF and GLB for an import: only what a mesh on the game's skeleton needs, with limits
//! as in the CGFX reader. What cannot be used faithfully is refused, not guessed at.

use std::path::Path;

use serde_json::Value;

use crate::ModelError;

/// Vertices of one mesh, more than any file here has.
const MAX_VERTICES: usize = 1 << 20;
/// Indices of one mesh.
const MAX_INDICES: usize = 1 << 24;
/// How deep nodes may hang.
const MAX_DEPTH: usize = 64;
/// Nodes of a file: a node can name the same big mesh as many others do.
const MAX_NODES: usize = 1 << 16;
/// Vertices and indices of a whole file, for the same reason.
const MAX_TOTAL: usize = 1 << 25;

fn refuse(why: impl Into<String>) -> ModelError {
    ModelError::format("glTF", why)
}

/// One mesh of the file: its primitives joined, under the name of its node.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GltfMesh {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    /// Empty when the file has none; so for the others.
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    /// Up to four sets.
    pub uvs: Vec<Vec<[f32; 2]>>,
    /// Bones by name, strongest not first: as the file has them.
    pub joints: Vec<[Option<usize>; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// Which mesh of the model it was exported from, if an editor left that in.
    pub source: Option<usize>,
}

/// A file as read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GltfFile {
    pub meshes: Vec<GltfMesh>,
    /// The bones a mesh's joints count in, with where each stands in the bind pose.
    pub bones: Vec<(String, [f32; 3])>,
    /// What CitrusTool wrote when it exported this, if an editor left it in.
    pub up_z: Option<bool>,
    pub scale: Option<f32>,
    pub flip_v: Option<bool>,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The JSON and the binary chunk of a GLB.
fn glb_parts(bytes: &[u8]) -> Result<(&[u8], &[u8]), ModelError> {
    let short = || refuse("the GLB ends early");
    if u32_at(bytes, 4).ok_or_else(short)? != 2 {
        return Err(refuse("only glTF 2.0 can be read"));
    }
    let json_len = u32_at(bytes, 12).ok_or_else(short)? as usize;
    if bytes.get(16..20) != Some(b"JSON".as_slice()) {
        return Err(refuse("the GLB has no JSON first"));
    }
    let json = bytes
        .get(20..20usize.checked_add(json_len).ok_or_else(short)?)
        .ok_or_else(short)?;
    let at = 20 + json_len;
    let mut bin: &[u8] = &[];
    if let Some(len) = u32_at(bytes, at) {
        if bytes.get(at + 4..at + 8) == Some(b"BIN\0".as_slice()) {
            bin = bytes
                .get(at + 8..(at + 8).checked_add(len as usize).ok_or_else(short)?)
                .ok_or_else(short)?;
        }
    }
    Ok((json, bin))
}

/// Reads a `.glb` or a `.gltf` with its buffer beside it.
pub fn read_file(path: &Path) -> Result<GltfFile, ModelError> {
    let bytes = crate::project::read_bounded(path)?;
    if bytes.starts_with(b"glTF") {
        let (json, bin) = glb_parts(&bytes)?;
        return parse(json, bin);
    }
    let root: Value = serde_json::from_slice(&bytes).map_err(|e| refuse(e.to_string()))?;
    let buffer = list(&root, "buffers")
        .first()
        .cloned()
        .unwrap_or(Value::Null);
    let uri = buffer["uri"].as_str().unwrap_or_default();
    let bin = if uri.is_empty() {
        Vec::new()
    } else {
        // only beside the file: what a file names must not reach elsewhere
        if uri.starts_with("data:") {
            return Err(refuse(
                "a buffer inside the JSON is not read: export as GLB",
            ));
        }
        let name = Path::new(uri);
        if uri.contains("..") || name.is_absolute() || uri.contains('\\') || uri.contains(':') {
            return Err(refuse(format!("the buffer {uri} is not beside the file")));
        }
        crate::project::read_bounded(&path.parent().unwrap_or(Path::new(".")).join(name))?
    };
    parse(&bytes, &bin)
}

fn list<'a>(root: &'a Value, key: &str) -> &'a [Value] {
    root[key].as_array().map_or(&[], Vec::as_slice)
}

/// An index into a list, if it is one.
fn index(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
}

/// Reads an accessor's elements as numbers. Integers come back as they are, or as 0 to 1 for a
/// normalized accessor.
fn accessor(root: &Value, bin: &[u8], i: usize, n: usize) -> Result<Vec<Vec<f32>>, ModelError> {
    accessor_of(root, bin, i, n, true)
}

fn accessor_of(
    root: &Value,
    bin: &[u8],
    i: usize,
    n: usize,
    float_allowed: bool,
) -> Result<Vec<Vec<f32>>, ModelError> {
    let a = list(root, "accessors")
        .get(i)
        .ok_or_else(|| refuse("an accessor is missing"))?;
    if a.get("sparse").is_some() {
        return Err(refuse("sparse accessors are not read"));
    }
    let kind = ["SCALAR", "VEC2", "VEC3", "VEC4"][n - 1];
    if a["type"] != kind {
        return Err(refuse(format!("an accessor is not of the type {kind}")));
    }
    let code = a["componentType"].as_u64().unwrap_or(0);
    if code == 5126 && !float_allowed {
        return Err(refuse("an accessor of indices has the type float"));
    }
    let size = match code {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => return Err(refuse("an accessor has an unknown type")),
    };
    let count = index(&a["count"]).ok_or_else(|| refuse("an accessor has no count"))?;
    if count > MAX_INDICES {
        return Err(refuse("an accessor is too long"));
    }
    let view = index(&a["bufferView"])
        .and_then(|v| list(root, "bufferViews").get(v))
        .ok_or_else(|| refuse("an accessor has no buffer view"))?;
    if index(&view["buffer"]).unwrap_or(0) != 0 {
        return Err(refuse("only one buffer is read: export as GLB"));
    }
    let offset = index(&a["byteOffset"]).unwrap_or(0);
    let length = index(&view["byteLength"]).unwrap_or(0);
    if offset.checked_add(0).is_none_or(|o| o > length) {
        return Err(refuse("an accessor leaves its buffer view"));
    }
    let start = index(&view["byteOffset"])
        .unwrap_or(0)
        .checked_add(offset)
        .ok_or_else(|| refuse("an accessor leaves its buffer"))?;
    let stride = index(&view["byteStride"]).unwrap_or(size * n).max(size * n);
    let needed = match count {
        0 => 0,
        c => (c - 1)
            .checked_mul(stride)
            .and_then(|v| v.checked_add(size * n))
            .ok_or_else(|| refuse("an accessor leaves its buffer"))?,
    };
    if offset.checked_add(needed).is_none_or(|e| e > length) {
        return Err(refuse("an accessor leaves its buffer view"));
    }
    let end = start
        .checked_add(needed)
        .ok_or_else(|| refuse("an accessor leaves its buffer"))?;
    let data = bin
        .get(start..end)
        .ok_or_else(|| refuse("an accessor leaves its buffer"))?;
    let normalized = a["normalized"].as_bool().unwrap_or(false);
    let read = |at: usize| -> f32 {
        let b = &data[at..at + size];
        match code {
            5126 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
            5123 => {
                let v = f32::from(u16::from_le_bytes([b[0], b[1]]));
                if normalized { v / 65535.0 } else { v }
            }
            5122 => {
                let v = f32::from(i16::from_le_bytes([b[0], b[1]]));
                if normalized {
                    (v / 32767.0).max(-1.0)
                } else {
                    v
                }
            }
            5121 => {
                let v = f32::from(b[0]);
                if normalized { v / 255.0 } else { v }
            }
            _ => {
                let v = f32::from(b[0] as i8);
                if normalized { (v / 127.0).max(-1.0) } else { v }
            }
        }
    };
    let out: Vec<Vec<f32>> = (0..count)
        .map(|e| (0..n).map(|c| read(e * stride + c * size)).collect())
        .collect();
    if out.iter().flatten().any(|v| !v.is_finite()) {
        return Err(refuse("an accessor holds something that is not a number"));
    }
    Ok(out)
}

/// A node's own matrix, by rows of three by four.
fn node_matrix(node: &Value) -> Result<[[f32; 4]; 3], ModelError> {
    let numbers = |key: &str| -> Option<Vec<f32>> {
        Some(
            node.get(key)?
                .as_array()?
                .iter()
                .map(|v| v.as_f64().unwrap_or(f64::NAN) as f32)
                .collect(),
        )
    };
    let finite = |v: &[f32]| v.iter().all(|c| c.is_finite());
    if let Some(m) = numbers("matrix") {
        if m.len() != 16 || !finite(&m) {
            return Err(refuse("a node's matrix is broken"));
        }
        return Ok([
            [m[0], m[4], m[8], m[12]],
            [m[1], m[5], m[9], m[13]],
            [m[2], m[6], m[10], m[14]],
        ]);
    }
    let t = numbers("translation").unwrap_or_else(|| vec![0.0; 3]);
    let q = numbers("rotation").unwrap_or_else(|| vec![0.0, 0.0, 0.0, 1.0]);
    let s = numbers("scale").unwrap_or_else(|| vec![1.0; 3]);
    if t.len() != 3 || q.len() != 4 || s.len() != 3 || !finite(&t) || !finite(&q) || !finite(&s) {
        return Err(refuse("a node's transform is broken"));
    }
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    Ok([
        [
            (1.0 - 2.0 * (y * y + z * z)) * s[0],
            2.0 * (x * y - z * w) * s[1],
            2.0 * (x * z + y * w) * s[2],
            t[0],
        ],
        [
            2.0 * (x * y + z * w) * s[0],
            (1.0 - 2.0 * (x * x + z * z)) * s[1],
            2.0 * (y * z - x * w) * s[2],
            t[1],
        ],
        [
            2.0 * (x * z - y * w) * s[0],
            2.0 * (y * z + x * w) * s[1],
            (1.0 - 2.0 * (x * x + y * y)) * s[2],
            t[2],
        ],
    ])
}

/// A node's matrix in the scene.
fn node_world(
    nodes: &[Value],
    parents: &[Option<usize>],
    i: usize,
) -> Result<[[f32; 4]; 3], ModelError> {
    let mut m = node_matrix(&nodes[i])?;
    let mut at = i;
    for _ in 0..MAX_DEPTH {
        let Some(p) = parents[at] else {
            return Ok(m);
        };
        m = crate::cgfx::multiply(&node_matrix(&nodes[p])?, &m);
        at = p;
    }
    Err(refuse("nodes hang too deep, or in a circle"))
}

/// Reads the JSON with its binary chunk.
pub fn parse(json: &[u8], bin: &[u8]) -> Result<GltfFile, ModelError> {
    let root: Value = serde_json::from_slice(json).map_err(|e| refuse(e.to_string()))?;
    if root["asset"]["version"]
        .as_str()
        .is_none_or(|v| !v.starts_with("2."))
    {
        return Err(refuse("only glTF 2.0 can be read"));
    }
    if let Some(needed) = list(&root, "extensionsRequired").first() {
        return Err(refuse(format!(
            "it needs {}: export without compression",
            needed.as_str().unwrap_or("an extension")
        )));
    }
    let nodes = list(&root, "nodes");
    if nodes.len() > MAX_NODES {
        return Err(refuse("too many nodes"));
    }
    let mut parents = vec![None; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        for child in list(node, "children") {
            let c = index(child).filter(|c| *c < nodes.len());
            *parents
                .get_mut(c.ok_or_else(|| refuse("a node's child is missing"))?)
                .ok_or_else(|| refuse("a node's child is missing"))? = Some(i);
        }
    }
    let extras = &root["asset"]["extras"]["citrustool"];
    let mut out = GltfFile {
        up_z: extras["up"].as_str().map(|u| u == "z"),
        scale: extras["scale"]
            .as_f64()
            .map(|v| v as f32)
            .filter(|v| v.is_finite() && *v > 0.0),
        flip_v: extras["flip_v"].as_bool(),
        ..GltfFile::default()
    };
    // one skeleton: all skins' joints counted together, by name
    let mut bone_of_node = vec![None; nodes.len()];
    for skin in list(&root, "skins") {
        for joint in list(skin, "joints") {
            let j = index(joint)
                .filter(|j| *j < nodes.len())
                .ok_or_else(|| refuse("a skin's joint is missing"))?;
            if bone_of_node[j].is_none() {
                let name = nodes[j]["name"].as_str().unwrap_or_default().to_string();
                let world = node_world(nodes, &parents, j)?;
                bone_of_node[j] = Some(out.bones.len());
                out.bones
                    .push((name, [world[0][3], world[1][3], world[2][3]]));
            }
        }
    }
    let mut total = 0usize;
    for (n, node) in nodes.iter().enumerate() {
        let Some(mesh_at) = index(&node["mesh"]) else {
            continue;
        };
        let source = list(&root, "meshes")
            .get(mesh_at)
            .ok_or_else(|| refuse("a node's mesh is missing"))?;
        let name = node["name"]
            .as_str()
            .or_else(|| source["name"].as_str())
            .unwrap_or_default()
            .to_string();
        let joints_of: Option<Vec<Option<usize>>> = index(&node["skin"])
            .and_then(|s| list(&root, "skins").get(s))
            .map(|skin| {
                list(skin, "joints")
                    .iter()
                    .map(|j| index(j).and_then(|j| bone_of_node.get(j).copied().flatten()))
                    .collect()
            });
        // a skin says where its vertices go; else the node does
        let world = if joints_of.is_none() {
            Some(node_world(nodes, &parents, n)?)
        } else {
            None
        };
        let mut mesh = GltfMesh {
            name,
            source: index(&node["extras"]["citrustool"]["mesh"]),
            ..GltfMesh::default()
        };
        for primitive in list(source, "primitives") {
            join_primitive(
                &root,
                bin,
                primitive,
                joints_of.as_deref(),
                world.as_ref(),
                &mut mesh,
            )?;
        }
        total += mesh.positions.len() + mesh.indices.len();
        if total > MAX_TOTAL {
            return Err(refuse("too many vertices in all"));
        }
        out.meshes.push(mesh);
    }
    Ok(out)
}

fn join_primitive(
    root: &Value,
    bin: &[u8],
    primitive: &Value,
    joints_of: Option<&[Option<usize>]>,
    world: Option<&[[f32; 4]; 3]>,
    mesh: &mut GltfMesh,
) -> Result<(), ModelError> {
    if primitive["mode"].as_u64().unwrap_or(4) != 4 {
        return Err(refuse(format!(
            "{}: only triangle lists are read",
            mesh.name
        )));
    }
    if primitive.get("targets").is_some() {
        return Err(refuse(format!("{}: morph targets are not read", mesh.name)));
    }
    let a = &primitive["attributes"];
    let get = |key: &str, n: usize| -> Result<Option<Vec<Vec<f32>>>, ModelError> {
        index(&a[key])
            .map(|i| accessor(root, bin, i, n))
            .transpose()
    };
    let positions = get("POSITION", 3)?
        .ok_or_else(|| refuse(format!("{}: a primitive has no positions", mesh.name)))?;
    let start = mesh.positions.len();
    if start + positions.len() > MAX_VERTICES {
        return Err(refuse(format!("{}: too many vertices", mesh.name)));
    }
    let count = positions.len();
    for p in &positions {
        let v = [p[0], p[1], p[2]];
        mesh.positions
            .push(world.map_or(v, |w| crate::cgfx::transform(w, v)));
    }
    if let Some(normals) = get("NORMAL", 3)?.filter(|n| n.len() == count) {
        if mesh.normals.len() == start {
            for n in &normals {
                let v = [n[0], n[1], n[2]];
                mesh.normals
                    .push(world.map_or(v, |w| crate::cgfx::rotate(w, v)));
            }
        }
    }
    let colors = match index(&a["COLOR_0"]).and_then(|i| list(root, "accessors").get(i)) {
        Some(c) if c["type"] == "VEC3" => get("COLOR_0", 3)?,
        Some(_) => get("COLOR_0", 4)?,
        None => None,
    };
    if let Some(colors) = colors.filter(|c| c.len() == count) {
        if mesh.colors.len() == start {
            mesh.colors.extend(
                colors
                    .iter()
                    .map(|c| [c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.0)]),
            );
        }
    }
    for set in 0..4 {
        let Some(uv) = get(&format!("TEXCOORD_{set}"), 2)?.filter(|u| u.len() == count) else {
            continue;
        };
        if mesh.uvs.len() <= set {
            mesh.uvs.resize(set + 1, Vec::new());
        }
        if mesh.uvs[set].len() == start {
            mesh.uvs[set].extend(uv.iter().map(|u| [u[0], u[1]]));
        }
    }
    let joints = index(&a["JOINTS_0"])
        .map(|i| accessor_of(root, bin, i, 4, false))
        .transpose()?
        .filter(|j| j.len() == count);
    let weights = get("WEIGHTS_0", 4)?.filter(|w| w.len() == count);
    if let (Some(table), Some(joints), Some(weights)) = (joints_of, joints, weights) {
        if mesh.joints.len() == start {
            for (j, w) in joints.iter().zip(&weights) {
                let mut bones = [None; 4];
                let mut shares = [0.0; 4];
                for e in 0..4 {
                    if w[e] > 0.0 {
                        bones[e] = table.get(j[e] as usize).copied().flatten();
                        if bones[e].is_none() {
                            return Err(refuse(format!(
                                "{}: a vertex names a joint the skin does not have",
                                mesh.name
                            )));
                        }
                        shares[e] = w[e];
                    }
                }
                mesh.joints.push(bones);
                mesh.weights.push(shares);
            }
        }
    }
    let list_of: Vec<u32> = match index(&primitive["indices"]) {
        Some(i) => accessor_of(root, bin, i, 1, false)?
            .iter()
            .map(|v| v[0] as u32)
            .collect(),
        None => (0..count as u32).collect(),
    };
    if mesh.indices.len() + list_of.len() > MAX_INDICES {
        return Err(refuse(format!("{}: too many triangles", mesh.name)));
    }
    if list_of.len() % 3 != 0 {
        return Err(refuse(format!(
            "{}: the triangles do not add up",
            mesh.name
        )));
    }
    if list_of.iter().any(|&v| v as usize >= count) {
        return Err(refuse(format!("{}: an index leaves the mesh", mesh.name)));
    }
    mesh.indices
        .extend(list_of.iter().map(|v| v + start as u32));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cgfx;
    use crate::export::{Format, Options, files};
    use crate::render::Textures;
    use crate::testing;

    #[test]
    fn a_file_nested_without_end_is_refused() {
        // far deeper than any stack
        for (open, close) in [("[", "]"), ("{\"a\":", "}")] {
            let json = [open.repeat(2_000_000), close.repeat(2_000_000)].concat();
            let err = parse(json.as_bytes(), &[]).unwrap_err().to_string();
            assert!(err.contains("recursion limit"), "{err}");
            // also where it is only an extra inside a file that is right otherwise
            let deep = format!(
                "{{\"asset\":{{\"version\":\"2.0\"}},\"extras\":{}1{}}}",
                open.repeat(200),
                close.repeat(200)
            );
            assert!(parse(deep.as_bytes(), &[]).is_err());
        }
    }

    fn exported(format: Format) -> Vec<crate::export::Output> {
        let model = cgfx::models(&testing::cgfx_model()).unwrap().remove(0);
        let options = Options {
            format,
            ..Options::default()
        };
        files(&model, &Textures::default(), &options, &[])
            .unwrap()
            .0
    }

    fn glb_file() -> GltfFile {
        let out = exported(Format::Glb);
        let (json, bin) = glb_parts(&out[0].bytes).unwrap();
        parse(json, bin).unwrap()
    }

    #[test]
    fn what_an_export_writes_comes_back() {
        let model = cgfx::models(&testing::cgfx_model()).unwrap().remove(0);
        let file = glb_file();
        let shown: Vec<_> = model.meshes.iter().filter(|m| m.visible).collect();
        assert_eq!(file.meshes.len(), shown.len());
        for (read, mesh) in file.meshes.iter().zip(&shown) {
            assert_eq!(read.name, mesh.name);
            assert_eq!(read.positions, mesh.positions);
            assert_eq!(read.indices, mesh.indices);
            assert_eq!(read.joints.len(), mesh.joints.len());
        }
        let bone = |j: Option<usize>| j.map(|j| file.bones[j].0.as_str());
        assert_eq!(bone(file.meshes[0].joints[0][0]), Some("arm"));
        assert_eq!(file.up_z, Some(false));
        assert_eq!(file.scale, Some(1.0));
        assert_eq!(file.flip_v, Some(false));
    }

    #[test]
    fn a_text_file_with_its_buffer_reads_the_same() {
        let dir = tempfile::tempdir().unwrap();
        for o in exported(Format::Gltf) {
            std::fs::create_dir_all(dir.path().join(&o.path).parent().unwrap()).unwrap();
            std::fs::write(dir.path().join(&o.path), &o.bytes).unwrap();
        }
        let read = read_file(&dir.path().join("thing.gltf")).unwrap();
        assert_eq!(read, glb_file());
        let glb = dir.path().join("thing.glb");
        std::fs::write(&glb, &exported(Format::Glb)[0].bytes).unwrap();
        assert_eq!(read_file(&glb).unwrap(), glb_file());
    }

    #[test]
    fn a_buffer_elsewhere_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for uri in ["../secret.bin", "/etc/passwd", "data:;base64,AAAA", "C:\\x"] {
            let json = serde_json::json!({
                "asset": {"version": "2.0"},
                "buffers": [{"uri": uri, "byteLength": 4}],
            });
            let file = dir.path().join("a.gltf");
            std::fs::write(&file, json.to_string()).unwrap();
            assert!(read_file(&file).is_err(), "{uri}");
        }
    }

    fn with(change: impl Fn(&mut Value)) -> Result<GltfFile, ModelError> {
        let out = exported(Format::Glb);
        let (json, bin) = glb_parts(&out[0].bytes).unwrap();
        let mut root: Value = serde_json::from_slice(json).unwrap();
        change(&mut root);
        parse(root.to_string().as_bytes(), bin)
    }

    #[test]
    fn what_cannot_be_used_is_refused() {
        let message = |change: &dyn Fn(&mut Value)| with(change).unwrap_err().to_string();
        assert!(message(&|r| r["asset"]["version"] = "1.0".into()).contains("2.0"));
        assert!(
            message(
                &|r| r["extensionsRequired"] = serde_json::json!(["KHR_draco_mesh_compression"])
            )
            .contains("draco")
        );
        assert!(
            message(&|r| r["meshes"][0]["primitives"][0]["mode"] = 5.into())
                .contains("triangle lists")
        );
        assert!(
            message(&|r| r["meshes"][0]["primitives"][0]["targets"] = serde_json::json!([]))
                .contains("morph")
        );
        assert!(
            message(&|r| r["accessors"][0]["count"] = 100000000u64.into()).contains("accessor")
        );
        assert!(
            message(&|r| r["accessors"][0]["sparse"] = serde_json::json!({})).contains("sparse")
        );
        assert!(
            message(&|r| r["nodes"][0]["children"] = serde_json::json!([999])).contains("child")
        );
    }

    #[test]
    fn a_node_moves_a_mesh_without_a_skin_and_not_one_with_a_skin() {
        let plain = |r: &mut Value| {
            for n in r["nodes"].as_array_mut().unwrap() {
                if n.get("mesh").is_some() {
                    n["translation"] = serde_json::json!([10.0, 0.0, 0.0]);
                }
            }
        };
        let file = with(plain).unwrap();
        assert_eq!(
            file.meshes[0].positions,
            glb_file().meshes[0].positions,
            "skinned"
        );
        let file = with(|r| {
            plain(r);
            for n in r["nodes"].as_array_mut().unwrap() {
                n.as_object_mut().unwrap().remove("skin");
            }
        })
        .unwrap();
        let was = glb_file().meshes[0].positions[0][0];
        assert!((file.meshes[0].positions[0][0] - was - 10.0).abs() < 1e-4);
    }

    #[test]
    fn nodes_in_a_circle_are_refused() {
        let r = with(|r| {
            let nodes = r["nodes"].as_array_mut().unwrap();
            nodes[0]["children"] = serde_json::json!([1]);
            nodes[1]["children"] = serde_json::json!([0]);
        });
        assert!(r.is_err());
    }

    #[test]
    fn broken_files_give_errors_not_panics() {
        let out = exported(Format::Glb);
        let good = &out[0].bytes;
        for len in (0..good.len()).step_by(11) {
            if let Ok((json, bin)) = glb_parts(&good[..len]) {
                let _ = parse(json, bin);
            }
        }
        for at in (0..good.len()).step_by(5) {
            let mut bytes = good.clone();
            bytes[at] ^= 0xFF;
            if let Ok((json, bin)) = glb_parts(&bytes) {
                let _ = parse(json, bin);
            }
        }
    }

    #[test]
    fn accessors_must_be_what_they_are_used_as() {
        let message = |change: &dyn Fn(&mut Value)| with(change).unwrap_err().to_string();
        assert!(message(&|r| r["accessors"][0]["type"] = "VEC2".into()).contains("type"));
        assert!(
            message(&|r| {
                let at = r["meshes"][0]["primitives"][0]["indices"].as_u64().unwrap() as usize;
                r["accessors"][at]["componentType"] = 5126.into();
            })
            .contains("type")
        );
        assert!(message(&|r| r["bufferViews"][0]["buffer"] = 1.into()).contains("buffer"));
        assert!(
            message(&|r| {
                let at = r["accessors"][0]["bufferView"].as_u64().unwrap() as usize;
                r["bufferViews"][at]["byteLength"] = 1.into();
            })
            .contains("view")
        );
    }

    #[test]
    fn many_nodes_of_one_mesh_do_not_add_up_without_end() {
        let r = with(|r| {
            let node = r["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n.get("mesh").is_some())
                .unwrap()
                .clone();
            let nodes = r["nodes"].as_array_mut().unwrap();
            for _ in 0..70_000 {
                nodes.push(node.clone());
            }
        });
        assert!(r.unwrap_err().to_string().contains("too many"));
    }

    #[test]
    fn a_primitive_without_weights_leaves_the_mesh_short_of_them() {
        // the import refuses a mesh whose counts differ, so the reader must not pretend
        let file = with(|r| {
            let primitive = r["meshes"][0]["primitives"][0].clone();
            let mut plain = primitive.clone();
            plain["attributes"]
                .as_object_mut()
                .unwrap()
                .remove("JOINTS_0");
            r["meshes"][0]["primitives"]
                .as_array_mut()
                .unwrap()
                .push(plain);
        })
        .unwrap();
        let m = &file.meshes[0];
        assert!(m.joints.len() < m.positions.len());
    }
}
