//! The software renderer: draws a model into an image with no GPU, so the same picture comes out
//! in the GUI, on the command line and in tests. Triangles are clipped at the near plane and filled
//! with perspective-correct attributes in bands, one per CPU core, in the game's draw order
//! (opaque, then translucent layers). "Material" shading runs the material's own six PICA200
//! combiner stages; the other modes are the usual viewer diagnostics.

use std::collections::{HashMap, HashSet};

use citrustool_texture::combine::{combine, input};
use citrustool_texture::pica::Rgba;

use crate::cgfx::Lut;
use crate::fog::Fog;

use crate::scene::{
    AlphaTest, Combine, Cull, Factor, LightTable, MapRole, Mapping, Material, Mesh, Model, Source,
    Stage, TextureMap, Wrap,
};

/// A texture with its mip levels, largest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub levels: Vec<Rgba>,
}

/// The textures found for a model, by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Textures {
    pub map: HashMap<String, Texture>,
    /// The light tables found for it, by "sampler/table".
    pub luts: HashMap<String, Lut>,
}

/// How surfaces are coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shading {
    /// As the game: the material's combiner stages, lit by the viewer's light.
    #[default]
    Material,
    /// The base colour map, lit.
    Textured,
    /// The base colour map, not lit.
    Unlit,
    /// Plain grey clay, lit: the shape alone.
    Clay,
    /// Only the wireframe, over the background.
    Wireframe,
    /// World normals as colours.
    Normals,
    /// A checker through the UV set.
    UvChecker,
    /// The UV set as red and green.
    UvColors,
    /// The vertex colours.
    VertexColors,
    /// Each bone in its own hue, by weight.
    BoneWeights,
    /// Near white, far black.
    Depth,
    /// One map's own picture (by unit) unlit, through one channel.
    Map(u8),
}

impl Shading {
    /// The modes that need no choice of map.
    pub const ALL: [Shading; 11] = [
        Shading::Material,
        Shading::Textured,
        Shading::Unlit,
        Shading::Clay,
        Shading::Wireframe,
        Shading::Normals,
        Shading::UvChecker,
        Shading::UvColors,
        Shading::VertexColors,
        Shading::BoneWeights,
        Shading::Depth,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Shading::Material => "Material",
            Shading::Textured => "Textured",
            Shading::Unlit => "Unlit",
            Shading::Clay => "Clay",
            Shading::Wireframe => "Wireframe",
            Shading::Normals => "Normals",
            Shading::UvChecker => "UV checker",
            Shading::UvColors => "UV colours",
            Shading::VertexColors => "Vertex colours",
            Shading::BoneWeights => "Bone weights",
            Shading::Depth => "Depth",
            Shading::Map(0) => "Map 1",
            Shading::Map(1) => "Map 2",
            Shading::Map(_) => "Map 3",
        }
    }

    /// The name the command line takes.
    pub fn key(self) -> &'static str {
        match self {
            Shading::Material => "material",
            Shading::Textured => "textured",
            Shading::Unlit => "unlit",
            Shading::Clay => "clay",
            Shading::Wireframe => "wireframe",
            Shading::Normals => "normals",
            Shading::UvChecker => "uv-checker",
            Shading::UvColors => "uv-colors",
            Shading::VertexColors => "vertex-colors",
            Shading::BoneWeights => "bone-weights",
            Shading::Depth => "depth",
            Shading::Map(0) => "map1",
            Shading::Map(1) => "map2",
            Shading::Map(_) => "map3",
        }
    }

    pub fn parse(text: &str) -> Option<Shading> {
        Shading::ALL
            .into_iter()
            .chain([Shading::Map(0), Shading::Map(1), Shading::Map(2)])
            .find(|s| s.key().eq_ignore_ascii_case(text))
    }
}

/// How textures are sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// What the material asks for.
    #[default]
    Material,
    Nearest,
    Bilinear,
    /// Bilinear between two mip levels.
    Trilinear,
}

/// What alpha does.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AlphaMode {
    /// The material's alpha test and blending.
    #[default]
    Material,
    /// Everything solid (the alpha channel of many game textures is a mask for something else).
    Opaque,
    /// Cut out below this level.
    Cutout(f32),
    /// Everything blended by alpha.
    Blend,
}

/// Which faces to leave out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Culling {
    #[default]
    Material,
    TwoSided,
    Back,
    Front,
}

/// What is behind the model.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Background {
    Solid([f32; 3]),
    #[default]
    Gradient,
    /// The checker of an image editor; the picture stays opaque.
    Checker,
    /// No background: alpha 0 in the image.
    Transparent,
}

/// Which channels a picture shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Channel {
    #[default]
    Rgb,
    Red,
    Green,
    Blue,
    Alpha,
}

/// A way of projecting.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Projection {
    /// With this vertical field of view, in degrees.
    Perspective(f32),
    #[default]
    Orthographic,
}

/// Everything that changes how a model is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub shading: Shading,
    pub channel: Channel,
    pub wireframe: bool,
    pub skeleton: bool,
    pub normals: bool,
    pub grid: bool,
    pub axes: bool,
    pub bounds: bool,
    pub projection: Projection,
    /// Radians around the up axis, and above the horizon.
    pub light_yaw: f32,
    pub light_pitch: f32,
    pub light_color: [f32; 3],
    /// A file's hemisphere light in place of the viewer's sky and ground.
    pub hemisphere: Option<Hemisphere>,
    pub light_strength: f32,
    pub ambient: f32,
    /// The light comes from the camera.
    pub headlight: bool,
    pub specular: bool,
    /// How strong highlights are: the game sets this per scene, in its light's own colour.
    pub highlight: f32,
    pub normal_maps: bool,
    pub environment_maps: bool,
    /// Shape the light through the material's own tables, as the game does.
    pub game_lighting: bool,
    /// The scene's fog, over the materials that ask for it; over all of a model where none does.
    /// Mario Kart 7's courses come with fogs, and no material of theirs asks.
    pub fog: Option<Fog>,
    pub filter: Filter,
    pub mip_bias: f32,
    pub alpha: AlphaMode,
    pub culling: Culling,
    pub background: Background,
    /// Pixels drawn per pixel shown, across: 1 to 4.
    pub antialias: usize,
    pub gamma: f32,
    pub exposure: f32,
    pub uv_set: usize,
    /// Meshes not to draw, by index.
    pub hidden: HashSet<usize>,
    /// Draw meshes the game keeps hidden until it needs them.
    pub show_hidden: bool,
    pub apply_uv_transforms: bool,
    /// What the viewer points at: drawn over the picture in [`FOCUS_COLOR`].
    pub focus: Option<Focus>,
}

/// A part of the model to point at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Its link to its parent and its mark, thicker, when the skeleton is shown.
    Bone(usize),
    /// A wireframe over the meshes of this material.
    Material(usize),
}

/// The colour of what [`Settings::focus`] points at.
pub const FOCUS_COLOR: [f32; 4] = [0.55, 1.0, 0.3, 1.0];

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            shading: Shading::Material,
            channel: Channel::Rgb,
            wireframe: false,
            skeleton: false,
            normals: false,
            grid: true,
            axes: false,
            bounds: false,
            projection: Projection::Perspective(35.0),
            hemisphere: None,
            light_yaw: 0.6,
            light_pitch: 0.8,
            light_color: [1.0, 1.0, 1.0],
            light_strength: 1.0,
            ambient: 0.6,
            headlight: false,
            specular: true,
            highlight: 0.3,
            normal_maps: true,
            environment_maps: true,
            game_lighting: true,
            fog: None,
            filter: Filter::Material,
            mip_bias: 0.0,
            alpha: AlphaMode::Material,
            culling: Culling::Material,
            background: Background::Gradient,
            antialias: 2,
            gamma: 1.0,
            exposure: 1.0,
            uv_set: 0,
            hidden: HashSet::new(),
            show_hidden: false,
            apply_uv_transforms: true,
            focus: None,
        }
    }
}

/// An orbiting camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

/// A hemisphere light: one colour from above, another from below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hemisphere {
    pub ground: [f32; 3],
    pub sky: [f32; 3],
    /// Towards the sky.
    pub direction: [f32; 3],
}

impl Hemisphere {
    fn at(&self, n: V3) -> [f32; 3] {
        let t = 0.5 + 0.5 * dot(n, self.direction);
        let mut out = [0.0; 3];
        for (i, v) in out.iter_mut().enumerate() {
            *v = self.ground[i] + (self.sky[i] - self.ground[i]) * t;
        }
        out
    }
}

/// The views of a viewer's "View" menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewpoint {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
    ThreeQuarter,
}

impl Viewpoint {
    pub const ALL: [Viewpoint; 7] = [
        Viewpoint::Front,
        Viewpoint::Back,
        Viewpoint::Left,
        Viewpoint::Right,
        Viewpoint::Top,
        Viewpoint::Bottom,
        Viewpoint::ThreeQuarter,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Viewpoint::Front => "Front",
            Viewpoint::Back => "Back",
            Viewpoint::Left => "Left",
            Viewpoint::Right => "Right",
            Viewpoint::Top => "Top",
            Viewpoint::Bottom => "Bottom",
            Viewpoint::ThreeQuarter => "3/4",
        }
    }

    pub fn parse(text: &str) -> Option<Viewpoint> {
        match text.to_ascii_lowercase().as_str() {
            "front" => Some(Viewpoint::Front),
            "back" => Some(Viewpoint::Back),
            "left" => Some(Viewpoint::Left),
            "right" => Some(Viewpoint::Right),
            "top" => Some(Viewpoint::Top),
            "bottom" => Some(Viewpoint::Bottom),
            "three-quarter" | "3/4" => Some(Viewpoint::ThreeQuarter),
            _ => None,
        }
    }
}

impl Camera {
    /// A camera at `eye` looking at `target`; none when they are in one place.
    pub fn looking(eye: [f32; 3], target: [f32; 3]) -> Option<Camera> {
        let d = sub(eye, target);
        let distance = dot(d, d).sqrt();
        if distance.is_nan() || distance <= 1e-6 {
            return None;
        }
        Some(Camera {
            target,
            yaw: d[0].atan2(d[2]),
            pitch: (d[1] / distance).clamp(-1.0, 1.0).asin(),
            distance,
        })
    }

    /// A camera that shows the whole model from the front and a little above.
    pub fn framing(model: &Model) -> Camera {
        let (lo, hi) = model
            .bounds_of_visible()
            .or_else(|| model.bounds())
            .unwrap_or(([-1.0; 3], [1.0; 3]));
        let target = [
            (lo[0] + hi[0]) / 2.0,
            (lo[1] + hi[1]) / 2.0,
            (lo[2] + hi[2]) / 2.0,
        ];
        let radius = (0..3)
            .map(|i| (hi[i] - lo[i]).powi(2))
            .sum::<f32>()
            .sqrt()
            .max(1e-3)
            / 2.0;
        Camera {
            target,
            yaw: 0.5,
            pitch: 0.3,
            distance: radius * 3.4,
        }
    }

