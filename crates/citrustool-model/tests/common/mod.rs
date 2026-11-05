//! What the official glTF validator and a USD reader would complain about, without either of them.
//! Each check returns its problems as text, so a failing test says what is wrong.

use serde_json::Value;

fn components(kind: &str) -> Option<usize> {
    Some(match kind {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => return None,
    })
}

fn component_size(code: u64) -> Option<usize> {
    Some(match code {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => return None,
    })
}

fn list<'a>(root: &'a Value, key: &str) -> &'a [Value] {
    root[key].as_array().map_or(&[], Vec::as_slice)
}

/// The numbers of an accessor, as `f64`, one list per element.
fn elements(root: &Value, bin: &[u8], index: usize) -> Result<Vec<Vec<f64>>, String> {
    let accessor = list(root, "accessors")
        .get(index)
        .ok_or(format!("accessor {index} does not exist"))?;
    let kind = accessor["type"].as_str().unwrap_or_default();
    let n = components(kind).ok_or(format!("accessor {index}: type {kind}"))?;
    let code = accessor["componentType"].as_u64().unwrap_or(0);
    let size = component_size(code).ok_or(format!("accessor {index}: component {code}"))?;
    let count = accessor["count"].as_u64().unwrap_or(0) as usize;
    let view = list(root, "bufferViews")
        .get(accessor["bufferView"].as_u64().unwrap_or(u64::MAX) as usize)
        .ok_or(format!("accessor {index} has no view"))?;
    let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
    if count * n * size > length {
        return Err(format!("accessor {index} does not fit its view"));
    }
    if offset % size != 0 {
        return Err(format!("accessor {index} is not aligned"));
    }
    let bytes = bin
        .get(offset..offset + length)
        .ok_or(format!("accessor {index}: its view leaves the buffer"))?;
    let read = |at: usize| -> f64 {
        let b = &bytes[at..at + size];
        match code {
            5126 => f32::from_le_bytes(b.try_into().unwrap()) as f64,
            5125 => u32::from_le_bytes(b.try_into().unwrap()) as f64,
            5123 => u16::from_le_bytes(b.try_into().unwrap()) as f64,
            _ => b[0] as f64,
        }
    };
    Ok((0..count)
        .map(|e| (0..n).map(|c| read((e * n + c) * size)).collect())
        .collect())
}

