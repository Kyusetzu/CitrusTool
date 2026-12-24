//! The neutral form of a model: what the renderer and the exports work from.

/// One model of a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub name: String,
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub bones: Vec<Bone>,
    /// In a joined model: the first mesh of each model it was made of, so that an animation's
    /// "mesh 0" means each one's first. Empty otherwise.
    pub parts: Vec<usize>,
    /// What of the model is not read or not checked ("materials: not read yet"), to show with it.
    pub notes: Vec<String>,
}

/// One part of a model with one material: triangles in the model's bind pose.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    /// The name of the node it hangs on (what a game shows and hides), else "mesh N".
    pub name: String,
    pub material: usize,
    pub visible: bool,
    /// Drawn in this order within a layer.
    pub priority: u8,
    pub positions: Vec<[f32; 3]>,
    /// Empty when the mesh has none; so for the others.
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: [Vec<[f32; 2]>; 3],
    /// Up to four bones per vertex (indices into [`Model::bones`]) and their weights.
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// Vertices on a bone scaled to nothing, which the bind pose has collapsed: where they are in
    /// that bone's space, so that an animation can bring them back.
    pub collapsed: Vec<Collapsed>,
}

/// See [`Mesh::collapsed`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Collapsed {
    pub vertex: u32,
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

/// One bone of the skeleton. Parents come before their children.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub scale: [f32; 3],
    /// Radians, applied X, then Y, then Z.
    pub rotation: [f32; 3],
    pub translation: [f32; 3],
    /// From the bone's space to the model's, rows of three by four.
    pub world: [[f32; 4]; 3],
    pub inverse: [[f32; 4]; 3],
    /// Segment scale compensation: it takes on its parent's place, not its parent's scale.
    pub compensate: bool,
    /// The bone's flag word as the file holds it, for showing; only `compensate` is acted on.
    pub flags: u32,
    /// How the game turns the bone towards the camera; shown, not drawn.
    pub billboard: Billboard,
}

/// How a bone faces the camera (the CGFX bone's billboard mode).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Billboard {
    #[default]
    Off,
    World,
    WorldViewpoint,
    Screen,
    ScreenViewpoint,
    YAxial,
    YAxialViewpoint,
}

impl Billboard {
    /// The mode for the file's number; numbers it does not know are off.
    pub fn from_code(code: u32) -> Billboard {
        match code {
            1 => Billboard::World,
            2 => Billboard::WorldViewpoint,
            3 => Billboard::Screen,
            4 => Billboard::ScreenViewpoint,
            5 => Billboard::YAxial,
            6 => Billboard::YAxialViewpoint,
            _ => Billboard::Off,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Billboard::Off => "off",
            Billboard::World => "world",
            Billboard::WorldViewpoint => "world viewpoint",
            Billboard::Screen => "screen",
            Billboard::ScreenViewpoint => "screen viewpoint",
            Billboard::YAxial => "Y axial",
            Billboard::YAxialViewpoint => "Y axial viewpoint",
        }
    }
}

/// How a texture's edge continues.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Wrap {
    ClampToEdge,
    ClampToBorder,
    #[default]
    Repeat,
    Mirror,
}

/// How a texture coordinate is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mapping {
    /// From the mesh's UV set.
    #[default]
    Uv,
    /// A reflection cube from the camera.
    CubeEnvironment,
    /// A reflection sphere from the camera.
    SphereEnvironment,
    /// Projected from a camera.
    Projection,
    Shadow,
    ShadowBox,
}

/// What a texture is used for, as read from the material.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MapRole {
    #[default]
    /// The surface's colour.
    Base,
    /// A second or third colour layer on top.
    Detail,
    /// Normals, from the material's bump setting.
    Normal,
    /// Tangent-space tangents, from the material's bump setting.
    Tangent,
    /// A reflection (sphere or cube).
    Environment,
    /// Projected from a camera.
    Projection,
    Shadow,
    /// Only its alpha is used, as a mask.
    Mask,
    /// Added on top: light the surface gives by itself.
    Emission,
}

impl MapRole {
    pub fn word(self) -> &'static str {
        match self {
            MapRole::Base => "Base colour",
            MapRole::Detail => "Detail",
            MapRole::Normal => "Normal",
            MapRole::Tangent => "Tangent",
            MapRole::Environment => "Environment",
            MapRole::Projection => "Projection",
            MapRole::Shadow => "Shadow",
            MapRole::Mask => "Mask",
            MapRole::Emission => "Emission",
        }
    }
}