    /// The same camera looking from `view`.
    pub fn from(self, view: Viewpoint) -> Camera {
        use std::f32::consts::{FRAC_PI_2, PI};
        let (yaw, pitch) = match view {
            Viewpoint::Front => (0.0, 0.0),
            Viewpoint::Back => (PI, 0.0),
            Viewpoint::Left => (-FRAC_PI_2, 0.0),
            Viewpoint::Right => (FRAC_PI_2, 0.0),
            Viewpoint::Top => (0.0, FRAC_PI_2 - 0.001),
            Viewpoint::Bottom => (0.0, -FRAC_PI_2 + 0.001),
            Viewpoint::ThreeQuarter => (0.5, 0.3),
        };
        Camera { yaw, pitch, ..self }
    }

    /// Turned by a drag: `dx` and `dy` in radians, never over the top.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        use std::f32::consts::FRAC_PI_2;
        self.yaw -= dx;
        self.pitch = (self.pitch + dy).clamp(-FRAC_PI_2 + 0.001, FRAC_PI_2 - 0.001);
    }

    /// Moved in the picture's plane, by this much of the distance across and up.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        let forward = norm(sub(self.target, self.eye()));
        let right = norm(cross(forward, [0.0, 1.0, 0.0]));
        let up = cross(right, forward);
        let d = self.distance;
        self.target = add(self.target, add(scale(right, -dx * d), scale(up, dy * d)));
    }

    /// Nearer or further, by a factor.
    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(1e-4, 1e7);
    }

    /// Where the camera is.
    pub fn eye(&self) -> [f32; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        add(self.target, scale([sy * cp, sp, cy * cp], self.distance))
    }
}

/// A finished picture: RGBA, 8 bits, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

type V3 = [f32; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 1e-9 { scale(a, 1.0 / l) } else { a }
}

/// From the model's space to clip space.
#[derive(Clone, Copy)]
struct Transform {
    right: V3,
    up: V3,
    forward: V3,
    eye: V3,
    /// x and y scale after the view; a perspective divides by depth.
    sx: f32,
    sy: f32,
    perspective: bool,
    near: f32,
    far: f32,
}

impl Transform {
    fn new(camera: &Camera, settings: &Settings, aspect: f32, radius: f32) -> Transform {
        let eye = camera.eye();
        let forward = norm(sub(camera.target, eye));
        let mut right = cross(forward, [0.0, 1.0, 0.0]);
        if dot(right, right) < 1e-8 {
            right = [1.0, 0.0, 0.0];
        }
        let right = norm(right);
        let up = cross(right, forward);
        let (sy, perspective) = match settings.projection {
            Projection::Perspective(fov) => {
                (1.0 / (fov.clamp(1.0, 170.0).to_radians() / 2.0).tan(), true)
            }
            Projection::Orthographic => {
                // the same size at the target as the default perspective
                (
                    1.0 / (camera.distance * (35f32.to_radians() / 2.0).tan()),
                    false,
                )
            }
        };
        let near = (camera.distance - radius * 1.5).max(camera.distance * 0.01);
        let far = camera.distance + radius * 6.0;
        Transform {
            right,
            up,
            forward,
            eye,
            sx: sy / aspect,
            sy,
            perspective,
            near,
            far,
        }
    }

    /// Clip coordinates: x, y, depth 0 to 1 times w, and w.
    fn clip(&self, p: V3) -> [f32; 4] {
        let d = sub(p, self.eye);
        let z = dot(d, self.forward);
        let x = dot(d, self.right) * self.sx;
        let y = dot(d, self.up) * self.sy;
        if self.perspective {
            let q = self.far / (self.far - self.near);
            [x, y, q * (z - self.near), z]
        } else {
            let depth = (z - self.near) / (self.far - self.near);
            [x, y, depth, 1.0]
        }
    }
}

/// One vertex after the transform.
#[derive(Clone, Copy)]
struct Vert {
    clip: [f32; 4],
    world: V3,
    normal: V3,
    tangent: V3,
    color: [f32; 4],
    uv: [[f32; 2]; 3],
    /// Bone tint for the weights view.
    bones: V3,
}

/// A triangle ready to fill: screen positions and what it draws with.
struct Tri {
    v: [Vert; 3],
    /// Screen x, y, depth, 1/w per vertex.
    s: [[f32; 4]; 3],
    material: usize,
    /// The mip level for each unit, from how many texels one pixel covers.
    lod: [f32; 3],
}

/// A hue for bone `i`, well apart from its neighbours.
fn bone_color(i: u16) -> V3 {
    let h = (f32::from(i) * 0.618_034).fract() * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
}

fn prepare(mesh: &Mesh, i: usize, transform: &Transform) -> Vert {
    let world = mesh.positions[i];
    let mut bones = [0.0; 3];
    if let (Some(j), Some(w)) = (mesh.joints.get(i), mesh.weights.get(i)) {
        for e in 0..4 {
            bones = add(bones, scale(bone_color(j[e]), w[e]));
        }
    }
    Vert {
        clip: transform.clip(world),
        world,
        normal: mesh.normals.get(i).copied().unwrap_or([0.0; 3]),
        tangent: mesh.tangents.get(i).copied().unwrap_or([0.0; 3]),
        color: mesh.colors.get(i).copied().unwrap_or([1.0; 4]),
        uv: [
            mesh.uvs[0].get(i).copied().unwrap_or([0.0; 2]),
            mesh.uvs[1].get(i).copied().unwrap_or([0.0; 2]),
            mesh.uvs[2].get(i).copied().unwrap_or([0.0; 2]),
        ],
        bones,
    }
}

fn lerp_vert(a: &Vert, b: &Vert, t: f32) -> Vert {
    let m = |x: f32, y: f32| x + (y - x) * t;
    let m3 = |x: V3, y: V3| [m(x[0], y[0]), m(x[1], y[1]), m(x[2], y[2])];
    let m2 = |x: [f32; 2], y: [f32; 2]| [m(x[0], y[0]), m(x[1], y[1])];
    let m4 =
        |x: [f32; 4], y: [f32; 4]| [m(x[0], y[0]), m(x[1], y[1]), m(x[2], y[2]), m(x[3], y[3])];
    Vert {
        clip: m4(a.clip, b.clip),
        world: m3(a.world, b.world),
        normal: m3(a.normal, b.normal),
        tangent: m3(a.tangent, b.tangent),
        color: m4(a.color, b.color),
        uv: [
            m2(a.uv[0], b.uv[0]),
            m2(a.uv[1], b.uv[1]),
            m2(a.uv[2], b.uv[2]),
        ],
        bones: m3(a.bones, b.bones),
    }
}

/// The triangle cut at the near plane: nothing, one or two triangles.
fn clip_near(t: [Vert; 3]) -> Vec<[Vert; 3]> {
    let mut poly: Vec<Vert> = Vec::with_capacity(4);
    let eps = 1e-5;
    for i in 0..3 {
        let (a, b) = (&t[i], &t[(i + 1) % 3]);
        let (da, db) = (
            a.clip[2] - eps * a.clip[3].abs(),
            b.clip[2] - eps * b.clip[3].abs(),
        );
        if da >= 0.0 {
            poly.push(*a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            poly.push(lerp_vert(a, b, da / (da - db)));
        }
    }
    (1..poly.len().saturating_sub(1))
        .map(|i| [poly[0], poly[i], poly[i + 1]])
        .collect()
}

/// Where a map's coordinate comes from for a vertex-independent view of its transform.
fn map_uv(map: &TextureMap, uv: [f32; 2], apply: bool) -> [f32; 2] {
    if !apply {
        return uv;
    }
    let m = &map.matrix;
    [
        m[0][0] * uv[0] + m[0][1] * uv[1] + m[0][2],
        m[1][0] * uv[0] + m[1][1] * uv[1] + m[1][2],
    ]
}

/// Where in a texture the coordinate falls: game textures have their first row at v = 1.
fn wrap_coord(c: f32, wrap: Wrap, size: usize) -> Option<usize> {
    let s = size as i64;
    let i = (c * size as f32).floor() as i64;
    Some(match wrap {
        Wrap::Repeat => i.rem_euclid(s) as usize,
        Wrap::Mirror => {
            let m = i.rem_euclid(2 * s);
            (if m < s { m } else { 2 * s - 1 - m }) as usize
        }
        Wrap::ClampToEdge => i.clamp(0, s - 1) as usize,
        Wrap::ClampToBorder => {
            if i < 0 || i >= s {
                return None;
            }
            i as usize
        }
    })
}

fn fetch(image: &Rgba, x: f32, y: f32, wu: Wrap, wv: Wrap) -> [f32; 4] {
    match (
        wrap_coord(x, wu, image.width),
        wrap_coord(y, wv, image.height),
    ) {
        (Some(px), Some(py)) => {
            let p = image.get(px, py);
            [
                f32::from(p[0]) / 255.0,
                f32::from(p[1]) / 255.0,
                f32::from(p[2]) / 255.0,
                f32::from(p[3]) / 255.0,
            ]
        }
        _ => [0.0; 4],
    }
}

fn bilinear(image: &Rgba, u: f32, v: f32, wu: Wrap, wv: Wrap) -> [f32; 4] {
    let (w, h) = (image.width as f32, image.height as f32);
    let (x, y) = (u - 0.5 / w, v - 0.5 / h);
    let (fx, fy) = ((x * w).rem_euclid(1.0), (y * h).rem_euclid(1.0));
    let (step_x, step_y) = (1.0 / w, 1.0 / h);
    let a = fetch(image, x, y, wu, wv);
    let b = fetch(image, x + step_x, y, wu, wv);
    let c = fetch(image, x, y + step_y, wu, wv);
    let d = fetch(image, x + step_x, y + step_y, wu, wv);
    let mut out = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        out[i] = top + (bottom - top) * fy;
    }
    out
}

fn sample(
    texture: &Texture,
    map: &TextureMap,
    uv: [f32; 2],
    lod: f32,
    settings: &Settings,
) -> [f32; 4] {
    let (u, v) = (uv[0], 1.0 - uv[1]);
    let top = texture.levels.len().saturating_sub(1);
    let lod = (lod + settings.mip_bias).clamp(0.0, top as f32);
    let level = |l: usize| &texture.levels[l.min(top)];
    let (nearest, trilinear) = match settings.filter {
        Filter::Material => (
            if lod > 0.0 {
                !map.linear_min
            } else {
                !map.linear_mag
            },
            map.linear_mip,
        ),
        Filter::Nearest => (true, false),
        Filter::Bilinear => (false, false),
        Filter::Trilinear => (false, true),
    };
    let one = |image: &Rgba| {
        if nearest {
            fetch(image, u, v, map.wrap_u, map.wrap_v)
        } else {
            bilinear(image, u, v, map.wrap_u, map.wrap_v)
        }
    };
    if trilinear && top > 0 {
        let low = lod.floor() as usize;
        let f = lod - low as f32;
        let (a, b) = (one(level(low)), one(level(low + 1)));
        let mut out = [0.0; 4];
        for i in 0..4 {
            out[i] = a[i] + (b[i] - a[i]) * f;
        }
        out
    } else {
        one(level(lod.round() as usize))
    }
}

