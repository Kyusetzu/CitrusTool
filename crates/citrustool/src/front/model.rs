//! What every front end of CitrusTool-Model shows the same way: facts about a model, what its
//! materials hold, and the texts of an export.

use std::fmt::Write;
use std::path::Path;

use citrustool_model::export::Report;
use citrustool_model::import::{ImportReport, Level};
use citrustool_model::project::BatchReport;
use citrustool_model::render::Textures;
use citrustool_model::scene::{
    Combine, Mapping, Material, Model, Operand, Source, Stage, TextureMap, Wrap,
};

use crate::front::text::count;

/// "3 meshes · 700 triangles · 21 bones · 4 textures".
pub fn facts(model: &Model) -> String {
    let triangles: usize = model.meshes.iter().map(|m| m.triangles()).sum();
    let mut parts = vec![
        count(model.meshes.len(), "mesh", "meshes"),
        count(triangles, "triangle", "triangles"),
    ];
    if !model.bones.is_empty() {
        parts.push(count(model.bones.len(), "bone", "bones"));
    }
    parts.push(count(model.texture_names().len(), "texture", "textures"));
    parts.join(" · ")
}

/// The texture names of `model` that were found nowhere.
pub fn missing_textures(model: &Model, textures: &Textures) -> Vec<String> {
    model
        .texture_names()
        .into_iter()
        .filter(|n| !textures.map.contains_key(n))
        .collect()
}

pub fn wrap_word(wrap: Wrap) -> &'static str {
    match wrap {
        Wrap::ClampToEdge => "clamp",
        Wrap::ClampToBorder => "border",
        Wrap::Repeat => "repeat",
        Wrap::Mirror => "mirror",
    }
}

pub fn mapping_word(mapping: Mapping) -> &'static str {
    match mapping {
        Mapping::Uv => "UV",
        Mapping::CubeEnvironment => "cube reflection",
        Mapping::SphereEnvironment => "sphere reflection",
        Mapping::Projection => "projection",
        Mapping::Shadow => "shadow",
        Mapping::ShadowBox => "shadow box",
    }
}

/// "Base colour: fish · UV set 0 · mirror × clamp · linear · scale 2 × 1".
pub fn map_line(map: &TextureMap) -> String {
    let mut line = format!("{}: {} · ", map.role.word(), map.texture);
    if map.mapping == Mapping::Uv {
        let _ = write!(line, "UV set {}", map.uv_set);
    } else {
        line.push_str(mapping_word(map.mapping));
    }
    let _ = write!(
        line,
        " · {} × {} · {}",
        wrap_word(map.wrap_u),
        wrap_word(map.wrap_v),
        if map.linear_mag { "linear" } else { "nearest" }
    );
    if map.scale != [1.0, 1.0] {
        let _ = write!(line, " · scale {} × {}", map.scale[0], map.scale[1]);
    }
    if map.rotation != 0.0 {
        let _ = write!(line, " · rotated {:.1}°", map.rotation.to_degrees());
    }
    if map.translation != [0.0, 0.0] {
        let _ = write!(
            line,
            " · moved {} × {}",
            map.translation[0], map.translation[1]
        );
    }
    line
}

/// "translucent · alpha test · lit through 2 tables".
pub fn material_line(m: &Material) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(
        match m.layer {
            0 => "opaque",
            1 => "translucent",
            2 => "additive",
            _ => "subtractive",
        }
        .to_string(),
    );
    if m.blend.enabled {
        parts.push("blended".into());
    }
    if m.alpha_test != Default::default() {
        parts.push("alpha test".into());
    }
    if m.fragment_lighting {
        let t = &m.tables;
        let tables = t
            .reflection
            .iter()
            .chain([&t.distribution0, &t.distribution1, &t.fresnel])
            .flatten()
            .count();
        parts.push(if tables == 0 {
            "lit".to_string()
        } else {
            format!("lit through {}", count(tables, "table", "tables"))
        });
    }
    parts.join(" · ")
}