/// One of a material's three texture units.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextureMap {
    pub texture: String,
    pub role: MapRole,
    pub mapping: Mapping,
    /// Which of the mesh's UV sets.
    pub uv_set: usize,
    /// Which of the material's three texture coordinates the unit takes: the transform below is
    /// that coordinate's, so two units may share one.
    pub coordinate: usize,
    pub scale: [f32; 2],
    pub rotation: f32,
    pub translation: [f32; 2],
    /// The tool that made it, whose formula turns the three above into the matrix: 0 Maya,
    /// 1 Softimage, 2 3ds Max, [`TextureMap::GAME_FREAK`] the GF models'.
    pub transform_style: u32,
    /// The transform above as the game's tool computed it: two rows of three (u, v, 1).
    pub matrix: [[f32; 3]; 2],
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    pub linear_mag: bool,
    pub linear_min: bool,
    pub linear_mip: bool,
}

/// Where a combiner stage takes a value from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    /// The vertex colour after vertex lighting.
    #[default]
    Primary,
    FragmentPrimary,
    FragmentSecondary,
    Texture(u8),
    PreviousBuffer,
    Constant,
    Previous,
}

pub use citrustool_texture::combine::{Combine, Operand};

/// One of the six fragment stages.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stage {
    pub color_sources: [Source; 3],
    pub alpha_sources: [Source; 3],
    pub color_operands: [Operand; 3],
    pub alpha_operands: [Operand; 3],
    pub color_combine: Combine,
    pub alpha_combine: Combine,
    pub color_scale: f32,
    pub alpha_scale: f32,
    pub constant: [f32; 4],
    /// Which of the material's colours `constant` is: 0–5 its constants, then 6 emission, 7 ambient,
    /// 8 diffuse, 9 specular 0, 10 specular 1.
    pub constant_source: usize,
    /// Whether the stage after this one sees this stage in its buffer.
    pub buffer_color: bool,
    pub buffer_alpha: bool,
}

/// A comparison of the alpha test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlphaTest {
    #[default]
    Off,
    Never,
    Always,
    Equal(u8),
    NotEqual(u8),
    Less(u8),
    LessEqual(u8),
    Greater(u8),
    GreaterEqual(u8),
}

/// A blend factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Factor {
    Zero,
    #[default]
    One,
    SrcColor,
    OneMinusSrcColor,
    DstColor,
    OneMinusDstColor,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstAlpha,
    OneMinusDstAlpha,
    ConstantColor,
    OneMinusConstantColor,
    ConstantAlpha,
    OneMinusConstantAlpha,
    SrcAlphaSaturate,
}

/// How a pixel joins what is behind it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Blend {
    pub enabled: bool,
    pub src: Factor,
    pub dst: Factor,
    pub src_alpha: Factor,
    pub dst_alpha: Factor,
    /// 0 add, 1 subtract (source − target), 2 reverse subtract, 3 min, 4 max.
    pub equation: u8,
    pub alpha_equation: u8,
    pub color: [f32; 4],
}

/// Which faces are not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cull {
    Never,
    Front,
    #[default]
    Back,
    Always,
}

/// A lookup table a material's fragment light reads through.
#[derive(Debug, Clone, PartialEq)]
pub struct LightTable {
    /// The table's key: "sampler/table", found in the file or elsewhere in the project.
    pub key: String,
    /// What indexes it: 0 N·H, 1 V·H, 2 N·V, 3 L·N, 4 L·spot, 5 phi.
    pub input: u8,
    pub scale: f32,
}

/// The fragment light's tables, those the material switches on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightTables {
    pub reflection: [Option<LightTable>; 3],
    pub distribution0: Option<LightTable>,
    pub distribution1: Option<LightTable>,
    pub fresnel: Option<LightTable>,
    /// Which alpha the fresnel table feeds: 1 primary, 2 secondary, 3 both.
    pub fresnel_selector: u8,
    /// No highlight on faces turned away from the light.
    pub clamp_highlight: bool,
    /// Whether each highlight is weakened by how light and viewer stand to the surface.
    pub geometric: [bool; 2],
}

/// A material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Material {
    pub name: String,
    pub emission: [f32; 4],
    pub ambient: [f32; 4],
    pub diffuse: [f32; 4],
    pub specular: [f32; 4],
    pub specular2: [f32; 4],
    /// Up to three maps, by texture unit.
    pub maps: [Option<TextureMap>; 3],
    pub stages: [Stage; 6],
    /// What the combiner buffer holds before the first stage.
    pub buffer_color: [f32; 4],
    pub fragment_lighting: bool,
    pub vertex_lighting: bool,
    pub hemisphere_lighting: bool,
    /// Whether the scene's fog colours it.
    pub fog: bool,
    pub tables: LightTables,
    pub alpha_test: AlphaTest,
    pub blend: Blend,
    pub depth_test: bool,
    pub depth_write: bool,
    pub cull: Cull,
    /// 0 opaque, 1 translucent, 2 additive, 3 subtractive: which pass draws it.
    pub layer: u8,
}