/// One fragment's values at one point of a triangle.
struct Fragment {
    world: V3,
    normal: V3,
    tangent: V3,
    color: [f32; 4],
    uv: [[f32; 2]; 3],
    bones: V3,
    depth: f32,
}

/// What every fragment needs from the frame.
struct Frame<'a> {
    model: &'a Model,
    textures: &'a Textures,
    settings: &'a Settings,
    eye: V3,
    /// The direction towards the light.
    light: V3,
    right: V3,
    up: V3,
    /// The way the camera looks.
    forward: V3,
    /// Whether no material asks for fog, so that each takes it.
    all_foggy: bool,
}

/// The six combiner stages of `material` for one fragment.
fn run_stages(
    stages: &[Stage; 6],
    buffer_color: [f32; 4],
    primary: [f32; 4],
    fragment: [f32; 4],
    secondary: [f32; 4],
    textures: &[[f32; 4]; 3],
) -> [f32; 4] {
    let mut previous = [0.0; 4];
    let mut buffer = [0.0; 4];
    let mut next_buffer = buffer_color;
    for stage in stages {
        let value = |s: Source| match s {
            Source::Primary => primary,
            Source::FragmentPrimary => fragment,
            Source::FragmentSecondary => secondary,
            Source::Texture(t) => textures[usize::from(t).min(2)],
            Source::PreviousBuffer => buffer,
            Source::Constant => stage.constant,
            Source::Previous => previous,
        };
        let inputs = |i: usize| {
            input(
                value(stage.color_sources[i]),
                stage.color_operands[i],
                false,
            )
        };
        let (a, b, c) = (inputs(0), inputs(1), inputs(2));
        let mut out = [0.0; 4];
        if matches!(stage.color_combine, Combine::Dot3Rgb | Combine::Dot3Rgba) {
            let d = 4.0
                * ((a[0] - 0.5) * (b[0] - 0.5)
                    + (a[1] - 0.5) * (b[1] - 0.5)
                    + (a[2] - 0.5) * (b[2] - 0.5));
            out[0] = d;
            out[1] = d;
            out[2] = d;
        } else {
            for i in 0..3 {
                out[i] = combine(stage.color_combine, a[i], b[i], c[i]);
            }
        }
        for v in out.iter_mut().take(3) {
            *v = (*v * stage.color_scale).clamp(0.0, 1.0);
        }
        let alpha =
            |i: usize| input(value(stage.alpha_sources[i]), stage.alpha_operands[i], true)[0];
        // Dot3 RGBA gives its result to alpha too
        out[3] = if stage.color_combine == Combine::Dot3Rgba {
            out[0]
        } else {
            (combine(stage.alpha_combine, alpha(0), alpha(1), alpha(2)) * stage.alpha_scale)
                .clamp(0.0, 1.0)
        };
        buffer = next_buffer;
        if stage.buffer_color {
            next_buffer[..3].copy_from_slice(&out[..3]);
        }
        if stage.buffer_alpha {
            next_buffer[3] = out[3];
        }
        previous = out;
    }
    previous
}

fn checker(uv: [f32; 2]) -> [f32; 4] {
    let cell = |c: f32| (c * 8.0).floor().rem_euclid(2.0) as i32;
    let on = cell(uv[0]) ^ cell(uv[1]) == 0;
    // a small colour drift says which way each axis runs
    let (fu, fv) = (uv[0].rem_euclid(1.0), uv[1].rem_euclid(1.0));
    let base = if on { 0.85 } else { 0.25 };
    [
        base * (0.7 + 0.3 * fu),
        base * (0.7 + 0.3 * fv),
        base * 0.8,
        1.0,
    ]
}

fn pick_channel(c: [f32; 4], channel: Channel) -> [f32; 4] {
    match channel {
        Channel::Rgb => c,
        Channel::Red => [c[0], c[0], c[0], 1.0],
        Channel::Green => [c[1], c[1], c[1], 1.0],
        Channel::Blue => [c[2], c[2], c[2], 1.0],
        Channel::Alpha => [c[3], c[3], c[3], 1.0],
    }
}

impl Frame<'_> {
    /// The maps' samples for this fragment.
    fn maps(&self, material: &Material, f: &Fragment, n: V3, lod: &[f32; 3]) -> [[f32; 4]; 3] {
        let mut out = [[1.0; 4]; 3];
        for (unit, slot) in material.maps.iter().enumerate() {
            let Some(map) = slot else { continue };
            let Some(texture) = self.textures.map.get(&map.texture) else {
                continue;
            };
            let uv = match map.mapping {
                Mapping::SphereEnvironment | Mapping::CubeEnvironment
                    if self.settings.environment_maps =>
                {
                    let view = norm(sub(self.eye, f.world));
                    let reflected = sub(scale(n, 2.0 * dot(n, view)), view);
                    [
                        dot(reflected, self.right) * 0.5 + 0.5,
                        dot(reflected, self.up) * 0.5 + 0.5,
                    ]
                }
                _ => map_uv(map, f.uv[map.uv_set], self.settings.apply_uv_transforms),
            };
            out[unit] = sample(texture, map, uv, lod[unit], self.settings);
        }
        out
    }

    /// The normal after the material's normal map, when it has one and the mesh has tangents.
    fn bumped(&self, material: &Material, f: &Fragment, n: V3, lod: &[f32; 3]) -> V3 {
        if !self.settings.normal_maps || dot(f.tangent, f.tangent) < 1e-6 {
            return n;
        }
        for (unit, slot) in material.maps.iter().enumerate() {
            let Some(map) = slot.as_ref().filter(|m| m.role == MapRole::Normal) else {
                continue;
            };
            let Some(texture) = self.textures.map.get(&map.texture) else {
                continue;
            };
            let uv = map_uv(map, f.uv[map.uv_set], self.settings.apply_uv_transforms);
            let c = sample(texture, map, uv, lod[unit], self.settings);
            let t = norm(sub(f.tangent, scale(n, dot(f.tangent, n))));
            let b = cross(n, t);
            let (x, y) = (c[0] * 2.0 - 1.0, c[1] * 2.0 - 1.0);
            let z = (1.0 - x * x - y * y).max(0.0).sqrt();
            return norm(add(add(scale(t, x), scale(b, y)), scale(n, z)));
        }
        n
    }

    /// Light on a surface: (diffuse strength, specular strength).
    fn light_on(&self, n: V3, world: V3) -> (f32, f32) {
        let s = self.settings;
        let view = norm(sub(self.eye, world));
        let l = if s.headlight { view } else { self.light };
        let diffuse = dot(n, l).max(0.0) * s.light_strength;
        let half = norm(add(l, view));
        let specular = if s.specular && dot(n, l) > 0.0 {
            dot(n, half).max(0.0).powf(32.0) * s.light_strength
        } else {
            0.0
        };
        (diffuse, specular)
    }

    /// One fragment light through the material's tables: the (primary, secondary) colours.
    fn game_light(&self, material: &Material, n: V3, world: V3) -> ([f32; 4], [f32; 4]) {
        let s = self.settings;
        let view = norm(sub(self.eye, world));
        let l = if s.headlight { view } else { self.light };
        let half = norm(add(l, view));
        let nl = dot(n, l);
        let read = |table: &Option<LightTable>| -> Option<f32> {
            let table = table.as_ref()?;
            let lut = self.textures.luts.get(&table.key)?;
            let cosine = match table.input {
                0 => dot(n, half),
                1 => dot(view, half),
                2 => dot(n, view),
                3 => nl,
                _ => 1.0,
            };
            Some(lut.at(cosine) * table.scale)
        };
        let t = &material.tables;
        // a highlight whose table no file holds stays away: without its shape it would cover
        // the whole surface. One without a table is even
        let shape = |table: &Option<LightTable>| read(table).unwrap_or(f32::from(table.is_none()));
        let d0 = shape(&t.distribution0);
        let d1 = shape(&t.distribution1);
        // green and blue without a table of their own take the red one's value
        let red = read(&t.reflection[0]);
        let reflection = [
            red,
            read(&t.reflection[1]).or(red),
            read(&t.reflection[2]).or(red),
        ];
        let fresnel = read(&t.fresnel);
        let lit = nl.max(0.0) * s.light_strength;
        // the material's hemisphere light lands in the vertex colour, so it is not counted twice
        let ambient = if material.hemisphere_lighting {
            0.0
        } else {
            s.ambient
        };
        let highlight = if t.clamp_highlight && nl <= 0.0 {
            0.0
        } else {
            1.0
        };
        // min(1, N·L / |L + V|²) for each highlight that asks for it
        let sum = add(l, view);
        let geometric = match dot(sum, sum) {
            0.0 => 0.0,
            size => (nl.max(0.0) / size).min(1.0),
        };
        let weak = t.geometric.map(|on| if on { geometric } else { 1.0 });
        let mut primary = [0.0, 0.0, 0.0, material.diffuse[3]];
        let mut secondary = [0.0, 0.0, 0.0, 1.0];
        for i in 0..3 {
            primary[i] = (material.emission[i]
                + material.ambient[i] * ambient
                + material.diffuse[i] * lit * s.light_color[i])
                .clamp(0.0, 1.0);
            let first = material.specular[i] * d0 * weak[0];
            // a reflection takes the light's own colour, not the material's second highlight; one
            // whose table no file holds stays away
            let named = t.reflection[i].is_some() || t.reflection[0].is_some();
            let even = if named { 0.0 } else { material.specular2[i] };
            let own = reflection[i].unwrap_or(even);
            let second = own * d1 * weak[1];
            let shine = if s.specular { s.highlight } else { 0.0 };
            secondary[i] =
                ((first + second) * highlight * shine * s.light_strength * s.light_color[i])
                    .clamp(0.0, 1.0);
        }
        if let Some(f) = fresnel {
            if t.fresnel_selector & 1 != 0 {
                primary[3] = f.clamp(0.0, 1.0);
            }
            if t.fresnel_selector & 2 != 0 {
                secondary[3] = f.clamp(0.0, 1.0);
            }
        }
        (primary, secondary)
    }

    /// The colour of one fragment, before the alpha test and blending.
    fn shade(&self, material: &Material, f: &Fragment, facing: f32, lod: &[f32; 3]) -> [f32; 4] {
        let s = self.settings;
        let mut n = if dot(f.normal, f.normal) > 1e-6 {
            norm(f.normal)
        } else {
            [0.0, 1.0, 0.0]
        };
        // a back face (positive area on screen: y runs down) is lit from its own side
        if facing > 0.0 {
            n = scale(n, -1.0);
        }
        let lit = |albedo: [f32; 4]| {
            let (d, sp) = self.light_on(n, f.world);
            let mut out = albedo;
            for i in 0..3 {
                out[i] = albedo[i] * (s.ambient + d * s.light_color[i]) + sp * 0.15;
            }
            out
        };
        match s.shading {
            Shading::Material => {
                let bumped = self.bumped(material, f, n, lod);
                let maps = self.maps(material, f, bumped, lod);
                let (fragment, secondary) = if s.game_lighting {
                    self.game_light(material, bumped, f.world)
                } else {
                    let (d, sp) = self.light_on(bumped, f.world);
                    let mut fragment = [0.0, 0.0, 0.0, material.diffuse[3]];
                    let mut secondary = [0.0, 0.0, 0.0, 1.0];
                    for i in 0..3 {
                        fragment[i] = (material.emission[i]
                            + material.ambient[i] * s.ambient
                            + material.diffuse[i] * d * s.light_color[i])
                            .clamp(0.0, 1.0);
                        secondary[i] =
                            (material.specular[i] * sp * s.light_color[i]).clamp(0.0, 1.0);
                    }
                    (fragment, secondary)
                };
                let mut primary = f.color;
                if material.hemisphere_lighting {
                    // sky above, ground below, with the viewer's ambient as their strength
                    let sky = 0.5 + 0.5 * n[1];
                    let hemisphere = s.ambient * (0.45 + 0.55 * sky);
                    for (i, v) in primary.iter_mut().enumerate().take(3) {
                        let light = s
                            .hemisphere
                            .as_ref()
                            .map_or(hemisphere, |h| h.at(n)[i] * s.ambient);
                        *v = (f.color[i] * material.diffuse[i] * light).clamp(0.0, 1.0);
                    }
                } else if material.vertex_lighting {
                    for (i, v) in primary.iter_mut().enumerate().take(3) {
                        *v = (f.color[i] * fragment[i]).clamp(0.0, 1.0);
                    }
                }
                let out = run_stages(
                    &material.stages,
                    material.buffer_color,
                    primary,
                    fragment,
                    secondary,
                    &maps,
                );
                match s.fog.filter(|_| material.fog || self.all_foggy) {
                    Some(fog) => fog.over(out, dot(sub(f.world, self.eye), self.forward)),
                    None => out,
                }
            }
            Shading::Textured | Shading::Unlit => {
                let bumped = self.bumped(material, f, n, lod);
                let maps = self.maps(material, f, bumped, lod);
                let base = material
                    .maps
                    .iter()
                    .position(|m| m.as_ref().is_some_and(|m| m.role == MapRole::Base))
                    .or_else(|| material.maps.iter().position(Option::is_some));
                let albedo = base.map_or([0.75, 0.75, 0.75, 1.0], |u| maps[u]);
                let albedo = pick_channel(albedo, s.channel);
                if s.shading == Shading::Unlit {
                    albedo
                } else {
                    let (d, sp) = self.light_on(bumped, f.world);
                    let mut out = albedo;
                    for i in 0..3 {
                        out[i] = albedo[i] * (s.ambient + d * s.light_color[i]) + sp * 0.15;
                    }
                    out
                }
            }
            Shading::Map(unit) => {
                let unit = usize::from(unit).min(2);
                let maps = self.maps(material, f, n, lod);
                pick_channel(maps[unit], s.channel)
            }
            Shading::Clay | Shading::Wireframe => lit([0.72, 0.72, 0.74, 1.0]),
            Shading::Normals => [n[0] * 0.5 + 0.5, n[1] * 0.5 + 0.5, n[2] * 0.5 + 0.5, 1.0],
            Shading::UvChecker => lit(checker(f.uv[s.uv_set.min(2)])),
            Shading::UvColors => {
                let uv = f.uv[s.uv_set.min(2)];
                [uv[0].rem_euclid(1.0), uv[1].rem_euclid(1.0), 0.0, 1.0]
            }
            Shading::VertexColors => f.color,
            Shading::BoneWeights => [f.bones[0], f.bones[1], f.bones[2], 1.0],
            Shading::Depth => {
                let v = (1.0 - f.depth).clamp(0.0, 1.0);
                [v, v, v, 1.0]
            }
        }
    }
}