/// The validator's rules that a writer can break.
pub fn gltf_problems(json: &str, bin: &[u8]) -> Vec<String> {
    let root: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(e) => return vec![format!("not JSON: {e}")],
    };
    let mut out = Vec::new();
    if root["asset"]["version"] != "2.0" {
        out.push("asset.version is not 2.0".to_string());
    }
    let buffer = list(&root, "buffers").first();
    if buffer.and_then(|b| b["byteLength"].as_u64()) != Some(bin.len() as u64) {
        out.push("the buffer's length is wrong".to_string());
    }
    for (i, view) in list(&root, "bufferViews").iter().enumerate() {
        let end =
            view["byteOffset"].as_u64().unwrap_or(0) + view["byteLength"].as_u64().unwrap_or(0);
        if end > bin.len() as u64 {
            out.push(format!("view {i} leaves the buffer"));
        }
    }
    for i in 0..list(&root, "accessors").len() {
        if let Err(e) = elements(&root, bin, i) {
            out.push(e);
        }
    }
    let nodes = list(&root, "nodes");
    let mut parents = vec![0; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        for child in list(node, "children") {
            let c = child.as_u64().unwrap_or(u64::MAX) as usize;
            match parents.get_mut(c) {
                Some(p) => *p += 1,
                None => out.push(format!("node {i}: child {c} does not exist")),
            }
            if c == i {
                out.push(format!("node {i} is its own child"));
            }
        }
        let matrix = node.get("matrix").is_some();
        let trs = ["translation", "rotation", "scale"]
            .iter()
            .any(|k| node.get(*k).is_some());
        if matrix && trs {
            out.push(format!("node {i} has both a matrix and TRS"));
        }
        if let Some(q) = node.get("rotation").and_then(Value::as_array) {
            let l: f64 = q.iter().map(|v| v.as_f64().unwrap_or(0.0).powi(2)).sum();
            if q.len() != 4 || (l.sqrt() - 1.0).abs() > 1e-3 {
                out.push(format!("node {i}: the rotation is not a unit quaternion"));
            }
        }
    }
    if let Some(i) = parents.iter().position(|&p| p > 1) {
        out.push(format!("node {i} has two parents"));
    }
    for (s, skin) in list(&root, "skins").iter().enumerate() {
        let joints = list(skin, "joints").len();
        match skin["inverseBindMatrices"].as_u64() {
            Some(a) => match elements(&root, bin, a as usize) {
                Ok(m) => {
                    if m.len() != joints {
                        out.push(format!("skin {s}: {joints} joints, {} matrices", m.len()));
                    }
                    for row in &m {
                        let last = [row[3], row[7], row[11], row[15]];
                        if last != [0.0, 0.0, 0.0, 1.0] {
                            out.push(format!("skin {s}: a matrix is not affine"));
                            break;
                        }
                    }
                }
                Err(e) => out.push(e),
            },
            None => out.push(format!("skin {s} has no matrices")),
        }
    }
    let joint_limit = list(&root, "skins")
        .first()
        .map_or(0, |s| list(s, "joints").len());
    for (m, mesh) in list(&root, "meshes").iter().enumerate() {
        for primitive in list(mesh, "primitives") {
            let a = &primitive["attributes"];
            let get = |key: &str| {
                a[key]
                    .as_u64()
                    .and_then(|i| elements(&root, bin, i as usize).ok())
            };
            let Some(positions) = get("POSITION") else {
                out.push(format!("mesh {m} has no positions"));
                continue;
            };
            if let Some(accessor) = a["POSITION"]
                .as_u64()
                .and_then(|i| list(&root, "accessors").get(i as usize))
            {
                for c in 0..3 {
                    let lo = positions.iter().map(|p| p[c]).fold(f64::MAX, f64::min);
                    let hi = positions.iter().map(|p| p[c]).fold(f64::MIN, f64::max);
                    let wrong = |key: &str, want: f64| {
                        accessor[key][c]
                            .as_f64()
                            .is_none_or(|v| (v - want).abs() > 1e-3)
                    };
                    if wrong("min", lo) || wrong("max", hi) {
                        out.push(format!("mesh {m}: min or max of the positions is wrong"));
                        break;
                    }
                }
            }
            for key in [
                "NORMAL",
                "TANGENT",
                "TEXCOORD_0",
                "COLOR_0",
                "JOINTS_0",
                "WEIGHTS_0",
            ] {
                if let Some(e) = get(key)
                    && e.len() != positions.len()
                {
                    out.push(format!("mesh {m}: {key} has another count"));
                }
            }
            if let Some(normals) = get("NORMAL")
                && normals
                    .iter()
                    .any(|n| ((n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() - 1.0).abs() > 5e-3)
            {
                out.push(format!("mesh {m}: a normal is not of unit length"));
            }
            if let Some(weights) = get("WEIGHTS_0")
                && weights
                    .iter()
                    .any(|w| (w.iter().sum::<f64>() - 1.0).abs() > 5e-3)
            {
                out.push(format!("mesh {m}: weights do not sum to one"));
            }
            if let Some(joints) = get("JOINTS_0")
                && joints
                    .iter()
                    .flatten()
                    .any(|&j| j as usize >= joint_limit.max(1))
            {
                out.push(format!("mesh {m}: a joint is outside the skin"));
            }
            match primitive["indices"]
                .as_u64()
                .and_then(|i| elements(&root, bin, i as usize).ok())
            {
                Some(indices) => {
                    if indices.len() % 3 != 0 {
                        out.push(format!("mesh {m}: the triangles do not add up"));
                    }
                    if indices.iter().any(|i| i[0] as usize >= positions.len()) {
                        out.push(format!("mesh {m}: an index is out of range"));
                    }
                }
                None => out.push(format!("mesh {m} has no indices")),
            }
            let material = primitive["material"].as_u64().unwrap_or(u64::MAX) as usize;
            if material >= list(&root, "materials").len() {
                out.push(format!("mesh {m}: the material does not exist"));
            }
        }
    }
    for (a, animation) in list(&root, "animations").iter().enumerate() {
        let samplers = list(animation, "samplers");
        for sampler in samplers {
            let times = sampler["input"]
                .as_u64()
                .and_then(|i| elements(&root, bin, i as usize).ok());
            let values = sampler["output"]
                .as_u64()
                .and_then(|i| elements(&root, bin, i as usize).ok());
            let (Some(times), Some(values)) = (times, values) else {
                out.push(format!("animation {a}: a sampler cannot be read"));
                continue;
            };
            if times.len() != values.len() {
                out.push(format!("animation {a}: times and values differ"));
            }
            if times.windows(2).any(|t| t[1][0] <= t[0][0]) {
                out.push(format!("animation {a}: times do not rise"));
            }
            let input = &list(&root, "accessors")[sampler["input"].as_u64().unwrap() as usize];
            if input.get("min").is_none() || input.get("max").is_none() {
                out.push(format!("animation {a}: the times lack min and max"));
            }
        }
        for channel in list(animation, "channels") {
            if channel["sampler"].as_u64().unwrap_or(u64::MAX) as usize >= samplers.len() {
                out.push(format!("animation {a}: a channel lacks its sampler"));
            }
            let node = channel["target"]["node"].as_u64().unwrap_or(u64::MAX) as usize;
            let Some(node) = nodes.get(node) else {
                out.push(format!("animation {a}: a channel lacks its node"));
                continue;
            };
            if node.get("matrix").is_some() {
                out.push(format!("animation {a}: a target node has a matrix"));
            }
        }
    }
    out
}