/// A combiner's input as a word: "1-map1.a".
fn source_word(s: Source, o: Operand) -> String {
    let name = match s {
        Source::Primary => "vertex".to_string(),
        Source::FragmentPrimary => "light".to_string(),
        Source::FragmentSecondary => "highlight".to_string(),
        Source::Texture(t) => format!("map{}", t + 1),
        Source::PreviousBuffer => "buffer".to_string(),
        Source::Constant => "constant".to_string(),
        Source::Previous => "previous".to_string(),
    };
    let channel = match o.channel {
        1 => ".a",
        2 => ".r",
        3 => ".g",
        4 => ".b",
        _ => "",
    };
    format!("{}{name}{channel}", if o.invert { "1-" } else { "" })
}

/// "1: rgb Modulate(map1, vertex) ×1 · a Replace(map1) ×1".
pub fn stage_line(n: usize, s: &Stage) -> String {
    let parts = |sources: &[Source; 3], ops: &[Operand; 3], combine: Combine| {
        let used = match combine {
            Combine::Replace => 1,
            Combine::Interpolate | Combine::MultAdd | Combine::AddMult => 3,
            _ => 2,
        };
        let inputs: Vec<String> = (0..used).map(|i| source_word(sources[i], ops[i])).collect();
        format!("{combine:?}({})", inputs.join(", "))
    };
    format!(
        "{}: rgb {} ×{} · a {} ×{}",
        n + 1,
        parts(&s.color_sources, &s.color_operands, s.color_combine),
        s.color_scale,
        parts(&s.alpha_sources, &s.alpha_operands, s.alpha_combine),
        s.alpha_scale
    )
}

/// What of a model is not read or not checked, as one line ("materials: not read yet"); None
/// when all of it is.
pub fn notes_line(model: &Model) -> Option<String> {
    (!model.notes.is_empty()).then(|| model.notes.join("; "))
}

/// A model's full description, as `model info` prints it.
pub fn describe(model: &Model, textures: &Textures) -> String {
    let mut out = format!("{}: {}\n", model.name, facts(model));
    for note in &model.notes {
        let _ = writeln!(out, "  {note}");
    }
    for m in &model.meshes {
        let material = model
            .materials
            .get(m.material)
            .map_or("?", |x| x.name.as_str());
        let hidden = if m.visible {
            ""
        } else {
            ", hidden by the game"
        };
        let _ = writeln!(
            out,
            "  mesh {}: {}, {}, material {material}{hidden}",
            m.name,
            count(m.positions.len(), "vertex", "vertices"),
            count(m.triangles(), "triangle", "triangles"),
        );
    }
    for m in &model.materials {
        let _ = writeln!(out, "  material {}: {}", m.name, material_line(m));
        for map in m.maps.iter().flatten() {
            let _ = writeln!(out, "    {}", map_line(map));
        }
        for (n, stage) in m.stages.iter().enumerate() {
            if stage.color_combine != Combine::Replace
                || stage.color_sources[0] != Source::Previous
                || stage.alpha_combine != Combine::Replace
                || stage.alpha_sources[0] != Source::Previous
            {
                let _ = writeln!(out, "    stage {}", stage_line(n, stage));
            }
        }
    }
    let missing = missing_textures(model, textures);
    if !missing.is_empty() {
        let _ = writeln!(out, "  textures found nowhere: {}", missing.join(", "));
    }
    out
}

/// "Exported 4 files to DIR", and what was not found.
pub fn export_summary(report: &Report, folder: &Path) -> String {
    let mut out = format!(
        "Exported {} to {}\n",
        count(report.written.len(), "file", "files"),
        folder.display()
    );
    if !report.missing.is_empty() {
        let _ = writeln!(out, "Textures found nowhere: {}", report.missing.join(", "));
    }
    out
}