fn factor_of(factor: Factor, src: [f32; 4], dst: [f32; 4], constant: [f32; 4]) -> [f32; 4] {
    let one = |c: [f32; 4]| [1.0 - c[0], 1.0 - c[1], 1.0 - c[2], 1.0 - c[3]];
    match factor {
        Factor::Zero => [0.0; 4],
        Factor::One => [1.0; 4],
        Factor::SrcColor => src,
        Factor::OneMinusSrcColor => one(src),
        Factor::DstColor => dst,
        Factor::OneMinusDstColor => one(dst),
        Factor::SrcAlpha => [src[3]; 4],
        Factor::OneMinusSrcAlpha => [1.0 - src[3]; 4],
        Factor::DstAlpha => [dst[3]; 4],
        Factor::OneMinusDstAlpha => [1.0 - dst[3]; 4],
        Factor::ConstantColor => constant,
        Factor::OneMinusConstantColor => one(constant),
        Factor::ConstantAlpha => [constant[3]; 4],
        Factor::OneMinusConstantAlpha => [1.0 - constant[3]; 4],
        Factor::SrcAlphaSaturate => {
            let f = src[3].min(1.0 - dst[3]);
            [f, f, f, 1.0]
        }
    }
}

/// A blend equation on one channel: the weighted values, or for min and max the plain ones.
fn blended(equation: u8, source: f32, target: f32, plain_source: f32, plain_target: f32) -> f32 {
    match equation {
        1 => source - target,
        2 => target - source,
        3 => plain_source.min(plain_target),
        4 => plain_source.max(plain_target),
        _ => source + target,
    }
    .clamp(0.0, 1.0)
}

/// A horizontal band of the picture.
struct Band<'a> {
    top: usize,
    width: usize,
    /// What the game's frame holds, its alpha too, which only blending reads.
    color: &'a mut [[f32; 4]],
    /// How much of each pixel the model hides, for a picture without a background.
    cover: &'a mut [f32],
    depth: &'a mut [f32],
}

fn alpha_passes(test: AlphaTest, a: f32) -> bool {
    let a = (a * 255.0).round() as i32;
    match test {
        AlphaTest::Off | AlphaTest::Always => true,
        AlphaTest::Never => false,
        AlphaTest::Equal(r) => a == i32::from(r),
        AlphaTest::NotEqual(r) => a != i32::from(r),
        AlphaTest::Less(r) => a < i32::from(r),
        AlphaTest::LessEqual(r) => a <= i32::from(r),
        AlphaTest::Greater(r) => a > i32::from(r),
        AlphaTest::GreaterEqual(r) => a >= i32::from(r),
    }
}

/// Whether the mode looks at transparency at all.
fn uses_material_blend(shading: Shading) -> bool {
    matches!(
        shading,
        Shading::Material | Shading::Textured | Shading::Unlit
    )
}

fn fill(band: &mut Band, tri: &Tri, frame: &Frame) {
    let [a, b, c] = tri.s;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area == 0.0 {
        return;
    }
    let material = &frame.model.materials[tri.material];
    let settings = frame.settings;
    let height = band.color.len() / band.width.max(1);
    let lo_x = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
    let hi_x = (a[0].max(b[0]).max(c[0]).ceil() as i64).min(band.width as i64 - 1);
    let lo_y = (a[1].min(b[1]).min(c[1]).floor() as i64).max(band.top as i64);
    let hi_y = (a[1].max(b[1]).max(c[1]).ceil() as i64).min((band.top + height) as i64 - 1);
    if hi_x < 0 || hi_y < lo_y {
        return;
    }
    let (depth_test, depth_write, blend, test) = match settings.alpha {
        AlphaMode::Material if uses_material_blend(settings.shading) => (
            material.depth_test,
            material.depth_write,
            material.blend.enabled,
            material.alpha_test,
        ),
        AlphaMode::Material | AlphaMode::Opaque => (true, true, false, AlphaTest::Off),
        AlphaMode::Cutout(level) => (
            true,
            true,
            false,
            AlphaTest::GreaterEqual((level * 255.0) as u8),
        ),
        AlphaMode::Blend => (true, false, true, AlphaTest::Off),
    };
    let plain = crate::scene::Blend {
        src: Factor::SrcAlpha,
        dst: Factor::OneMinusSrcAlpha,
        src_alpha: Factor::One,
        dst_alpha: Factor::OneMinusSrcAlpha,
        ..material.blend
    };
    let mode = match settings.alpha {
        AlphaMode::Blend => &plain,
        _ => &material.blend,
    };
    let inv = 1.0 / area;
    for y in lo_y as usize..=hi_y as usize {
        let py = y as f32 + 0.5;
        let row = (y - band.top) * band.width;
        for x in lo_x..=hi_x as usize {
            let px = x as f32 + 0.5;
            let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) * inv;
            let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) * inv;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
            if !(0.0..=1.0).contains(&z) {
                continue;
            }
            let at = row + x;
            if depth_test && z >= band.depth[at] {
                continue;
            }
            let (p0, p1, p2) = (w0 * a[3], w1 * b[3], w2 * c[3]);
            let inv_sum = 1.0 / (p0 + p1 + p2);
            let (p0, p1, p2) = (p0 * inv_sum, p1 * inv_sum, p2 * inv_sum);
            let m3 = |f: fn(&Vert) -> V3| {
                let (u, v, s) = (f(&tri.v[0]), f(&tri.v[1]), f(&tri.v[2]));
                [
                    u[0] * p0 + v[0] * p1 + s[0] * p2,
                    u[1] * p0 + v[1] * p1 + s[1] * p2,
                    u[2] * p0 + v[2] * p1 + s[2] * p2,
                ]
            };
            let (ca, cb, cc) = (tri.v[0].color, tri.v[1].color, tri.v[2].color);
            let mut uv = [[0.0; 2]; 3];
            for (set, out) in uv.iter_mut().enumerate() {
                let (u, v, s) = (tri.v[0].uv[set], tri.v[1].uv[set], tri.v[2].uv[set]);
                *out = [
                    u[0] * p0 + v[0] * p1 + s[0] * p2,
                    u[1] * p0 + v[1] * p1 + s[1] * p2,
                ];
            }
            let fragment = Fragment {
                world: m3(|v| v.world),
                normal: m3(|v| v.normal),
                tangent: m3(|v| v.tangent),
                color: [
                    ca[0] * p0 + cb[0] * p1 + cc[0] * p2,
                    ca[1] * p0 + cb[1] * p1 + cc[1] * p2,
                    ca[2] * p0 + cb[2] * p1 + cc[2] * p2,
                    ca[3] * p0 + cb[3] * p1 + cc[3] * p2,
                ],
                uv,
                bones: m3(|v| v.bones),
                depth: z,
            };
            let color = frame.shade(material, &fragment, area, &tri.lod);
            if !alpha_passes(test, color[3]) {
                continue;
            }
            let out = if blend {
                let dst = band.color[at];
                let sf = factor_of(mode.src, color, dst, mode.color);
                let df = factor_of(mode.dst, color, dst, mode.color);
                let sa = factor_of(mode.src_alpha, color, dst, mode.color)[3];
                let da = factor_of(mode.dst_alpha, color, dst, mode.color)[3];
                let mut o = [0.0; 4];
                for i in 0..3 {
                    o[i] = blended(
                        mode.equation,
                        color[i] * sf[i],
                        dst[i] * df[i],
                        color[i],
                        dst[i],
                    );
                }
                o[3] = blended(
                    mode.alpha_equation,
                    color[3] * sa,
                    dst[3] * da,
                    color[3],
                    dst[3],
                );
                // what it keeps of the frame shows through it, also where the frame is a factor
                // of its own colour; what it adds to the frame is there, and so is all light the
                // frame holds by now
                let tints = mode.equation == 0 && mode.src == Factor::DstColor;
                let kept = (0..3).fold(1.0, |least: f32, i| {
                    least.min(df[i] + if tints { color[i] } else { 0.0 })
                });
                let there = (0..3).fold(0.0, |most: f32, i| most.max(color[i] * sf[i]).max(o[i]));
                let cover = 1.0 - (1.0 - band.cover[at]) * kept;
                band.cover[at] = cover.max(there).clamp(0.0, 1.0);
                o
            } else {
                band.cover[at] = 1.0;
                color
            };
            band.color[at] = out;
            if depth_write {
                band.depth[at] = z;
            }
        }
    }
}