impl Mesh {
    /// The triangles in this mesh.
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// Whether any vertex hangs on a bone.
    pub fn skinned(&self) -> bool {
        !self.joints.is_empty()
    }
}

impl Model {
    /// The lowest and highest point of the visible meshes, or `None` without any point.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        bounds_of(self.meshes.iter())
    }

    /// The same for the parts the game shows from the start.
    pub fn bounds_of_visible(&self) -> Option<([f32; 3], [f32; 3])> {
        bounds_of(self.meshes.iter().filter(|m| m.visible))
    }

    /// The keys of the light tables its materials use, once each, in order.
    pub fn table_keys(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in &self.materials {
            let t = &m.tables;
            for table in t
                .reflection
                .iter()
                .chain([&t.distribution0, &t.distribution1, &t.fresnel])
                .flatten()
            {
                if !out.contains(&table.key) {
                    out.push(table.key.clone());
                }
            }
        }
        out
    }

    /// The names of the textures its materials use, once each, in order.
    pub fn texture_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for map in self.materials.iter().flat_map(|m| m.maps.iter().flatten()) {
            if !out.contains(&map.texture) {
                out.push(map.texture.clone());
            }
        }
        out
    }
}

fn bounds_of<'a>(meshes: impl Iterator<Item = &'a Mesh>) -> Option<([f32; 3], [f32; 3])> {
    let mut out: Option<([f32; 3], [f32; 3])> = None;
    for p in meshes.flat_map(|m| &m.positions) {
        let (lo, hi) = out.get_or_insert((*p, *p));
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    out
}

impl Model {
    /// Several models as one, to see or export a whole file: each keeps its own parts and bones.
    pub fn joined(name: &str, models: &[Model]) -> Model {
        let mut out = Model {
            name: name.to_string(),
            ..Model::default()
        };
        for model in models {
            let (materials, bones) = (out.materials.len(), out.bones.len());
            out.parts.push(out.meshes.len());
            for note in &model.notes {
                if !out.notes.contains(note) {
                    out.notes.push(note.clone());
                }
            }
            out.materials.extend(model.materials.iter().cloned());
            out.bones.extend(model.bones.iter().cloned().map(|mut b| {
                b.parent = b.parent.map(|p| p + bones);
                b
            }));
            out.meshes.extend(model.meshes.iter().cloned().map(|mut m| {
                m.material += materials;
                for j in m.joints.iter_mut().flatten() {
                    *j = j.saturating_add(bones as u16);
                }
                m
            }));
        }
        out
    }
}

impl TextureMap {
    /// The way the models of Pokemon Sun to Ultra Moon turn their textures: scaled and moved first,
    /// then turned about (-0.5, -0.5). No file holds this number.
    pub const GAME_FREAK: u32 = u32::MAX;

    /// The matrix for its scale, rotation and translation, by the formula of the tool it came from.
    pub fn computed_matrix(&self) -> [[f32; 3]; 2] {
        let [sx, sy] = self.scale;
        let [tx, ty] = self.translation;
        let (sa, ca) = self.rotation.sin_cos();
        if self.transform_style == Self::GAME_FREAK {
            let (x, y) = (0.5 - sx * tx, 0.5 - sy * ty);
            return [
                [sx * ca, -sy * sa, ca * x - sa * y - 0.5],
                [sx * sa, sy * ca, sa * x + ca * y - 0.5],
            ];
        }
        let (x, y) = match self.transform_style {
            1 => (sx * (-ca * tx - sa * ty), sy * (sa * tx - ca * ty)),
            2 => (
                sx * ca * (-tx - 0.5) - sx * sa * (ty - 0.5) + 0.5,
                sy * sa * (-tx - 0.5) + sy * ca * (ty - 0.5) + 0.5,
            ),
            _ => (
                sx * (0.5 * sa - 0.5 * ca + 0.5 - tx),
                sy * (-0.5 * sa - 0.5 * ca + 0.5 - ty),
            ),
        };
        [[sx * ca, -sx * sa, x], [sy * sa, sy * ca, y]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_models_keep_their_links_inside() {
        let one = Model {
            name: "a".into(),
            parts: Vec::new(),
            notes: Vec::new(),
            materials: vec![Material::default()],
            bones: vec![
                Bone::default(),
                Bone {
                    parent: Some(0),
                    ..Bone::default()
                },
            ],
            meshes: vec![Mesh {
                material: 0,
                joints: vec![[1, 0, 0, 0]],
                ..Mesh::default()
            }],
        };
        let both = Model::joined("all", &[one.clone(), one]);
        assert_eq!(both.name, "all");
        assert_eq!(both.materials.len(), 2);
        assert_eq!(both.bones[3].parent, Some(2));
        assert_eq!(both.meshes[1].material, 1);
        assert_eq!(both.meshes[1].joints[0][0], 3);
        assert_eq!(both.meshes[0].joints[0][0], 1);
    }
}