/// "Exported 3 models (12 files) to DIR", and what could not be.
pub fn batch_summary(report: &BatchReport, folder: &Path) -> String {
    let mut out = format!(
        "Exported {} ({}) to {}\n",
        count(report.models, "model", "models"),
        count(report.files, "file", "files"),
        folder.display()
    );
    for (file, why) in &report.failed {
        let _ = writeln!(out, "Not exported: {file}: {why}");
    }
    if !report.missing.is_empty() {
        let _ = writeln!(
            out,
            "{} found nowhere (a game fills some at runtime)",
            count(report.missing.len(), "texture", "textures")
        );
    }
    out
}

/// "1280x720" as width and height.
pub fn parse_size(text: &str) -> Option<(usize, usize)> {
    let (w, h) = text.split_once(['x', 'X', '×'])?;
    let (w, h): (usize, usize) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    ((1..=8192).contains(&w) && (1..=8192).contains(&h)).then_some((w, h))
}

/// What an import did, for a person. Shared by the app and the command line.
pub fn import_summary(report: &ImportReport) -> String {
    let mut out = String::new();
    for m in &report.done {
        let how = match m.level {
            Level::InPlace => "fits in place".to_string(),
            Level::Appended(n) => format!("the file grows by {n} bytes"),
            Level::Hidden => "no triangles left: it is hidden".to_string(),
        };
        out.push_str(&format!(
            "{}: {} to {} vertices, {} to {} triangles; {how}\n",
            m.name, m.vertices.0, m.vertices.1, m.triangles.0, m.triangles.1
        ));
        for note in &m.notes {
            out.push_str(&format!("  {note}\n"));
        }
    }
    for (name, why) in &report.refused {
        out.push_str(&format!("{name}: refused, {why}\n"));
    }
    if !report.untouched.is_empty() {
        out.push_str(&format!(
            "Not in the file, and staying as they are: {}\n",
            report.untouched.join(", ")
        ));
    }
    for note in &report.notes {
        out.push_str(&format!("{note}\n"));
    }
    if report
        .done
        .iter()
        .any(|m| matches!(m.level, Level::Appended(_)))
    {
        out.push_str("Whether the game takes a grown BCH is not tested yet.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_typed() {
        assert_eq!(parse_size("1280x720"), Some((1280, 720)));
        assert_eq!(parse_size("64 X 32"), Some((64, 32)));
        assert_eq!(parse_size("0x720"), None);
        assert_eq!(parse_size("wide"), None);
    }

    #[test]
    fn a_grown_file_carries_the_caution() {
        let mesh = |level| citrustool_model::import::MeshReport {
            name: "m".into(),
            vertices: (3, 3),
            triangles: (1, 1),
            level,
            notes: vec![],
        };
        let mut report = ImportReport::default();
        report.done.push(mesh(Level::InPlace));
        let plain = import_summary(&report);
        assert!(!plain.contains("not tested yet"), "{plain}");
        report.done.push(mesh(Level::Appended(0x80)));
        let grown = import_summary(&report);
        assert!(
            grown.contains("Whether the game takes a grown BCH is not tested yet"),
            "{grown}"
        );
    }

    #[test]
    fn what_is_not_read_shows_with_the_model() {
        let mut model = Model {
            name: "thing".into(),
            ..Model::default()
        };
        assert_eq!(notes_line(&model), None);
        let none = describe(&model, &Textures::default());
        model.notes = vec![
            "materials: not read yet".into(),
            "skinned positions: not checked".into(),
        ];
        let line = notes_line(&model).unwrap();
        assert_eq!(
            line,
            "materials: not read yet; skinned positions: not checked"
        );
        let text = describe(&model, &Textures::default());
        assert!(text.contains("  materials: not read yet\n"), "{text}");
        assert!(
            text.contains("  skinned positions: not checked\n"),
            "{text}"
        );
        assert!(!none.contains("not read yet"));
    }
}