/// How far apart the texels are per pixel, as a mip level, for each unit.
fn triangle_lod(
    s: &[[f32; 4]; 3],
    v: &[Vert; 3],
    material: &Material,
    textures: &Textures,
) -> [f32; 3] {
    let screen = ((s[1][0] - s[0][0]) * (s[2][1] - s[0][1])
        - (s[1][1] - s[0][1]) * (s[2][0] - s[0][0]))
        .abs()
        .max(1e-3);
    let mut out = [0.0; 3];
    for (unit, slot) in material.maps.iter().enumerate() {
        let Some(map) = slot else { continue };
        let Some(t) = textures
            .map
            .get(&map.texture)
            .and_then(|t| t.levels.first())
        else {
            continue;
        };
        let (a, b, c) = (
            v[0].uv[map.uv_set],
            v[1].uv[map.uv_set],
            v[2].uv[map.uv_set],
        );
        let area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
            * (t.width * t.height) as f32;
        out[unit] = if area > 0.0 {
            0.5 * (area / screen).log2().max(0.0)
        } else {
            0.0
        };
    }
    out
}

/// The draw order: opaque first, then the translucent layers, each by priority.
fn draw_order(model: &Model, settings: &Settings) -> Vec<usize> {
    let mut order: Vec<usize> = (0..model.meshes.len())
        .filter(|&i| !settings.hidden.contains(&i))
        .filter(|&i| settings.show_hidden || model.meshes[i].visible)
        .collect();
    order.sort_by_key(|&i| {
        let mesh = &model.meshes[i];
        let layer = model.materials.get(mesh.material).map_or(0, |m| m.layer);
        (layer, mesh.priority, i)
    });
    order
}

/// A line over the picture, in model space.
struct Line {
    from: V3,
    to: V3,
    color: [f32; 4],
    /// Hidden by what is in front of it.
    depth: bool,
    width: usize,
}

fn overlay_lines(model: &Model, order: &[usize], settings: &Settings) -> Vec<Line> {
    let mut lines = Vec::new();
    let (lo, hi) = model.bounds().unwrap_or(([-1.0; 3], [1.0; 3]));
    let size = (0..3).map(|i| hi[i] - lo[i]).fold(1e-3, f32::max);
    if settings.grid {
        let step = 10f32.powf((size / 2.0).log10().floor());
        let reach = ((size / step).ceil() as i32 + 1).min(40);
        let center = [
            ((lo[0] + hi[0]) / 2.0 / step).round() * step,
            ((lo[2] + hi[2]) / 2.0 / step).round() * step,
        ];
        for i in -reach..=reach {
            let t = i as f32 * step;
            let far = reach as f32 * step;
            let color = if i == 0 {
                [0.5, 0.5, 0.55, 0.55]
            } else {
                [0.5, 0.5, 0.55, 0.16]
            };
            lines.push(Line {
                from: [center[0] + t, lo[1], center[1] - far],
                to: [center[0] + t, lo[1], center[1] + far],
                color,
                depth: true,
                width: 1,
            });
            lines.push(Line {
                from: [center[0] - far, lo[1], center[1] + t],
                to: [center[0] + far, lo[1], center[1] + t],
                color,
                depth: true,
                width: 1,
            });
        }
    }
    if settings.axes {
        let reach = size * 0.75;
        for (axis, color) in [
            ([reach, 0.0, 0.0], [0.95, 0.25, 0.25, 1.0]),
            ([0.0, reach, 0.0], [0.3, 0.85, 0.3, 1.0]),
            ([0.0, 0.0, reach], [0.3, 0.45, 0.95, 1.0]),
        ] {
            lines.push(Line {
                from: [0.0; 3],
                to: axis,
                color,
                depth: false,
                width: 2,
            });
        }
    }
    if settings.bounds {
        let corner = |i: usize| {
            [
                if i & 1 == 0 { lo[0] } else { hi[0] },
                if i & 2 == 0 { lo[1] } else { hi[1] },
                if i & 4 == 0 { lo[2] } else { hi[2] },
            ]
        };
        for a in 0..8usize {
            for bit in [1usize, 2, 4] {
                if a & bit == 0 {
                    lines.push(Line {
                        from: corner(a),
                        to: corner(a | bit),
                        color: [0.95, 0.75, 0.2, 1.0],
                        depth: true,
                        width: 1,
                    });
                }
            }
        }
    }
    let wire = settings.wireframe || settings.shading == Shading::Wireframe;
    let focus_material = match settings.focus {
        Some(Focus::Material(i)) => Some(i),
        _ => None,
    };
    for &m in order {
        let mesh = &model.meshes[m];
        if focus_material == Some(mesh.material) {
            mesh_edges(mesh, FOCUS_COLOR, false, &mut lines);
        }
        if wire {
            let color = if settings.shading == Shading::Wireframe {
                [0.75, 0.82, 0.95, 1.0]
            } else {
                [0.05, 0.05, 0.08, 0.75]
            };
            mesh_edges(
                mesh,
                color,
                settings.shading != Shading::Wireframe,
                &mut lines,
            );
        }
        if settings.normals {
            for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
                lines.push(Line {
                    from: *p,
                    to: add(*p, scale(norm(*n), size * 0.03)),
                    color: [0.4, 0.8, 1.0, 1.0],
                    depth: true,
                    width: 1,
                });
            }
        }
    }
    if settings.skeleton {
        for (i, bone) in model.bones.iter().enumerate() {
            let focused = settings.focus == Some(Focus::Bone(i));
            let (link, mark, width) = if focused {
                (FOCUS_COLOR, FOCUS_COLOR, 4)
            } else {
                ([1.0, 0.72, 0.15, 1.0], [1.0, 0.95, 0.5, 1.0], 2)
            };
            let at = [bone.world[0][3], bone.world[1][3], bone.world[2][3]];
            if let Some(p) = bone.parent.and_then(|p| model.bones.get(p)) {
                lines.push(Line {
                    from: [p.world[0][3], p.world[1][3], p.world[2][3]],
                    to: at,
                    color: link,
                    depth: false,
                    width,
                });
            }
            let dot_size = size * 0.006;
            for axis in [
                [dot_size, 0.0, 0.0],
                [0.0, dot_size, 0.0],
                [0.0, 0.0, dot_size],
            ] {
                lines.push(Line {
                    from: sub(at, axis),
                    to: add(at, axis),
                    color: mark,
                    depth: false,
                    width,
                });
            }
        }
    }
    lines
}

/// A mesh's triangle edges as thin lines.
fn mesh_edges(mesh: &Mesh, color: [f32; 4], depth: bool, lines: &mut Vec<Line>) {
    for t in mesh.indices.chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if a < b || !has_edge(t, b, a) {
                lines.push(Line {
                    from: mesh.positions[a as usize],
                    to: mesh.positions[b as usize],
                    color,
                    depth,
                    width: 1,
                });
            }
        }
    }
}

fn has_edge(t: &[u32], a: u32, b: u32) -> bool {
    (t[0] == a && t[1] == b) || (t[1] == a && t[2] == b) || (t[2] == a && t[0] == b)
}

fn draw_line(
    line: &Line,
    transform: &Transform,
    (w, h): (usize, usize),
    thick: usize,
    color: &mut [[f32; 4]],
    cover: &mut [f32],
    depth: &[f32],
) {
    let (mut a, mut b) = (transform.clip(line.from), transform.clip(line.to));
    let eps = 1e-5;
    let inside = |p: &[f32; 4]| p[2] - eps * p[3].abs() >= 0.0;
    if !inside(&a) && !inside(&b) {
        return;
    }
    let cut = |o: [f32; 4], i: [f32; 4]| {
        let (d0, d1) = (o[2] - eps * o[3].abs(), i[2] - eps * i[3].abs());
        let t = d0 / (d0 - d1);
        [
            o[0] + (i[0] - o[0]) * t,
            o[1] + (i[1] - o[1]) * t,
            o[2] + (i[2] - o[2]) * t,
            o[3] + (i[3] - o[3]) * t,
        ]
    };
    if !inside(&a) {
        a = cut(a, b);
    } else if !inside(&b) {
        b = cut(b, a);
    }
    let screen = |p: [f32; 4]| {
        [
            (p[0] / p[3] * 0.5 + 0.5) * w as f32,
            (0.5 - p[1] / p[3] * 0.5) * h as f32,
            p[2] / p[3],
        ]
    };
    let (sa, sb) = (screen(a), screen(b));
    let steps = (sb[0] - sa[0]).abs().max((sb[1] - sa[1]).abs()).ceil();
    if !steps.is_finite() || steps > 20_000.0 {
        return;
    }
    let steps = steps.max(1.0) as usize;
    let radius = (line.width * thick) as i64;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let (x, y, z) = (
            sa[0] + (sb[0] - sa[0]) * t,
            sa[1] + (sb[1] - sa[1]) * t,
            sa[2] + (sb[2] - sa[2]) * t,
        );
        for oy in 0..radius {
            for ox in 0..radius {
                let (px, py) = (x as i64 + ox - radius / 2, y as i64 + oy - radius / 2);
                if px < 0 || py < 0 || px >= w as i64 || py >= h as i64 {
                    continue;
                }
                let at = py as usize * w + px as usize;
                if line.depth && z > depth[at] + 2e-4 {
                    continue;
                }
                let a = line.color[3];
                let d = color[at];
                color[at] = [
                    d[0] + (line.color[0] - d[0]) * a,
                    d[1] + (line.color[1] - d[1]) * a,
                    d[2] + (line.color[2] - d[2]) * a,
                    d[3],
                ];
                cover[at] = 1.0 - (1.0 - cover[at]) * (1.0 - a);
            }
        }
    }
}