/// What keeps a `.usda` from loading: unbalanced brackets, or a link to a prim that is not there.
pub fn usda_problems(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !text.starts_with("#usda 1.0") {
        out.push("the header is missing".to_string());
    }
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut in_asset = false;
    for c in text.chars() {
        match c {
            '"' if !in_asset => in_string = !in_string,
            '@' if !in_string => in_asset = !in_asset,
            _ if in_string || in_asset => {}
            '{' | '(' | '[' => stack.push(c),
            '}' | ')' | ']' => {
                let want = match c {
                    '}' => '{',
                    ')' => '(',
                    _ => '[',
                };
                if stack.pop() != Some(want) {
                    out.push(format!("an unmatched {c}"));
                }
            }
            _ => {}
        }
    }
    if !stack.is_empty() || in_string || in_asset {
        out.push("something is left open".to_string());
    }
    // the prims by path, from the nesting of `def` and braces
    let mut paths = std::collections::HashSet::new();
    let mut scope: Vec<Option<String>> = Vec::new();
    let mut pending: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("def ") {
            pending = line.split('"').nth(1).map(str::to_string);
        }
        if line == "{" {
            scope.push(pending.take());
            let path: Vec<&str> = scope.iter().flatten().map(String::as_str).collect();
            paths.insert(format!("/{}", path.join("/")));
        } else if line == "}" {
            scope.pop();
        } else if line.ends_with('{') && line.contains("def ") {
            scope.push(pending.take());
            let path: Vec<&str> = scope.iter().flatten().map(String::as_str).collect();
            paths.insert(format!("/{}", path.join("/")));
        }
    }
    for part in text.split('<').skip(1) {
        let Some(link) = part.split('>').next() else {
            continue;
        };
        let prim = link.split('.').next().unwrap_or(link);
        if !paths.contains(prim) {
            out.push(format!("a link to {prim}, which is not there"));
        }
    }
    let default = text
        .split("defaultPrim = \"")
        .nth(1)
        .and_then(|t| t.split('"').next());
    if default.is_none_or(|d| !paths.contains(&format!("/{d}"))) {
        out.push("defaultPrim is not there".to_string());
    }
    out
}