fn background(settings: &Settings, w: usize, h: usize, shown_scale: usize) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            out[y * w + x] = match settings.background {
                Background::Solid(c) => [c[0], c[1], c[2], 1.0],
                Background::Gradient => {
                    let t = y as f32 / h.max(1) as f32;
                    [0.20 - 0.08 * t, 0.21 - 0.08 * t, 0.24 - 0.08 * t, 1.0]
                }
                Background::Checker => {
                    let cell = 12 * shown_scale;
                    let v = if (x / cell + y / cell) % 2 == 0 {
                        0.62
                    } else {
                        0.42
                    };
                    [v, v, v, 1.0]
                }
                Background::Transparent => [0.0, 0.0, 0.0, 1.0],
            };
        }
    }
    out
}

/// The background alone as `render` draws it (exposure and gamma included) at `width`×`height`,
/// for what lies under marks over the picture.
pub fn background_image(settings: &Settings, width: usize, height: usize) -> Image {
    let color = background(settings, width, height, 1);
    let cover = vec![uncovered(settings); color.len()];
    finish(&color, &cover, width, width, height, 1, settings)
}

/// How much a pixel shows before anything is drawn on it.
fn uncovered(settings: &Settings) -> f32 {
    match settings.background {
        Background::Transparent => 0.0,
        _ => 1.0,
    }
}

/// Draws `model` into a picture of `width`×`height`.
pub fn render(
    model: &Model,
    textures: &Textures,
    camera: &Camera,
    settings: &Settings,
    width: usize,
    height: usize,
) -> Image {
    let (width, height) = (width.clamp(1, 8192), height.clamp(1, 8192));
    let k = settings.antialias.clamp(1, 4);
    let (w, h) = (width * k, height * k);
    let (lo, hi) = model.bounds().unwrap_or(([-1.0; 3], [1.0; 3]));
    let center = scale(add(lo, hi), 0.5);
    let radius = dot(sub(hi, lo), sub(hi, lo)).sqrt().max(1e-3) / 2.0
        + dot(sub(center, camera.target), sub(center, camera.target)).sqrt();
    let transform = Transform::new(camera, settings, w as f32 / h as f32, radius);
    let order = draw_order(model, settings);
    let (sy, cy) = settings.light_yaw.sin_cos();
    let (sp, cp) = settings.light_pitch.sin_cos();
    let frame = Frame {
        model,
        textures,
        settings,
        eye: transform.eye,
        light: norm([sy * cp, sp, cy * cp]),
        right: transform.right,
        up: transform.up,
        forward: transform.forward,
        all_foggy: !model.materials.iter().any(|m| m.fog),
    };
    let mut tris = Vec::new();
    if settings.shading != Shading::Wireframe {
        for &m in &order {
            let mesh = &model.meshes[m];
            let Some(material) = model.materials.get(mesh.material) else {
                continue;
            };
            let cull = match settings.culling {
                Culling::Material => material.cull,
                Culling::TwoSided => Cull::Never,
                Culling::Back => Cull::Back,
                Culling::Front => Cull::Front,
            };
            if cull == Cull::Always {
                continue;
            }
            for t in mesh.indices.chunks_exact(3) {
                let verts = [
                    prepare(mesh, t[0] as usize, &transform),
                    prepare(mesh, t[1] as usize, &transform),
                    prepare(mesh, t[2] as usize, &transform),
                ];
                for v in clip_near(verts) {
                    let screen = v.map(|p| {
                        let inv = 1.0 / p.clip[3];
                        [
                            (p.clip[0] * inv * 0.5 + 0.5) * w as f32,
                            (0.5 - p.clip[1] * inv * 0.5) * h as f32,
                            p.clip[2] * inv,
                            inv,
                        ]
                    });
                    let area = (screen[1][0] - screen[0][0]) * (screen[2][1] - screen[0][1])
                        - (screen[1][1] - screen[0][1]) * (screen[2][0] - screen[0][0]);
                    // y points down on screen, so a counter-clockwise face has a negative area
                    let back = area > 0.0;
                    if (cull == Cull::Back && back) || (cull == Cull::Front && !back) {
                        continue;
                    }
                    let lod = triangle_lod(&screen, &v, material, textures);
                    tris.push(Tri {
                        v,
                        s: screen,
                        material: mesh.material,
                        lod,
                    });
                }
            }
        }
    }
    let mut color = background(settings, w, h, k);
    let mut cover = vec![uncovered(settings); w * h];
    let mut depth = vec![1.0f32; w * h];
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 16);
    let band_rows = h.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let (tris, frame) = (&tris, &frame);
        for (i, ((c, v), d)) in color
            .chunks_mut(band_rows * w)
            .zip(cover.chunks_mut(band_rows * w))
            .zip(depth.chunks_mut(band_rows * w))
            .enumerate()
        {
            scope.spawn(move || {
                let mut band = Band {
                    top: i * band_rows,
                    width: w,
                    color: c,
                    cover: v,
                    depth: d,
                };
                for tri in tris {
                    fill(&mut band, tri, frame);
                }
            });
        }
    });
    for line in overlay_lines(model, &order, settings) {
        draw_line(&line, &transform, (w, h), k, &mut color, &mut cover, &depth);
    }
    finish(&color, &cover, w, width, height, k, settings)
}

/// Shrinks the drawn picture to its shown size and applies exposure and gamma.
fn finish(
    color: &[[f32; 4]],
    cover: &[f32],
    w: usize,
    width: usize,
    height: usize,
    k: usize,
    settings: &Settings,
) -> Image {
    let inverse = 1.0 / settings.gamma.max(0.01);
    let mut pixels = vec![[0u8; 4]; width * height];
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.0f32; 4];
            for sy in 0..k {
                for sx in 0..k {
                    let at = (y * k + sy) * w + x * k + sx;
                    // over nothing the colour is there by as much as it covers already
                    let c = color[at];
                    sum[0] += c[0];
                    sum[1] += c[1];
                    sum[2] += c[2];
                    sum[3] += cover[at];
                }
            }
            let a = sum[3] / (k * k) as f32;
            let to = |v: f32| {
                let v = if sum[3] > 0.0 { v / sum[3] } else { 0.0 };
                let v = (v * settings.exposure).clamp(0.0, 1.0);
                let v = if settings.gamma == 1.0 {
                    v
                } else {
                    v.powf(inverse)
                };
                (v * 255.0).round() as u8
            };
            pixels[y * width + x] = [
                to(sum[0]),
                to(sum[1]),
                to(sum[2]),
                (a * 255.0).round() as u8,
            ];
        }
    }
    Image {
        width,
        height,
        pixels,
    }
}

/// A map's picture with the UV layout of `model`'s meshes that use it drawn over it.
pub fn uv_layout(
    model: &Model,
    texture: &str,
    image: Option<&Rgba>,
    size: usize,
    channel: Channel,
) -> Image {
    let (width, height) = match image {
        Some(i) => {
            let f = (size as f32 / i.width.max(i.height) as f32).max(0.01);
            (
                ((i.width as f32 * f) as usize).max(1),
                ((i.height as f32 * f) as usize).max(1),
            )
        }
        None => (size.max(1), size.max(1)),
    };
    let mut pixels = vec![[40, 40, 44, 255]; width * height];
    if let Some(i) = image {
        for y in 0..height {
            for x in 0..width {
                let p = i.get(x * i.width / width, y * i.height / height);
                let c = pick_channel(
                    [
                        f32::from(p[0]) / 255.0,
                        f32::from(p[1]) / 255.0,
                        f32::from(p[2]) / 255.0,
                        f32::from(p[3]) / 255.0,
                    ],
                    channel,
                );
                pixels[y * width + x] = [
                    (c[0] * 255.0) as u8,
                    (c[1] * 255.0) as u8,
                    (c[2] * 255.0) as u8,
                    255,
                ];
            }
        }
    }
    for mesh in &model.meshes {
        let Some(material) = model.materials.get(mesh.material) else {
            continue;
        };
        for map in material
            .maps
            .iter()
            .flatten()
            .filter(|m| m.texture == texture)
        {
            let uvs = &mesh.uvs[map.uv_set];
            if uvs.is_empty() {
                continue;
            }
            for t in mesh.indices.chunks_exact(3) {
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let (ua, ub) = (
                        map_uv(map, uvs[a as usize], true),
                        map_uv(map, uvs[b as usize], true),
                    );
                    let px = |uv: [f32; 2]| {
                        (
                            uv[0].rem_euclid(1.0) * width as f32,
                            (1.0 - uv[1].rem_euclid(1.0)) * height as f32,
                        )
                    };
                    // lines that wrap around the picture are not drawn across it
                    if (ua[0] - ub[0]).abs() >= 1.0 || (ua[1] - ub[1]).abs() >= 1.0 {
                        continue;
                    }
                    if ua[0].floor() != ub[0].floor() || ua[1].floor() != ub[1].floor() {
                        continue;
                    }
                    let ((x0, y0), (x1, y1)) = (px(ua), px(ub));
                    let steps = (x1 - x0).abs().max((y1 - y0).abs()).ceil().max(1.0) as usize;
                    for i in 0..=steps {
                        let f = i as f32 / steps as f32;
                        let (x, y) = (x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
                        if (x as usize) < width && (y as usize) < height {
                            pixels[y as usize * width + x as usize] = [255, 214, 90, 255];
                        }
                    }
                }
            }
        }
    }
    Image {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_frames_what_shows_not_what_the_game_hides() {
        let part = |x: f32, visible| Mesh {
            visible,
            positions: vec![[x, 0.0, 0.0], [x + 2.0, 0.0, 0.0]],
            ..Mesh::default()
        };
        let model = Model {
            meshes: vec![part(0.0, true), part(100.0, false)],
            ..Model::default()
        };
        let camera = Camera::framing(&model);
        assert_eq!(camera.target[0], 1.0);
        // all hidden: then all counts, or there is nothing to aim at
        let hidden = Model {
            meshes: vec![part(4.0, false)],
            ..Model::default()
        };
        assert_eq!(Camera::framing(&hidden).target[0], 5.0);
    }
    use crate::scene::{Bone, Material, Mesh, Model};

    /// A square facing +Z, side 2, with a solid material.
    fn square() -> Model {
        let mut stage = Stage {
            color_scale: 1.0,
            alpha_scale: 1.0,
            ..Stage::default()
        };
        stage.color_sources = [Source::Primary; 3];
        stage.alpha_sources = [Source::Primary; 3];
        let mut stages = [stage; 6];
        for s in stages.iter_mut().skip(1) {
            s.color_sources = [Source::Previous; 3];
            s.alpha_sources = [Source::Previous; 3];
        }
        Model {
            parts: Vec::new(),
            notes: Vec::new(),
            name: "square".into(),
            meshes: vec![Mesh {
                name: "a".into(),
                material: 0,
                visible: true,
                positions: vec![
                    [-1.0, -1.0, 0.0],
                    [1.0, -1.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [-1.0, 1.0, 0.0],
                ],
                normals: vec![[0.0, 0.0, 1.0]; 4],
                colors: vec![[1.0, 0.0, 0.0, 1.0]; 4],
                uvs: [
                    vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                    Vec::new(),
                    Vec::new(),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
                ..Mesh::default()
            }],
            materials: vec![Material {
                name: "m".into(),
                stages,
                depth_test: true,
                depth_write: true,
                cull: Cull::Back,
                ..Material::default()
            }],
            bones: Vec::new(),
        }
    }

    fn flat() -> Settings {
        Settings {
            grid: false,
            antialias: 1,
            background: Background::Solid([0.0, 0.0, 1.0]),
            ..Settings::default()
        }
    }

    fn front(model: &Model) -> Camera {
        Camera::framing(model).from(Viewpoint::Front)
    }

    #[test]
    fn a_square_fills_the_middle_of_the_picture() {
        let m = square();
        let image = render(&m, &Textures::default(), &front(&m), &flat(), 64, 64);
        assert_eq!(image.pixels[32 * 64 + 32], [255, 0, 0, 255]);
        assert_eq!(image.pixels[0], [0, 0, 255, 255]);
    }

    #[test]
    fn back_faces_follow_the_culling_setting() {
        let m = square();
        let behind = front(&m).from(Viewpoint::Back);
        let image = render(&m, &Textures::default(), &behind, &flat(), 64, 64);
        assert_eq!(image.pixels[32 * 64 + 32], [0, 0, 255, 255]);
        let two = Settings {
            culling: Culling::TwoSided,
            ..flat()
        };
        let image = render(&m, &Textures::default(), &behind, &two, 64, 64);
        assert_eq!(image.pixels[32 * 64 + 32], [255, 0, 0, 255]);
    }

    #[test]
    fn hidden_meshes_and_the_transparent_background_are_kept_out() {
        let m = square();
        let mut s = flat();
        s.hidden.insert(0);
        s.background = Background::Transparent;
        let image = render(&m, &Textures::default(), &front(&m), &s, 8, 8);
        assert!(image.pixels.iter().all(|p| p[3] == 0));
    }

    #[test]
    fn a_map_is_sampled_with_its_first_row_at_v_one() {
        let mut m = square();
        let mut image = Rgba::new(8, 8);
        for x in 0..8 {
            for y in 0..4 {
                image.pixels[y * 8 + x] = [0, 255, 0, 255];
            }
            for y in 4..8 {
                image.pixels[y * 8 + x] = [255, 255, 255, 255];
            }
        }
        let mut t = Textures::default();
        t.map.insert(
            "t".into(),
            Texture {
                levels: vec![image],
            },
        );
        m.materials[0].maps[0] = Some(TextureMap {
            texture: "t".into(),
            role: MapRole::Base,
            mapping: Mapping::Uv,
            uv_set: 0,
            coordinate: 0,
            scale: [1.0; 2],
            rotation: 0.0,
            translation: [0.0; 2],
            transform_style: 0,
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            wrap_u: Wrap::Repeat,
            wrap_v: Wrap::Repeat,
            linear_mag: false,
            linear_min: false,
            linear_mip: false,
        });
        m.materials[0].stages[0].color_sources = [Source::Texture(0); 3];
        let image = render(&m, &t, &front(&m), &flat(), 64, 64);
        let (top, bottom) = (image.pixels[24 * 64 + 32], image.pixels[40 * 64 + 32]);
        assert_eq!(top, [0, 255, 0, 255]);
        assert_eq!(bottom, [255, 255, 255, 255]);
    }

    #[test]
    fn combiners_compute_like_the_gpu() {
        let mut stages = [Stage {
            color_scale: 1.0,
            alpha_scale: 1.0,
            color_sources: [Source::Previous; 3],
            alpha_sources: [Source::Previous; 3],
            ..Stage::default()
        }; 6];
        stages[0].color_sources = [Source::Primary, Source::Constant, Source::Previous];
        stages[0].color_combine = Combine::Modulate;
        stages[0].color_scale = 2.0;
        stages[0].constant = [0.5, 0.25, 1.0, 1.0];
        stages[0].alpha_sources = [Source::Constant; 3];
        let out = run_stages(
            &stages,
            [0.0; 4],
            [0.5, 1.0, 1.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            &[[0.0; 4]; 3],
        );
        assert_eq!(out, [0.5, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn the_blue_channel_view_shows_one_channel() {
        assert_eq!(
            pick_channel([0.1, 0.2, 0.3, 0.4], Channel::Blue),
            [0.3, 0.3, 0.3, 1.0]
        );
        assert_eq!(
            pick_channel([0.1, 0.2, 0.3, 0.4], Channel::Alpha),
            [0.4, 0.4, 0.4, 1.0]
        );
    }

    #[test]
    fn a_light_table_is_read_from_zero_or_with_the_sign() {
        let values: Vec<f32> = (0..256).map(|i| i as f32).collect();
        let by_size = Lut {
            absolute: true,
            values: values.clone(),
            steps: vec![1.0; 256],
        };
        assert_eq!(by_size.at(0.5), 128.0);
        assert_eq!(by_size.at(-0.5), 0.0, "the light is behind");
        assert_eq!(by_size.at(f32::NAN), 0.0);
        assert_eq!(by_size.at(1.0), 256.0, "the last entry and its step");
        assert_eq!(
            by_size.at(0.5 + 0.25 / 256.0),
            128.25,
            "between two entries"
        );
        let signed = Lut {
            absolute: false,
            values,
            steps: vec![1.0; 256],
        };
        assert_eq!(signed.at(0.5), 64.0);
        assert_eq!(signed.at(f32::NAN), 0.0);
        assert_eq!(signed.at(-0.5), 192.0);
        assert_eq!(signed.at(-1.0), 128.0);
        assert_eq!(signed.at(1.0), 128.0, "entry 127 and its step");
        assert_eq!(signed.at(-0.25 / 128.0), 255.75);
    }

    #[test]
    fn a_tables_words_hold_values_and_signed_steps() {
        let lut = Lut::of_words(true, &[0x40_0FFF, 0xC0_0000]);
        assert_eq!(lut.values, [1.0, 0.0]);
        assert_eq!(lut.steps, [0.5, -0.5]);
    }

    #[test]
    fn the_camera_turns_moves_and_stays_upright() {
        let mut c = Camera {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
        };
        c.orbit(0.0, 100.0);
        assert!(c.pitch < std::f32::consts::FRAC_PI_2);
        let mut c = Camera {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
        };
        c.pan(0.5, 0.0);
        // the camera looks along -Z; dragging right moves the target left of the picture
        assert!((c.target[0] - 5.0).abs() < 1e-4 || (c.target[0] + 5.0).abs() < 1e-4);
        c.zoom(0.5);
        assert_eq!(c.distance, 5.0);
        for s in Shading::ALL {
            assert_eq!(Shading::parse(s.key()), Some(s));
        }
        assert_eq!(Viewpoint::parse("TOP"), Some(Viewpoint::Top));
    }

    #[test]
    fn blending_follows_its_equation_and_its_alpha_factors() {
        assert_eq!(blended(0, 0.5, 0.25, 1.0, 1.0), 0.75);
        assert_eq!(blended(1, 0.5, 0.25, 1.0, 1.0), 0.25);
        assert_eq!(blended(2, 0.5, 0.25, 1.0, 1.0), 0.0);
        assert_eq!(blended(3, 0.5, 0.25, 0.75, 0.5), 0.5);
        assert_eq!(blended(4, 0.5, 0.25, 0.75, 0.5), 0.75);
    }

    #[test]
    fn a_fog_colours_the_materials_that_ask_or_all_where_none_does() {
        // two squares side by side, a material each, wholly in the fog
        let mut m = square();
        m.materials.push(m.materials[0].clone());
        let mut other = m.meshes[0].clone();
        other.material = 1;
        for at in &mut other.positions {
            at[0] += 4.0;
        }
        m.meshes.push(other);
        let s = Settings {
            shading: Shading::Material,
            background: Background::Solid([0.0; 3]),
            fog: Some(Fog {
                kind: crate::fog::FogKind::Linear,
                color: [0.0, 1.0, 0.0],
                start: -2.0,
                end: -1.0,
                density: 1.0,
            }),
            ..flat()
        };
        let green = |m: &Model| {
            let p = render(m, &Textures::default(), &front(m), &s, 64, 32).pixels;
            let is = |half: usize| {
                let mut side = (0..p.len()).filter(|i| (i % 64) / 32 == half);
                side.any(|i| p[i] == [0, 255, 0, 255])
            };
            (is(0), is(1))
        };
        assert_eq!(green(&m), (true, true));
        m.materials[1].fog = true;
        assert_eq!(green(&m), (false, true));
    }

    #[test]
    fn what_shows_is_not_the_alpha_a_material_writes() {
        // a red square whose combiner leaves alpha 0
        let mut m = square();
        let red = Stage {
            color_scale: 1.0,
            alpha_scale: 1.0,
            constant: [1.0, 0.0, 0.0, 0.0],
            color_sources: [Source::Constant; 3],
            alpha_sources: [Source::Constant; 3],
            ..Stage::default()
        };
        m.materials[0].stages = [red; 6];
        m.materials[0].blend = crate::scene::Blend {
            enabled: true,
            src: Factor::One,
            dst: Factor::Zero,
            src_alpha: Factor::One,
            dst_alpha: Factor::Zero,
            ..Default::default()
        };
        let middle = |m: &Model, background| {
            let s = Settings {
                shading: Shading::Material,
                background,
                ..flat()
            };
            render(m, &Textures::default(), &front(m), &s, 32, 32).pixels[16 * 32 + 16]
        };
        for background in [Background::Gradient, Background::Transparent] {
            assert_eq!(middle(&m, background), [255, 0, 0, 255]);
        }
        // half see-through: half red over a background, red that covers half without one
        for s in &mut m.materials[0].stages {
            s.constant[3] = 0.5;
        }
        m.materials[0].blend.src = Factor::SrcAlpha;
        m.materials[0].blend.dst = Factor::OneMinusSrcAlpha;
        let black = Background::Solid([0.0; 3]);
        assert_eq!(middle(&m, black), [128, 0, 0, 255]);
        assert_eq!(middle(&m, Background::Transparent), [255, 0, 0, 128]);
        // light added to the frame is there without a background too
        m.materials[0].blend.src = Factor::One;
        m.materials[0].blend.dst = Factor::One;
        for s in &mut m.materials[0].stages {
            s.constant = [0.5, 0.0, 0.0, 0.0];
        }
        assert_eq!(middle(&m, black), [128, 0, 0, 255]);
        assert_eq!(middle(&m, Background::Transparent), [255, 0, 0, 128]);
        // two such lights, one before the other, add up
        for s in &mut m.materials[0].stages {
            s.constant = [0.4, 0.4, 0.4, 0.0];
        }
        m.materials[0].depth_write = false;
        let mut two = m.clone();
        let mut front = two.meshes[0].clone();
        front.positions.iter_mut().for_each(|p| p[2] += 0.01);
        two.meshes.push(front);
        assert_eq!(middle(&two, black), [204, 204, 204, 255]);
        let alone = middle(&two, Background::Transparent);
        assert_eq!(alone, [255, 255, 255, 204]);
        // a colour the frame is taken times: white changes nothing, grey takes half away
        m.materials[0].blend.src = Factor::DstColor;
        m.materials[0].blend.dst = Factor::Zero;
        for (grey, over_white, alone) in [(1.0, 255, 0), (0.5, 128, 128)] {
            for s in &mut m.materials[0].stages {
                s.constant = [grey, grey, grey, 1.0];
            }
            let white = middle(&m, Background::Solid([1.0; 3]));
            assert_eq!(white[..3], [over_white; 3]);
            let without = middle(&m, Background::Transparent);
            assert_eq!(without, [0, 0, 0, alone]);
        }
    }

    #[test]
    fn the_buffer_starts_with_its_colour() {
        let mut stages = [Stage {
            color_scale: 1.0,
            alpha_scale: 1.0,
            color_sources: [Source::PreviousBuffer; 3],
            alpha_sources: [Source::PreviousBuffer; 3],
            ..Stage::default()
        }; 6];
        // the first stage sees nothing yet; the second what the register said
        stages[0].color_sources = [Source::Primary; 3];
        let start = [0.25, 0.5, 0.75, 1.0];
        let out = run_stages(&stages, start, [1.0; 4], [0.0; 4], [0.0; 4], &[[0.0; 4]; 3]);
        assert_eq!(out, start);
    }

    #[test]
    fn a_front_face_is_lit_by_its_own_normal() {
        let m = square();
        let s = Settings {
            shading: Shading::Normals,
            ..flat()
        };
        let image = render(&m, &Textures::default(), &front(&m), &s, 32, 32);
        // a normal towards +Z shows blue-dominant
        let [r, g, b, _] = image.pixels[16 * 32 + 16];
        assert!(b > 240 && r < 140 && g < 140, "{r} {g} {b}");
    }

    #[test]
    fn dot3_rgba_writes_alpha_too() {
        let mut stages = [Stage {
            color_scale: 1.0,
            alpha_scale: 1.0,
            color_sources: [Source::Previous; 3],
            alpha_sources: [Source::Previous; 3],
            ..Stage::default()
        }; 6];
        stages[0].color_sources = [Source::Primary, Source::Primary, Source::Primary];
        stages[0].color_combine = Combine::Dot3Rgba;
        stages[0].alpha_sources = [Source::Constant; 3];
        let out = run_stages(
            &stages,
            [0.0; 4],
            [1.0, 0.5, 0.5, 1.0],
            [0.0; 4],
            [0.0; 4],
            &[[0.0; 4]; 3],
        );
        assert_eq!(out, [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn highlights_can_be_switched_off() {
        let mut m = square();
        m.materials[0].specular = [1.0; 4];
        m.materials[0].fragment_lighting = true;
        m.materials[0].stages[0].color_sources = [Source::FragmentSecondary; 3];
        let on = Settings {
            highlight: 1.0,
            ..flat()
        };
        let off = Settings {
            specular: false,
            ..on.clone()
        };
        let c = front(&m);
        let t = Textures::default();
        let middle = |s: &Settings| render(&m, &t, &c, s, 32, 32).pixels[16 * 32 + 16];
        assert!(middle(&on)[0] > 0);
        assert_eq!(middle(&off)[0], 0);
    }

    /// Seen and lit from the front, L + V is twice L, and the factor a quarter; one factor leaves
    /// the other highlight alone.
    #[test]
    fn a_geometric_factor_weakens_its_own_highlight() {
        let mut m = square();
        m.materials[0].specular = [0.4, 0.0, 0.0, 1.0];
        m.materials[0].specular2 = [0.0, 0.4, 0.0, 1.0];
        m.materials[0].fragment_lighting = true;
        m.materials[0].stages[0].color_sources = [Source::FragmentSecondary; 3];
        let s = Settings {
            highlight: 1.0,
            headlight: true,
            ..flat()
        };
        let mut middle = |geometric| {
            m.materials[0].tables.geometric = geometric;
            let [r, g, ..] =
                render(&m, &Textures::default(), &front(&m), &s, 32, 32).pixels[16 * 32 + 16];
            (r, g)
        };
        let (full, _) = middle([false, false]);
        let near = |a: u8, b: f32| (f32::from(a) - b).abs() <= 2.0;
        let quarter = f32::from(full) / 4.0;
        for (geometric, first, second) in [
            ([false, false], f32::from(full), f32::from(full)),
            ([true, false], quarter, f32::from(full)),
            ([false, true], f32::from(full), quarter),
        ] {
            let (r, g) = middle(geometric);
            assert!(near(r, first) && near(g, second), "{geometric:?}: {r} {g}");
        }
    }

    /// With a reflection table the light's own colour shines, not the material's second one:
    /// the games leave that black on such materials.
    #[test]
    fn a_reflection_shines_on_a_material_without_a_second_highlight() {
        let mut m = square();
        let material = &mut m.materials[0];
        material.specular = [0.0; 4];
        material.specular2 = [0.0; 4];
        material.fragment_lighting = true;
        material.stages[0].color_sources = [Source::FragmentSecondary; 3];
        let table = LightTable {
            key: "set/red".into(),
            input: 2,
            scale: 1.0,
        };
        let s = Settings {
            highlight: 1.0,
            ..flat()
        };
        let mut t = Textures::default();
        let lut = Lut {
            absolute: true,
            values: vec![1.0; 256],
            steps: vec![0.0; 256],
        };
        t.luts.insert(table.key.clone(), lut);
        let middle = |m: &Model| render(m, &t, &front(m), &s, 32, 32).pixels[16 * 32 + 16];
        assert_eq!(middle(&m)[..3], [0, 0, 0]);
        m.materials[0].tables.reflection[0] = Some(table);
        let lit = middle(&m);
        assert!(lit[0] > 0, "{lit:?}");
        // one whose table is in no file does not give way to an even second highlight
        m.materials[0].specular2 = [0.5; 4];
        m.materials[0].tables.reflection[0].as_mut().unwrap().key = "set/nowhere".into();
        assert_eq!(middle(&m)[..3], [0, 0, 0]);
        m.materials[0].specular2 = [0.0; 4];
        // the first highlight: even without a table, away when its table is in no file
        m.materials[0].tables.reflection[0] = None;
        m.materials[0].specular = [0.5; 4];
        assert!(middle(&m)[0] > 0);
        m.materials[0].tables.distribution0 = Some(LightTable {
            key: "set/nowhere".into(),
            input: 2,
            scale: 1.0,
        });
        assert_eq!(middle(&m)[..3], [0, 0, 0]);
    }

    #[test]
    fn repeats_mirror_and_clamp() {
        assert_eq!(wrap_coord(1.25, Wrap::Repeat, 4), Some(1));
        assert_eq!(wrap_coord(-0.25, Wrap::Repeat, 4), Some(3));
        assert_eq!(wrap_coord(1.25, Wrap::Mirror, 4), Some(2));
        assert_eq!(wrap_coord(1.25, Wrap::ClampToEdge, 4), Some(3));
        assert_eq!(wrap_coord(1.25, Wrap::ClampToBorder, 4), None);
    }

    #[test]
    fn background_image_is_what_render_draws_without_a_model() {
        let m = Model::default();
        for background in [
            Background::Gradient,
            Background::Checker,
            Background::Solid([0.3, 0.6, 0.9]),
        ] {
            let settings = Settings {
                background,
                antialias: 1,
                grid: false,
                axes: false,
                exposure: 1.7,
                gamma: 1.4,
                ..Settings::default()
            };
            let drawn = render(
                &m,
                &Textures::default(),
                &Camera::framing(&m),
                &settings,
                48,
                48,
            );
            assert_eq!(background_image(&settings, 48, 48).pixels, drawn.pixels);
        }
    }

    #[test]
    fn a_model_without_triangles_draws_only_the_background() {
        let m = Model::default();
        let image = render(
            &m,
            &Textures::default(),
            &Camera::framing(&m),
            &flat(),
            4,
            4,
        );
        assert!(image.pixels.iter().all(|p| *p == [0, 0, 255, 255]));
    }

    /// The square with a second mesh of another material beside it, and two bones.
    fn two_parts() -> Model {
        let mut m = square();
        let mut other = m.meshes[0].clone();
        other.material = 1;
        for p in other.positions.iter_mut() {
            p[0] += 3.0;
        }
        m.meshes.push(other);
        m.materials.push(m.materials[0].clone());
        let at = |y: f32| {
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, y],
                [0.0, 0.0, 1.0, 0.0],
            ]
        };
        m.bones = vec![
            Bone {
                world: at(0.0),
                ..Bone::default()
            },
            Bone {
                parent: Some(0),
                world: at(1.0),
                ..Bone::default()
            },
        ];
        m
    }

    fn lines_of(m: &Model, settings: &Settings) -> Vec<([f32; 4], usize)> {
        let order = draw_order(m, settings);
        overlay_lines(m, &order, settings)
            .iter()
            .map(|l| (l.color, l.width))
            .collect()
    }

    #[test]
    fn focus_bone_changes_only_the_skeleton_overlay() {
        let m = two_parts();
        let plain = Settings {
            skeleton: true,
            ..flat()
        };
        let focused = Settings {
            focus: Some(Focus::Bone(1)),
            ..plain.clone()
        };
        let (a, b) = (lines_of(&m, &plain), lines_of(&m, &focused));
        assert_eq!(a.len(), b.len());
        let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        // the bone's link to its parent and its three dot strokes
        assert_eq!(changed.len(), 4);
        for &i in &changed {
            assert_eq!(b[i].0, FOCUS_COLOR);
            assert!(b[i].1 > a[i].1, "drawn thicker");
        }
        // without the skeleton there is nothing to focus
        let off = Settings {
            skeleton: false,
            ..focused
        };
        assert!(lines_of(&m, &off).is_empty());
        let image = |s: &Settings| render(&m, &Textures::default(), &front(&m), s, 48, 48);
        assert_ne!(
            image(&plain).pixels,
            image(&Settings {
                focus: Some(Focus::Bone(1)),
                ..plain.clone()
            })
            .pixels
        );
        let flat = flat();
        assert_eq!(
            image(&flat).pixels,
            image(&Settings {
                focus: Some(Focus::Bone(1)),
                ..flat.clone()
            })
            .pixels
        );
    }

    #[test]
    fn focus_material_outlines_its_meshes() {
        let m = two_parts();
        let focused = Settings {
            focus: Some(Focus::Material(1)),
            ..flat()
        };
        let lines = lines_of(&m, &focused);
        // the second square's two triangles, three edges each, as the wireframe draws them
        assert_eq!(lines.len(), 6);
        assert!(lines.iter().all(|l| l.0 == FOCUS_COLOR));
        let order = draw_order(&m, &focused);
        let drawn = overlay_lines(&m, &order, &focused);
        assert!(
            drawn.iter().all(|l| l.from[0] >= 2.0 && l.to[0] >= 2.0),
            "only material 1's mesh"
        );
        let none = Settings {
            focus: Some(Focus::Material(7)),
            ..flat()
        };
        assert!(lines_of(&m, &none).is_empty());
        // a hidden mesh is not outlined
        let hidden = Settings {
            hidden: HashSet::from([1]),
            ..focused
        };
        assert!(lines_of(&m, &hidden).is_empty());
    }
}
